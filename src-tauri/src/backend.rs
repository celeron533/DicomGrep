pub(super) mod dictionary;
pub(super) mod export;
pub(super) mod search;
pub(super) mod settings;
pub(super) mod system;
#[cfg(test)]
mod test_support;

use dicom_grep_core::{
    CancellationToken, Dictionary, DictionaryLoad, MatchPattern, PrivateTag, ResultDicomFile,
    SearchCriteria, SearchService, Tag,
};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct History {
    search_path: String,
    file_types: String,
    sop_class_uid: String,
    tag: String,
    private_creator: String,
    value: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
    #[serde(rename = "high-contrast")]
    HighContrast,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum LanguagePreference {
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "zh-CN")]
    SimplifiedChinese,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum FontSize {
    Small,
    #[default]
    Default,
    Large,
    ExtraLarge,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    search_path: String,
    file_types: String,
    sop_class_uid: String,
    tag: String,
    private_creator: String,
    value: String,
    case_sensitive: bool,
    whole_word: bool,
    include_subfolders: bool,
    pattern: String,
    search_threads: usize,
    history: Vec<History>,
    theme: ThemePreference,
    language: LanguagePreference,
    font_size: FontSize,
}

impl Settings {
    fn criteria(&self, in_results: bool) -> Result<SearchCriteria, String> {
        let (search_tag, private_tag) = if !self.private_creator.is_empty() {
            (
                None,
                Some(
                    PrivateTag::parse(&self.tag, &self.private_creator)
                        .map_err(|e| format!("Invalid DICOM Tag: {e}"))?,
                ),
            )
        } else if self.tag.trim().is_empty() {
            (None, None)
        } else {
            let tag = self.tag.trim();
            let tag = tag
                .strip_prefix('(')
                .and_then(|inner| inner.strip_suffix(')'))
                .filter(|inner| inner.len() == 8 && inner.is_ascii())
                .unwrap_or(tag);
            (
                Some(
                    tag.parse::<Tag>()
                        .map_err(|e| format!("Invalid DICOM Tag: {e}"))?,
                ),
                None,
            )
        };
        let match_pattern = match self.pattern.as_str() {
            "" | "Normal" => MatchPattern::Normal,
            "Wildcard" => MatchPattern::Wildcard,
            "Regex" => MatchPattern::Regex,
            _ => return Err(format!("Invalid pattern: {}", self.pattern)),
        };
        Ok(SearchCriteria {
            search_path: self.search_path.trim().into(),
            file_types: self.file_types.clone(),
            search_sop_class_uid: self.sop_class_uid.trim().into(),
            search_tag,
            private_tag,
            search_text: self.value.clone(),
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            include_subfolders: self.include_subfolders,
            match_pattern,
            search_in_results: in_results,
            search_threads: self.search_threads,
        })
    }

    fn remember(&mut self) {
        let entry = History {
            search_path: self.search_path.clone(),
            file_types: self.file_types.clone(),
            sop_class_uid: self.sop_class_uid.clone(),
            tag: self.tag.clone(),
            private_creator: self.private_creator.clone(),
            value: self.value.clone(),
        };
        self.history.retain(|h| {
            h.search_path != entry.search_path
                || h.file_types != entry.file_types
                || h.sop_class_uid != entry.sop_class_uid
                || h.tag != entry.tag
                || h.private_creator != entry.private_creator
                || h.value != entry.value
        });
        self.history.insert(0, entry);
        self.history.truncate(10);
    }
}

#[derive(Clone, Serialize)]
pub struct FileRow {
    id: usize,
    filename: String,
    directory: String,
    full_path: String,
    patient: String,
    sop_name: String,
    sop_uid: String,
    matches: usize,
}

impl FileRow {
    fn from_result(id: usize, file: &ResultDicomFile) -> Self {
        Self {
            id,
            filename: file
                .full_filename
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            directory: file
                .full_filename
                .parent()
                .unwrap_or(Path::new(""))
                .to_string_lossy()
                .into(),
            full_path: file.full_filename.to_string_lossy().into(),
            patient: file.patient_name.clone(),
            sop_name: file.sop_class_name.clone().unwrap_or_default(),
            sop_uid: file.sop_class_uid.clone().unwrap_or_default(),
            matches: file.match_count,
        }
    }
}

#[derive(Default)]
struct SearchState {
    service: Option<SearchService>,
    generation: u64,
    working: bool,
    cancellation: Option<CancellationToken>,
    criteria: Option<SearchCriteria>,
    path_output_root: Option<Result<dicom_grep_core::PathOutputRoot, String>>,
    results: Vec<FileRow>,
    paths: Vec<PathBuf>,
    total: usize,
    searched: usize,
    current: String,
    status: String,
    issues: Vec<String>,
}

pub struct Backend {
    search: Arc<Mutex<SearchState>>,
    settings_lock: Mutex<()>,
    export: Mutex<Option<ExportJob>>,
    dictionary: Arc<Dictionary>,
    dictionary_warnings: Vec<String>,
}

impl Backend {
    pub fn with_dictionary(loaded: DictionaryLoad) -> Self {
        Self {
            search: Arc::default(),
            settings_lock: Mutex::default(),
            export: Mutex::default(),
            dictionary: Arc::new(loaded.dictionary),
            dictionary_warnings: loaded.warnings,
        }
    }
}

impl Default for Backend {
    fn default() -> Self {
        Self::with_dictionary(DictionaryLoad {
            dictionary: Dictionary::built_in().expect("Invalid built-in Tag dictionary"),
            warnings: Vec::new(),
        })
    }
}

#[derive(Default)]
struct ExportControl {
    cancelled: bool,
    committing: bool,
}

struct ExportJob {
    id: String,
    control: Arc<Mutex<ExportControl>>,
}

fn lock<T>(mutex: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, String> {
    mutex
        .lock()
        .map_err(|_| "Internal state lock was poisoned".into())
}
