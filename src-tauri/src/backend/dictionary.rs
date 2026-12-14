use super::{Backend, search::result_target};
use dicom_grep_core::{Dictionary, ResultDicomItem, SearchService, TagEntry};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::State;

#[derive(Serialize)]
pub struct Item {
    tag: String,
    value: String,
    buffer: Vec<u8>,
    name: String,
    keyword: String,
    vr: String,
    detected_vr: String,
    vm: String,
    retired: bool,
    private: bool,
    private_creator: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct UidEntry {
    #[serde(rename = "UID")]
    uid: String,
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Keyword")]
    keyword: String,
    #[serde(rename = "Type")]
    kind: String,
    #[serde(rename = "IsRetired")]
    retired: bool,
}

fn tags(dictionary: &Dictionary) -> Vec<TagEntry> {
    let mut entries = dictionary.public_entries();
    entries.extend(dictionary.private_entries());
    entries
}

#[tauri::command]
pub fn tag_dictionary(state: State<'_, Backend>) -> Vec<TagEntry> {
    tags(&state.dictionary)
}

#[tauri::command]
pub fn dictionary_warnings(state: State<'_, Backend>) -> Vec<String> {
    state.dictionary_warnings.clone()
}

#[tauri::command]
pub fn uid_dictionary() -> Result<Vec<UidEntry>, String> {
    let all: Vec<UidEntry> =
        csv::Reader::from_reader(include_bytes!("../../../data/uids.csv").as_slice())
            .deserialize()
            .collect::<Result<_, _>>()
            .map_err(|e| format!("Could not load UID dictionary: {e}"))?;
    Ok(all
        .into_iter()
        .filter(|e| {
            e.kind == "SOP Class"
                || e.kind == "Storage SOP Class"
                || e.kind.ends_with(" Storage SOP Class")
        })
        .collect())
}

#[tauri::command]
pub async fn inspect_result(
    state: State<'_, Backend>,
    generation: u64,
    id: usize,
) -> Result<Vec<Item>, String> {
    let (path, criteria, expression) = result_target(&state, generation, id)?;
    let dictionary = Arc::clone(&state.dictionary);
    tauri::async_runtime::spawn_blocking(move || {
        let file = match expression {
            Some(expression) => {
                SearchService::inspect_file_expression(&criteria, &expression, &path)
            }
            None => SearchService::inspect_file(&criteria, &path),
        }
        .map_err(|e| format!("Could not inspect {}: {e}", path.display()))?
        .ok_or_else(|| format!("File no longer matches: {}", path.display()))?;
        Ok(file
            .items
            .into_iter()
            .map(|item| describe_item(item, &dictionary))
            .collect())
    })
    .await
    .map_err(|e| format!("Details task failed: {e}"))?
}

fn describe_item(item: ResultDicomItem, dictionary: &Dictionary) -> Item {
    let entry = dictionary.find(item.tag, item.private_creator.as_deref());
    Item {
        tag: item.tag.to_string(),
        value: item.value_string,
        buffer: item.buffer,
        name: entry.map_or("Unknown Tag", |e| &e.name).into(),
        keyword: entry.map_or("", |e| &e.keyword).into(),
        vr: entry.map_or("", |e| &e.vr).into(),
        detected_vr: item.detected_vr.to_string().to_owned(),
        vm: entry.map_or("", |e| &e.vm).into(),
        retired: entry.is_some_and(|e| e.retired),
        private: item.tag.group() % 2 == 1,
        private_creator: item.private_creator,
    }
}

#[tauri::command]
pub fn reinterpret_value(buffer: Vec<u8>, vr: String) -> Result<String, String> {
    dicom_grep_core::reinterpret_value(&buffer, &vr)
}

#[cfg(test)]
mod tests {
    use super::super::{PrivateTag, Settings};
    use super::*;
    use dicom_dictionary_std::uids;
    use dicom_grep_core::Tag;

    #[test]
    fn dictionaries_and_criteria_are_validated() {
        let entries = tags(&Dictionary::built_in().unwrap());
        assert!(
            entries
                .iter()
                .any(|entry| entry.tag == "(0010,0010)" && entry.keyword == "PatientName")
        );
        let uids = uid_dictionary().unwrap();
        assert!(uids.iter().any(|entry| entry.uid == uids::CT_IMAGE_STORAGE));
        assert!(!uids.iter().any(|entry| entry.kind == "Transfer Syntax"));
        let settings = Settings {
            tag: "not a tag".into(),
            ..Default::default()
        };
        assert!(
            settings
                .criteria(false)
                .unwrap_err()
                .contains("Invalid DICOM Tag")
        );
    }

    #[test]
    fn criteria_accepts_tags_without_commas() {
        for tag in ["00100010", "(00100010)"] {
            let settings = Settings {
                tag: tag.into(),
                ..Default::default()
            };
            assert_eq!(
                settings.criteria(false).unwrap().search_tag,
                Some(Tag(0x0010, 0x0010))
            );
        }
        for tag in ["0011xx01", "(0011xx01)"] {
            let settings = Settings {
                tag: tag.into(),
                private_creator: "ACME".into(),
                ..Default::default()
            };
            assert_eq!(
                settings.criteria(false).unwrap().private_tag,
                Some(PrivateTag::parse("(0011,xx01)", "ACME").unwrap())
            );
        }
    }

    #[test]
    fn private_dictionary_details_and_history_keep_creator_identity() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = Dictionary::load_from_dir(dir.path()).unwrap();
        let backend = Backend::with_dictionary(loaded);
        assert!(backend.dictionary_warnings.is_empty());
        assert!(
            tags(&backend.dictionary)
                .iter()
                .any(|entry| entry.private_creator.as_deref() == Some("ACME"))
        );
        let item = |creator: &str| ResultDicomItem {
            tag: Tag(0x0011, 0x1501),
            value_string: "value".into(),
            buffer: Vec::new(),
            detected_vr: dicom_grep_core::VR::LO,
            private_creator: Some(creator.into()),
        };
        assert_eq!(
            describe_item(item("ACME"), &backend.dictionary).name,
            "Example Private Tag"
        );
        assert_eq!(
            describe_item(item("OTHER"), &backend.dictionary).name,
            "Unknown Tag"
        );

        let mut settings = Settings {
            tag: "(0011,xx01)".into(),
            private_creator: "ACME".into(),
            ..Default::default()
        };
        let criteria = settings.criteria(false).unwrap();
        assert_eq!(
            criteria.private_tag.unwrap(),
            PrivateTag::parse("(0011,xx01)", "ACME").unwrap()
        );
        settings.remember();
        settings.private_creator = "OTHER".into();
        settings.remember();
        assert_eq!(settings.history.len(), 2);
        let encoded = toml::to_string(&settings).unwrap();
        let decoded: Settings = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded.history[1].private_creator, "ACME");
        let legacy: Settings = toml::from_str("tag = '(0010,0010)'").unwrap();
        assert!(legacy.private_creator.is_empty());
    }
}
