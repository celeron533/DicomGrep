use clap::{Parser, ValueEnum};
use dicom_grep_core::{
    CancellationToken, CompleteReason, Dictionary, MatchPattern, PROJECT_HOMEPAGE, PathOutputRoot,
    PrivateTag, SearchCriteria, SearchService, Tag,
};
use std::{
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

mod lookup;

#[derive(Debug, Parser)]
#[command(
    name = "dicom-grep",
    version = concat!(env!("CARGO_PKG_VERSION"), "\nProject homepage: ", env!("CARGO_PKG_REPOSITORY")),
    about = "Search DICOM file contents",
    after_help = concat!("Project homepage: ", env!("CARGO_PKG_REPOSITORY"))
)]
struct Arguments {
    #[arg(
        short = 'l',
        long,
        value_enum,
        ignore_case = true,
        help = "List the DICOM Tag, private Tag, or UID dictionary without searching"
    )]
    lookup: Option<lookup::LookupType>,
    #[arg(
        long,
        conflicts_with = "lookup",
        help = "Print only absolute paths of matching files"
    )]
    paths_only: bool,
    #[arg(
        short = 'd',
        long = "dir",
        default_value = ".",
        help = "Directory to search (default: current directory)"
    )]
    directory: PathBuf,
    #[arg(
        short = 'f',
        long = "file-type",
        default_value = "*.dcm",
        help = "Filename glob to search"
    )]
    file_type: String,
    #[arg(short = 'r', long, help = "Search subdirectories")]
    recursive: bool,
    #[arg(long, default_value = "", help = "Filter by SOP Class UID")]
    sop: String,
    #[arg(short = 't', long, value_parser = parse_tag, help = "DICOM Tag or private selector (GGGG,xxEE)")]
    tag: Option<TagArgument>,
    #[arg(long, requires = "tag", help = "Private creator for a (GGGG,xxEE) Tag")]
    private_creator: Option<String>,
    #[arg(
        short = 'v',
        long,
        default_value = "",
        help = "DICOM Tag value to search"
    )]
    value: String,
    #[arg(short = 'c', long, help = "Match Tag values case-sensitively")]
    case_sensitive: bool,
    #[arg(
        short = 'w',
        long,
        help = "Anchor the pattern to match the whole value"
    )]
    whole_word: bool,
    #[arg(
        short = 'j',
        long,
        default_value_t = 0,
        help = "Search threads (0: logical CPU count)"
    )]
    threads: usize,
    #[arg(
        long,
        value_enum,
        ignore_case = true,
        default_value = "normal",
        help = "Value matching mode"
    )]
    pattern: Pattern,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Pattern {
    #[value(alias = "0")]
    Normal,
    #[value(alias = "1")]
    Wildcard,
    #[value(alias = "2")]
    Regex,
}

#[derive(Debug, Clone)]
enum TagArgument {
    Numeric(Tag),
    Private(String),
}

impl Arguments {
    fn criteria(&self) -> Result<SearchCriteria, String> {
        let (search_tag, private_tag) = match (&self.tag, &self.private_creator) {
            (None, None) => (None, None),
            (Some(TagArgument::Numeric(tag)), None) => (Some(*tag), None),
            (Some(TagArgument::Private(tag)), Some(creator)) => {
                (None, Some(PrivateTag::parse(tag, creator)?))
            }
            _ => {
                return Err("A private Tag and --private-creator must be supplied together".into());
            }
        };
        Ok(SearchCriteria {
            search_path: self.directory.clone(),
            file_types: self.file_type.clone(),
            search_sop_class_uid: self.sop.clone(),
            search_tag,
            private_tag,
            search_text: self.value.clone(),
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            include_subfolders: self.recursive,
            search_threads: self.threads,
            match_pattern: match self.pattern {
                Pattern::Normal => MatchPattern::Normal,
                Pattern::Wildcard => MatchPattern::Wildcard,
                Pattern::Regex => MatchPattern::Regex,
            },
            ..Default::default()
        })
    }
}

