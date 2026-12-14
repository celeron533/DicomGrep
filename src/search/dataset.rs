use super::{
    CompiledTagCondition, CompiledTagExpression, ResultDicomFile, ResultDicomItem, SearchError,
    charset::{
        TextCharsetContext, dataset_text_charset, decode_declared_text, is_charset_sensitive_vr,
    },
};
use crate::{SearchCriteria, TagSelector, criteria::ValueMatcher};
use dicom_core::{PrimitiveValue, Tag, VR, dictionary::UidDictionary, header::Header};
use dicom_dictionary_std::{sop_class::StandardSopClassDictionary, tags};
use dicom_object::{InMemDicomObject, meta::FileMetaTable};
use std::path::Path;

fn matches_tag(criteria: &SearchCriteria, tag: Tag, creator: Option<&str>) -> bool {
    criteria.search_tag.is_none_or(|wanted| wanted == tag)
        && criteria.private_tag.as_ref().is_none_or(|wanted| {
            tag.group() == wanted.group
                && tag.element() >= 0x1000
                && tag.element() as u8 == wanted.offset
                && creator == Some(wanted.creator.as_str())
        })
}

struct MatchedItems {
    count: usize,
    items: Vec<ResultDicomItem>,
    is_summary: bool,
}

impl MatchedItems {
    fn new(is_summary: bool) -> Self {
        Self {
            count: 0,
            items: Vec::new(),
            is_summary,
        }
    }

    fn push(&mut self, item: impl FnOnce() -> ResultDicomItem) {
        self.count += 1;
        if !self.is_summary {
            self.items.push(item());
        }
    }
}

pub(super) fn search_dataset(
    filename: &Path,
    criteria: &SearchCriteria,
    matcher: &ValueMatcher,
    object: &InMemDicomObject,
    meta: Option<&FileMetaTable>,
    is_summary: bool,
) -> Result<Option<ResultDicomFile>, SearchError> {
    let charset = dataset_text_charset(object, None)?;
    let sop_class_uid = read_string(object, tags::SOP_CLASS_UID, charset.as_ref())?;
    if sop_class_mismatch(criteria, sop_class_uid.as_deref()) {
        return Ok(None);
    }
    let sop_class_name = sop_class_uid
        .as_deref()
        .and_then(|uid| StandardSopClassDictionary.by_uid(uid))
        .map(|entry| entry.name.to_owned());
    let mut items = MatchedItems::new(is_summary);
    if let Some(meta) = meta {
        for element in meta.to_element_iter() {
            if let Some(value) = element.value().primitive() {
                compare_primitive(
                    element.tag(),
                    element.vr(),
                    value,
                    criteria,
                    matcher,
                    charset.as_ref(),
                    None,
                    &mut items,
                )?;
            }
        }
    }
    compare_dataset(object, criteria, matcher, charset.as_ref(), &mut items)?;
    let match_count = items.count;
    if match_count == 0 {
        return Ok(None);
    }
    Ok(Some(ResultDicomFile {
        full_filename: filename.to_path_buf(),
        sop_class_name,
        sop_class_uid,
        patient_name: read_string(object, tags::PATIENT_NAME, charset.as_ref())?
            .unwrap_or_default(),
        match_count,
        is_summary,
        items: items.items,
    }))
}

pub(super) fn search_dataset_expression(
    filename: &Path,
    criteria: &SearchCriteria,
    matcher: &CompiledTagExpression<'_>,
    object: &InMemDicomObject,
    meta: Option<&FileMetaTable>,
    is_summary: bool,
) -> Result<Option<ResultDicomFile>, SearchError> {
    let charset = dataset_text_charset(object, None)?;
    let sop_class_uid = read_string(object, tags::SOP_CLASS_UID, charset.as_ref())?;
    if sop_class_mismatch(criteria, sop_class_uid.as_deref()) {
        return Ok(None);
    }
    let sop_class_name = sop_class_uid
        .as_deref()
        .and_then(|uid| StandardSopClassDictionary.by_uid(uid))
        .map(|entry| entry.name.to_owned());
    let mut items = MatchedItems::new(is_summary);
    let mut matched = vec![false; matcher.conditions.len()];
    if let Some(meta) = meta {
        for element in meta.to_element_iter() {
            if let Some(value) = element.value().primitive() {
                let tag = element.tag();
                let selected = matcher.conditions.iter().enumerate().filter(|(_, condition)| {
                    matches!(condition.selector, TagSelector::Numeric(wanted) if wanted == tag)
                });
                compare_primitive_expression(
                    tag,
                    element.vr(),
                    value,
                    charset.as_ref(),
                    None,
                    selected,
                    &mut matched,
                    &mut items,
                )?;
            }
        }
    }
    compare_dataset_expression(object, matcher, charset.as_ref(), &mut matched, &mut items)?;
    if !matcher.matches(&matched) {
        return Ok(None);
    }
    Ok(Some(ResultDicomFile {
        full_filename: filename.to_path_buf(),
        sop_class_name,
        sop_class_uid,
        patient_name: read_string(object, tags::PATIENT_NAME, charset.as_ref())?
            .unwrap_or_default(),
        match_count: items.count,
        is_summary: items.is_summary,
        items: items.items,
    }))
}

