use super::{Backend, FileRow, SearchState, Settings, lock};
use dicom_grep_core::{
    CancellationToken, CompleteReason, MatchPattern, SearchCriteria, SearchError,
    SearchProgressEvent, SearchService, SearchSummary, TagExpression,
};
use serde::Serialize;
use std::{
    any::Any,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::State;

fn flush_search_update_batch(
    shared: &Arc<Mutex<SearchState>>,
    batch: &Mutex<SearchUpdateBatch>,
    generation: u64,
) {
    // Keep batches in delivery order so result IDs stay aligned with search paths.
    let mut batch = batch.lock().expect("Search update batch lock poisoned");
    let Some((searched, current, matches)) = batch.take() else {
        return;
    };
    let mut search = shared.lock().expect("Search state lock poisoned");
    if search.generation != generation {
        return;
    }
    if searched > 0 {
        search.searched = searched;
    }
    if let Some(current) = current {
        search.current = current;
    }
    for (path, row) in matches {
        let id = search.paths.len();
        let row = FileRow { id, ..row };
        search.paths.push(path);
        search.results.push(row);
    }
}

#[derive(Default)]
struct SearchUpdateBatch {
    completions: usize,
    searched: usize,
    current: Option<String>,
    matches: Vec<(PathBuf, FileRow)>,
    last_flush: Option<Instant>,
}

impl SearchUpdateBatch {
    fn should_flush(&self) -> bool {
        self.completions >= 10
            || self
                .last_flush
                .is_some_and(|last_flush| last_flush.elapsed() >= Duration::from_millis(100))
    }

    fn take(&mut self) -> Option<(usize, Option<String>, Vec<(PathBuf, FileRow)>)> {
        if self.completions == 0 && self.current.is_none() && self.matches.is_empty() {
            return None;
        }
        let batch = (
            self.searched,
            self.current.take(),
            std::mem::take(&mut self.matches),
        );
        self.completions = 0;
        self.searched = 0;
        self.last_flush = Some(Instant::now());
        Some(batch)
    }
}

#[derive(Serialize)]
pub struct Snapshot {
    generation: u64,
    working: bool,
    total: usize,
    searched: usize,
    matches: usize,
    current: String,
    status: String,
    issue_count: usize,
    issues: Vec<String>,
    results: Vec<FileRow>,
}

#[tauri::command]
pub async fn validate_search_regex(
    value: String,
    case_sensitive: bool,
    whole_word: bool,
) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        validate_search_regex_impl(value, case_sensitive, whole_word)
    })
    .await
    .map_err(|error| format!("Regex validation worker failed: {error}"))
}

fn validate_search_regex_impl(value: String, case_sensitive: bool, whole_word: bool) -> bool {
    SearchCriteria {
        search_text: value,
        case_sensitive,
        whole_word,
        match_pattern: MatchPattern::Regex,
        ..Default::default()
    }
    .validate_search_text()
    .is_ok()
}

#[tauri::command]
pub async fn validate_search_expression(settings: Settings) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let (_, expression) = settings.search_request(false)?;
        if settings.search_mode == super::SearchMode::Multiple && expression.is_none() {
            return Err("invalid_search_expression:root:expression".into());
        }
        Ok(())
    })
    .await
    .map_err(|error| format!("Expression validation worker failed: {error}"))?
}

#[tauri::command]
pub fn start_search(
    state: State<'_, Backend>,
    mut settings: Settings,
    in_results: bool,
) -> Result<Settings, String> {
    start_search_impl(&state, &mut settings, in_results)?;
    Ok(settings)
}