fn parse_tag(text: &str) -> Result<TagArgument, String> {
    if !text.is_ascii() {
        return Err("DICOM Tag must contain ASCII hexadecimal digits".into());
    }
    if text.contains(['x', 'X']) {
        PrivateTag::parse(text, "placeholder")?;
        Ok(TagArgument::Private(text.trim().to_owned()))
    } else {
        let text = text.trim();
        text.strip_prefix('(')
            .and_then(|inner| inner.strip_suffix(')'))
            .filter(|inner| inner.len() == 8)
            .unwrap_or(text)
            .parse()
            .map(TagArgument::Numeric)
            .map_err(|error| format!("invalid DICOM Tag: {error}"))
    }
}

fn main() -> ExitCode {
    let arguments = Arguments::parse();
    match run(arguments) {
        Ok(code) => code,
        Err(error) => {
            if error
                .downcast_ref::<io::Error>()
                .is_some_and(|error| error.kind() == io::ErrorKind::BrokenPipe)
            {
                return ExitCode::SUCCESS;
            }
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(arguments: Arguments) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let loaded = Dictionary::load_for_current_exe().map_err(io::Error::other)?;
    for warning in &loaded.warnings {
        eprintln!("warning: {warning}");
    }
    if let Some(kind) = arguments.lookup {
        lookup::print(kind, &loaded.dictionary, io::stdout().lock())?;
        return Ok(ExitCode::SUCCESS);
    }
    let criteria = arguments.criteria().map_err(io::Error::other)?;
    if !std::fs::metadata(&criteria.search_path)?.is_dir() {
        return Err("--dir must refer to a directory".into());
    }
    let path_root = if arguments.paths_only {
        Some(PathOutputRoot::new(&criteria.search_path)?)
    } else {
        None
    };
    let cancellation = CancellationToken::default();
    let handle = cancellation.clone();
    ctrlc::set_handler(move || handle.cancel())?;
    let mut output = io::BufWriter::new(io::stdout());
    if !arguments.paths_only {
        writeln!(
            output,
            "DicomGrep CLI - DicomGrep Command Line Interface (Rust)"
        )?;
        writeln!(output, "> Project homepage: {PROJECT_HOMEPAGE}")?;
        writeln!(output, "> SearchPath={}", criteria.search_path.display())?;
        writeln!(output, "> FileTypes={}", criteria.file_types)?;
        writeln!(
            output,
            "> IncludeSubfolders={}",
            criteria.include_subfolders
        )?;
        writeln!(
            output,
            "> SearchSopClassUid={}",
            criteria.search_sop_class_uid
        )?;
        writeln!(
            output,
            "> SearchTag={}",
            criteria
                .search_tag
                .map(|tag| tag.to_string())
                .or_else(|| criteria.private_tag.as_ref().map(PrivateTag::tag_string))
                .unwrap_or_default()
        )?;
        if let Some(private) = &criteria.private_tag {
            writeln!(output, "> PrivateCreator={}", private.creator)?;
        }
        writeln!(output, "> SearchText={}", criteria.search_text)?;
        writeln!(output, "> MatchPattern={:?}", criteria.match_pattern)?;
        writeln!(output, "> CaseSensitive={}", criteria.case_sensitive)?;
        writeln!(output, "> WholeWord={}", criteria.whole_word)?;
        writeln!(output, "> SearchThreads={}", criteria.search_threads)?;
        output.flush()?;
    }
    let output = std::sync::Mutex::new(output);
    let output_error = std::sync::Mutex::new(None);
    let report =
        SearchService::default().search_with_events(&criteria, &cancellation, |event| {
            if let dicom_grep_core::SearchEvent::FileListCompleted(files) = event
                && !arguments.paths_only
            {
                let mut writer = output.lock().expect("output lock poisoned");
                let result = writeln!(writer, "> Search in {} files...", files.len())
                    .and_then(|_| writer.flush());
                if let Err(error) = result {
                    *output_error.lock().expect("output error lock poisoned") = Some(error);
                    cancellation.cancel();
                }
            }
        })?;
    if let Some(error) = output_error
        .into_inner()
        .expect("output error lock poisoned")
    {
        return Err(error.into());
    }
    let mut output = output.into_inner().expect("output lock poisoned");
    if arguments.paths_only {
        for issue in &report.issues {
            eprintln!("{}: {}", issue.path.display(), issue.message);
        }
    }
    if let Some(root) = path_root {
        let paths: Vec<_> = report
            .matches
            .iter()
            .map(|result| result.full_filename.clone())
            .collect();
        for path in root.format_paths(&paths).map_err(io::Error::other)? {
            writeln!(output, "{path}")?;
        }
    } else {
        for result in &report.matches {
            writeln!(output, "{}", result.full_filename.display())?;
        }
    }
    if !arguments.paths_only {
        for issue in &report.issues {
            eprintln!("{}: {}", issue.path.display(), issue.message);
        }
    }
    let code = if report.reason == CompleteReason::UserCancelled {
        if !arguments.paths_only {
            writeln!(output, "> Search cancelled.")?;
        }
        ExitCode::from(130)
    } else {
        if !arguments.paths_only {
            writeln!(output, "> Search completed.")?;
        }
        if report.issues.is_empty() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    };
    output.flush()?;
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_csharp_cli() {
        let criteria = Arguments::try_parse_from(["dicom-grep"])
            .unwrap()
            .criteria()
            .unwrap();
        assert_eq!(criteria.search_path, PathBuf::from("."));
        assert_eq!(criteria.file_types, "*.dcm");
        assert!(!criteria.include_subfolders);
        assert!(criteria.search_tag.is_none());
        assert_eq!(criteria.search_threads, 0);
        assert_eq!(criteria.match_pattern, MatchPattern::Normal);
    }

    #[test]
    fn search_arguments_map_to_core_criteria() {
        let criteria = Arguments::try_parse_from([
            "dicom-grep",
            "-d",
            "data",
            "-f",
            "*",
            "-r",
            "--sop",
            "1.2.3",
            "-t",
            "(0010,0010)",
            "-v",
            "Smith*",
            "-c",
            "-w",
            "-j",
            "2",
            "--pattern",
            "Wildcard",
        ])
        .unwrap()
        .criteria()
        .unwrap();
        assert_eq!(criteria.search_path, PathBuf::from("data"));
        assert_eq!(criteria.file_types, "*");
        assert!(criteria.include_subfolders && criteria.case_sensitive && criteria.whole_word);
        assert_eq!(criteria.search_sop_class_uid, "1.2.3");
        assert_eq!(criteria.search_tag, Some(Tag(0x0010, 0x0010)));
        assert_eq!(criteria.search_text, "Smith*");
        assert_eq!(criteria.search_threads, 2);
        assert_eq!(criteria.match_pattern, MatchPattern::Wildcard);
    }

    #[test]
    fn tag_formats_and_numeric_pattern_are_supported() {
        for text in ["(0010,0010)", "0010,0010", "00100010", "(00100010)"] {
            let criteria =
                Arguments::try_parse_from(["dicom-grep", "--tag", text, "--pattern", "2"])
                    .unwrap()
                    .criteria()
                    .unwrap();
            assert_eq!(criteria.search_tag, Some(Tag(0x0010, 0x0010)));
            assert_eq!(criteria.match_pattern, MatchPattern::Regex);
        }
    }

    #[test]
    fn invalid_arguments_are_rejected() {
        for arguments in [
            vec!["--tag", "invalid"],
            vec!["--threads", "-1"],
            vec!["--pattern", "invalid"],
            vec!["--unknown"],
        ] {
            assert!(
                Arguments::try_parse_from(std::iter::once("dicom-grep").chain(arguments)).is_err()
            );
        }
    }
}
