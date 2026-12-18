use super::{Backend, ExportControl, ExportJob, lock};
use dicom_grep_core::{SearchCriteria, SearchService};
use serde::{Deserialize, Serialize};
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

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportKind {
    Details,
    Paths,
}

#[tauri::command]
pub async fn export_results(
    state: State<'_, Backend>,
    text_file_label: String,
    job_id: String,
    progress: Channel<ExportProgress>,
    kind: ExportKind,
) -> Result<ExportResult, String> {
    let control = begin_export(&state, &job_id)?;
    let result = export_results_impl(&state, text_file_label, control, progress, kind).await;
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
    kind: ExportKind,
) -> Result<ExportResult, String> {
    let (paths, criteria, expression, root) = {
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
            search.expression.clone(),
            search.path_output_root.clone(),
        )
    };
    let formatted_paths = match kind {
        ExportKind::Details => None,
        ExportKind::Paths => Some(
            root.ok_or("Search path is unavailable")??
                .format_paths(&paths)?,
        ),
    };
    let total = formatted_paths.as_ref().map_or(paths.len(), Vec::len);
    let default_name = match kind {
        ExportKind::Details => "dicom-grep-results.txt",
        ExportKind::Paths => "dicom-grep-paths.txt",
    };
    let Some(path) = rfd::AsyncFileDialog::new()
        .add_filter(&text_file_label, &["txt"])
        .set_file_name(default_name)
        .save_file()
        .await
        .map(|file| file.path().to_path_buf())
    else {
        return Ok(ExportResult::Dismissed);
    };
    progress
        .send(ExportProgress::Started { total })
        .map_err(|e| format!("Could not report export progress: {e}"))?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut last_update = Instant::now();
        let format = match &formatted_paths {
            Some(formatted) => ExportFormat::Paths(formatted),
            None => ExportFormat::Details(&criteria, expression.as_ref()),
        };
        let result = export_to_impl(
            &path,
            &paths,
            format,
            &control,
            |completed| {
                if completed == total || last_update.elapsed() >= Duration::from_millis(100) {
                    progress
                        .send(ExportProgress::Processing { completed, total })
                        .map_err(|e| format!("Could not report export progress: {e}"))?;
                    last_update = Instant::now();
                }
                Ok(())
            },
            || {
                progress
                    .send(ExportProgress::Saving { total })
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

#[cfg(test)]
pub(super) fn export_to(
    path: &Path,
    criteria: &SearchCriteria,
    paths: &[PathBuf],
    control: &Mutex<ExportControl>,
    report: impl FnMut(usize) -> Result<(), String>,
    saving: impl FnMut() -> Result<(), String>,
) -> Result<bool, String> {
    export_to_with_expression(path, criteria, None, paths, control, report, saving)
}

#[cfg(test)]
pub(super) fn export_to_with_expression(
    path: &Path,
    criteria: &SearchCriteria,
    expression: Option<&dicom_grep_core::TagExpression>,
    paths: &[PathBuf],
    control: &Mutex<ExportControl>,
    mut report: impl FnMut(usize) -> Result<(), String>,
    mut saving: impl FnMut() -> Result<(), String>,
) -> Result<bool, String> {
    export_to_impl(
        path,
        paths,
        ExportFormat::Details(criteria, expression),
        control,
        &mut report,
        &mut saving,
    )
}

enum ExportFormat<'a> {
    Details(
        &'a SearchCriteria,
        Option<&'a dicom_grep_core::TagExpression>,
    ),
    Paths(&'a [String]),
}

fn export_to_impl(
    path: &Path,
    paths: &[PathBuf],
    format: ExportFormat<'_>,
    control: &Mutex<ExportControl>,
    mut report: impl FnMut(usize) -> Result<(), String>,
    mut saving: impl FnMut() -> Result<(), String>,
) -> Result<bool, String> {
    if lock(control)?.cancelled {
        return Ok(false);
    }
    match &format {
        ExportFormat::Details(_, _) => {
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
        }
        ExportFormat::Paths(formatted) => {
            let absolute_destination = std::path::absolute(path)
                .map_err(|e| format!("Could not resolve export path: {e}"))?;
            let destination = match path.canonicalize() {
                Ok(path) => Some(path),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(format!("Could not access export destination: {error}")),
            };
            for source in formatted.iter().map(Path::new) {
                if lock(control)?.cancelled {
                    return Ok(false);
                }
                if source == absolute_destination {
                    return Err("Cannot overwrite a matching DICOM file".into());
                }
                let Some(destination) = &destination else {
                    continue;
                };
                match source.canonicalize() {
                    Ok(source) if &source == destination => {
                        return Err("Cannot overwrite a matching DICOM file".into());
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(format!("Could not access {}: {error}", source.display()));
                    }
                }
            }
        }
    }
    let parent = path.parent().ok_or("Export path has no parent")?;
    let mut file = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("Could not create export: {e}"))?;
    let write_result = (|| -> Result<bool, String> {
        let mut writer = BufWriter::new(file.as_file_mut());
        if matches!(format, ExportFormat::Details(_, _)) {
            writeln!(
                writer,
                "{} match files on {}",
                paths.len(),
                chrono::Local::now().format("%Y-%m-%dT%H:%M:%S")
            )
            .map_err(|e| e.to_string())?;
        }
        let total = match &format {
            ExportFormat::Details(_, _) => paths.len(),
            ExportFormat::Paths(formatted) => formatted.len(),
        };
        for index in 0..total {
            if lock(control)?.cancelled {
                return Ok(false);
            }
            match &format {
                ExportFormat::Details(criteria, expression) => {
                    let path = &paths[index];
                    let file = match expression {
                        Some(expression) => {
                            SearchService::inspect_file_expression(criteria, expression, path)
                        }
                        None => SearchService::inspect_file(criteria, path),
                    }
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
                }
                ExportFormat::Paths(formatted) => {
                    writeln!(writer, "{}", formatted[index]).map_err(|e| e.to_string())?;
                }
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
    use super::super::{
        GroupOperator, SearchMode, SearchNode, Settings, test_support::write_dicom,
    };
    use super::*;
    use std::{fs, thread};

    #[test]
    fn path_export_uses_snapshot_and_preserves_destination_on_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.dcm");
        let second = dir.path().join("second.dcm");
        write_dicom(&first, "Smith^John");
        write_dicom(&second, "Smith^Jane");
        let paths = vec![first.clone(), second.clone()];
        let root = dicom_grep_core::PathOutputRoot::new(dir.path()).unwrap();
        let formatted = root.format_paths(&paths).unwrap();
        fs::remove_file(&first).unwrap();
        fs::write(&second, b"changed").unwrap();
        let destination = dir.path().join("result.txt");
        fs::write(&destination, "original").unwrap();

        let control = Mutex::new(ExportControl::default());
        assert!(
            !export_to_impl(
                &destination,
                &paths,
                ExportFormat::Paths(&formatted),
                &control,
                |_| {
                    lock(&control)?.cancelled = true;
                    Ok(())
                },
                || Ok(())
            )
            .unwrap()
        );
        assert_eq!(fs::read_to_string(&destination).unwrap(), "original");

        let control = Mutex::new(ExportControl::default());
        assert!(
            export_to_impl(
                &destination,
                &paths,
                ExportFormat::Paths(&formatted),
                &control,
                |_| Ok(()),
                || Ok(())
            )
            .unwrap()
        );
        assert_eq!(
            fs::read_to_string(&destination).unwrap(),
            format!("{}\n{}\n", formatted[0], formatted[1])
        );
        assert!(
            export_to_impl(
                &second,
                &paths,
                ExportFormat::Paths(&formatted),
                &Mutex::new(ExportControl::default()),
                |_| Ok(()),
                || Ok(())
            )
            .is_err()
        );
        assert_eq!(fs::read(&second).unwrap(), b"changed");
        assert!(
            export_to_impl(
                &first,
                &paths,
                ExportFormat::Paths(&formatted),
                &Mutex::new(ExportControl::default()),
                |_| Ok(()),
                || Ok(())
            )
            .is_err()
        );
        assert!(!first.exists());
    }

    #[test]
    fn details_export_reinspects_using_the_expression_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("patient.dcm");
        write_dicom(&source, "Smith^John");
        let settings = Settings {
            pattern: "Normal".into(),
            search_mode: SearchMode::Multiple,
            search_expression: SearchNode::Group {
                operator: GroupOperator::And,
                children: vec![SearchNode::Condition {
                    tag: "(0010,0010)".into(),
                    private_creator: String::new(),
                    value: "Smith".into(),
                }],
            },
            ..Default::default()
        };
        let (criteria, expression) = settings.search_request(false).unwrap();
        let destination = dir.path().join("result.txt");
        let control = Mutex::new(ExportControl::default());
        export_to_with_expression(
            &destination,
            &criteria,
            expression.as_ref(),
            &[source],
            &control,
            |_| Ok(()),
            || Ok(()),
        )
        .unwrap();
        let text = fs::read_to_string(destination).unwrap();
        assert!(text.contains("matches:1"));
        assert!(text.contains("(0010,0010) | Smith^John"));
    }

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