pub(super) fn prefix_sop_class_mismatch(
    object: &InMemDicomObject,
    criteria: &SearchCriteria,
) -> Result<bool, SearchError> {
    let charset = dataset_text_charset(object, None)?;
    let uid = read_string(object, tags::SOP_CLASS_UID, charset.as_ref())?;
    Ok(sop_class_mismatch(criteria, uid.as_deref()))
}

fn selector_candidate(selector: &TagSelector, tag: Tag) -> bool {
    match selector {
        TagSelector::Numeric(wanted) => *wanted == tag,
        TagSelector::Private(wanted) => {
            wanted.group == tag.group()
                && tag.element() >= 0x1000
                && wanted.offset == tag.element() as u8
        }
    }
}

fn selector_matches(selector: &TagSelector, tag: Tag, creator: Option<&str>) -> bool {
    match selector {
        TagSelector::Numeric(wanted) => *wanted == tag,
        TagSelector::Private(wanted) => {
            wanted.group == tag.group()
                && tag.element() >= 0x1000
                && wanted.offset == tag.element() as u8
                && creator == Some(wanted.creator.as_str())
        }
    }
}

fn compare_dataset_expression(
    dataset: &InMemDicomObject,
    matcher: &CompiledTagExpression<'_>,
    inherited_charset: Option<&TextCharsetContext>,
    matched: &mut [bool],
    results: &mut MatchedItems,
) -> Result<(), SearchError> {
    let charset = dataset_text_charset(dataset, inherited_charset)?;
    for element in dataset {
        let tag = element.tag();
        let candidate = matcher
            .conditions
            .iter()
            .any(|condition| selector_candidate(&condition.selector, tag));
        let creator = if candidate && tag.group() % 2 == 1 && tag.element() >= 0x1000 {
            read_string(
                dataset,
                Tag(tag.group(), tag.element() >> 8),
                charset.as_ref(),
            )?
            .map(|value| value.trim_end_matches([' ', '\0']).to_owned())
        } else {
            None
        };
        let selected = matcher
            .conditions
            .iter()
            .enumerate()
            .filter(|(_, condition)| {
                selector_matches(&condition.selector, tag, creator.as_deref())
            });
        if let Some(items) = element.value().items() {
            let mut any_match = false;
            for (index, condition) in selected {
                if condition.matches_sequence {
                    matched[index] = true;
                    any_match = true;
                }
            }
            if any_match {
                results.push(|| ResultDicomItem {
                    tag,
                    value_string: format!("Count = {}", items.len()),
                    buffer: Vec::new(),
                    detected_vr: element.vr(),
                    private_creator: creator,
                });
            }
            for item in items {
                compare_dataset_expression(item, matcher, charset.as_ref(), matched, results)?;
            }
        } else if let Some(value) = element.value().primitive() {
            compare_primitive_expression(
                tag,
                element.vr(),
                value,
                charset.as_ref(),
                creator.as_deref(),
                selected,
                matched,
                results,
            )?;
        }
    }
    Ok(())
}

fn sop_class_mismatch(criteria: &SearchCriteria, uid: Option<&str>) -> bool {
    !criteria.search_sop_class_uid.trim().is_empty()
        && uid.is_some_and(|uid| uid != criteria.search_sop_class_uid)
}

fn read_string(
    object: &InMemDicomObject,
    tag: Tag,
    charset: Option<&TextCharsetContext>,
) -> Result<Option<String>, SearchError> {
    let Ok(element) = object.element(tag) else {
        return Ok(None);
    };
    let value = element
        .to_str()
        .map_err(|error| SearchError::TextDecode(error.to_string()))?
        .into_owned();
    if let Some(charset) = charset.filter(|_| is_charset_sensitive_vr(element.vr())) {
        Ok(Some(decode_declared_text(&value, charset)?))
    } else {
        Ok(Some(value))
    }
}

fn compare_dataset(
    dataset: &InMemDicomObject,
    criteria: &SearchCriteria,
    matcher: &ValueMatcher,
    inherited_charset: Option<&TextCharsetContext>,
    results: &mut MatchedItems,
) -> Result<(), SearchError> {
    let charset = dataset_text_charset(dataset, inherited_charset)?;
    for element in dataset {
        let tag = element.tag();
        let candidate = criteria.search_tag.is_none_or(|wanted| wanted == tag)
            && criteria.private_tag.as_ref().is_none_or(|wanted| {
                wanted.group == tag.group() && wanted.offset == tag.element() as u8
            });
        let creator = if candidate && tag.group() % 2 == 1 && tag.element() >= 0x1000 {
            read_string(
                dataset,
                Tag(tag.group(), tag.element() >> 8),
                charset.as_ref(),
            )?
            .map(|value| value.trim_end_matches([' ', '\0']).to_owned())
        } else {
            None
        };
        if let Some(items) = element.value().items() {
            if criteria.search_text.is_empty() && matches_tag(criteria, tag, creator.as_deref()) {
                results.push(|| ResultDicomItem {
                    tag,
                    value_string: format!("Count = {}", items.len()),
                    buffer: Vec::new(),
                    detected_vr: element.vr(),
                    private_creator: creator.clone(),
                });
            }
            for item in items {
                compare_dataset(item, criteria, matcher, charset.as_ref(), results)?;
            }
        } else if let Some(value) = element.value().primitive() {
            compare_primitive(
                tag,
                element.vr(),
                value,
                criteria,
                matcher,
                charset.as_ref(),
                creator.as_deref(),
                results,
            )?;
        }
    }
    Ok(())
}

