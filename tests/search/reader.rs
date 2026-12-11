use super::common::{sample_object, search, write_object};
use dicom_core::{DataElement, Length, VR, value::Value};
use dicom_dictionary_std::{tags, uids};
use dicom_grep_core::{CancellationToken, SearchCriteria, SearchService};
use dicom_object::{FileMetaTableBuilder, InMemDicomObject};

#[test]
#[allow(deprecated)]
fn searches_data_sets_without_file_meta_information() {
    let directory = tempfile::tempdir().unwrap();
    for (name, syntax) in [
        ("explicit.dcm", uids::EXPLICIT_VR_LITTLE_ENDIAN),
        ("implicit.dcm", uids::IMPLICIT_VR_LITTLE_ENDIAN),
        ("big-endian.dcm", uids::EXPLICIT_VR_BIG_ENDIAN),
    ] {
        let path = directory.path().join(name);
        let mut object = sample_object("Raw^\u{5f20}");
        object.put(DataElement::new(
            tags::SPECIFIC_CHARACTER_SET,
            VR::CS,
            "ISO_IR 192",
        ));
        object.put(DataElement::new(
            tags::REFERENCED_STUDY_SEQUENCE,
            VR::SQ,
            Value::new_sequence(
                vec![InMemDicomObject::from_element_iter([DataElement::new(
                    tags::PATIENT_ID,
                    VR::LO,
                    "NESTED",
                )])],
                Length::UNDEFINED,
            ),
        ));
        write_object(&path, object, syntax);
        let file = std::fs::read(&path).unwrap();
        let meta_length = u32::from_le_bytes(file[140..144].try_into().unwrap()) as usize;
        std::fs::write(&path, &file[144 + meta_length..]).unwrap();
    }

    let mut criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_tag: Some(tags::PATIENT_NAME),
        search_text: "Raw^\u{5f20}".into(),
        search_sop_class_uid: uids::CT_IMAGE_STORAGE.into(),
        ..Default::default()
    };
    let report = search(&criteria);
    assert!(report.issues.is_empty(), "{:?}", report.issues);
    assert_eq!(report.matches.len(), 3);
    for result in &report.matches {
        assert_eq!(result.patient_name, "Raw^\u{5f20}");
        assert_eq!(
            result.sop_class_uid.as_deref(),
            Some(uids::CT_IMAGE_STORAGE)
        );
        assert_eq!(result.items[0].value_string, "Raw^\u{5f20}");
        assert!(
            SearchService::inspect_file(&criteria, &result.full_filename)
                .unwrap()
                .is_some()
        );
    }

    let summary = SearchService::default()
        .search_streaming_with_events(&criteria, &CancellationToken::default(), |_| {})
        .unwrap();
    assert!(summary.issues.is_empty(), "{:?}", summary.issues);
    assert_eq!(summary.match_file_count, 3);

    let summary = SearchService::default()
        .search_streaming_with_options(&criteria, &CancellationToken::default(), true, |_| {})
        .unwrap();
    assert!(summary.issues.is_empty(), "{:?}", summary.issues);
    assert_eq!(summary.match_file_count, 3);

    criteria.search_tag = Some(tags::PATIENT_ID);
    criteria.search_text = "NESTED".into();
    assert_eq!(search(&criteria).matches.len(), 3);

    criteria.search_tag = Some(tags::TRANSFER_SYNTAX_UID);
    criteria.search_text.clear();
    assert!(search(&criteria).matches.is_empty());
}

#[test]
fn searches_short_data_set_without_file_meta_information() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("short.dcm"),
        b"\x10\x00\x10\x00PN\x04\x00Test",
    )
    .unwrap();
    let report = search(&SearchCriteria {
        search_path: directory.path().into(),
        search_tag: Some(tags::PATIENT_NAME),
        search_text: "Test".into(),
        ..Default::default()
    });
    assert!(report.issues.is_empty(), "{:?}", report.issues);
    assert_eq!(report.matches.len(), 1);
    assert_eq!(report.matches[0].patient_name, "Test");
}

