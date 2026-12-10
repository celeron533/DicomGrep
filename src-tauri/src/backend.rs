use dicom_grep_core::{
    CancellationToken, CompleteReason, Dictionary, DictionaryLoad, MatchPattern, PrivateTag,
    ResultDicomFile, ResultDicomItem, SearchCriteria, SearchProgressEvent, SearchService, Tag,
    TagEntry,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{State, ipc::Channel};
use tauri_plugin_clipboard_manager::ClipboardExt;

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
            (
                Some(
                    self.tag
                        .trim()
                        .parse::<Tag>()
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

fn settings_path() -> Result<PathBuf, String> {
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("DICOM_GREP_TEST_SETTINGS_PATH") {
        return Ok(PathBuf::from(path));
    }
    executable_settings_path()
}

fn executable_settings_path() -> Result<PathBuf, String> {
    let executable =
        std::env::current_exe().map_err(|e| format!("Could not determine executable path: {e}"))?;
    let directory = executable
        .parent()
        .ok_or("Executable path has no parent directory")?;
    Ok(directory.join("settings.toml"))
}

fn read_settings(path: &Path) -> Result<Settings, String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Settings::default()),
        Err(e) => return Err(format!("Could not read settings: {e}")),
    };
    toml::from_str(&text).map_err(|e| format!("Could not parse settings: {e}"))
}

fn write_settings(path: &Path, settings: &Settings) -> Result<(), String> {
    let text = toml::to_string_pretty(settings)
        .map_err(|e| format!("Could not serialize settings: {e}"))?;
    let parent = path.parent().ok_or("Settings path has no parent")?;
    fs::create_dir_all(parent).map_err(|e| format!("Could not create settings directory: {e}"))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("Could not save settings: {e}"))?;
    temporary
        .write_all(text.as_bytes())
        .map_err(|e| format!("Could not save settings: {e}"))?;
    temporary
        .persist(path)
        .map_err(|e| format!("Could not save settings: {e}"))?;
    Ok(())
}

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
            matches: file.items.len(),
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
    results: Vec<FileRow>,
    paths: Vec<PathBuf>,
    total: usize,
    searched: usize,
    current: String,
    status: String,
    issues: Vec<String>,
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

