use crate::{SearchCriteria, criteria::ValueMatcher};
use dicom_core::{PrimitiveValue, Tag, VR, dictionary::UidDictionary, header::Header};
use dicom_dictionary_std::{sop_class::StandardSopClassDictionary, tags, uids};
use dicom_encoding::text::{SpecificCharacterSet, TextCodec};
use dicom_object::{DicomCollectorOptions, InMemDicomObject, meta::FileMetaTable};
use glob::{MatchOptions, Pattern};
use rayon::prelude::*;
use std::{
    fs::File,
    io::{BufReader, Read, Seek},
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

pub fn reinterpret_value(bytes: &[u8], vr: &str) -> Result<String, String> {
    use VR::*;

    fn format_chunks<T>(
        bytes: &[u8],
        vr: &str,
        width: usize,
        decode: impl Fn(&[u8]) -> T,
    ) -> Result<String, String>
    where
        T: std::fmt::Display,
    {
        if bytes.len() % width != 0 {
            return Err(format!("{vr} requires a multiple of {width} bytes"));
        }
        Ok(bytes
            .chunks_exact(width)
            .map(decode)
            .map(|value| value.to_string())
            .collect::<Vec<_>>()
            .join("\\"))
    }

    fn hex_bytes(bytes: &[u8]) -> String {
        bytes
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    let vr = vr
        .parse::<VR>()
        .map_err(|_| format!("Invalid DICOM VR: {vr}"))?;
    if bytes.is_empty() {
        return Err("The selected value has no primitive bytes".into());
    }

    match vr {
        AE | AS | CS | DA | DS | DT | IS | LO | LT | PN | SH | ST | TM | UC | UI | UR | UT => {
            std::str::from_utf8(bytes)
                .map(|value| value.trim_end_matches(['\0', ' ']).to_owned())
                .map_err(|error| format!("{vr} contains invalid UTF-8: {error}"))
        }
        AT => {
            if bytes.len() % 4 != 0 {
                return Err("AT requires a multiple of 4 bytes".into());
            }
            Ok(bytes
                .chunks_exact(4)
                .map(|tag| {
                    let group = u16::from_ne_bytes([tag[0], tag[1]]);
                    let element = u16::from_ne_bytes([tag[2], tag[3]]);
                    format!("({group:04X},{element:04X})")
                })
                .collect::<Vec<_>>()
                .join("\\"))
        }
        FL | OF => format_chunks(bytes, vr.to_string(), 4, |part| {
            f32::from_ne_bytes([part[0], part[1], part[2], part[3]])
        }),
        FD | OD => format_chunks(bytes, vr.to_string(), 8, |part| {
            f64::from_ne_bytes([
                part[0], part[1], part[2], part[3], part[4], part[5], part[6], part[7],
            ])
        }),
        SL => format_chunks(bytes, "SL", 4, |part| {
            i32::from_ne_bytes([part[0], part[1], part[2], part[3]])
        }),
        UL | OL => format_chunks(bytes, vr.to_string(), 4, |part| {
            u32::from_ne_bytes([part[0], part[1], part[2], part[3]])
        }),
        SS => format_chunks(bytes, "SS", 2, |part| {
            i16::from_ne_bytes([part[0], part[1]])
        }),
        US => format_chunks(bytes, "US", 2, |part| {
            u16::from_ne_bytes([part[0], part[1]])
        }),
        SV => format_chunks(bytes, "SV", 8, |part| {
            i64::from_ne_bytes([
                part[0], part[1], part[2], part[3], part[4], part[5], part[6], part[7],
            ])
        }),
        UV | OV => format_chunks(bytes, vr.to_string(), 8, |part| {
            u64::from_ne_bytes([
                part[0], part[1], part[2], part[3], part[4], part[5], part[6], part[7],
            ])
        }),
        OW => {
            if bytes.len() % 2 != 0 {
                return Err("OW requires a multiple of 2 bytes".into());
            }
            Ok(bytes
                .chunks_exact(2)
                .map(|part| format!("{:04X}", u16::from_ne_bytes([part[0], part[1]])))
                .collect::<Vec<_>>()
                .join("\\"))
        }
        OB | UN => Ok(hex_bytes(bytes)),
        SQ => Err("Sequence values cannot be reinterpreted as primitive values".into()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultDicomFile {
    pub full_filename: PathBuf,
    pub sop_class_name: Option<String>,
    pub sop_class_uid: Option<String>,
    pub patient_name: String,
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
}

#[derive(Clone)]
struct TextCharsetExtension {
    code: String,
    codec: SpecificCharacterSet,
    escape_sequences: &'static [&'static [u8]],
}

#[derive(Clone)]
struct TextCharsetContext {
    default_codec: SpecificCharacterSet,
    extensions: Vec<TextCharsetExtension>,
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
    matcher: ValueMatcher,
    filenames: Vec<PathBuf>,
    issues: Vec<SearchIssue>,
}

impl SearchService {
    fn prepare_search(
        &mut self,
        criteria: &SearchCriteria,
        cancellation: &CancellationToken,
    ) -> Result<PreparedSearch<'_>, SearchError> {
        validate_tag_selector(criteria)?;
        let matcher = ValueMatcher::new(criteria)?;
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
            matcher,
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
        search_file(filename, criteria, &matcher)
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
        let PreparedSearch {
            pool,
            matcher,
            filenames,
            mut issues,
        } = self.prepare_search(criteria, cancellation)?;
        notify(SearchEvent::FileListCompleted(&filenames));
        let mut outcomes = Vec::new();
        let (searched_file_count, _) = process_files(
            pool,
            &filenames,
            criteria,
            &matcher,
            cancellation,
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
        let PreparedSearch {
            pool,
            matcher,
            filenames,
            mut issues,
        } = self.prepare_search(criteria, cancellation)?;
        notify(SearchProgressEvent::FileListCompleted(&filenames));

        let mut match_filenames = Vec::new();
        let mut file_issues = Vec::new();
        let (searched_file_count, match_file_count) = process_files(
            pool,
            &filenames,
            criteria,
            &matcher,
            cancellation,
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
    criteria: &SearchCriteria,
    matcher: &ValueMatcher,
    cancellation: &CancellationToken,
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
                    let (result, issue) = match search_file(filename, criteria, matcher) {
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

fn matches_tag(criteria: &SearchCriteria, tag: Tag, creator: Option<&str>) -> bool {
    criteria.search_tag.is_none_or(|wanted| wanted == tag)
        && criteria.private_tag.as_ref().is_none_or(|wanted| {
            tag.group() == wanted.group
                && tag.element() >= 0x1000
                && tag.element() as u8 == wanted.offset
                && creator == Some(wanted.creator.as_str())
        })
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
                    && pattern.matches_path_with(Path::new(entry.file_name()), options) =>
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

#[allow(deprecated)] // Explicit VR Big Endian is retired but still encountered in data sets.
fn search_file(
    filename: &Path,
    criteria: &SearchCriteria,
    matcher: &ValueMatcher,
) -> Result<Option<ResultDicomFile>, SearchError> {
    let mut reader = BufReader::new(File::open(filename)?);
    let mut header = Vec::with_capacity(132);
    reader.by_ref().take(132).read_to_end(&mut header)?;
    reader.rewind()?;
    let has_file_meta =
        header.starts_with(b"DICM") || (header.len() >= 132 && &header[128..132] == b"DICM");
    if has_file_meta || header.len() < 8 {
        let object = dicom_object::from_reader(reader)?;
        return search_dataset(filename, criteria, matcher, &object, Some(object.meta()));
    }

    let explicit = VR::from_binary([header[4], header[5]]).is_some();
    let big_endian = explicit && header[0] == 0 && header[1] != 0;
    let transfer_syntax = match (explicit, big_endian) {
        (false, _) => uids::IMPLICIT_VR_LITTLE_ENDIAN,
        (true, false) => uids::EXPLICIT_VR_LITTLE_ENDIAN,
        (true, true) => uids::EXPLICIT_VR_BIG_ENDIAN,
    };
    let mut collector = DicomCollectorOptions::new()
        .expected_ts(transfer_syntax)
        .from_reader(reader);
    let mut object = InMemDicomObject::new_empty();
    collector.read_dataset_to_end(&mut object)?;
    search_dataset(filename, criteria, matcher, &object, None)
}

fn search_dataset(
    filename: &Path,
    criteria: &SearchCriteria,
    matcher: &ValueMatcher,
    object: &InMemDicomObject,
    meta: Option<&FileMetaTable>,
) -> Result<Option<ResultDicomFile>, SearchError> {
    let charset = dataset_text_charset(object, None)?;
    let sop_class_uid = read_string(object, tags::SOP_CLASS_UID, charset.as_ref())?;
    if let Some(uid) = &sop_class_uid
        && !criteria.search_sop_class_uid.trim().is_empty()
        && uid != &criteria.search_sop_class_uid
    {
        return Ok(None);
    }
    let sop_class_name = sop_class_uid
        .as_deref()
        .and_then(|uid| StandardSopClassDictionary.by_uid(uid))
        .map(|entry| entry.name.to_owned());
    let mut items = Vec::new();
    if let Some(meta) = meta {
        for element in meta.to_element_iter() {
            if let Some(value) = element.value().primitive() {
                compare_primitive(
                    element.tag(),
                    element.vr(),
                    value,
                    criteria,
                    matcher,
                    charset.as_ref(),
                    None,
                    &mut items,
                )?;
            }
        }
    }
    compare_dataset(object, criteria, matcher, charset.as_ref(), &mut items)?;
    if items.is_empty() {
        return Ok(None);
    }
    Ok(Some(ResultDicomFile {
        full_filename: filename.to_path_buf(),
        sop_class_name,
        sop_class_uid,
        patient_name: read_string(object, tags::PATIENT_NAME, charset.as_ref())?
            .unwrap_or_default(),
        items,
    }))
}

fn read_string(
    object: &InMemDicomObject,
    tag: Tag,
    charset: Option<&TextCharsetContext>,
) -> Result<Option<String>, SearchError> {
    let Ok(element) = object.element(tag) else {
        return Ok(None);
    };
    let value = element
        .to_str()
        .map_err(|error| SearchError::TextDecode(error.to_string()))?
        .into_owned();
    if let Some(charset) = charset.filter(|_| is_charset_sensitive_vr(element.vr())) {
        Ok(Some(decode_declared_text(&value, charset)?))
    } else {
        Ok(Some(value))
    }
}

fn compare_dataset(
    dataset: &InMemDicomObject,
    criteria: &SearchCriteria,
    matcher: &ValueMatcher,
    inherited_charset: Option<&TextCharsetContext>,
    results: &mut Vec<ResultDicomItem>,
) -> Result<(), SearchError> {
    let charset = dataset_text_charset(dataset, inherited_charset)?;
    for element in dataset {
        let tag = element.tag();
        let candidate = criteria.search_tag.is_none_or(|wanted| wanted == tag)
            && criteria.private_tag.as_ref().is_none_or(|wanted| {
                wanted.group == tag.group() && wanted.offset == tag.element() as u8
            });
        let creator = if candidate && tag.group() % 2 == 1 && tag.element() >= 0x1000 {
            read_string(
                dataset,
                Tag(tag.group(), tag.element() >> 8),
                charset.as_ref(),
            )?
            .map(|value| value.trim_end_matches([' ', '\0']).to_owned())
        } else {
            None
        };
        if let Some(items) = element.value().items() {
            if criteria.search_text.is_empty() && matches_tag(criteria, tag, creator.as_deref()) {
                results.push(ResultDicomItem {
                    tag,
                    value_string: format!("Count = {}", items.len()),
                    buffer: Vec::new(),
                    detected_vr: element.vr(),
                    private_creator: creator.clone(),
                });
            }
            for item in items {
                compare_dataset(item, criteria, matcher, charset.as_ref(), results)?;
            }
        } else if let Some(value) = element.value().primitive() {
            compare_primitive(
                tag,
                element.vr(),
                value,
                criteria,
                matcher,
                charset.as_ref(),
                creator.as_deref(),
                results,
            )?;
        }
    }
    Ok(())
}

fn compare_primitive(
    tag: Tag,
    vr: VR,
    value: &PrimitiveValue,
    criteria: &SearchCriteria,
    matcher: &ValueMatcher,
    charset: Option<&TextCharsetContext>,
    private_creator: Option<&str>,
    results: &mut Vec<ResultDicomItem>,
) -> Result<(), SearchError> {
    if !matches_tag(criteria, tag, private_creator)
        || matches!(vr, VR::OB | VR::OF | VR::OW)
        || value.multiplicity() == 0
    {
        return Ok(());
    }
    let (value_string, buffer) = if vr == VR::UN {
        let bytes = primitive_value_bytes(vr, value);
        let un_value = if bytes.len() > 1 {
            bytes
                .iter()
                .map(|byte| {
                    if byte.is_ascii() {
                        char::from(*byte)
                    } else {
                        '?'
                    }
                })
                .collect()
        } else {
            String::new()
        };
        if !matcher.matches_str(&un_value) {
            return Ok(());
        }
        (un_value, bytes)
    } else if let Some(charset) = charset.filter(|_| is_charset_sensitive_vr(vr)) {
        let raw = value.to_str();
        let decoded = decode_declared_text(&raw, charset)?;
        if !matcher.matches_components(&decoded) {
            return Ok(());
        }
        (decoded.clone(), decoded.as_bytes().to_vec())
    } else {
        let values = value.to_multi_str().into_owned();
        if !matcher.matches(&values) {
            return Ok(());
        }
        (values.join("\\"), primitive_value_bytes(vr, value))
    };
    results.push(ResultDicomItem {
        tag,
        value_string,
        buffer,
        detected_vr: vr,
        private_creator: private_creator.map(str::to_owned),
    });
    Ok(())
}

fn primitive_value_bytes(vr: VR, value: &PrimitiveValue) -> Vec<u8> {
    if vr == VR::AT
        && let PrimitiveValue::Tags(tags) = value
    {
        let mut bytes = Vec::with_capacity(tags.len() * 4);
        for tag in tags {
            bytes.extend_from_slice(&tag.group().to_ne_bytes());
            bytes.extend_from_slice(&tag.element().to_ne_bytes());
        }
        return bytes;
    }
    value.to_bytes().into_owned()
}

fn dataset_text_charset(
    dataset: &InMemDicomObject,
    inherited_charset: Option<&TextCharsetContext>,
) -> Result<Option<TextCharsetContext>, SearchError> {
    let Ok(element) = dataset.element(tags::SPECIFIC_CHARACTER_SET) else {
        return Ok(inherited_charset.cloned());
    };
    let value = element
        .to_str()
        .map_err(|error| SearchError::TextDecode(error.to_string()))?;
    parse_text_charset_declaration(&value)
}

fn parse_text_charset_declaration(
    declaration: &str,
) -> Result<Option<TextCharsetContext>, SearchError> {
    let mut values = declaration.split('\\');
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if !matches!(
        normalize_charset_code(first).as_str(),
        "" | "ISO IR 6" | "ISO 2022 IR 6"
    ) {
        return Ok(None);
    }

    let mut extensions = Vec::new();
    for code in values.filter(|code| !code.trim().is_empty()) {
        let normalized_code = normalize_charset_code(code);
        let codec = SpecificCharacterSet::from_code(code.trim())
            .or_else(|| {
                normalized_code
                    .strip_prefix("ISO IR ")
                    .and_then(|code| SpecificCharacterSet::from_code(&format!("ISO_IR {code}")))
            })
            .ok_or_else(|| {
                SearchError::TextDecode(format!(
                    "unsupported Specific Character Set value `{}`",
                    code.trim()
                ))
            })?;
        extensions.push(TextCharsetExtension {
            code: normalized_code.clone(),
            codec,
            escape_sequences: escape_sequences_for_charset(&normalized_code),
        });
    }

    if extensions.is_empty() {
        Ok(None)
    } else {
        Ok(Some(TextCharsetContext {
            default_codec: SpecificCharacterSet::default(),
            extensions,
        }))
    }
}

fn normalize_charset_code(value: &str) -> String {
    value
        .trim()
        .to_ascii_uppercase()
        .replace('_', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn escape_sequences_for_charset(code: &str) -> &'static [&'static [u8]] {
    match code {
        "ISO IR 13" | "ISO 2022 IR 13" => &[b"\x1b)I"],
        "ISO IR 87" | "ISO 2022 IR 87" => &[b"\x1b$B", b"\x1b$@"],
        "ISO IR 100" | "ISO 2022 IR 100" => &[b"\x1b-A"],
        "ISO IR 101" | "ISO 2022 IR 101" => &[b"\x1b-B"],
        "ISO IR 109" | "ISO 2022 IR 109" => &[b"\x1b-C"],
        "ISO IR 110" | "ISO 2022 IR 110" => &[b"\x1b-D"],
        "ISO IR 126" | "ISO 2022 IR 126" => &[b"\x1b-F"],
        "ISO IR 127" | "ISO 2022 IR 127" => &[b"\x1b-G"],
        "ISO IR 138" | "ISO 2022 IR 138" => &[b"\x1b-H"],
        "ISO IR 144" | "ISO 2022 IR 144" => &[b"\x1b-L"],
        "ISO IR 149" | "ISO 2022 IR 149" => &[b"\x1b$)C"],
        "ISO IR 166" | "ISO 2022 IR 166" => &[b"\x1b-T"],
        "ISO 2022 IR 58" | "GBK" | "GB2312" => &[b"\x1b$)A"],
        _ => &[],
    }
}

fn is_charset_sensitive_vr(vr: VR) -> bool {
    matches!(
        vr,
        VR::LO | VR::LT | VR::PN | VR::SH | VR::ST | VR::UC | VR::UT
    )
}

fn decode_declared_text(value: &str, charset: &TextCharsetContext) -> Result<String, SearchError> {
    let bytes = value
        .chars()
        .map(|character| {
            u8::try_from(u32::from(character)).map_err(|_| {
                SearchError::TextDecode(format!(
                    "expected Latin-1-decoded source bytes, found U+{:04X}",
                    u32::from(character)
                ))
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    if !bytes.contains(&0x1b) {
        let extension = charset.extensions.first().ok_or_else(|| {
            SearchError::TextDecode("missing declared character set extension".into())
        })?;
        let mut decoded = String::new();
        append_decoded_segment(
            &mut decoded,
            &bytes,
            Some(extension),
            None,
            &charset.default_codec,
        )?;
        return Ok(decoded);
    }

    let mut decoded = String::new();
    let mut current_extension = None;
    let mut current_designator = None;
    let mut segment = Vec::new();
    let mut position = 0;
    while position < bytes.len() {
        if bytes[position..].starts_with(b"\x1b(B") {
            append_decoded_segment(
                &mut decoded,
                &segment,
                current_extension,
                current_designator,
                &charset.default_codec,
            )?;
            segment.clear();
            current_extension = None;
            current_designator = None;
            position += 3;
        } else if bytes[position] == 0x1b {
            append_decoded_segment(
                &mut decoded,
                &segment,
                current_extension,
                current_designator,
                &charset.default_codec,
            )?;
            segment.clear();
            let Some((extension, designator)) = charset.extensions.iter().find_map(|extension| {
                extension
                    .escape_sequences
                    .iter()
                    .find(|sequence| bytes[position..].starts_with(sequence))
                    .map(|sequence| (extension, *sequence))
            }) else {
                return Err(SearchError::TextDecode(format!(
                    "unsupported ISO 2022 escape sequence at byte {position}"
                )));
            };
            current_extension = Some(extension);
            current_designator = Some(designator);
            position += designator.len();
        } else {
            segment.push(bytes[position]);
            position += 1;
        }
    }

    append_decoded_segment(
        &mut decoded,
        &segment,
        current_extension,
        current_designator,
        &charset.default_codec,
    )?;
    Ok(decoded)
}

fn append_decoded_segment(
    output: &mut String,
    bytes: &[u8],
    extension: Option<&TextCharsetExtension>,
    designator: Option<&[u8]>,
    default_codec: &SpecificCharacterSet,
) -> Result<(), SearchError> {
    if bytes.is_empty() {
        return Ok(());
    }
    let value = match extension {
        Some(extension) => {
            let mut encoded = Vec::new();
            if matches!(extension.code.as_str(), "ISO IR 87" | "ISO 2022 IR 87") {
                encoded.extend_from_slice(designator.unwrap_or(b"\x1b$B"));
                encoded.extend_from_slice(bytes);
                encoded.extend_from_slice(b"\x1b(B");
                extension.codec.decode(&encoded)
            } else {
                extension.codec.decode(bytes)
            }
        }
        None => default_codec.decode(bytes),
    }
    .map_err(|error| SearchError::TextDecode(error.to_string()))?;
    output.push_str(&value);
    Ok(())
}
