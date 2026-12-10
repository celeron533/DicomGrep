use super::{Backend, FileRow, SearchState, Settings, lock};
use dicom_grep_core::{CancellationToken, CompleteReason, SearchCriteria, SearchProgressEvent};
use serde::Serialize;
use std::{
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
    let mut batch = match batch.lock() {
        Ok(batch) => batch,
        Err(error) => {
            eprintln!("Search update batch lock failed: {error}");
            return;
        }
    };
    let Some((searched, current, matches)) = batch.take() else {
        return;
    };
    let Ok(mut search) = shared.lock() else {
        return;
    };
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
    let criteria = settings.criteria(in_results)?;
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
    let mut service = search.service.take().unwrap_or_default();
    let token = CancellationToken::default();
    search.generation = search.generation.wrapping_add(1);
    let generation = search.generation;
    search.working = true;
    search.cancellation = Some(token.clone());
    search.criteria = Some(criteria.clone());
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
    std::thread::spawn(move || {
        let outcome =
            service.search_streaming_with_options(&criteria, &token, true, |event| match event {
                SearchProgressEvent::FileListCompleted(files) => {
                    if let Ok(mut search) = shared.lock()
                        && search.generation == generation
                    {
                        search.total = files.len();
                    }
                }
                SearchProgressEvent::LoadDicomFile(path) => {
                    let should_flush = {
                        let Ok(mut batch) = callback_batch.lock() else {
                            return;
                        };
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
                        let Ok(mut batch) = callback_batch.lock() else {
                            return;
                        };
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
            });
        flush_search_update_batch(&shared, &update_batch, generation);
        match shared.lock() {
            Ok(mut search) => {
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
            }
            Err(error) => eprintln!("Search state lock failed: {error}"),
        };
    });
    Ok(())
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
) -> Result<(PathBuf, SearchCriteria), String> {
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
    Ok((path, criteria))
}

#[cfg(test)]
mod tests {
    use super::super::{
        ExportControl,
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
        start_search_impl(&backend, &mut settings, true).unwrap();
        wait_for_search(&backend);
        let search = lock(&backend.search).unwrap();
        assert_eq!(search.total, 1);
        assert_eq!(search.results.len(), 1);
        assert_ne!(generation, search.generation);
        drop(search);
        assert!(result_target(&backend, generation, 0).is_err());
        fs::remove_file(&smith).unwrap();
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
            let (path, _) = result_target(&backend, generation, id).unwrap();
            let search = lock(&backend.search).unwrap();
            assert_eq!(search.results[id].full_path, path.to_string_lossy());
        }
    }

    #[test]
    fn invalid_expression_and_empty_narrowing_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let backend = Backend::default();
        let mut settings = Settings {
            search_path: dir.path().to_string_lossy().into(),
            file_types: "*.dcm".into(),
            value: "[".into(),
            pattern: "Regex".into(),
            ..Default::default()
        };
        assert!(start_search_impl(&backend, &mut settings, true).is_err());
        start_search_impl(&backend, &mut settings, false).unwrap();
        wait_for_search(&backend);
        let search = lock(&backend.search).unwrap();
        assert_eq!(search.status, "Search failed");
        assert_eq!(search.issues.len(), 1);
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
