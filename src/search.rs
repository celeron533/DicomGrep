mod charset;
mod dataset;
mod reader;
mod value;

use self::reader::{search_file, search_file_expression};
pub use self::value::reinterpret_value;
use crate::{
    SearchCriteria, TagCondition, TagExpression, TagSelector,
    criteria::{PrivateTag, ValueMatcher},
};
use dicom_core::{Tag, VR};
use glob::{MatchOptions, Pattern};
use rayon::prelude::*;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use thiserror::Error;
use walkdir::WalkDir;

#[derive(Debug, Clone, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultDicomItem {
    pub tag: Tag,
    pub value_string: String,
    pub buffer: Vec<u8>,
    pub detected_vr: VR,
    pub private_creator: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultDicomFile {
    pub full_filename: PathBuf,
    pub sop_class_name: Option<String>,
    pub sop_class_uid: Option<String>,
    pub patient_name: String,
    /// Number of matching elements, including sequence matches.
    pub match_count: usize,
    /// Whether matching item details were omitted.
    pub is_summary: bool,
    /// Empty for summaries; otherwise contains all `match_count` matching items.
    pub items: Vec<ResultDicomItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompleteReason {
    Normal,
    UserCancelled,
}

#[derive(Debug, Clone)]
pub struct SearchIssue {
    pub path: PathBuf,
    pub message: String,
}

#[derive(Debug)]
pub struct SearchReport {
    pub total_file_count: usize,
    pub searched_file_count: usize,
    pub matches: Vec<ResultDicomFile>,
    pub issues: Vec<SearchIssue>,
    pub reason: CompleteReason,
}

#[derive(Debug)]
pub struct SearchSummary {
    pub total_file_count: usize,
    pub searched_file_count: usize,
    pub match_file_count: usize,
    pub issues: Vec<SearchIssue>,
    pub reason: CompleteReason,
}

#[derive(Debug)]
pub enum SearchProgressEvent<'a> {
    FileListCompleted(&'a [PathBuf]),
    LoadDicomFile(&'a Path),
    FileCompleted {
        filename: &'a Path,
        result: Option<&'a ResultDicomFile>,
        issue: Option<&'a SearchIssue>,
        searched_file_count: usize,
        match_file_count: usize,
    },
}

#[derive(Debug)]
pub enum SearchEvent<'a> {
    FileListCompleted(&'a [PathBuf]),
    LoadDicomFile(&'a Path),
    FileCompleted {
        filename: &'a Path,
        result: Option<&'a ResultDicomFile>,
        issue: Option<&'a SearchIssue>,
        searched_file_count: usize,
        match_file_count: usize,
    },
    SearchCompleted(&'a SearchReport),
}

#[derive(Debug, Error)]
pub enum SearchError {
    #[error("invalid search expression: {0}")]
    Regex(#[from] regex::Error),
    #[error("invalid file pattern: {0}")]
    FilePattern(#[from] glob::PatternError),
    #[error("cannot create search thread pool: {0}")]
    ThreadPool(#[from] rayon::ThreadPoolBuildError),
    #[error("could not read DICOM file: {0}")]
    FileRead(#[from] dicom_object::ReadError),
    #[error("could not read DICOM file: {0}")]
    FileIo(#[from] std::io::Error),
    #[error("could not read DICOM data set: {0}")]
    DatasetRead(#[from] dicom_object::collector::Error),
    #[error("could not decode DICOM text: {0}")]
    TextDecode(String),
    #[error("invalid Tag selector: {0}")]
    InvalidTagSelector(String),
    #[error("invalid Tag expression: {0}")]
    InvalidExpression(String),
}

#[derive(Debug, Default)]
pub struct SearchService {
    match_filenames: Vec<PathBuf>,
    pool: Option<SearchPool>,
}

#[derive(Debug)]
struct SearchPool {
    threads: usize,
    pool: rayon::ThreadPool,
}

struct PreparedSearch<'a> {
    pool: &'a rayon::ThreadPool,
    filenames: Vec<PathBuf>,
    issues: Vec<SearchIssue>,
}

struct CompiledTagCondition {
    selector: TagSelector,
    matcher: ValueMatcher,
    matches_sequence: bool,
}

struct CompiledTagExpression<'a> {
    expression: &'a TagExpression,
    conditions: Vec<CompiledTagCondition>,
}

impl<'a> CompiledTagExpression<'a> {
    fn new(expression: &'a TagExpression, criteria: &SearchCriteria) -> Result<Self, SearchError> {
        fn compile_conditions(
            expression: &TagExpression,
            criteria: &SearchCriteria,
            conditions: &mut Vec<CompiledTagCondition>,
        ) -> Result<(), SearchError> {
            match expression {
                TagExpression::Condition(TagCondition { selector, value }) => {
                    validate_selector(selector)?;
                    conditions.push(CompiledTagCondition {
                        selector: selector.clone(),
                        matcher: ValueMatcher::with_text(criteria, value)?,
                        matches_sequence: value.is_empty(),
                    });
                }
                TagExpression::And(children) | TagExpression::Or(children) => {
                    if children.is_empty() {
                        return Err(SearchError::InvalidExpression(
                            "AND/OR groups must contain at least one condition".into(),
                        ));
                    }
                    for child in children {
                        compile_conditions(child, criteria, conditions)?;
                    }
                }
            }
            Ok(())
        }

        fn validate_selector(selector: &TagSelector) -> Result<(), SearchError> {
            if let TagSelector::Private(PrivateTag { group, creator, .. }) = selector
                && (group % 2 == 0 || creator.trim().is_empty())
            {
                return Err(SearchError::InvalidTagSelector(
                    "private selector requires an odd group and a creator".into(),
                ));
            }
            Ok(())
        }

        let mut conditions = Vec::new();
        compile_conditions(expression, criteria, &mut conditions)?;
        Ok(Self {
            expression,
            conditions,
        })
    }

    fn matches(&self, matched: &[bool]) -> bool {
        fn evaluate(expression: &TagExpression, matched: &[bool], cursor: &mut usize) -> bool {
            match expression {
                TagExpression::Condition(_) => {
                    let result = matched[*cursor];
                    *cursor += 1;
                    result
                }
                TagExpression::And(children) => {
                    let mut result = true;
                    for child in children {
                        result &= evaluate(child, matched, cursor);
                    }
                    result
                }
                TagExpression::Or(children) => {
                    let mut result = false;
                    for child in children {
                        result |= evaluate(child, matched, cursor);
                    }
                    result
                }
            }
        }

        let mut cursor = 0;
        evaluate(self.expression, matched, &mut cursor)
    }
}

impl SearchService {
    pub fn validate_expression(
        criteria: &SearchCriteria,
        expression: &TagExpression,
    ) -> Result<(), SearchError> {
        CompiledTagExpression::new(expression, criteria).map(|_| ())
    }

    fn prepare_search(
        &mut self,
        criteria: &SearchCriteria,
        cancellation: &CancellationToken,
        validate_legacy_selector: bool,
    ) -> Result<PreparedSearch<'_>, SearchError> {
        if validate_legacy_selector {
            validate_tag_selector(criteria)?;
        }
        let pattern = Pattern::new(&criteria.file_types)?;
        let threads = if criteria.search_threads == 0 {
            std::thread::available_parallelism().map_or(1, usize::from)
        } else {
            criteria.search_threads
        };
        if self
            .pool
            .as_ref()
            .is_none_or(|pool| pool.threads != threads)
        {
            self.pool = None;
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()?;
            self.pool = Some(SearchPool { threads, pool });
        }
        let mut issues = Vec::new();
        let filenames = if criteria.search_in_results {
            self.match_filenames.clone()
        } else {
            collect_filenames(criteria, &pattern, cancellation, &mut issues)
        };
        Ok(PreparedSearch {
            pool: &self
                .pool
                .as_ref()
                .expect("search pool was initialized")
                .pool,
            filenames,
            issues,
        })
    }

    /// Returns the paths retained for the next search-in-results operation.
    pub fn matched_filenames(&self) -> &[PathBuf] {
        &self.match_filenames
    }

    pub fn inspect_file(
        criteria: &SearchCriteria,
        filename: &Path,
    ) -> Result<Option<ResultDicomFile>, SearchError> {
        validate_tag_selector(criteria)?;
        let matcher = ValueMatcher::new(criteria)?;
        search_file(filename, criteria, &matcher, false)
    }

    pub fn inspect_file_expression(
        criteria: &SearchCriteria,
        expression: &TagExpression,
        filename: &Path,
    ) -> Result<Option<ResultDicomFile>, SearchError> {
        let matcher = CompiledTagExpression::new(expression, criteria)?;
        search_file_expression(filename, criteria, &matcher, false)
    }

    pub fn search(
        &mut self,
        criteria: &SearchCriteria,
        cancellation: &CancellationToken,
    ) -> Result<SearchReport, SearchError> {
        self.search_with_events(criteria, cancellation, |_| {})
    }

    pub fn search_with_events(
        &mut self,
        criteria: &SearchCriteria,
        cancellation: &CancellationToken,
        notify: impl Fn(SearchEvent<'_>) + Sync,
    ) -> Result<SearchReport, SearchError> {
        let matcher = ValueMatcher::new(criteria)?;
        self.search_with_events_using(
            criteria,
            cancellation,
            true,
            |filename| search_file(filename, criteria, &matcher, false),
            notify,
        )
    }

    pub fn search_expression(
        &mut self,
        criteria: &SearchCriteria,
        expression: &TagExpression,
        cancellation: &CancellationToken,
    ) -> Result<SearchReport, SearchError> {
        self.search_expression_with_events(criteria, expression, cancellation, |_| {})
    }

    pub fn search_expression_with_events(
        &mut self,
        criteria: &SearchCriteria,
        expression: &TagExpression,
        cancellation: &CancellationToken,
        notify: impl Fn(SearchEvent<'_>) + Sync,
    ) -> Result<SearchReport, SearchError> {
        let matcher = CompiledTagExpression::new(expression, criteria)?;
        self.search_with_events_using(
            criteria,
            cancellation,
            false,
            |filename| search_file_expression(filename, criteria, &matcher, false),
            notify,
        )
    }

    fn search_with_events_using(
        &mut self,
        criteria: &SearchCriteria,
        cancellation: &CancellationToken,
        validate_legacy_selector: bool,
        read_file: impl Fn(&Path) -> Result<Option<ResultDicomFile>, SearchError> + Sync,
        notify: impl Fn(SearchEvent<'_>) + Sync,
    ) -> Result<SearchReport, SearchError> {
        let PreparedSearch {
            pool,
            filenames,
            mut issues,
        } = self.prepare_search(criteria, cancellation, validate_legacy_selector)?;
        notify(SearchEvent::FileListCompleted(&filenames));
        let mut outcomes = Vec::new();
        let (searched_file_count, _) = process_files(
            pool,
            &filenames,
            cancellation,
            read_file,
            |filename| notify(SearchEvent::LoadDicomFile(filename)),
            |index, filename, result, issue, searched_file_count, match_file_count| {
                notify(SearchEvent::FileCompleted {
                    filename,
                    result: result.as_ref(),
                    issue: issue.as_ref(),
                    searched_file_count,
                    match_file_count,
                });
                outcomes.push((index, result, issue));
            },
        );
        outcomes.sort_unstable_by_key(|(index, _, _)| *index);
        let mut matches = Vec::new();
        for (_, result, issue) in outcomes {
            if let Some(result) = result {
                matches.push(result);
            }
            if let Some(issue) = issue {
                issues.push(issue);
            }
        }
        self.match_filenames = matches
            .iter()
            .map(|result| result.full_filename.clone())
            .collect();
        let report = SearchReport {
            total_file_count: filenames.len(),
            searched_file_count,
            matches,
            issues,
            reason: if cancellation.is_cancelled() {
                CompleteReason::UserCancelled
            } else {
                CompleteReason::Normal
            },
        };
        notify(SearchEvent::SearchCompleted(&report));
        Ok(report)
    }

    pub fn search_streaming_with_events(
        &mut self,
        criteria: &SearchCriteria,
        cancellation: &CancellationToken,
        notify: impl Fn(SearchProgressEvent<'_>) + Sync,
    ) -> Result<SearchSummary, SearchError> {
        self.search_streaming_with_options(criteria, cancellation, false, notify)
    }

    pub fn search_expression_streaming_with_events(
        &mut self,
        criteria: &SearchCriteria,
        expression: &TagExpression,
        cancellation: &CancellationToken,
        notify: impl Fn(SearchProgressEvent<'_>) + Sync,
    ) -> Result<SearchSummary, SearchError> {
        self.search_expression_streaming_with_options(
            criteria,
            expression,
            cancellation,
            false,
            notify,
        )
    }

    /// If `is_summary` is true, omit item details; use `inspect_file` to retrieve them.
    pub fn search_streaming_with_options(
        &mut self,
        criteria: &SearchCriteria,
        cancellation: &CancellationToken,
        is_summary: bool,
        notify: impl Fn(SearchProgressEvent<'_>) + Sync,
    ) -> Result<SearchSummary, SearchError> {
        let matcher = ValueMatcher::new(criteria)?;
        self.search_streaming_with_options_using(
            criteria,
            cancellation,
            true,
            |filename| search_file(filename, criteria, &matcher, is_summary),
            notify,
        )
    }

    pub fn search_expression_streaming_with_options(
        &mut self,
        criteria: &SearchCriteria,
        expression: &TagExpression,
        cancellation: &CancellationToken,
        is_summary: bool,
        notify: impl Fn(SearchProgressEvent<'_>) + Sync,
    ) -> Result<SearchSummary, SearchError> {
        let matcher = CompiledTagExpression::new(expression, criteria)?;
        self.search_streaming_with_options_using(
            criteria,
            cancellation,
            false,
            |filename| search_file_expression(filename, criteria, &matcher, is_summary),
            notify,
        )
    }

    fn search_streaming_with_options_using(
        &mut self,
        criteria: &SearchCriteria,
        cancellation: &CancellationToken,
        validate_legacy_selector: bool,
        read_file: impl Fn(&Path) -> Result<Option<ResultDicomFile>, SearchError> + Sync,
        notify: impl Fn(SearchProgressEvent<'_>) + Sync,
    ) -> Result<SearchSummary, SearchError> {
        let PreparedSearch {
            pool,
            filenames,
            mut issues,
        } = self.prepare_search(criteria, cancellation, validate_legacy_selector)?;
        notify(SearchProgressEvent::FileListCompleted(&filenames));

        let mut match_filenames = Vec::new();
        let mut file_issues = Vec::new();
        let (searched_file_count, match_file_count) = process_files(
            pool,
            &filenames,
            cancellation,
            read_file,
            |filename| notify(SearchProgressEvent::LoadDicomFile(filename)),
            |_, filename, result, issue, searched_file_count, match_file_count| {
                if result.is_some() {
                    match_filenames.push(filename.to_path_buf());
                }
                notify(SearchProgressEvent::FileCompleted {
                    filename,
                    result: result.as_ref(),
                    issue: issue.as_ref(),
                    searched_file_count,
                    match_file_count,
                });
                if let Some(issue) = issue {
                    file_issues.push(issue);
                }
            },
        );
        self.match_filenames = match_filenames;
        issues.extend(file_issues);
        Ok(SearchSummary {
            total_file_count: filenames.len(),
            searched_file_count,
            match_file_count,
            issues,
            reason: if cancellation.is_cancelled() {
                CompleteReason::UserCancelled
            } else {
                CompleteReason::Normal
            },
        })
    }
}

struct FileCompletion<'a> {
    index: usize,
    filename: &'a Path,
    result: Option<ResultDicomFile>,
    issue: Option<SearchIssue>,
    acknowledgement: Option<mpsc::SyncSender<()>>,
}

fn process_files(
    pool: &rayon::ThreadPool,
    filenames: &[PathBuf],
    cancellation: &CancellationToken,
    read_file: impl Fn(&Path) -> Result<Option<ResultDicomFile>, SearchError> + Sync,
    notify_load: impl Fn(&Path) + Sync,
    mut notify_complete: impl FnMut(
        usize,
        &Path,
        Option<ResultDicomFile>,
        Option<SearchIssue>,
        usize,
        usize,
    ) + Send,
) -> (usize, usize) {
    if filenames.is_empty() {
        return (0, 0);
    }
    let threads = pool.current_num_threads();
    let (sender, receiver) = mpsc::sync_channel(threads);
    std::thread::scope(move |scope| {
        let dispatcher = scope.spawn(move || {
            let mut searched = 0;
            let mut matched = 0;
            for FileCompletion {
                index,
                filename,
                result,
                issue,
                acknowledgement,
            } in receiver
            {
                searched += 1;
                matched += usize::from(result.is_some());
                notify_complete(index, filename, result, issue, searched, matched);
                if let Some(acknowledgement) = acknowledgement {
                    acknowledgement
                        .send(())
                        .expect("search worker stopped waiting for completion");
                }
            }
            (searched, matched)
        });
        pool.install(|| {
            filenames
                .par_iter()
                .enumerate()
                .for_each(|(index, filename)| {
                    if cancellation.is_cancelled() {
                        return;
                    }
                    notify_load(filename);
                    let (result, issue) = match read_file(filename) {
                        Ok(result) => (result, None),
                        Err(error) => (
                            None,
                            Some(SearchIssue {
                                path: filename.clone(),
                                message: error.to_string(),
                            }),
                        ),
                    };
                    // Preserve cancellation from a completion callback in single-thread searches.
                    let (acknowledgement, wait) = if threads == 1 {
                        let (sender, receiver) = mpsc::sync_channel(0);
                        (Some(sender), Some(receiver))
                    } else {
                        (None, None)
                    };
                    sender
                        .send(FileCompletion {
                            index,
                            filename,
                            result,
                            issue,
                            acknowledgement,
                        })
                        .expect("search completion dispatcher stopped");
                    if let Some(wait) = wait {
                        wait.recv().expect("search completion dispatcher stopped");
                    }
                });
        });
        drop(sender);
        dispatcher
            .join()
            .expect("search completion dispatcher panicked")
    })
}

fn validate_tag_selector(criteria: &SearchCriteria) -> Result<(), SearchError> {
    if let Some(private) = &criteria.private_tag {
        if criteria.search_tag.is_some() || private.group % 2 == 0 || private.creator.is_empty() {
            return Err(SearchError::InvalidTagSelector(
                "private selector requires an odd group, a creator, and no numeric Tag".into(),
            ));
        }
    }
    Ok(())
}

fn collect_filenames(
    criteria: &SearchCriteria,
    pattern: &Pattern,
    cancellation: &CancellationToken,
    issues: &mut Vec<SearchIssue>,
) -> Vec<PathBuf> {
    let mut filenames = Vec::new();
    let max_depth = if criteria.include_subfolders {
        usize::MAX
    } else {
        1
    };
    let options = MatchOptions {
        case_sensitive: !cfg!(windows),
        require_literal_separator: true,
        require_literal_leading_dot: false,
    };
    for entry in WalkDir::new(&criteria.search_path)
        .min_depth(1)
        .max_depth(max_depth)
    {
        if cancellation.is_cancelled() {
            break;
        }
        match entry {
            Ok(entry)
                if entry.file_type().is_file()
                    && pattern
                        .matches_with(entry.file_name().to_string_lossy().as_ref(), options) =>
            {
                filenames.push(entry.into_path());
            }
            Ok(_) => {}
            Err(error) => issues.push(SearchIssue {
                path: error.path().unwrap_or(&criteria.search_path).to_path_buf(),
                message: error.to_string(),
            }),
        }
    }
    filenames
}
