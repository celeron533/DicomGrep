use super::{Backend, ExportControl, ExportJob, lock};
use dicom_grep_core::{SearchCriteria, SearchService};
use serde::Serialize;
use std::{
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{State, ipc::Channel};

#[derive(Clone, Serialize)]
#[serde(tag = "phase", rename_all = "lowercase")]
pub enum ExportProgress {
    Started { total: usize },
    Processing { completed: usize, total: usize },
    Saving { total: usize },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum ExportResult {
    Saved { path: String },
    Cancelled,
    Dismissed,
}

#[tauri::command]
pub async fn export_results(
    state: State<'_, Backend>,
    text_file_label: String,
    job_id: String,
    progress: Channel<ExportProgress>,
) -> Result<ExportResult, String> {
    let control = begin_export(&state, &job_id)?;
    let result = export_results_impl(&state, text_file_label, control, progress).await;
    let mut active = lock(&state.export)?;
    if active.as_ref().is_some_and(|job| job.id == job_id) {
        *active = None;
    }
    result
}

fn begin_export(state: &Backend, job_id: &str) -> Result<Arc<Mutex<ExportControl>>, String> {
    let mut active = lock(&state.export)?;
    if active.is_some() {
        return Err("An export is already running".into());
    }
    let control = Arc::new(Mutex::new(ExportControl::default()));
    *active = Some(ExportJob {
        id: job_id.into(),
        control: Arc::clone(&control),
    });
    Ok(control)
}

async fn export_results_impl(
    state: &Backend,
    text_file_label: String,
    control: Arc<Mutex<ExportControl>>,
    progress: Channel<ExportProgress>,
) -> Result<ExportResult, String> {
    let (paths, criteria) = {
        let search = lock(&state.search)?;
        if search.working || search.results.is_empty() {
            return Err("No completed results to export".into());
        }
        let paths = search
            .service
            .as_ref()
            .ok_or("Search results are unavailable")?
            .matched_filenames()
            .to_vec();
        (
            paths,
            search
                .criteria
                .clone()
                .ok_or("Search criteria are unavailable")?,
        )
    };
    let Some(path) = rfd::AsyncFileDialog::new()
        .add_filter(&text_file_label, &["txt"])
        .set_file_name("dicom-grep-results.txt")
        .save_file()
        .await
        .map(|file| file.path().to_path_buf())
    else {
        return Ok(ExportResult::Dismissed);
    };
    progress
        .send(ExportProgress::Started { total: paths.len() })
        .map_err(|e| format!("Could not report export progress: {e}"))?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut last_update = Instant::now();
        let result = export_to(
            &path,
            &criteria,
            &paths,
            &control,
            |completed| {
                if completed == paths.len() || last_update.elapsed() >= Duration::from_millis(100) {
                    progress
                        .send(ExportProgress::Processing {
                            completed,
                            total: paths.len(),
                        })
                        .map_err(|e| format!("Could not report export progress: {e}"))?;
                    last_update = Instant::now();
                }
                Ok(())
            },
            || {
                progress
                    .send(ExportProgress::Saving { total: paths.len() })
                    .map_err(|e| format!("Could not report export progress: {e}"))
            },
        )?;
        Ok(if result {
            ExportResult::Saved {
                path: path.to_string_lossy().into_owned(),
            }
        } else {
            ExportResult::Cancelled
        })
    })
    .await
    .map_err(|e| format!("Export task failed: {e}"))?
}

#[tauri::command]
pub async fn cancel_export(state: State<'_, Backend>, job_id: String) -> Result<bool, String> {
    request_export_cancel(&state, &job_id)
}

fn request_export_cancel(state: &Backend, job_id: &str) -> Result<bool, String> {
    let control = {
        let active = lock(&state.export)?;
        active
            .as_ref()
            .filter(|job| job.id == job_id)
            .map(|job| Arc::clone(&job.control))
    };
    let Some(control) = control else {
        return Ok(false);
    };
    let mut control = lock(&control)?;
    if control.committing {
        return Ok(false);
    }

    control.cancelled = true;
    Ok(true)
}

