use super::SearchError;
use dicom_core::VR;
use dicom_dictionary_std::tags;
use dicom_encoding::text::{SpecificCharacterSet, TextCodec};
use dicom_object::InMemDicomObject;

#[derive(Clone)]
struct TextCharsetExtension {
    code: String,
    codec: SpecificCharacterSet,
    escape_sequences: &'static [&'static [u8]],
}

#[derive(Clone)]
pub(super) struct TextCharsetContext {
    default_codec: SpecificCharacterSet,
    extensions: Vec<TextCharsetExtension>,
}

pub(super) fn dataset_text_charset(
    dataset: &InMemDicomObject,
    inherited_charset: Option<&TextCharsetContext>,
) -> Result<Option<TextCharsetContext>, SearchError> {
    let Ok(element) = dataset.element(tags::SPECIFIC_CHARACTER_SET) else {
        return Ok(inherited_charset.cloned());
    };
    let value = element
        .to_str()
        .map_err(|error| SearchError::TextDecode(error.to_string()))?;
    parse_text_charset_declaration(&value)
}

fn parse_text_charset_declaration(
    declaration: &str,
) -> Result<Option<TextCharsetContext>, SearchError> {
    let mut values = declaration.split('\\');
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if !matches!(
        normalize_charset_code(first).as_str(),
        "" | "ISO IR 6" | "ISO 2022 IR 6"
    ) {
        return Ok(None);
    }

    let mut extensions = Vec::new();
    for code in values.filter(|code| !code.trim().is_empty()) {
        let normalized_code = normalize_charset_code(code);
        let codec = SpecificCharacterSet::from_code(code.trim())
            .or_else(|| {
                normalized_code
                    .strip_prefix("ISO IR ")
                    .and_then(|code| SpecificCharacterSet::from_code(&format!("ISO_IR {code}")))
            })
            .ok_or_else(|| {
                SearchError::TextDecode(format!(
                    "unsupported Specific Character Set value `{}`",
                    code.trim()
                ))
            })?;
        extensions.push(TextCharsetExtension {
            code: normalized_code.clone(),
            codec,
            escape_sequences: escape_sequences_for_charset(&normalized_code),
        });
    }

    if extensions.is_empty() {
        Ok(None)
    } else {
        Ok(Some(TextCharsetContext {
            default_codec: SpecificCharacterSet::default(),
            extensions,
        }))
    }
}

fn normalize_charset_code(value: &str) -> String {
    value
        .trim()
        .to_ascii_uppercase()
        .replace('_', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn escape_sequences_for_charset(code: &str) -> &'static [&'static [u8]] {
    match code {
        "ISO IR 13" | "ISO 2022 IR 13" => &[b"\x1b)I"],
        "ISO IR 87" | "ISO 2022 IR 87" => &[b"\x1b$B", b"\x1b$@"],
        "ISO IR 100" | "ISO 2022 IR 100" => &[b"\x1b-A"],
        "ISO IR 101" | "ISO 2022 IR 101" => &[b"\x1b-B"],
        "ISO IR 109" | "ISO 2022 IR 109" => &[b"\x1b-C"],
        "ISO IR 110" | "ISO 2022 IR 110" => &[b"\x1b-D"],
        "ISO IR 126" | "ISO 2022 IR 126" => &[b"\x1b-F"],
        "ISO IR 127" | "ISO 2022 IR 127" => &[b"\x1b-G"],
        "ISO IR 138" | "ISO 2022 IR 138" => &[b"\x1b-H"],
        "ISO IR 144" | "ISO 2022 IR 144" => &[b"\x1b-L"],
        "ISO IR 149" | "ISO 2022 IR 149" => &[b"\x1b$)C"],
        "ISO IR 166" | "ISO 2022 IR 166" => &[b"\x1b-T"],
        "ISO 2022 IR 58" | "GBK" | "GB2312" => &[b"\x1b$)A"],
        _ => &[],
    }
}

pub(super) fn is_charset_sensitive_vr(vr: VR) -> bool {
    matches!(
        vr,
        VR::LO | VR::LT | VR::PN | VR::SH | VR::ST | VR::UC | VR::UT
    )
}

pub(super) fn decode_declared_text(
    value: &str,
    charset: &TextCharsetContext,
) -> Result<String, SearchError> {
    let bytes = value
        .chars()
        .map(|character| {
            u8::try_from(u32::from(character)).map_err(|_| {
                SearchError::TextDecode(format!(
                    "expected Latin-1-decoded source bytes, found U+{:04X}",
                    u32::from(character)
                ))
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    if !bytes.contains(&0x1b) {
        let extension = charset.extensions.first().ok_or_else(|| {
            SearchError::TextDecode("missing declared character set extension".into())
        })?;
        let mut decoded = String::new();
        append_decoded_segment(
            &mut decoded,
            &bytes,
            Some(extension),
            None,
            &charset.default_codec,
        )?;
        return Ok(decoded);
    }

    let mut decoded = String::new();
    let mut current_extension = None;
    let mut current_designator = None;
    let mut segment = Vec::new();
    let mut position = 0;
    while position < bytes.len() {
        if bytes[position..].starts_with(b"\x1b(B") {
            append_decoded_segment(
                &mut decoded,
                &segment,
                current_extension,
                current_designator,
                &charset.default_codec,
            )?;
            segment.clear();
            current_extension = None;
            current_designator = None;
            position += 3;
        } else if bytes[position] == 0x1b {
            append_decoded_segment(
                &mut decoded,
                &segment,
                current_extension,
                current_designator,
                &charset.default_codec,
            )?;
            segment.clear();
            let Some((extension, designator)) = charset.extensions.iter().find_map(|extension| {
                extension
                    .escape_sequences
                    .iter()
                    .find(|sequence| bytes[position..].starts_with(sequence))
                    .map(|sequence| (extension, *sequence))
            }) else {
                return Err(SearchError::TextDecode(format!(
                    "unsupported ISO 2022 escape sequence at byte {position}"
                )));
            };
            current_extension = Some(extension);
            current_designator = Some(designator);
            position += designator.len();
        } else {
            segment.push(bytes[position]);
            position += 1;
        }
    }

    append_decoded_segment(
        &mut decoded,
        &segment,
        current_extension,
        current_designator,
        &charset.default_codec,
    )?;
    Ok(decoded)
}

fn append_decoded_segment(
    output: &mut String,
    bytes: &[u8],
    extension: Option<&TextCharsetExtension>,
    designator: Option<&[u8]>,
    default_codec: &SpecificCharacterSet,
) -> Result<(), SearchError> {
    if bytes.is_empty() {
        return Ok(());
    }
    let value = match extension {
        Some(extension) => {
            let mut encoded = Vec::new();
            if matches!(extension.code.as_str(), "ISO IR 87" | "ISO 2022 IR 87") {
                encoded.extend_from_slice(designator.unwrap_or(b"\x1b$B"));
                encoded.extend_from_slice(bytes);
                encoded.extend_from_slice(b"\x1b(B");
                extension.codec.decode(&encoded)
            } else {
                extension.codec.decode(bytes)
            }
        }
        None => default_codec.decode(bytes),
    }
    .map_err(|error| SearchError::TextDecode(error.to_string()))?;
    output.push_str(&value);
    Ok(())
}
