use super::common::{search, write_dicom};
use dicom_dictionary_std::tags;
use dicom_grep_core::{
    CancellationToken, CompleteReason, MatchPattern, SearchCriteria, SearchEvent,
    SearchProgressEvent, SearchService,
};
use std::{
    sync::{Condvar, Mutex},
    time::Duration,
};

#[test]
fn searches_files_and_retains_only_previous_matches() {
    let directory = tempfile::tempdir().unwrap();
    write_dicom(&directory.path().join("smith.dcm"), "Smith^John");
    write_dicom(&directory.path().join("doe.dcm"), "Doe^Jane");
    let mut service = SearchService::default();
    let mut criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_tag: Some(tags::PATIENT_NAME),
        search_text: "smith".into(),
        search_threads: 2,
        ..Default::default()
    };
    let report = service
        .search(&criteria, &CancellationToken::default())
        .unwrap();
    assert_eq!(report.total_file_count, 2);
    assert_eq!(report.searched_file_count, 2);
    assert_eq!(report.matches.len(), 1);
    assert_eq!(report.matches[0].patient_name, "Smith^John");
    assert_eq!(
        report.matches[0].sop_class_name.as_deref(),
        Some("CT Image Storage")
    );
    assert_eq!(report.matches[0].items[0].value_string, "Smith^John");
    assert_eq!(report.reason, CompleteReason::Normal);
    assert!(report.issues.is_empty());

    criteria.search_in_results = true;
    criteria.search_text = "doe".into();
    let report = service
        .search(&criteria, &CancellationToken::default())
        .unwrap();
    assert_eq!(report.total_file_count, 1);
    assert!(report.matches.is_empty());
}

#[test]
fn streaming_search_retains_paths_but_releases_full_results_and_can_inspect_on_demand() {
    let directory = tempfile::tempdir().unwrap();
    write_dicom(&directory.path().join("smith.dcm"), "Smith^John");
    write_dicom(&directory.path().join("doe.dcm"), "Doe^Jane");
    let mut service = SearchService::default();
    let mut criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_tag: Some(tags::PATIENT_NAME),
        search_text: "smith".into(),
        search_threads: 2,
        ..Default::default()
    };
    let observed = Mutex::new(Vec::new());
    let summary = service
        .search_streaming_with_events(&criteria, &CancellationToken::default(), |event| {
            if let SearchProgressEvent::FileCompleted {
                filename,
                result,
                searched_file_count,
                match_file_count,
                ..
            } = event
            {
                observed.lock().unwrap().push((
                    filename.file_name().unwrap().to_string_lossy().into_owned(),
                    result.map(|result| result.items[0].buffer.clone()),
                    searched_file_count,
                    match_file_count,
                ));
            }
        })
        .unwrap();
    assert_eq!(summary.total_file_count, 2);
    assert_eq!(summary.searched_file_count, 2);
    assert_eq!(summary.match_file_count, 1);
    assert!(summary.issues.is_empty());
    let observed = observed.into_inner().unwrap();
    let (filename, buffer, _, _) = observed
        .iter()
        .find(|(_, buffer, _, _)| buffer.is_some())
        .unwrap();
    let inspected = SearchService::inspect_file(&criteria, &directory.path().join(filename))
        .unwrap()
        .unwrap();
    assert_eq!(inspected.items[0].value_string, "Smith^John");
    assert_eq!(inspected.items[0].buffer, buffer.clone().unwrap());

    criteria.search_in_results = true;
    criteria.search_text = "John".into();
    let narrowed = service
        .search_streaming_with_events(&criteria, &CancellationToken::default(), |_| {})
        .unwrap();
    assert_eq!(narrowed.total_file_count, 1);
    assert_eq!(narrowed.match_file_count, 1);
}