fn compare_primitive(
    tag: Tag,
    vr: VR,
    value: &PrimitiveValue,
    criteria: &SearchCriteria,
    matcher: &ValueMatcher,
    charset: Option<&TextCharsetContext>,
    private_creator: Option<&str>,
    results: &mut MatchedItems,
) -> Result<(), SearchError> {
    if !matches_tag(criteria, tag, private_creator) {
        return Ok(());
    }
    compare_primitive_value(tag, vr, value, charset, private_creator, results, |value| {
        value.matches(matcher)
    })
}

fn compare_primitive_expression<'a>(
    tag: Tag,
    vr: VR,
    value: &PrimitiveValue,
    charset: Option<&TextCharsetContext>,
    private_creator: Option<&str>,
    selected: impl Iterator<Item = (usize, &'a CompiledTagCondition)>,
    matched: &mut [bool],
    results: &mut MatchedItems,
) -> Result<(), SearchError> {
    let mut selected = selected.peekable();
    if selected.peek().is_none() {
        return Ok(());
    }
    compare_primitive_value(tag, vr, value, charset, private_creator, results, |value| {
        let mut any_match = false;
        for (index, condition) in selected {
            if value.matches(&condition.matcher) {
                matched[index] = true;
                any_match = true;
            }
        }
        any_match
    })
}

enum PrimitiveMatchValue<'a> {
    Unknown(&'a str),
    Decoded(&'a str),
    Components(&'a [String]),
}

impl PrimitiveMatchValue<'_> {
    fn matches(&self, matcher: &ValueMatcher) -> bool {
        match self {
            Self::Unknown(value) => matcher.matches_str(value),
            Self::Decoded(value) => matcher.matches_components(value),
            Self::Components(values) => matcher.matches(values),
        }
    }
}

fn compare_primitive_value(
    tag: Tag,
    vr: VR,
    value: &PrimitiveValue,
    charset: Option<&TextCharsetContext>,
    private_creator: Option<&str>,
    results: &mut MatchedItems,
    matches: impl FnOnce(PrimitiveMatchValue<'_>) -> bool,
) -> Result<(), SearchError> {
    if matches!(vr, VR::OB | VR::OF | VR::OW) || value.multiplicity() == 0 {
        return Ok(());
    }
    if vr == VR::UN {
        let bytes = value.to_bytes();
        let un_value = if bytes.len() > 1 {
            bytes
                .iter()
                .map(|byte| {
                    if byte.is_ascii() {
                        char::from(*byte)
                    } else {
                        '?'
                    }
                })
                .collect()
        } else {
            String::new()
        };
        if matches(PrimitiveMatchValue::Unknown(&un_value)) {
            results.push(|| ResultDicomItem {
                tag,
                value_string: un_value,
                buffer: bytes.into_owned(),
                detected_vr: vr,
                private_creator: private_creator.map(str::to_owned),
            });
        }
    } else if let Some(charset) = charset.filter(|_| is_charset_sensitive_vr(vr)) {
        let raw = value.to_str();
        let decoded = decode_declared_text(&raw, charset)?;
        if matches(PrimitiveMatchValue::Decoded(&decoded)) {
            results.push(|| ResultDicomItem {
                tag,
                buffer: decoded.as_bytes().to_vec(),
                value_string: decoded,
                detected_vr: vr,
                private_creator: private_creator.map(str::to_owned),
            });
        }
    } else {
        let values = value.to_multi_str();
        if matches(PrimitiveMatchValue::Components(&values)) {
            results.push(|| ResultDicomItem {
                tag,
                value_string: values.join("\\"),
                buffer: primitive_value_bytes(vr, value),
                detected_vr: vr,
                private_creator: private_creator.map(str::to_owned),
            });
        }
    }
    Ok(())
}

fn primitive_value_bytes(vr: VR, value: &PrimitiveValue) -> Vec<u8> {
    if vr == VR::AT
        && let PrimitiveValue::Tags(tags) = value
    {
        let mut bytes = Vec::with_capacity(tags.len() * 4);
        for tag in tags {
            bytes.extend_from_slice(&tag.group().to_ne_bytes());
            bytes.extend_from_slice(&tag.element().to_ne_bytes());
        }
        return bytes;
    }
    value.to_bytes().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_counts_matches_without_constructing_details() {
        let mut matches = MatchedItems::new(true);
        matches.push(|| panic!("summary search must not construct an item"));
        matches.push(|| panic!("summary search must not construct an item"));
        assert_eq!(matches.count, 2);
        assert!(matches.items.is_empty());
    }
}
