use super::common::{sample_object, write_object};
use dicom_core::{DataElement, Length, Tag, VR, value::Value};
use dicom_dictionary_std::{tags, uids};
use dicom_grep_core::{
    CancellationToken, MatchPattern, PrivateTag, SearchCriteria, SearchError, SearchProgressEvent,
    SearchService, TagCondition, TagExpression, TagSelector,
};
use dicom_object::InMemDicomObject;
use std::sync::Mutex;

fn condition(selector: TagSelector, value: &str) -> TagExpression {
    TagExpression::Condition(TagCondition {
        selector,
        value: value.into(),
    })
}

#[test]
fn nested_expressions_match_across_sequence_items_and_collect_unique_matching_details() {
    let directory = tempfile::tempdir().unwrap();
    let nested = InMemDicomObject::from_element_iter([DataElement::new(
        tags::PATIENT_ID,
        VR::LO,
        "NESTED-42",
    )]);
    let mut object = sample_object("Smith^John");
    object.put(DataElement::new(
        tags::REFERENCED_STUDY_SEQUENCE,
        VR::SQ,
        Value::new_sequence(vec![nested], Length::UNDEFINED),
    ));
    let path = directory.path().join("nested.dcm");
    write_object(&path, object, uids::EXPLICIT_VR_LITTLE_ENDIAN);

    let expression = TagExpression::And(vec![
        condition(TagSelector::Numeric(tags::PATIENT_NAME), "Smith"),
        TagExpression::Or(vec![
            condition(TagSelector::Numeric(tags::MODALITY), "MR"),
            condition(TagSelector::Numeric(tags::PATIENT_ID), "NESTED"),
        ]),
    ]);
    let criteria = SearchCriteria {
        search_path: directory.path().into(),
        ..Default::default()
    };
    let report = SearchService::default()
        .search_expression(&criteria, &expression, &CancellationToken::default())
        .unwrap();

    assert_eq!(report.matches.len(), 1);
    let result = &report.matches[0];
    assert_eq!(result.match_count, 2);
    assert!(
        result
            .items
            .iter()
            .any(|item| item.tag == tags::PATIENT_NAME)
    );
    assert!(result.items.iter().any(|item| item.tag == tags::PATIENT_ID));
    assert!(result.items.iter().all(|item| item.tag != tags::MODALITY));

    let mut service = SearchService::default();
    let summary = service
        .search_expression_streaming_with_options(
            &criteria,
            &expression,
            &CancellationToken::default(),
            true,
            |_| {},
        )
        .unwrap();
    assert_eq!(summary.match_file_count, 1);
    let inspected = SearchService::inspect_file_expression(&criteria, &expression, &path)
        .unwrap()
        .unwrap();
    assert_eq!(inspected.match_count, result.match_count);
    assert_eq!(inspected.items.len(), result.items.len());
}

#[test]
fn overlapping_conditions_report_an_element_only_once_and_legacy_search_is_unchanged() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("patient.dcm");
    write_object(
        &path,
        sample_object("Smith^John"),
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
    );
    let criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_tag: Some(tags::PATIENT_NAME),
        search_text: "Smith".into(),
        ..Default::default()
    };
    let expression = TagExpression::And(vec![
        condition(TagSelector::Numeric(tags::PATIENT_NAME), "Smith"),
        condition(TagSelector::Numeric(tags::PATIENT_NAME), "John"),
    ]);
    let legacy = SearchService::default()
        .search(&criteria, &CancellationToken::default())
        .unwrap();
    let combined = SearchService::default()
        .search_expression(&criteria, &expression, &CancellationToken::default())
        .unwrap();

    assert_eq!(legacy.matches.len(), 1);
    assert_eq!(combined.matches.len(), 1);
    assert_eq!(combined.matches[0].match_count, 1);
    assert_eq!(combined.matches[0].items.len(), 1);
    assert_eq!(
        combined.matches[0].items[0].tag,
        legacy.matches[0].items[0].tag
    );

    let rows = Mutex::new(Vec::new());
    SearchService::default()
        .search_expression_streaming_with_options(
            &criteria,
            &expression,
            &CancellationToken::default(),
            true,
            |event| {
                if let SearchProgressEvent::FileCompleted {
                    result: Some(file), ..
                } = event
                {
                    rows.lock()
                        .unwrap()
                        .push((file.match_count, file.items.len()));
                }
            },
        )
        .unwrap();
    assert_eq!(rows.into_inner().unwrap(), vec![(1, 0)]);
}

#[test]
fn private_tag_conditions_match_their_creator() {
    let directory = tempfile::tempdir().unwrap();
    let mut object = sample_object("Private");
    object.put(DataElement::new(Tag(0x0011, 0x0010), VR::LO, "ACME"));
    object.put(DataElement::new(
        Tag(0x0011, 0x1001),
        VR::LO,
        "private-value",
    ));
    let path = directory.path().join("private.dcm");
    write_object(&path, object, uids::EXPLICIT_VR_LITTLE_ENDIAN);
    let criteria = SearchCriteria {
        search_path: directory.path().into(),
        ..Default::default()
    };
    let expression = condition(
        TagSelector::Private(PrivateTag::parse("(0011,xx01)", "ACME").unwrap()),
        "private",
    );

    let report = SearchService::default()
        .search_expression(&criteria, &expression, &CancellationToken::default())
        .unwrap();
    assert_eq!(report.matches.len(), 1);
    assert_eq!(report.matches[0].items.len(), 1);
    assert_eq!(
        report.matches[0].items[0].private_creator.as_deref(),
        Some("ACME")
    );
}

#[test]
fn rejects_empty_groups_and_invalid_condition_regexes() {
    let directory = tempfile::tempdir().unwrap();
    let criteria = SearchCriteria {
        search_path: directory.path().into(),
        match_pattern: MatchPattern::Regex,
        ..Default::default()
    };
    let mut service = SearchService::default();
    let empty_group = TagExpression::And(Vec::new());
    assert!(matches!(
        service.search_expression(&criteria, &empty_group, &CancellationToken::default()),
        Err(SearchError::InvalidExpression(_))
    ));

    let invalid_regex = condition(TagSelector::Numeric(tags::PATIENT_NAME), "[");
    assert!(matches!(
        service.search_expression(&criteria, &invalid_regex, &CancellationToken::default()),
        Err(SearchError::Regex(_))
    ));
}