fn start_search_impl(
    state: &Backend,
    settings: &mut Settings,
    in_results: bool,
) -> Result<(), String> {
    let (criteria, expression) = settings.search_request(in_results)?;
    if expression.is_none() && criteria.match_pattern == MatchPattern::Regex {
        criteria
            .validate_search_text()
            .map_err(|_| "invalid_search_regex".to_owned())?;
    }
    if !in_results && !criteria.search_path.is_dir() {
        return Err(format!(
            "Search directory does not exist: {}",
            criteria.search_path.display()
        ));
    }
    let mut search = lock(&state.search)?;
    if search.working {
        return Err("A search is already running".into());
    }
    if in_results
        && (search.results.is_empty()
            || search
                .service
                .as_ref()
                .is_none_or(|service| service.matched_filenames().is_empty()))
    {
        return Err("There are no results to search".into());
    }
    if !in_results {
        search.path_output_root = Some(
            dicom_grep_core::PathOutputRoot::new(&criteria.search_path)
                .map_err(|error| format!("Could not resolve search directory: {error}")),
        );
    }
    let service = search.service.take().unwrap_or_default();
    let token = CancellationToken::default();
    search.generation = search.generation.wrapping_add(1);
    let generation = search.generation;
    search.working = true;
    search.cancellation = Some(token.clone());
    search.criteria = Some(criteria.clone());
    search.expression = expression.clone();
    search.results.clear();
    search.paths.clear();
    search.total = 0;
    search.searched = 0;
    search.current.clear();
    search.status = "Searching".into();
    search.issues.clear();
    settings.remember();
    let shared = Arc::clone(&state.search);
    let update_batch = Arc::new(Mutex::new(SearchUpdateBatch {
        last_flush: Some(Instant::now()),
        ..Default::default()
    }));
    let callback_batch = Arc::clone(&update_batch);
    let worker = std::thread::Builder::new().spawn(move || {
        run_search_worker(&shared, &update_batch, generation, service, |service| {
            let notify = |event: SearchProgressEvent<'_>| match event {
                SearchProgressEvent::FileListCompleted(files) => {
                    let mut search = shared.lock().expect("Search state lock poisoned");
                    if search.generation == generation {
                        search.total = files.len();
                    }
                }
                SearchProgressEvent::LoadDicomFile(path) => {
                    let should_flush = {
                        let mut batch = callback_batch
                            .lock()
                            .expect("Search update batch lock poisoned");
                        batch.current = Some(path.to_string_lossy().into_owned());
                        batch.should_flush()
                    };
                    if should_flush {
                        flush_search_update_batch(&shared, &callback_batch, generation);
                    }
                }
                SearchProgressEvent::FileCompleted {
                    result,
                    searched_file_count,
                    ..
                } => {
                    let should_flush = {
                        let mut batch = callback_batch
                            .lock()
                            .expect("Search update batch lock poisoned");
                        batch.completions += 1;
                        batch.searched = searched_file_count;
                        if let Some(file) = result {
                            batch
                                .matches
                                .push((file.full_filename.clone(), FileRow::from_result(0, file)));
                        }
                        batch.should_flush()
                    };
                    if should_flush {
                        flush_search_update_batch(&shared, &callback_batch, generation);
                    }
                }
            };
            if let Some(expression) = expression {
                service.search_expression_streaming_with_options(
                    &criteria,
                    &expression,
                    &token,
                    true,
                    notify,
                )
            } else {
                service.search_streaming_with_options(&criteria, &token, true, notify)
            }
        });
    });
    if let Err(error) = worker {
        let message = format!("Could not start background search: {error}");
        search.working = false;
        search.cancellation = None;
        search.status = "Search failed".into();
        search.issues.push(message.clone());
        return Err(message);
    }
    Ok(())
}

fn run_search_worker(
    shared: &Arc<Mutex<SearchState>>,
    batch: &Mutex<SearchUpdateBatch>,
    generation: u64,
    mut service: SearchService,
    run: impl FnOnce(&mut SearchService) -> Result<SearchSummary, SearchError>,
) {
    // A panicking search service is discarded instead of being reused.
    let result = catch_unwind(AssertUnwindSafe(|| {
        let outcome = run(&mut service);
        flush_search_update_batch(shared, batch, generation);
        let mut search = shared.lock().expect("Search state lock poisoned");
        if search.generation != generation {
            return;
        }
        search.service = Some(service);
        search.paths.clear();
        search.working = false;
        search.cancellation = None;
        match outcome {
            Ok(summary) => {
                search.total = summary.total_file_count;
                search.searched = summary.searched_file_count;
                search.status = match summary.reason {
                    CompleteReason::Normal => "Search complete",
                    CompleteReason::UserCancelled => "Search cancelled",
                }
                .into();
                search.issues = summary
                    .issues
                    .into_iter()
                    .map(|issue| format!("{}: {}", issue.path.display(), issue.message))
                    .collect();
            }
            Err(error) => {
                search.status = "Search failed".into();
                search.issues.push(error.to_string());
            }
        }
    }));
    let Err(payload) = result else {
        return;
    };
    let (mut search, poisoned) = match shared.lock() {
        Ok(search) => (search, false),
        Err(error) => (error.into_inner(), true),
    };
    if search.generation != generation {
        if poisoned {
            eprintln!("Search state lock was poisoned after the search generation changed");
        }
        return;
    }
    // Invalidate snapshots that may already contain partial results.
    *search = SearchState {
        generation: generation.wrapping_add(1),
        status: "Search failed".into(),
        issues: vec![format!(
            "Background search failed unexpectedly; partial results were discarded: {}",
            panic_message(payload.as_ref())
        )],
        ..Default::default()
    };
    shared.clear_poison();
}

