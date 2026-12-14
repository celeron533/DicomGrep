pub(super) mod dictionary;
pub(super) mod export;
pub(super) mod search;
pub(super) mod settings;
pub(super) mod system;
#[cfg(test)]
mod test_support;

use dicom_grep_core::{
    CancellationToken, Dictionary, DictionaryLoad, MatchPattern, PrivateTag, ResultDicomFile,
    SearchCriteria, SearchService, Tag, TagCondition, TagExpression, TagSelector,
};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct History {
    search_path: String,
    file_types: String,
    sop_class_uid: String,
    tag: String,
    private_creator: String,
    value: String,
    search_mode: SearchMode,
    search_expression: SearchNode,
    search_expression_initialized: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SearchMode {
    #[default]
    Single,
    Multiple,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum GroupOperator {
    #[default]
    And,
    Or,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SearchNode {
    Condition {
        #[serde(default)]
        tag: String,
        #[serde(default)]
        private_creator: String,
        #[serde(default)]
        value: String,
    },
    Group {
        #[serde(default)]
        operator: GroupOperator,
        #[serde(default)]
        children: Vec<SearchNode>,
    },
}

impl Default for SearchNode {
    fn default() -> Self {
        Self::Group {
            operator: GroupOperator::And,
            children: Vec::new(),
        }
    }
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
    search_mode: SearchMode,
    search_expression: SearchNode,
    search_expression_initialized: bool,
    history: Vec<History>,
    theme: ThemePreference,
    language: LanguagePreference,
    font_size: FontSize,
}

impl Settings {
    fn base_criteria(&self, in_results: bool) -> Result<SearchCriteria, String> {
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
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            include_subfolders: self.include_subfolders,
            match_pattern,
            search_in_results: in_results,
            search_threads: self.search_threads,
            ..Default::default()
        })
    }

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
        let mut criteria = self.base_criteria(in_results)?;
        criteria.search_tag = search_tag;
        criteria.private_tag = private_tag;
        criteria.search_text = self.value.clone();
        Ok(criteria)
    }

    fn search_request(
        &self,
        in_results: bool,
    ) -> Result<(SearchCriteria, Option<TagExpression>), String> {
        match self.search_mode {
            SearchMode::Single => Ok((self.criteria(in_results)?, None)),
            SearchMode::Multiple => {
                let criteria = self.base_criteria(in_results)?;
                let expression = self.expression()?;
                validate_expression_node(&self.search_expression, &criteria, "root")?;
                SearchService::validate_expression(&criteria, &expression).map_err(|error| {
                    if matches!(error, dicom_grep_core::SearchError::Regex(_)) {
                        "invalid_search_expression:root:regex".to_owned()
                    } else {
                        format!("invalid_search_expression:root:expression:{error}")
                    }
                })?;
                Ok((criteria, Some(expression)))
            }
        }
    }

    fn expression(&self) -> Result<TagExpression, String> {
        fn convert(node: &SearchNode, path: &str) -> Result<TagExpression, String> {
            match node {
                SearchNode::Condition {
                    tag,
                    private_creator,
                    value,
                } => {
                    if tag.trim().is_empty() {
                        return Err(format!("invalid_search_expression:{path}:tag_required"));
                    }
                    let selector = if !private_creator.is_empty() {
                        TagSelector::Private(
                            PrivateTag::parse(tag, private_creator)
                                .map_err(|_| format!("invalid_search_expression:{path}:tag"))?,
                        )
                    } else {
                        let tag_text = tag.trim();
                        let tag_text = tag_text
                            .strip_prefix('(')
                            .and_then(|inner| inner.strip_suffix(')'))
                            .filter(|inner| inner.len() == 8 && inner.is_ascii())
                            .unwrap_or(tag_text);
                        TagSelector::Numeric(
                            tag_text
                                .parse::<Tag>()
                                .map_err(|_| format!("invalid_search_expression:{path}:tag"))?,
                        )
                    };
                    Ok(TagExpression::Condition(TagCondition {
                        selector,
                        value: value.clone(),
                    }))
                }
                SearchNode::Group { operator, children } => {
                    if children.is_empty() {
                        return Err(format!("invalid_search_expression:{path}:empty_group"));
                    }
                    let children = children
                        .iter()
                        .enumerate()
                        .map(|(index, child)| convert(child, &format!("{path}.{}", index + 1)))
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(match operator {
                        GroupOperator::And => TagExpression::And(children),
                        GroupOperator::Or => TagExpression::Or(children),
                    })
                }
            }
        }

        convert(&self.search_expression, "root")
    }

    fn remember(&mut self) {
        let (tag, private_creator, value, search_expression) = match self.search_mode {
            SearchMode::Single => (
                self.tag.clone(),
                self.private_creator.clone(),
                self.value.clone(),
                SearchNode::default(),
            ),
            SearchMode::Multiple => (
                String::new(),
                String::new(),
                String::new(),
                self.search_expression.clone(),
            ),
        };
        let entry = History {
            search_path: self.search_path.clone(),
            file_types: self.file_types.clone(),
            sop_class_uid: self.sop_class_uid.clone(),
            tag,
            private_creator,
            value,
            search_mode: self.search_mode,
            search_expression,
            search_expression_initialized: self.search_mode == SearchMode::Multiple,
        };
        self.history.retain(|h| h != &entry);
        self.history.insert(0, entry);
        self.history.truncate(10);
    }
}

fn validate_expression_node(
    node: &SearchNode,
    criteria: &SearchCriteria,
    path: &str,
) -> Result<(), String> {
    match node {
        SearchNode::Condition { value, .. } => {
            if criteria.match_pattern == MatchPattern::Regex {
                let mut leaf_criteria = criteria.clone();
                leaf_criteria.search_text = value.clone();
                leaf_criteria
                    .validate_search_text()
                    .map_err(|_| format!("invalid_search_expression:{path}:regex"))?;
            }
            Ok(())
        }
        SearchNode::Group { children, .. } => {
            if children.is_empty() {
                return Err(format!("invalid_search_expression:{path}:empty_group"));
            }
            for (index, child) in children.iter().enumerate() {
                validate_expression_node(child, criteria, &format!("{path}.{}", index + 1))?;
            }
            Ok(())
        }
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
    expression: Option<TagExpression>,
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
