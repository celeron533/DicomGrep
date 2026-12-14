use super::common::{sample_object, write_dicom, write_object};
use dicom_core::{DataElement, Tag, VR};
use dicom_dictionary_std::uids;
use std::{
    path::Path,
    process::{Command, Output},
};

fn command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_dicom-grep"))
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

#[test]
fn custom_dictionaries_and_private_selector_are_available_without_changing_help() {
    let directory = tempfile::tempdir().unwrap();
    let source = Path::new(env!("CARGO_BIN_EXE_dicom-grep"));
    let executable = directory.path().join(source.file_name().unwrap());
    std::fs::copy(source, &executable).unwrap();
    let public = directory.path().join("DICOM Dictionary.csv");
    let private = directory.path().join("Private Dictionary.csv");
    for flag in ["--help", "--version"] {
        assert!(
            Command::new(&executable)
                .arg(flag)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    assert!(!public.exists() && !private.exists());
    let output = Command::new(&executable)
        .args(["--lookup", "private"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    assert!(stdout(&output).starts_with("PrivateCreator|Tag|Name|Keyword|VR|VM|IsRetired"));
    assert!(stdout(&output).contains("ACME"));
    assert!(public.exists() && private.exists());

    std::fs::write(
        &public,
        "Tag,Name,Keyword,VR,VM,IsRetired\n\"(0010,0010)\",Custom,PatientName,PN,1,false\n",
    )
    .unwrap();
    let output = Command::new(&executable)
        .args(["--lookup", "dict"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(stdout(&output).starts_with("Tag|Name|Keyword|VR|VM|IsRetired"));
    assert!(stdout(&output).contains("(0010,0010)|Custom|PatientName"));

    std::fs::write(&private, "invalid header\n").unwrap();
    let output = Command::new(&executable)
        .args(["--lookup", "dict"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Private Dictionary.csv"));
    assert!(stdout(&output).contains("(0010,0010)|Custom|PatientName"));

    let mut object = sample_object("Private");
    object.put(DataElement::new(Tag(0x0011, 0x0015), VR::LO, "ACME"));
    object.put(DataElement::new(Tag(0x0011, 0x1501), VR::LO, "SEARCH-ME"));
    write_object(
        &directory.path().join("match.dcm"),
        object,
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
    );
    for tag in ["(0011,xx01)", "0011xx01"] {
        let output = Command::new(&executable)
            .arg("--dir")
            .arg(directory.path())
            .args([
                "--tag",
                tag,
                "--private-creator",
                "ACME",
                "--value",
                "SEARCH-ME",
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output);
        assert!(stdout(&output).contains("match.dcm"));
    }
    let output = Command::new(&executable)
        .args(["--tag", "(0011,xx01)"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("must be supplied together"));
}

#[test]
fn help_and_version_are_available() {
    let homepage = "https://github.com/celeron533/DicomGrep";
    for flag in ["-h", "--help", "-V", "--version"] {
        let output = command().arg(flag).output().unwrap();
        assert!(output.status.success());
        assert!(stdout(&output).contains(homepage), "{flag}");
    }
    let output = command().arg("--help").output().unwrap();
    assert!(output.status.success());
    for option in [
        "--dir",
        "--file-type",
        "--recursive",
        "--sop",
        "--tag",
        "--value",
        "--case-sensitive",
        "--whole-word",
        "--threads",
        "--pattern",
        "--lookup",
        "--paths-only",
    ] {
        assert!(stdout(&output).contains(option), "missing {option}");
    }
    let output = command().arg("--version").output().unwrap();
    assert!(output.status.success());
    assert!(stdout(&output).contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn paths_only_outputs_absolute_paths_without_status_text() {
    let directory = tempfile::tempdir().unwrap();
    let nested = directory.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    write_dicom(&directory.path().join("first.dcm"), "Smith^John");
    write_dicom(&nested.join("second.dcm"), "Smith^Jane");
    write_dicom(&nested.join("other.dcm"), "Doe^Jane");
    let output = command()
        .current_dir(directory.path())
        .args([
            "--paths-only",
            "--recursive",
            "--tag",
            "00100010",
            "--value",
            "Smith",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let text = stdout(&output);
    let paths: Vec<_> = text.lines().map(Path::new).collect();
    assert_eq!(paths.len(), 2, "{text}");
    assert!(paths.iter().all(|path| path.is_absolute()));
    assert!(paths.contains(&directory.path().join("first.dcm").as_path()));
    assert!(paths.contains(&nested.join("second.dcm").as_path()));

    let output = command()
        .current_dir(directory.path())
        .args(["--paths-only", "--value", "not present"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty());

    let output = command()
        .args(["--paths-only", "--lookup", "dict"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));

    std::fs::write(directory.path().join("bad.dcm"), b"invalid").unwrap();
    let output = command()
        .arg("--dir")
        .arg(directory.path())
        .args(["--paths-only", "--tag", "00100010", "--value", "Smith"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let text = stdout(&output);
    assert_eq!(text.lines().count(), 1);
    assert_eq!(
        Path::new(text.trim_end()),
        directory.path().join("first.dcm")
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("bad.dcm"));
}

#[cfg(unix)]
#[test]
fn paths_only_rejects_unrepresentable_paths_without_output() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    for name in [
        OsString::from("line\nbreak.dcm"),
        OsString::from_vec(b"invalid\xff.dcm".to_vec()),
    ] {
        let directory = tempfile::tempdir().unwrap();
        write_dicom(&directory.path().join(name), "Smith^John");
        let output = command()
            .arg("--dir")
            .arg(directory.path())
            .arg("--paths-only")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("error:"));
    }
}

#[test]
fn searches_current_directory_by_default() {
    let directory = tempfile::tempdir().unwrap();
    write_dicom(&directory.path().join("match.dcm"), "Smith^John");
    write_dicom(&directory.path().join("other.dcm"), "Doe^Jane");
    let output = command()
        .current_dir(directory.path())
        .args(["-t", "00100010", "-v", "smith", "-j", "2"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    let text = stdout(&output);
    assert!(text.contains(env!("CARGO_PKG_REPOSITORY")));
    assert!(text.contains("match.dcm"));
    assert!(!text.contains("other.dcm"));
    assert!(text.contains("> Search in 2 files..."));
    assert!(text.contains("> Search completed."));
}

#[test]
fn long_options_support_recursive_sop_and_value_patterns() {
    let directory = tempfile::tempdir().unwrap();
    let child = directory.path().join("nested");
    std::fs::create_dir(&child).unwrap();
    write_dicom(&child.join("match.bin"), "Smith^John");
    for (pattern, value) in [
        ("Normal", "Smith^John"),
        ("Wildcard", "Sm?th*"),
        ("Regex", r"Smith\^J.*"),
    ] {
        let output = command()
            .arg("--dir")
            .arg(directory.path())
            .args([
                "--file-type",
                "*.bin",
                "--recursive",
                "--sop",
                uids::CT_IMAGE_STORAGE,
                "--tag",
                "0010,0010",
                "--value",
                value,
                "--case-sensitive",
                "--whole-word",
                "--threads",
                "1",
                "--pattern",
                pattern,
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output);
        assert!(stdout(&output).contains("match.bin"), "{pattern}");
    }
    let output = command()
        .arg("-d")
        .arg(directory.path())
        .args(["-f", "*.bin"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(stdout(&output).contains("> Search in 0 files..."));
}

#[test]
fn no_match_is_a_successful_search() {
    let directory = tempfile::tempdir().unwrap();
    write_dicom(&directory.path().join("other.dcm"), "Doe^Jane");
    let output = command()
        .arg("-d")
        .arg(directory.path())
        .args(["-t", "00100010", "-v", "Smith"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(!stdout(&output).contains("other.dcm"));
    assert!(stdout(&output).contains("> Search completed."));
}

#[test]
fn invalid_arguments_return_usage_exit_code() {
    for args in [
        vec!["--tag", "not-a-tag"],
        vec!["--tag", "\u{4e2d}00100"],
        vec!["--threads", "-1"],
        vec!["--pattern", "unknown"],
        vec!["--lookup", "bad"],
    ] {
        let output = command().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&output.stderr).contains("error:"));
    }
}

#[test]
fn invalid_path_regex_glob_and_bad_files_return_error() {
    let directory = tempfile::tempdir().unwrap();
    let output = command()
        .arg("-d")
        .arg(directory.path().join("missing"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let file = directory.path().join("bad.dcm");
    std::fs::write(&file, b"invalid DICOM").unwrap();
    let output = command().arg("-d").arg(&file).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    for args in [
        vec!["--value", "[", "--pattern", "regex"],
        vec!["--file-type", "["],
    ] {
        let output = command()
            .arg("-d")
            .arg(directory.path())
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).contains("error:"));
    }
    let output = command().arg("-d").arg(directory.path()).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("bad.dcm"));
}

#[test]
fn lookup_lists_standard_records_and_skips_search() {
    let directory = tempfile::tempdir().unwrap();
    for (kind, expected_header, expected_record) in [
        ("DICT", "Tag|Name|Keyword|VR|VM|IsRetired", "PatientName"),
        ("UID", "UID|Name|Keyword|Type|IsRetired", "CTImageStorage"),
    ] {
        let output = command()
            .args(["--lookup", kind, "--value", "[", "--pattern", "regex"])
            .arg("--dir")
            .arg(directory.path().join("missing"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output);
        let text = stdout(&output);
        assert!(text.starts_with(expected_header));
        assert!(!text.contains("Search completed"));
        let mut reader = csv::ReaderBuilder::new()
            .delimiter(b'|')
            .from_reader(text.as_bytes());
        let records: Vec<_> = reader
            .records()
            .take_while(|record| record.is_ok())
            .map(Result::unwrap)
            .collect();
        assert!(
            records
                .iter()
                .any(|row| row.get(2) == Some(expected_record))
        );
    }
    let output = command().args(["-l", "1"]).output().unwrap();
    assert!(output.status.success());
    assert!(stdout(&output).contains("CTImageStorage"));
}