#[test]
fn malformed_part10_and_truncated_data_set_are_reported() {
    let directory = tempfile::tempdir().unwrap();
    let mut broken_part10 = vec![0; 128];
    broken_part10.extend_from_slice(b"DICM\x02\x00");
    std::fs::write(directory.path().join("broken-part10.dcm"), broken_part10).unwrap();
    std::fs::write(
        directory.path().join("truncated.dcm"),
        b"\x10\x00\x10\x00PN\x08\x00Test",
    )
    .unwrap();

    let report = search(&SearchCriteria {
        search_path: directory.path().into(),
        ..Default::default()
    });
    assert!(report.matches.is_empty());
    assert_eq!(report.issues.len(), 2, "{:?}", report.issues);
}

#[test]
fn sop_prefilter_skips_truncated_values_only_for_mismatching_uid() {
    let directory = tempfile::tempdir().unwrap();
    let mut uid = uids::CT_IMAGE_STORAGE.as_bytes().to_vec();
    if uid.len() % 2 != 0 {
        uid.push(0);
    }
    let mut dataset = b"\x08\x00\x16\x00UI".to_vec();
    dataset.extend_from_slice(&(uid.len() as u16).to_le_bytes());
    dataset.extend_from_slice(&uid);
    dataset.extend_from_slice(b"\x10\x00\x10\x00PN\x08\x00Test");

    std::fs::write(directory.path().join("raw.dcm"), &dataset).unwrap();
    let part10 = directory.path().join("part10.dcm");
    write_object(
        &part10,
        sample_object("Test"),
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
    );
    let file = std::fs::read(&part10).unwrap();
    let meta_length = u32::from_le_bytes(file[140..144].try_into().unwrap()) as usize;
    let mut truncated = file[..144 + meta_length].to_vec();
    truncated.extend_from_slice(&dataset);
    std::fs::write(part10, truncated).unwrap();

    let mut criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_sop_class_uid: uids::MR_IMAGE_STORAGE.into(),
        ..Default::default()
    };
    let report = search(&criteria);
    assert!(report.matches.is_empty());
    assert!(report.issues.is_empty(), "{:?}", report.issues);

    criteria.search_sop_class_uid = uids::CT_IMAGE_STORAGE.into();
    assert_eq!(search(&criteria).issues.len(), 2);
    criteria.search_sop_class_uid = "  ".into();
    assert_eq!(search(&criteria).issues.len(), 2);
}

#[test]
fn sop_prefilter_skips_truncated_deflated_dataset_for_mismatching_uid() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("deflated.dcm");
    let mut state = 0x1234_5678_u32;
    let text: String = (0..100_000)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            char::from(b'A' + (state % 26) as u8)
        })
        .collect();
    let mut object = sample_object("Test");
    object.put(DataElement::new(tags::PATIENT_COMMENTS, VR::UT, text));
    write_object(&path, object, uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN);
    let mut file = std::fs::read(&path).unwrap();
    assert!(file.len() > 16_384);
    file.truncate(file.len() / 2);
    std::fs::write(path, file).unwrap();

    let mut criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_sop_class_uid: uids::MR_IMAGE_STORAGE.into(),
        ..Default::default()
    };
    let report = search(&criteria);
    assert!(report.matches.is_empty());
    assert!(report.issues.is_empty(), "{:?}", report.issues);

    criteria.search_sop_class_uid = uids::CT_IMAGE_STORAGE.into();
    assert_eq!(search(&criteria).issues.len(), 1);
}