fn lock<T>(mutex: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, String> {
    mutex
        .lock()
        .map_err(|_| "Internal state lock was poisoned".into())
}

#[tauri::command]
pub fn load_settings(state: State<'_, Backend>) -> Result<Settings, String> {
    let _guard = lock(&state.settings_lock)?;
    let mut settings = read_settings(&settings_path()?)?;
    if settings.search_path.is_empty() {
        settings.search_path = ".".into();
    }
    if settings.file_types.is_empty() {
        settings.file_types = "*.dcm".into();
    }
    if settings.pattern.is_empty() {
        settings.pattern = "Normal".into();
    }
    Ok(settings)
}

#[tauri::command]
pub fn save_settings(state: State<'_, Backend>, settings: Settings) -> Result<(), String> {
    let _guard = lock(&state.settings_lock)?;
    write_settings(&settings_path()?, &settings)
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
            service.search_streaming_with_events(&criteria, &token, |event| match event {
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
        csv::Reader::from_reader(include_bytes!("../../data/uids.csv").as_slice())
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

fn result_target(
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

#[tauri::command]
pub async fn inspect_result(
    state: State<'_, Backend>,
    generation: u64,
    id: usize,
) -> Result<Vec<Item>, String> {
    let (path, criteria) = result_target(&state, generation, id)?;
    let dictionary = Arc::clone(&state.dictionary);
    tauri::async_runtime::spawn_blocking(move || {
        let file = SearchService::inspect_file(&criteria, &path)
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

#[tauri::command]
pub async fn choose_folder(directory: String) -> Result<Option<String>, String> {
    Ok(rfd::AsyncFileDialog::new()
        .set_directory(directory)
        .pick_folder()
        .await
        .map(|p| p.path().to_string_lossy().into_owned()))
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

fn export_to(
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

#[tauri::command]
pub fn project_homepage() -> &'static str {
    dicom_grep_core::PROJECT_HOMEPAGE
}

#[tauri::command]
pub fn open_project_homepage() -> Result<(), String> {
    open::that(dicom_grep_core::PROJECT_HOMEPAGE)
        .map_err(|e| format!("Could not open project homepage: {e}"))
}

#[tauri::command]
pub fn open_release_page(tag: String) -> Result<(), String> {
    if !is_valid_release_tag(&tag) {
        return Err("Invalid GitHub release tag".into());
    }
    let url = format!("https://github.com/celeron533/DicomGrep/releases/tag/{tag}");
    open::that(url).map_err(|e| format!("Could not open GitHub release: {e}"))
}

fn is_valid_release_tag(tag: &str) -> bool {
    let version = tag.strip_prefix('v').unwrap_or(tag);
    let (core, prerelease) = version
        .split_once('-')
        .map_or((version, None), |(core, prerelease)| {
            (core, Some(prerelease))
        });
    let mut components = core.split('.');
    let valid_core = (0..3).all(|_| {
        components.next().is_some_and(|component| {
            !component.is_empty()
                && component.bytes().all(|byte| byte.is_ascii_digit())
                && !(component.len() > 1 && component.starts_with('0'))
        })
    }) && components.next().is_none();
    if !valid_core {
        return false;
    }
    let Some(prerelease) = prerelease else {
        return true;
    };
    if prerelease.is_empty() {
        return false;
    }
    prerelease.split('.').all(|identifier| {
        !identifier.is_empty()
            && identifier
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            && !(identifier.len() > 1
                && identifier.bytes().all(|byte| byte.is_ascii_digit())
                && identifier.starts_with('0'))
    })
}

#[tauri::command]
pub fn file_action(
    app: tauri::AppHandle,
    state: State<'_, Backend>,
    generation: u64,
    id: usize,
    action: String,
) -> Result<(), String> {
    let (path, _) = result_target(&state, generation, id)?;
    match action.as_str() {
        "open" => open::that(&path).map_err(|e| format!("Could not open file: {e}")),
        "folder" => open::that(path.parent().ok_or("File has no parent directory")?)
            .map_err(|e| format!("Could not open directory: {e}")),
        "copy_path" => app
            .clipboard()
            .write_text(path.to_string_lossy().into_owned())
            .map_err(|e| format!("Could not copy path: {e}")),
        "copy_name" => app
            .clipboard()
            .write_text(
                path.file_name()
                    .ok_or("File has no name")?
                    .to_string_lossy()
                    .into_owned(),
            )
            .map_err(|e| format!("Could not copy name: {e}")),
        _ => Err("Unknown file action".into()),
    }
}

#[tauri::command]
pub fn sample_memory() -> Result<u64, String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2},
            Threading::GetCurrentProcess,
        };
        let mut counters = PROCESS_MEMORY_COUNTERS_EX2::default();
        let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        counters.cb = size;
        // The current-process pseudo handle and the output buffer are valid.
        let success = unsafe {
            K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX2).cast(),
                size,
            )
        };
        if success == 0 {
            return Err(format!(
                "Could not read process memory: {}",
                std::io::Error::last_os_error()
            ));
        }
        if counters.cb < size || counters.PrivateWorkingSetSize == 0 {
            return Err("Private working set is unavailable".into());
        }
        Ok(counters.PrivateWorkingSetSize as u64)
    }
    #[cfg(not(windows))]
    {
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
        let pid = Pid::from_u32(std::process::id());
        let mut system = System::new();
        if system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing().with_memory().without_tasks(),
        ) == 0
        {
            return Err("Could not refresh current process memory".into());
        }
        system
            .process(pid)
            .map(|p| p.memory())
            .filter(|n| *n > 0)
            .ok_or_else(|| "Current process memory is unavailable".into())
    }
}

#[tauri::command]
pub fn exit_app(app: tauri::AppHandle, state: State<'_, Backend>) -> Result<(), String> {
    if let Some(token) = &lock(&state.search)?.cancellation {
        token.cancel();
    }
    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dicom_core::{DataElement, VR};
    use dicom_dictionary_std::{tags, uids};
    use dicom_object::{FileMetaTableBuilder, InMemDicomObject};
    use std::{
        thread,
        time::{Duration, Instant},
    };

    fn write_dicom(path: &Path, patient: &str) {
        InMemDicomObject::from_element_iter([
            DataElement::new(tags::SOP_CLASS_UID, VR::UI, uids::CT_IMAGE_STORAGE),
            DataElement::new(tags::SOP_INSTANCE_UID, VR::UI, "1.2.826.0.1.1"),
            DataElement::new(tags::PATIENT_NAME, VR::PN, patient),
        ])
        .with_meta(FileMetaTableBuilder::new().transfer_syntax(uids::EXPLICIT_VR_LITTLE_ENDIAN))
        .unwrap()
        .write_to_file(path)
        .unwrap();
    }

    fn wait_for_search(backend: &Backend) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while lock(&backend.search).unwrap().working {
            assert!(Instant::now() < deadline, "search did not complete");
            thread::sleep(Duration::from_millis(10));
        }
    }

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
    fn settings_are_located_next_to_executable() {
        let executable = std::env::current_exe().unwrap();
        assert_eq!(
            executable_settings_path().unwrap(),
            executable.parent().unwrap().join("settings.toml")
        );
    }

    #[test]
    fn settings_read_old_format_and_keep_recent_distinct_searches() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        fs::write(&path, "search_path = 'C:\\DICOM'\nfile_types = '*.dcm'\nvalue = 'Smith'\n[[history]]\nvalue = 'previous'\n").unwrap();
        let mut settings = read_settings(&path).unwrap();
        assert_eq!(settings.search_path, "C:\\DICOM");
        assert_eq!(settings.history[0].value, "previous");
        assert_eq!(settings.theme, ThemePreference::System);
        assert_eq!(settings.language, LanguagePreference::System);
        assert_eq!(settings.font_size, FontSize::Default);
        for i in 0..12 {
            settings.value = format!("{i}");
            settings.remember();
        }
        settings.remember();
        assert_eq!(settings.history.len(), 10);
        assert_eq!(settings.history[0].value, "11");
        assert_eq!(settings.history[1].value, "10");
        write_settings(&path, &settings).unwrap();
        assert_eq!(read_settings(&path).unwrap().history[0].value, "11");
        for theme in [
            ThemePreference::System,
            ThemePreference::Light,
            ThemePreference::Dark,
        ] {
            settings.theme = theme;
            write_settings(&path, &settings).unwrap();
            assert_eq!(read_settings(&path).unwrap().theme, theme);
        }
        for language in [
            LanguagePreference::System,
            LanguagePreference::English,
            LanguagePreference::SimplifiedChinese,
        ] {
            settings.language = language;
            write_settings(&path, &settings).unwrap();
            assert_eq!(read_settings(&path).unwrap().language, language);
        }
        for (font_size, expected) in [
            (FontSize::Small, "small"),
            (FontSize::Default, "default"),
            (FontSize::Large, "large"),
            (FontSize::ExtraLarge, "extra-large"),
        ] {
            settings.font_size = font_size;
            write_settings(&path, &settings).unwrap();
            assert!(
                fs::read_to_string(&path)
                    .unwrap()
                    .contains(&format!("font_size = \"{expected}\""))
            );
            assert_eq!(read_settings(&path).unwrap().font_size, font_size);
        }
        fs::write(&path, "font_size = 'medium'").unwrap();
        assert!(read_settings(&path).unwrap_err().contains("parse"));
        fs::write(&path, "font_size = 'unknown'").unwrap();
        assert!(read_settings(&path).unwrap_err().contains("parse"));
        fs::write(&path, "language = 'unknown'").unwrap();
        assert!(read_settings(&path).unwrap_err().contains("parse"));
        fs::write(&path, "theme = 'unknown'").unwrap();
        assert!(read_settings(&path).unwrap_err().contains("parse"));
        fs::write(&path, "broken = [").unwrap();
        assert!(read_settings(&path).unwrap_err().contains("parse"));
    }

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

    #[test]
    fn release_tag_validation_rejects_non_version_paths() {
        assert!(is_valid_release_tag("v2.0.1"));
        assert!(is_valid_release_tag("v2.1.0-rc.1"));
        assert!(!is_valid_release_tag("../latest"));
        assert!(!is_valid_release_tag("https://example.com/v2.0.1"));
        assert!(!is_valid_release_tag("v2.0"));
        assert!(!is_valid_release_tag("v2.0.1-rc.01"));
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
            .search_streaming_with_events(&criteria, &token, |event| {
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
            .search_streaming_with_events(&next, &CancellationToken::default(), |_| {})
            .unwrap();
        assert_eq!(narrowed.total_file_count, 1);
        assert_eq!(narrowed.match_file_count, 1);
    }
}