#[test]
fn search_service_reuses_workers_across_modes_and_rebuilds_when_thread_count_changes() {
    let directory = tempfile::tempdir().unwrap();
    write_dicom(&directory.path().join("smith.dcm"), "Smith^John");
    let mut criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_tag: Some(tags::PATIENT_NAME),
        search_text: "Smith".into(),
        search_threads: 1,
        ..Default::default()
    };
    let mut service = SearchService::default();
    let mut observed = Vec::new();

    for (index, (streaming, threads)) in [(false, 1), (true, 1), (false, 2), (true, 1)]
        .into_iter()
        .enumerate()
    {
        if index == 1 {
            criteria.search_threads = 2;
            criteria.match_pattern = MatchPattern::Regex;
            criteria.search_text = "[".into();
            assert!(
                service
                    .search(&criteria, &CancellationToken::default())
                    .is_err()
            );
            assert_eq!(service.matched_filenames().len(), 1);
            criteria.match_pattern = MatchPattern::Normal;
            criteria.search_text = "Smith".into();
        }
        criteria.search_threads = threads;
        criteria.search_in_results = index > 0;
        let worker = Mutex::new(None);
        let record_worker = || {
            *worker.lock().unwrap() =
                Some((std::thread::current().id(), rayon::current_num_threads()));
        };
        if streaming {
            let summary = service
                .search_streaming_with_events(&criteria, &CancellationToken::default(), |event| {
                    if matches!(event, SearchProgressEvent::LoadDicomFile(_)) {
                        record_worker();
                    }
                })
                .unwrap();
            assert_eq!(summary.match_file_count, 1);
        } else {
            let report = service
                .search_with_events(&criteria, &CancellationToken::default(), |event| {
                    if matches!(event, SearchEvent::LoadDicomFile(_)) {
                        record_worker();
                    }
                })
                .unwrap();
            assert_eq!(report.matches.len(), 1);
        }
        let (worker_id, actual_threads) = worker.into_inner().unwrap().unwrap();
        assert_eq!(actual_threads, threads);
        observed.push(worker_id);
    }

    assert_eq!(observed[0], observed[1]);
    assert_ne!(observed[1], observed[2]);
    assert_ne!(observed[0], observed[3]);
}

#[test]
fn recursion_and_file_pattern_control_candidate_files() {
    let directory = tempfile::tempdir().unwrap();
    let child = directory.path().join("child");
    std::fs::create_dir(&child).unwrap();
    write_dicom(&directory.path().join("root.dcm"), "Root");
    write_dicom(&child.join("nested.dcm"), "Nested");
    write_dicom(&directory.path().join("other.bin"), "Other");
    let mut criteria = SearchCriteria {
        search_path: directory.path().into(),
        ..Default::default()
    };
    assert_eq!(search(&criteria).total_file_count, 1);
    criteria.include_subfolders = true;
    assert_eq!(search(&criteria).total_file_count, 2);
    criteria.file_types = "*".into();
    assert_eq!(search(&criteria).total_file_count, 3);
}

#[test]
fn invalid_file_does_not_abort_search_and_events_report_progress() {
    let directory = tempfile::tempdir().unwrap();
    write_dicom(&directory.path().join("valid.dcm"), "Valid");
    std::fs::write(directory.path().join("invalid.dcm"), b"not a DICOM file").unwrap();
    let criteria = SearchCriteria {
        search_path: directory.path().into(),
        ..Default::default()
    };
    let completed = Mutex::new(Vec::new());
    let report = SearchService::default()
        .search_with_events(&criteria, &CancellationToken::default(), |event| {
            if let SearchEvent::FileCompleted {
                searched_file_count,
                match_file_count,
                ..
            } = event
            {
                completed
                    .lock()
                    .unwrap()
                    .push((searched_file_count, match_file_count));
            }
        })
        .unwrap();
    assert_eq!(report.searched_file_count, 2);
    assert_eq!(report.matches.len(), 1);
    assert_eq!(report.issues.len(), 1);
    let completed = completed.into_inner().unwrap();
    assert_eq!(completed.len(), 2);
    assert_eq!(completed[0].0, 1);
    assert_eq!(completed[1], (2, 1));
}

#[test]
fn slow_completion_callback_does_not_block_parallel_file_processing() {
    let directory = tempfile::tempdir().unwrap();
    for index in 0..6 {
        write_dicom(&directory.path().join(format!("{index}.dcm")), "Parallel");
    }
    let criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_threads: 2,
        ..Default::default()
    };

    for streaming in [false, true] {
        let loads = (Mutex::new(0), Condvar::new());
        let completed = Mutex::new(Vec::new());
        let timed_out = Mutex::new(false);
        let on_load = || {
            let mut count = loads.0.lock().unwrap();
            *count += 1;
            loads.1.notify_all();
        };
        let on_complete = |searched, matched| {
            if searched == 1 {
                let count = loads.0.lock().unwrap();
                let (count, _) = loads
                    .1
                    .wait_timeout_while(count, Duration::from_secs(5), |count| *count < 3)
                    .unwrap();
                *timed_out.lock().unwrap() = *count < 3;
            }
            completed.lock().unwrap().push((searched, matched));
        };
        let mut service = SearchService::default();
        if streaming {
            let summary = service
                .search_streaming_with_events(&criteria, &CancellationToken::default(), |event| {
                    match event {
                        SearchProgressEvent::LoadDicomFile(_) => on_load(),
                        SearchProgressEvent::FileCompleted {
                            searched_file_count,
                            match_file_count,
                            ..
                        } => on_complete(searched_file_count, match_file_count),
                        _ => {}
                    }
                })
                .unwrap();
            assert_eq!(summary.match_file_count, 6);
        } else {
            let report =
                service
                    .search_with_events(&criteria, &CancellationToken::default(), |event| {
                        match event {
                            SearchEvent::LoadDicomFile(_) => on_load(),
                            SearchEvent::FileCompleted {
                                searched_file_count,
                                match_file_count,
                                ..
                            } => on_complete(searched_file_count, match_file_count),
                            _ => {}
                        }
                    })
                    .unwrap();
            assert_eq!(report.matches.len(), 6);
        }
        assert!(!*timed_out.lock().unwrap(), "streaming={streaming}");
        assert_eq!(
            *completed.lock().unwrap(),
            (1..=6).map(|count| (count, count)).collect::<Vec<_>>()
        );
    }
}