#[test]
fn sop_prefilter_uses_dataset_uid_and_preserves_missing_uid_behavior() {
    let directory = tempfile::tempdir().unwrap();
    let mut object = sample_object("Test")
        .with_meta(FileMetaTableBuilder::new().transfer_syntax(uids::EXPLICIT_VR_LITTLE_ENDIAN))
        .unwrap();
    object.put(DataElement::new(
        tags::SOP_CLASS_UID,
        VR::UI,
        uids::MR_IMAGE_STORAGE,
    ));
    object
        .write_to_file(directory.path().join("different.dcm"))
        .unwrap();
    let without_preamble = std::fs::read(directory.path().join("different.dcm")).unwrap();
    std::fs::write(
        directory.path().join("without-preamble.dcm"),
        &without_preamble[128..],
    )
    .unwrap();
    object.remove_element(tags::SOP_CLASS_UID);
    let missing_path = directory.path().join("missing.dcm");
    object.write_to_file(&missing_path).unwrap();
    let missing = std::fs::read(&missing_path).unwrap();
    let meta_length = u32::from_le_bytes(missing[140..144].try_into().unwrap()) as usize;
    std::fs::write(
        directory.path().join("missing-raw.dcm"),
        &missing[144 + meta_length..],
    )
    .unwrap();

    let mut criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_sop_class_uid: uids::MR_IMAGE_STORAGE.into(),
        search_tag: Some(tags::PATIENT_NAME),
        ..Default::default()
    };
    let report = search(&criteria);
    assert!(report.issues.is_empty(), "{:?}", report.issues);
    assert_eq!(report.matches.len(), 4);
    assert_eq!(
        report
            .matches
            .iter()
            .filter(|result| result.sop_class_uid.is_none())
            .count(),
        2
    );

    criteria.search_sop_class_uid = uids::CT_IMAGE_STORAGE.into();
    let report = search(&criteria);
    assert!(report.issues.is_empty(), "{:?}", report.issues);
    assert_eq!(report.matches.len(), 2);
    assert!(
        report
            .matches
            .iter()
            .all(|result| result.sop_class_uid.is_none())
    );
}

#[test]
fn sop_prefilter_preserves_file_meta_uid_inference() {
    let directory = tempfile::tempdir().unwrap();
    let mut object = sample_object("Test")
        .with_meta(FileMetaTableBuilder::new().transfer_syntax(uids::EXPLICIT_VR_LITTLE_ENDIAN))
        .unwrap();
    object.update_meta(|meta| {
        meta.media_storage_sop_class_uid.clear();
        meta.media_storage_sop_instance_uid.clear();
    });
    object
        .write_to_file(directory.path().join("missing-meta-uids.dcm"))
        .unwrap();

    for tag in [
        tags::MEDIA_STORAGE_SOP_CLASS_UID,
        tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
    ] {
        let mut criteria = SearchCriteria {
            search_path: directory.path().into(),
            search_tag: Some(tag),
            ..Default::default()
        };
        let unfiltered = search(&criteria);
        assert!(unfiltered.issues.is_empty(), "{:?}", unfiltered.issues);
        assert_eq!(unfiltered.matches.len(), 1);
        criteria.search_sop_class_uid = uids::CT_IMAGE_STORAGE.into();
        let filtered = search(&criteria);
        assert!(filtered.issues.is_empty(), "{:?}", filtered.issues);
        assert_eq!(filtered.matches, unfiltered.matches);
    }
}

#[test]
#[allow(
    deprecated,
    reason = "Verify support for the retired Big Endian transfer syntax"
)]
fn filters_sop_class_and_reads_implicit_and_big_endian_files() {
    let directory = tempfile::tempdir().unwrap();
    for (index, syntax) in [
        uids::IMPLICIT_VR_LITTLE_ENDIAN,
        uids::EXPLICIT_VR_BIG_ENDIAN,
        uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN,
    ]
    .into_iter()
    .enumerate()
    {
        write_object(
            &directory.path().join(format!("{index}.dcm")),
            sample_object("Syntax"),
            syntax,
        );
    }
    let mut criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_tag: Some(tags::PATIENT_NAME),
        ..Default::default()
    };
    let mut unfiltered = search(&criteria);
    assert!(unfiltered.issues.is_empty(), "{:?}", unfiltered.issues);
    criteria.search_sop_class_uid = uids::CT_IMAGE_STORAGE.into();
    let mut report = search(&criteria);
    assert!(report.issues.is_empty(), "{:?}", report.issues);
    assert_eq!(report.matches.len(), 3);
    unfiltered
        .matches
        .sort_by(|a, b| a.full_filename.cmp(&b.full_filename));
    report
        .matches
        .sort_by(|a, b| a.full_filename.cmp(&b.full_filename));
    assert_eq!(report.matches, unfiltered.matches);
    criteria.search_sop_class_uid = uids::MR_IMAGE_STORAGE.into();
    let report = search(&criteria);
    assert!(report.matches.is_empty());
    assert!(report.issues.is_empty(), "{:?}", report.issues);
}