fn panic_message(payload: &(dyn Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("unknown panic payload")
}

#[tauri::command]
pub fn cancel_search(state: State<'_, Backend>) -> Result<(), String> {
    if let Some(token) = &lock(&state.search)?.cancellation {
        token.cancel();
    }
    Ok(())
}

fn make_search_snapshot(
    search: &SearchState,
    generation: u64,
    offset: usize,
    issue_offset: usize,
) -> Snapshot {
    let (offset, issue_offset) = if generation == search.generation {
        (offset, issue_offset)
    } else {
        (0, 0)
    };
    Snapshot {
        generation: search.generation,
        working: search.working,
        total: search.total,
        searched: search.searched,
        matches: search.results.len(),
        current: search.current.clone(),
        status: if search.status.is_empty() {
            "Ready".into()
        } else {
            search.status.clone()
        },
        issue_count: search.issues.len(),
        issues: search
            .issues
            .iter()
            .skip(issue_offset)
            .take(200)
            .cloned()
            .collect(),
        results: search
            .results
            .iter()
            .skip(offset)
            .take(200)
            .cloned()
            .collect(),
    }
}

#[tauri::command]
pub fn search_snapshot(
    state: State<'_, Backend>,
    generation: u64,
    offset: usize,
    issue_offset: usize,
) -> Result<Snapshot, String> {
    let search = lock(&state.search)?;
    Ok(make_search_snapshot(
        &search,
        generation,
        offset,
        issue_offset,
    ))
}

pub(super) fn result_target(
    state: &Backend,
    generation: u64,
    id: usize,
) -> Result<(PathBuf, SearchCriteria, Option<TagExpression>), String> {
    let search = lock(&state.search)?;
    if search.generation != generation {
        return Err("Search results have changed".into());
    }
    if id >= search.results.len() {
        return Err("Result no longer exists".into());
    }
    let path = if search.working {
        search.paths.get(id)
    } else {
        search
            .service
            .as_ref()
            .and_then(|service| service.matched_filenames().get(id))
    }
    .ok_or("Result no longer exists")?
    .clone();
    let criteria = search
        .criteria
        .clone()
        .ok_or("Search criteria are unavailable")?;
    Ok((path, criteria, search.expression.clone()))
}

#[cfg(test)]
mod tests {
    use super::super::{
        ExportControl, GroupOperator, SearchMode, SearchNode,
        export::export_to,
        test_support::{wait_for_search, write_dicom},
    };
    use super::*;
    use dicom_dictionary_std::tags;
    use dicom_grep_core::SearchService;
    use std::fs;

    #[test]
    fn search_update_batch_flushes_by_count_and_takes_pending_state() {
        let mut batch = SearchUpdateBatch {
            last_flush: Some(Instant::now()),
            ..Default::default()
        };
        batch.searched = 9;
        batch.completions = 9;
        batch.current = Some("current.dcm".into());
        assert!(!batch.should_flush());
        batch.completions = 10;
        assert!(batch.should_flush());
        let (searched, current, matches) = batch.take().unwrap();
        assert_eq!(searched, 9);
        assert_eq!(current.as_deref(), Some("current.dcm"));
        assert!(matches.is_empty());
        assert_eq!(batch.completions, 0);
        assert!(batch.take().is_none());
    }

    #[test]
    fn search_snapshot_pages_issues_and_resets_offsets_for_new_generations() {
        let search = SearchState {
            generation: 7,
            issues: (0..450).map(|index| format!("issue {index}")).collect(),
            results: vec![FileRow {
                id: 0,
                filename: "file.dcm".into(),
                directory: String::new(),
                full_path: "file.dcm".into(),
                patient: String::new(),
                sop_name: String::new(),
                sop_uid: String::new(),
                matches: 1,
            }],
            ..Default::default()
        };
        let first = make_search_snapshot(&search, 6, 100, 400);
        assert_eq!(first.generation, 7);
        assert_eq!(first.issue_count, 450);
        assert_eq!(first.issues.len(), 200);
        assert_eq!(first.issues[0], "issue 0");
        assert_eq!(first.results[0].id, 0);

        let second = make_search_snapshot(&search, 7, 1, 200);
        assert_eq!(second.issue_count, 450);
        assert_eq!(second.issues.len(), 200);
        assert_eq!(second.issues[0], "issue 200");
        assert!(second.results.is_empty());

        let last = make_search_snapshot(&search, 7, 1, 400);
        assert_eq!(last.issues.len(), 50);
        assert_eq!(last.issues.last().unwrap(), "issue 449");
        assert!(make_search_snapshot(&search, 7, 1, 450).issues.is_empty());
        assert!(
            make_search_snapshot(&search, 7, 1, usize::MAX)
                .issues
                .is_empty()
        );
    }

    #[test]
    fn search_narrowing_stale_results_and_export_use_search_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let smith = dir.path().join("smith.dcm");
        write_dicom(&smith, "Smith^John");
        write_dicom(&dir.path().join("doe.dcm"), "Doe^Jane");
        fs::write(dir.path().join("invalid.dcm"), b"invalid").unwrap();
        let backend = Backend::default();
        let mut settings = Settings {
            search_path: dir.path().to_string_lossy().into(),
            file_types: "*.dcm".into(),
            tag: "(0010,0010)".into(),
            value: "Smith".into(),
            pattern: "Normal".into(),
            search_threads: 2,
            ..Default::default()
        };
        start_search_impl(&backend, &mut settings, false).unwrap();
        wait_for_search(&backend);
        let (generation, criteria, paths) = {
            let search = lock(&backend.search).unwrap();
            assert_eq!(search.results.len(), 1);
            assert_eq!(search.searched, 3);
            assert_eq!(search.issues.len(), 1);
            assert_eq!(search.results[0].patient, "Smith^John");
            assert_eq!(search.results[0].matches, 1);
            assert!(search.paths.is_empty());
            let service = search.service.as_ref().unwrap();
            assert_eq!(service.matched_filenames().len(), search.results.len());
            (
                search.generation,
                search.criteria.clone().unwrap(),
                service.matched_filenames().to_vec(),
            )
        };
        assert!(result_target(&backend, generation + 1, 0).is_err());
        assert_eq!(result_target(&backend, generation, 0).unwrap().0, paths[0]);
        let export = dir.path().join("result.txt");
        let control = Mutex::new(ExportControl::default());
        export_to(&export, &criteria, &paths, &control, |_| Ok(()), || Ok(())).unwrap();
        let content = fs::read_to_string(&export).unwrap();
        assert!(content.contains("matches:1"));
        assert!(content.contains("Smith^John"));
        assert!(export_to(&smith, &criteria, &paths, &control, |_| Ok(()), || Ok(())).is_err());
        assert!(
            SearchService::inspect_file(&criteria, &smith)
                .unwrap()
                .is_some()
        );
        settings.value = "John".into();
        settings.search_path = dir.path().join("unused").to_string_lossy().into();
        start_search_impl(&backend, &mut settings, true).unwrap();
        wait_for_search(&backend);
        let search = lock(&backend.search).unwrap();
        assert_eq!(search.total, 1);
        assert_eq!(search.results.len(), 1);
        assert_ne!(generation, search.generation);
        let paths = search
            .service
            .as_ref()
            .unwrap()
            .matched_filenames()
            .to_vec();
        let root = search
            .path_output_root
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .clone();
        drop(search);
        assert!(result_target(&backend, generation, 0).is_err());
        fs::remove_file(&smith).unwrap();
        assert_eq!(
            root.format_paths(&paths).unwrap(),
            vec![smith.to_str().unwrap()]
        );
        fs::write(&export, "preserved").unwrap();
        assert!(export_to(&export, &criteria, &paths, &control, |_| Ok(()), || Ok(())).is_err());
        assert_eq!(fs::read_to_string(export).unwrap(), "preserved");
    }

    #[test]
    fn parallel_search_keeps_result_ids_aligned_with_retained_paths() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..64 {
            write_dicom(&dir.path().join(format!("{i}.dcm")), "Smith^John");
        }
        let backend = Backend::default();
        let mut settings = Settings {
            search_path: dir.path().to_string_lossy().into(),
            file_types: "*.dcm".into(),
            search_threads: 4,
            ..Default::default()
        };
        start_search_impl(&backend, &mut settings, false).unwrap();
        wait_for_search(&backend);
        let search = lock(&backend.search).unwrap();
        let paths = search.service.as_ref().unwrap().matched_filenames();
        assert_eq!(search.results.len(), 64);
        assert_eq!(paths.len(), search.results.len());
        for (row, path) in search.results.iter().zip(paths) {
            assert_eq!(row.full_path, path.to_string_lossy());
        }
        let generation = search.generation;
        drop(search);
        for id in 0..64 {
            let (path, _, _) = result_target(&backend, generation, id).unwrap();
            let search = lock(&backend.search).unwrap();
            assert_eq!(search.results[id].full_path, path.to_string_lossy());
        }
    }

    #[test]
    fn invalid_expression_preserves_previous_search_results() {
        let dir = tempfile::tempdir().unwrap();
        write_dicom(&dir.path().join("patient.dcm"), "Smith^John");
        let backend = Backend::default();
        let mut settings = Settings {
            search_path: dir.path().to_string_lossy().into(),
            file_types: "*.dcm".into(),
            value: "Smith".into(),
            pattern: "Normal".into(),
            ..Default::default()
        };
        assert!(start_search_impl(&backend, &mut settings, true).is_err());
        start_search_impl(&backend, &mut settings, false).unwrap();
        wait_for_search(&backend);
        let generation = {
            let search = lock(&backend.search).unwrap();
            assert_eq!(search.results.len(), 1);
            search.generation
        };
        settings.pattern = "Regex".into();
        settings.value = "[".into();
        for in_results in [false, true] {
            assert_eq!(
                start_search_impl(&backend, &mut settings, in_results).unwrap_err(),
                "invalid_search_regex"
            );
        }
        let search = lock(&backend.search).unwrap();
        assert_eq!(search.generation, generation);
        assert_eq!(search.results.len(), 1);
        assert!(!search.working);
    }

    #[test]
    fn regex_validation_command_uses_rust_search_rules() {
        assert!(validate_search_regex_impl(
            r"\p{Greek}+".into(),
            false,
            true
        ));
        assert!(validate_search_regex_impl("  ".into(), false, false));
        assert!(!validate_search_regex_impl("[".into(), true, false));
        assert!(!validate_search_regex_impl(r"(?=a)".into(), false, false));
    }

    #[test]
    fn multiple_condition_search_uses_expression_snapshot_for_results_and_details() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("patient.dcm");
        write_dicom(&path, "Smith^John");
        let backend = Backend::default();
        let expression = SearchNode::Group {
            operator: GroupOperator::And,
            children: vec![
                SearchNode::Condition {
                    tag: "(0010,0010)".into(),
                    private_creator: String::new(),
                    value: "Smith".into(),
                },
                SearchNode::Group {
                    operator: GroupOperator::Or,
                    children: vec![
                        SearchNode::Condition {
                            tag: "(0010,0010)".into(),
                            private_creator: String::new(),
                            value: "John".into(),
                        },
                        SearchNode::Condition {
                            tag: "(0010,0010)".into(),
                            private_creator: String::new(),
                            value: "Doe".into(),
                        },
                    ],
                },
            ],
        };
        let mut settings = Settings {
            search_path: dir.path().to_string_lossy().into(),
            file_types: "*.dcm".into(),
            tag: "invalid legacy tag is inactive".into(),
            value: "inactive value".into(),
            pattern: "Normal".into(),
            search_mode: SearchMode::Multiple,
            search_expression: expression.clone(),
            search_expression_initialized: true,
            ..Default::default()
        };
        start_search_impl(&backend, &mut settings, false).unwrap();
        wait_for_search(&backend);

        let search = lock(&backend.search).unwrap();
        assert_eq!(search.results.len(), 1, "{:?}", search.issues);
        assert_eq!(search.results[0].matches, 1);
        assert_eq!(
            search.expression.as_ref(),
            Some(&settings.expression().unwrap())
        );
        let generation = search.generation;
        drop(search);

        let (result_path, criteria, search_expression) =
            result_target(&backend, generation, 0).unwrap();
        assert_eq!(result_path, path);
        assert_eq!(criteria.search_tag, None);
        let details = SearchService::inspect_file_expression(
            &criteria,
            &search_expression.unwrap(),
            &result_path,
        )
        .unwrap()
        .unwrap();
        assert_eq!(details.items.len(), 1);
    }

    #[test]
    fn invalid_multiple_condition_expression_does_not_clear_existing_results() {
        let dir = tempfile::tempdir().unwrap();
        write_dicom(&dir.path().join("patient.dcm"), "Smith^John");
        let backend = Backend::default();
        let mut settings = Settings {
            search_path: dir.path().to_string_lossy().into(),
            file_types: "*.dcm".into(),
            tag: "(0010,0010)".into(),
            value: "Smith".into(),
            pattern: "Normal".into(),
            ..Default::default()
        };
        start_search_impl(&backend, &mut settings, false).unwrap();
        wait_for_search(&backend);
        let generation = lock(&backend.search).unwrap().generation;

        settings.search_mode = SearchMode::Multiple;
        settings.search_expression = SearchNode::Group {
            operator: GroupOperator::And,
            children: Vec::new(),
        };
        assert_eq!(
            start_search_impl(&backend, &mut settings, false).unwrap_err(),
            "invalid_search_expression:root:empty_group"
        );
        let search = lock(&backend.search).unwrap();
        assert_eq!(search.generation, generation);
        assert_eq!(search.results.len(), 1);
        assert!(!search.working);
    }

    #[test]
    fn background_panics_clear_partial_results_and_allow_a_new_search() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("patient.dcm");
        write_dicom(&path, "Smith^John");

        for scenario in [
            "plain",
            "search lock",
            "batch lock",
            "poisoned search",
            "poisoned batch",
            "other payload",
        ] {
            let backend = Backend::default();
            *lock(&backend.search).unwrap() = SearchState {
                generation: 7,
                working: true,
                cancellation: Some(CancellationToken::default()),
                paths: vec![path.clone()],
                results: vec![FileRow {
                    id: 0,
                    filename: "patient.dcm".into(),
                    directory: dir.path().to_string_lossy().into(),
                    full_path: path.to_string_lossy().into(),
                    patient: "Smith^John".into(),
                    sop_name: String::new(),
                    sop_uid: String::new(),
                    matches: 1,
                }],
                ..Default::default()
            };
            let shared = Arc::clone(&backend.search);
            let worker =
                std::thread::spawn(move || {
                    let batch = Mutex::new(SearchUpdateBatch::default());
                    run_search_worker(&shared, &batch, 7, SearchService::default(), |_| {
                        match scenario {
                            "search lock" => {
                                let _guard = shared.lock().unwrap();
                                panic!("search lock panic");
                            }
                            "batch lock" => {
                                let _guard = batch.lock().unwrap();
                                panic!("batch lock panic");
                            }
                            "poisoned search" | "poisoned batch" => {
                                std::thread::scope(|scope| {
                                    let worker = scope.spawn(|| {
                                        if scenario == "poisoned search" {
                                            let _guard = shared.lock().unwrap();
                                            panic!("poison search state");
                                        }
                                        let _guard = batch.lock().unwrap();
                                        panic!("poison search batch");
                                    });
                                    assert!(worker.join().is_err());
                                });
                                Ok(SearchSummary {
                                    total_file_count: 0,
                                    searched_file_count: 0,
                                    match_file_count: 0,
                                    issues: Vec::new(),
                                    reason: CompleteReason::Normal,
                                })
                            }
                            "other payload" => std::panic::panic_any(42_u32),
                            _ => panic!("search panic"),
                        }
                    });
                });
            worker.join().unwrap();

            let search = lock(&backend.search).unwrap();
            let snapshot = make_search_snapshot(&search, 7, 1, 0);
            assert_eq!(snapshot.generation, 8, "{scenario}");
            assert!(!snapshot.working, "{scenario}");
            assert_eq!(snapshot.status, "Search failed", "{scenario}");
            assert_eq!(snapshot.matches, 0, "{scenario}");
            assert!(snapshot.results.is_empty(), "{scenario}");
            assert_eq!(snapshot.issue_count, 1, "{scenario}");
            assert!(
                snapshot.issues[0].contains(match scenario {
                    "other payload" => "unknown panic payload",
                    "poisoned search" | "poisoned batch" => "poisoned",
                    _ => "panic",
                }),
                "{scenario}: {:?}",
                snapshot.issues
            );
            assert!(search.cancellation.is_none(), "{scenario}");
            assert!(search.service.is_none(), "{scenario}");
            assert!(search.paths.is_empty(), "{scenario}");
            drop(search);
            assert!(result_target(&backend, 7, 0).is_err(), "{scenario}");

            let mut settings = Settings {
                search_path: dir.path().to_string_lossy().into(),
                file_types: "*.dcm".into(),
                ..Default::default()
            };
            assert!(start_search_impl(&backend, &mut settings, true).is_err());
            start_search_impl(&backend, &mut settings, false).unwrap();
            wait_for_search(&backend);
            let search = lock(&backend.search).unwrap();
            assert_eq!(search.status, "Search complete", "{scenario}");
            assert_eq!(search.results.len(), 1, "{scenario}");
        }
    }

    #[test]
    fn callback_panic_is_reported_by_the_background_worker() {
        let dir = tempfile::tempdir().unwrap();
        write_dicom(&dir.path().join("patient.dcm"), "Smith^John");
        let backend = Backend::default();
        *lock(&backend.search).unwrap() = SearchState {
            generation: 4,
            working: true,
            cancellation: Some(CancellationToken::default()),
            ..Default::default()
        };
        let shared = Arc::clone(&backend.search);
        let criteria = SearchCriteria {
            search_path: dir.path().into(),
            search_threads: 1,
            ..Default::default()
        };
        let (finished, wait) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let batch = Mutex::new(SearchUpdateBatch::default());
            run_search_worker(&shared, &batch, 4, SearchService::default(), |service| {
                service.search_streaming_with_options(
                    &criteria,
                    &CancellationToken::default(),
                    true,
                    |event| {
                        if matches!(event, SearchProgressEvent::FileCompleted { .. }) {
                            panic!("completion callback panic");
                        }
                    },
                )
            });
            finished.send(()).unwrap();
        });
        wait.recv_timeout(Duration::from_secs(10))
            .expect("search worker did not finish after callback panic");
        worker.join().unwrap();
        let search = lock(&backend.search).unwrap();
        assert_eq!(search.generation, 5);
        assert!(!search.working);
        assert_eq!(search.status, "Search failed");
        assert_eq!(search.issues.len(), 1);
        assert!(search.issues[0].contains("partial results were discarded"));
    }

    #[test]
    fn stale_worker_panic_does_not_replace_newer_search_state() {
        let shared = Arc::new(Mutex::new(SearchState {
            generation: 9,
            working: true,
            status: "Searching".into(),
            ..Default::default()
        }));
        let batch = Mutex::new(SearchUpdateBatch::default());
        run_search_worker(&shared, &batch, 8, SearchService::default(), |_| {
            panic!("stale worker panic");
        });
        let search = lock(&shared).unwrap();
        assert_eq!(search.generation, 9);
        assert!(search.working);
        assert_eq!(search.status, "Searching");
        assert!(search.issues.is_empty());
    }

    #[test]
    fn streaming_cancellation_retains_partial_results_for_narrowing() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..4 {
            write_dicom(&dir.path().join(format!("{i}.dcm")), "Smith^John");
        }
        let mut service = SearchService::default();
        let token = CancellationToken::default();
        let criteria = SearchCriteria {
            search_path: dir.path().into(),
            search_tag: Some(tags::PATIENT_NAME),
            search_text: "Smith".into(),
            search_threads: 1,
            ..Default::default()
        };
        let summary = service
            .search_streaming_with_options(&criteria, &token, true, |event| {
                if matches!(event, SearchProgressEvent::FileCompleted { .. }) {
                    token.cancel();
                }
            })
            .unwrap();
        assert_eq!(summary.reason, CompleteReason::UserCancelled);
        assert_eq!(summary.match_file_count, 1);
        let next = SearchCriteria {
            search_in_results: true,
            search_text: "John".into(),
            ..criteria
        };
        let narrowed = service
            .search_streaming_with_options(&next, &CancellationToken::default(), true, |_| {})
            .unwrap();
        assert_eq!(narrowed.total_file_count, 1);
        assert_eq!(narrowed.match_file_count, 1);
    }
}