#[test]
fn cancellation_before_search_or_after_first_file_returns_partial_report() {
    let directory = tempfile::tempdir().unwrap();
    for index in 0..4 {
        write_dicom(&directory.path().join(format!("{index}.dcm")), "Cancel");
    }
    let criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_threads: 1,
        ..Default::default()
    };
    let cancelled = CancellationToken::default();
    cancelled.cancel();
    let report = SearchService::default()
        .search(&criteria, &cancelled)
        .unwrap();
    assert_eq!(report.reason, CompleteReason::UserCancelled);
    assert_eq!(report.searched_file_count, 0);
    let cancellation = CancellationToken::default();
    let handle = cancellation.clone();
    let report = SearchService::default()
        .search_with_events(&criteria, &cancellation, |event| {
            if matches!(event, SearchEvent::FileCompleted { .. }) {
                handle.cancel();
            }
        })
        .unwrap();
    assert_eq!(report.reason, CompleteReason::UserCancelled);
    assert_eq!(report.total_file_count, 4);
    assert_eq!(report.searched_file_count, 1);
    assert_eq!(report.matches.len(), 1);
}

#[test]
fn parallel_callback_cancellation_retains_partial_matches_for_narrowing() {
    let directory = tempfile::tempdir().unwrap();
    for index in 0..16 {
        write_dicom(&directory.path().join(format!("{index}.dcm")), "Cancel");
    }
    let mut criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_threads: 2,
        ..Default::default()
    };

    for streaming in [false, true] {
        let token = CancellationToken::default();
        let mut service = SearchService::default();
        let (reason, searched, matches) = if streaming {
            let summary = service
                .search_streaming_with_events(&criteria, &token, |event| {
                    if matches!(event, SearchProgressEvent::FileCompleted { .. }) {
                        token.cancel();
                    }
                })
                .unwrap();
            (
                summary.reason,
                summary.searched_file_count,
                summary.match_file_count,
            )
        } else {
            let report = service
                .search_with_events(&criteria, &token, |event| {
                    if matches!(event, SearchEvent::FileCompleted { .. }) {
                        token.cancel();
                    }
                })
                .unwrap();
            (
                report.reason,
                report.searched_file_count,
                report.matches.len(),
            )
        };
        assert_eq!(reason, CompleteReason::UserCancelled);
        assert!(searched > 0 && searched < 16);
        assert_eq!(searched, matches);
        assert_eq!(service.matched_filenames().len(), matches);

        criteria.search_in_results = true;
        let narrowed = service
            .search(&criteria, &CancellationToken::default())
            .unwrap();
        assert_eq!(narrowed.total_file_count, matches);
        assert_eq!(narrowed.matches.len(), matches);
        criteria.search_in_results = false;
    }
}

#[test]
fn parallel_search_retains_every_matching_file() {
    let directory = tempfile::tempdir().unwrap();
    for index in 0..64 {
        write_dicom(&directory.path().join(format!("{index}.dcm")), "Parallel");
    }
    let mut criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_threads: 4,
        search_tag: Some(tags::PATIENT_NAME),
        ..Default::default()
    };
    let mut service = SearchService::default();
    let report = service
        .search(&criteria, &CancellationToken::default())
        .unwrap();
    assert_eq!(report.matches.len(), 64);
    assert_eq!(report.searched_file_count, 64);
    criteria.search_in_results = true;
    let report = service
        .search(&criteria, &CancellationToken::default())
        .unwrap();
    assert_eq!(report.total_file_count, 64);
    assert_eq!(report.matches.len(), 64);
}

#[test]
fn empty_directory_and_empty_previous_results_are_valid() {
    let directory = tempfile::tempdir().unwrap();
    let mut criteria = SearchCriteria {
        search_path: directory.path().into(),
        ..Default::default()
    };
    assert_eq!(search(&criteria).total_file_count, 0);
    criteria.search_in_results = true;
    assert_eq!(search(&criteria).searched_file_count, 0);
}