fn begin_export_commit(control: &Mutex<ExportControl>) -> Result<bool, String> {
    let mut state = lock(control)?;
    if state.cancelled {
        return Ok(false);
    }
    state.committing = true;
    Ok(true)
}

pub(super) fn export_to(
    path: &Path,
    criteria: &SearchCriteria,
    paths: &[PathBuf],
    control: &Mutex<ExportControl>,
    mut report: impl FnMut(usize) -> Result<(), String>,
    mut saving: impl FnMut() -> Result<(), String>,
) -> Result<bool, String> {
    if lock(control)?.cancelled {
        return Ok(false);
    }
    if let Ok(destination) = path.canonicalize() {
        for source in paths {
            if lock(control)?.cancelled {
                return Ok(false);
            }
            if source
                .canonicalize()
                .map_err(|e| format!("Could not access {}: {e}", source.display()))?
                == destination
            {
                return Err("Cannot overwrite a matching DICOM file".into());
            }
        }
    }
    let parent = path.parent().ok_or("Export path has no parent")?;
    let mut file = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("Could not create export: {e}"))?;
    let write_result = (|| -> Result<bool, String> {
        let mut writer = BufWriter::new(file.as_file_mut());
        writeln!(
            writer,
            "{} match files on {}",
            paths.len(),
            chrono::Local::now().format("%Y-%m-%dT%H:%M:%S")
        )
        .map_err(|e| e.to_string())?;
        for (index, path) in paths.iter().enumerate() {
            if lock(control)?.cancelled {
                return Ok(false);
            }
            let file = SearchService::inspect_file(criteria, path)
                .map_err(|e| format!("Could not inspect {}: {e}", path.display()))?
                .ok_or_else(|| format!("File no longer matches: {}", path.display()))?;
            writeln!(
                writer,
                "{} | {} | {} | {} | matches:{}",
                file.full_filename.display(),
                file.sop_class_uid.as_deref().unwrap_or(""),
                file.sop_class_name.as_deref().unwrap_or(""),
                file.patient_name,
                file.items.len()
            )
            .map_err(|e| e.to_string())?;
            for item in file.items {
                writeln!(writer, "    {} | {}", item.tag, item.value_string)
                    .map_err(|e| e.to_string())?;
            }
            if lock(control)?.cancelled {
                return Ok(false);
            }
            report(index + 1)?;
        }
        writer
            .flush()
            .map_err(|e| format!("Could not finish export: {e}"))?;
        drop(writer);
        Ok(true)
    })();
    match write_result {
        Ok(true) => {}
        other => {
            if let Err(e) = file.close() {
                return Err(match other {
                    Err(error) => format!("{error}; could not remove temporary export: {e}"),
                    _ => format!("Could not remove temporary export: {e}"),
                });
            }
            return other;
        }
    }
    if let Err(error) = saving() {
        file.close()
            .map_err(|e| format!("{error}; could not remove temporary export: {e}"))?;
        return Err(error);
    }
    match begin_export_commit(control) {
        Ok(true) => {}
        outcome => {
            if let Err(e) = file.close() {
                return Err(match outcome {
                    Err(error) => format!("{error}; could not remove temporary export: {e}"),
                    _ => format!("Could not remove temporary export: {e}"),
                });
            }
            return outcome;
        }
    }
    match file.persist(path) {
        Ok(_) => Ok(true),
        Err(error) => {
            let message = format!("Could not save export: {}", error.error);
            error
                .file
                .close()
                .map_err(|e| format!("{message}; could not remove temporary export: {e}"))?;
            Err(message)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Settings, test_support::write_dicom};
    use super::*;
    use std::{fs, thread};

    #[test]
    fn export_progress_and_cancellation_preserve_destination_and_remove_temporary_files() {
        let dir = tempfile::tempdir().unwrap();
        let paths = [dir.path().join("first.dcm"), dir.path().join("second.dcm")];
        for path in &paths {
            write_dicom(path, "Smith^John");
        }
        let criteria = Settings {
            tag: "(0010,0010)".into(),
            value: "Smith".into(),
            pattern: "Normal".into(),
            ..Default::default()
        }
        .criteria(false)
        .unwrap();
        let destination = dir.path().join("result.txt");
        fs::write(&destination, "original").unwrap();

        for stage in 0..3 {
            let control = Mutex::new(ExportControl {
                cancelled: stage == 0,
                ..Default::default()
            });
            let mut updates = Vec::new();
            let result = export_to(
                &destination,
                &criteria,
                &paths,
                &control,
                |count| {
                    updates.push(count);
                    if stage == 1 {
                        lock(&control)?.cancelled = true;
                    }
                    Ok(())
                },
                || {
                    if stage == 2 {
                        lock(&control)?.cancelled = true;
                    }
                    Ok(())
                },
            )
            .unwrap();
            assert!(!result);
            assert_eq!(fs::read_to_string(&destination).unwrap(), "original");
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
            assert_eq!(
                updates,
                match stage {
                    0 => vec![],
                    1 => vec![1],
                    _ => vec![1, 2],
                }
            );
        }

        let absent = dir.path().join("not-created.txt");
        let control = Mutex::new(ExportControl::default());
        assert!(
            !export_to(
                &absent,
                &criteria,
                &paths,
                &control,
                |_| {
                    lock(&control)?.cancelled = true;
                    Ok(())
                },
                || Ok(())
            )
            .unwrap()
        );
        assert!(!absent.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);

        fs::write(&paths[1], b"not a DICOM file").unwrap();
        let control = Mutex::new(ExportControl::default());
        let mut updates = Vec::new();
        assert!(
            export_to(
                &destination,
                &criteria,
                &paths,
                &control,
                |count| {
                    updates.push(count);
                    Ok(())
                },
                || Ok(())
            )
            .is_err()
        );
        assert_eq!(updates, vec![1]);
        assert_eq!(fs::read_to_string(&destination).unwrap(), "original");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
        write_dicom(&paths[1], "Smith^John");

        let control = Mutex::new(ExportControl::default());
        let mut updates = Vec::new();
        assert!(
            export_to(
                &destination,
                &criteria,
                &paths,
                &control,
                |count| {
                    updates.push(count);
                    Ok(())
                },
                || Ok(())
            )
            .unwrap()
        );
        assert_eq!(updates, vec![1, 2]);
        assert!(
            fs::read_to_string(&destination)
                .unwrap()
                .contains("Smith^John")
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn export_cancel_and_commit_are_scoped_and_mutually_exclusive() {
        let backend = Backend::default();
        let control = begin_export(&backend, "first").unwrap();
        assert!(begin_export(&backend, "second").is_err());
        assert!(!request_export_cancel(&backend, "other").unwrap());
        assert!(request_export_cancel(&backend, "first").unwrap());
        assert!(!begin_export_commit(&control).unwrap());

        *lock(&backend.export).unwrap() = None;
        let control = begin_export(&backend, "second").unwrap();
        assert!(begin_export_commit(&control).unwrap());
        assert!(!request_export_cancel(&backend, "second").unwrap());
        assert!(!lock(&control).unwrap().cancelled);
    }

    #[test]
    fn concurrent_export_cancel_and_commit_have_one_winner() {
        for _ in 0..32 {
            let backend = Arc::new(Backend::default());
            let control = begin_export(&backend, "job").unwrap();
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let cancel_backend = Arc::clone(&backend);
            let cancel_barrier = Arc::clone(&barrier);
            let cancel = thread::spawn(move || {
                cancel_barrier.wait();
                request_export_cancel(&cancel_backend, "job").unwrap()
            });
            barrier.wait();
            let committed = begin_export_commit(&control).unwrap();
            let cancelled = cancel.join().unwrap();
            assert_ne!(committed, cancelled);
            let state = lock(&control).unwrap();
            assert_eq!(state.committing, committed);
            assert_eq!(state.cancelled, cancelled);
        }
    }
}
