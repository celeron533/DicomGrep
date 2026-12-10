use super::common::{sample_object, search, write_object};
use dicom_core::{DataElement, Length, VR, value::Value};
use dicom_dictionary_std::{tags, uids};
use dicom_grep_core::{CancellationToken, SearchCriteria, SearchService};
use dicom_object::InMemDicomObject;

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
        search_sop_class_uid: uids::CT_IMAGE_STORAGE.into(),
        search_tag: Some(tags::PATIENT_NAME),
        ..Default::default()
    };
    let report = search(&criteria);
    assert!(report.issues.is_empty(), "{:?}", report.issues);
    assert_eq!(report.matches.len(), 3);
    criteria.search_sop_class_uid = uids::MR_IMAGE_STORAGE.into();
    assert!(search(&criteria).matches.is_empty());
}
