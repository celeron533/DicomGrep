use dicom_core::{DataElement, Length, PrimitiveValue, Tag, VR, value::Value};
use dicom_dictionary_std::{tags, uids};
use dicom_grep_core::{
    CancellationToken, CompleteReason, MatchPattern, PrivateTag, SearchCriteria, SearchEvent,
    SearchProgressEvent, SearchService, reinterpret_value,
};
use dicom_object::{FileMetaTableBuilder, InMemDicomObject};
use std::{
    path::Path,
    sync::{Condvar, Mutex},
    time::Duration,
};

fn write_dicom(path: &Path, patient: &str) {
    write_object(
        path,
        sample_object(patient),
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
    );
}

fn sample_object(patient: &str) -> InMemDicomObject {
    InMemDicomObject::from_element_iter([
        DataElement::new(tags::SOP_CLASS_UID, VR::UI, uids::CT_IMAGE_STORAGE),
        DataElement::new(
            tags::SOP_INSTANCE_UID,
            VR::UI,
            "1.2.826.0.1.3680043.10.543.1",
        ),
        DataElement::new(tags::PATIENT_NAME, VR::PN, patient),
        DataElement::new(tags::MODALITY, VR::CS, "CT"),
        DataElement::new(
            tags::PIXEL_DATA,
            VR::OB,
            PrimitiveValue::from(vec![1_u8, 2]),
        ),
    ])
}

fn write_object(path: &Path, object: InMemDicomObject, transfer_syntax: &str) {
    object
        .with_meta(FileMetaTableBuilder::new().transfer_syntax(transfer_syntax))
        .unwrap()
        .write_to_file(path)
        .unwrap();
}

fn search(criteria: &SearchCriteria) -> dicom_grep_core::SearchReport {
    SearchService::default()
        .search(criteria, &CancellationToken::default())
        .unwrap()
}

#[test]
fn reinterpret_value_decodes_standard_vr_values() {
    assert_eq!(
        reinterpret_value(&42_u16.to_ne_bytes(), "US").unwrap(),
        "42"
    );
    assert_eq!(
        reinterpret_value(&(-7_i16).to_ne_bytes(), "SS").unwrap(),
        "-7"
    );
    assert_eq!(
        reinterpret_value(&12.5_f32.to_ne_bytes(), "FL").unwrap(),
        "12.5"
    );
    let tag_bytes = [0x10_u16.to_ne_bytes(), 0x1000_u16.to_ne_bytes()].concat();
    assert_eq!(reinterpret_value(&tag_bytes, "AT").unwrap(), "(0010,1000)");
    assert_eq!(
        reinterpret_value(b"Alpha\\Beta ", "LO").unwrap(),
        "Alpha\\Beta"
    );
}

#[test]
fn reinterpret_value_reports_invalid_or_non_primitive_values() {
    assert!(
        reinterpret_value(&[1], "US")
            .unwrap_err()
            .contains("multiple of 2")
    );
    assert!(
        reinterpret_value(&[1, 2], "ZZ")
            .unwrap_err()
            .contains("Invalid")
    );
    assert!(
        reinterpret_value(&[1, 2], "SQ")
            .unwrap_err()
            .contains("Sequence")
    );
    assert!(
        reinterpret_value(&[], "US")
            .unwrap_err()
            .contains("no primitive")
    );
    assert!(
        reinterpret_value(&[0xFF], "LO")
            .unwrap_err()
            .contains("invalid UTF-8")
    );
}

#[test]
#[allow(deprecated)]
fn inspection_preserves_the_file_vr_for_unknown_dictionary_tags() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("unknown-tag.dcm");
    let tag = Tag(0x0011, 0x1001);
    let object = InMemDicomObject::from_element_iter([
        DataElement::new(tags::SOP_CLASS_UID, VR::UI, uids::CT_IMAGE_STORAGE),
        DataElement::new(
            tags::SOP_INSTANCE_UID,
            VR::UI,
            "1.2.826.0.1.3680043.10.543.1",
        ),
        DataElement::new(tags::PATIENT_NAME, VR::PN, "Smith^John"),
        DataElement::new(tag, VR::US, PrimitiveValue::U16(vec![42].into())),
    ]);
    write_object(&path, object, uids::EXPLICIT_VR_BIG_ENDIAN);

    let criteria = SearchCriteria {
        search_tag: Some(tag),
        ..Default::default()
    };
    let result = SearchService::inspect_file(&criteria, &path)
        .unwrap()
        .unwrap();
    assert_eq!(result.items.len(), 1);
    assert_eq!(result.items[0].detected_vr, VR::US);
    assert_eq!(result.items[0].buffer, 42_u16.to_ne_bytes());
    assert_eq!(
        reinterpret_value(&result.items[0].buffer, "US").unwrap(),
        "42"
    );
}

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
fn searches_file_meta_information() {
    let directory = tempfile::tempdir().unwrap();
    write_dicom(&directory.path().join("image.dcm"), "Meta");
    let criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_tag: Some(tags::TRANSFER_SYNTAX_UID),
        search_text: uids::EXPLICIT_VR_LITTLE_ENDIAN.into(),
        whole_word: true,
        ..Default::default()
    };
    let report = search(&criteria);
    assert_eq!(report.matches.len(), 1);
    assert_eq!(report.matches[0].items.len(), 1);
    assert_eq!(report.matches[0].items[0].tag, tags::TRANSFER_SYNTAX_UID);
}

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
fn searches_nested_sequences_even_when_parent_tag_does_not_match() {
    let directory = tempfile::tempdir().unwrap();
    let inner = InMemDicomObject::from_element_iter([DataElement::new(
        tags::PATIENT_ID,
        VR::LO,
        "NESTED-123",
    )]);
    let middle = InMemDicomObject::from_element_iter([DataElement::new(
        tags::REFERENCED_SERIES_SEQUENCE,
        VR::SQ,
        Value::new_sequence(vec![inner], Length::UNDEFINED),
    )]);
    let mut object = sample_object("Sequence");
    object.put(DataElement::new(
        tags::REFERENCED_STUDY_SEQUENCE,
        VR::SQ,
        Value::new_sequence(vec![middle], Length::UNDEFINED),
    ));
    write_object(
        &directory.path().join("sequence.dcm"),
        object,
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
    );
    let mut criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_tag: Some(tags::PATIENT_ID),
        search_text: "nested".into(),
        ..Default::default()
    };
    let report = search(&criteria);
    assert_eq!(report.matches.len(), 1);
    assert_eq!(report.matches[0].items[0].value_string, "NESTED-123");

    criteria.search_tag = Some(tags::REFERENCED_STUDY_SEQUENCE);
    criteria.search_text.clear();
    let report = search(&criteria);
    assert_eq!(report.matches[0].items.len(), 1);
    assert_eq!(report.matches[0].items[0].value_string, "Count = 1");
    assert!(report.matches[0].items[0].buffer.is_empty());
    criteria.search_text = "Count".into();
    assert!(search(&criteria).matches.is_empty());
}

#[test]
fn private_creator_selectors_follow_each_dataset_and_block() {
    let dir = tempfile::tempdir().unwrap();
    for (name, syntax) in [
        ("explicit.dcm", uids::EXPLICIT_VR_LITTLE_ENDIAN),
        ("implicit.dcm", uids::IMPLICIT_VR_LITTLE_ENDIAN),
    ] {
        let nested = InMemDicomObject::from_element_iter([
            DataElement::new(Tag(0x0011, 0x0012), VR::LO, "ACME"),
            DataElement::new(Tag(0x0011, 0x1201), VR::LO, "nested"),
        ]);
        let orphan = InMemDicomObject::from_element_iter([DataElement::new(
            Tag(0x0011, 0x1001),
            VR::LO,
            "orphan",
        )]);
        let mut object = sample_object("Private");
        object.put(DataElement::new(Tag(0x0011, 0x0010), VR::LO, "ACME"));
        object.put(DataElement::new(Tag(0x0011, 0x0011), VR::LO, "OTHER"));
        object.put(DataElement::new(Tag(0x0011, 0x1001), VR::LO, "root"));
        object.put(DataElement::new(Tag(0x0011, 0x1101), VR::LO, "different"));
        object.put(DataElement::new(
            tags::REFERENCED_STUDY_SEQUENCE,
            VR::SQ,
            Value::new_sequence(vec![nested, orphan], Length::UNDEFINED),
        ));
        write_object(&dir.path().join(name), object, syntax);
    }
    let mut criteria = SearchCriteria {
        search_path: dir.path().into(),
        private_tag: Some(PrivateTag::parse("(0011,xx01)", "ACME").unwrap()),
        ..Default::default()
    };
    let report = search(&criteria);
    assert!(report.issues.is_empty(), "{:?}", report.issues);
    assert_eq!(report.matches.len(), 2);
    for file in &report.matches {
        assert_eq!(file.items.len(), 2, "{:?}", file.items);
        assert!(
            file.items
                .iter()
                .all(|item| item.private_creator.as_deref() == Some("ACME"))
        );
        assert!(
            file.items
                .iter()
                .any(|item| item.tag == Tag(0x0011, 0x1001))
        );
        assert!(
            file.items
                .iter()
                .any(|item| item.tag == Tag(0x0011, 0x1201))
        );
    }
    criteria.private_tag = Some(PrivateTag::parse("(0011,xx01)", "OTHER").unwrap());
    let report = search(&criteria);
    assert!(
        report
            .matches
            .iter()
            .all(|file| file.items.len() == 1 && file.items[0].tag == Tag(0x0011, 0x1101))
    );
    criteria.private_tag = None;
    criteria.search_tag = Some(Tag(0x0011, 0x1001));
    let report = search(&criteria);
    assert!(report.matches.iter().all(|file| file.items.len() == 2));
}

#[test]
fn empty_sequence_matches_tag_presence_but_empty_primitive_does_not() {
    let directory = tempfile::tempdir().unwrap();
    let mut object = sample_object("Empty");
    object.put(DataElement::new(
        tags::REFERENCED_STUDY_SEQUENCE,
        VR::SQ,
        Value::new_sequence(Vec::<InMemDicomObject>::new(), Length::UNDEFINED),
    ));
    object.put(DataElement::new(
        tags::PATIENT_ID,
        VR::LO,
        PrimitiveValue::Empty,
    ));
    write_object(
        &directory.path().join("empty.dcm"),
        object,
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
    );
    let mut criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_tag: Some(tags::REFERENCED_STUDY_SEQUENCE),
        ..Default::default()
    };
    assert_eq!(
        search(&criteria).matches[0].items[0].value_string,
        "Count = 0"
    );
    criteria.search_tag = Some(tags::PATIENT_ID);
    assert!(search(&criteria).matches.is_empty());
}

#[test]
fn skips_binary_vrs_and_guesses_unknown_values_as_ascii() {
    let directory = tempfile::tempdir().unwrap();
    let mut object = sample_object("Binary");
    for (tag, vr) in [
        (Tag(0x0011, 0x1010), VR::OB),
        (Tag(0x0011, 0x1011), VR::OW),
        (Tag(0x0011, 0x1012), VR::OF),
        (Tag(0x0011, 0x1013), VR::UN),
    ] {
        object.put(DataElement::new(
            tag,
            vr,
            PrimitiveValue::from(b"secret12".to_vec()),
        ));
    }
    write_object(
        &directory.path().join("binary.dcm"),
        object,
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
    );
    let criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_text: "secret".into(),
        ..Default::default()
    };
    let report = search(&criteria);
    assert_eq!(report.matches.len(), 1);
    assert_eq!(report.matches[0].items.len(), 1);
    assert_eq!(report.matches[0].items[0].tag, Tag(0x0011, 0x1013));
    assert_eq!(report.matches[0].items[0].buffer, b"secret12");
}

#[test]
fn handles_multiple_values_numeric_values_and_utf8() {
    let directory = tempfile::tempdir().unwrap();
    let mut object = sample_object("\u{5f20}^\u{4e09}");
    object.put(DataElement::new(
        tags::SPECIFIC_CHARACTER_SET,
        VR::CS,
        "ISO_IR 192",
    ));
    object.put(DataElement::new(
        tags::IMAGE_TYPE,
        VR::CS,
        PrimitiveValue::Strs(vec!["ORIGINAL".into(), "PRIMARY".into()].into()),
    ));
    object.put(DataElement::new(
        tags::ROWS,
        VR::US,
        PrimitiveValue::from(512_u16),
    ));
    write_object(
        &directory.path().join("values.dcm"),
        object,
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
    );
    for (tag, text) in [
        (tags::IMAGE_TYPE, "PRIMARY"),
        (tags::ROWS, "512"),
        (tags::PATIENT_NAME, "\u{5f20}^\u{4e09}"),
    ] {
        let criteria = SearchCriteria {
            search_path: directory.path().into(),
            search_tag: Some(tag),
            search_text: text.into(),
            whole_word: true,
            ..Default::default()
        };
        let report = search(&criteria);
        assert_eq!(report.matches.len(), 1, "{tag}");
        assert_eq!(report.matches[0].items.len(), 1);
    }
}

#[test]
fn decodes_leading_empty_character_set_for_all_dataset_text_values() {
    let directory = tempfile::tempdir().unwrap();
    let patient_name_bytes = b"Hong^Gildong=\x1b$)C\xfb\xf3^\x1b$)C\xd1\xce\xd4\xd7=\x1b$)C\xc8\xab^\x1b$)C\xb1\xe6\xb5\xbf";
    let patient_name = patient_name_bytes
        .iter()
        .copied()
        .map(char::from)
        .collect::<String>();
    let patient_id_bytes = b"\x1b$)C\xc8\xab\xb1\xe6\xb5\xbf\x1b(B";
    let patient_id = patient_id_bytes
        .iter()
        .copied()
        .map(char::from)
        .collect::<String>();
    let mut object = sample_object(&patient_name);
    object.put(DataElement::new(
        tags::SPECIFIC_CHARACTER_SET,
        VR::CS,
        r"\ISO 2022 IR 149",
    ));
    object.put(DataElement::new(tags::PATIENT_ID, VR::LO, patient_id));
    let nested_comments_bytes = b"\x1b$)C\xc8\xab";
    let nested_comments = nested_comments_bytes
        .iter()
        .copied()
        .map(char::from)
        .collect::<String>();
    let nested = InMemDicomObject::from_element_iter([DataElement::new(
        tags::PATIENT_COMMENTS,
        VR::LT,
        nested_comments,
    )]);
    object.put(DataElement::new(
        tags::REFERENCED_STUDY_SEQUENCE,
        VR::SQ,
        Value::new_sequence(vec![nested], Length::UNDEFINED),
    ));
    write_object(
        &directory.path().join("korean.dcm"),
        object,
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
    );

    let criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_tag: Some(tags::PATIENT_NAME),
        search_text: "홍^길동".into(),
        ..Default::default()
    };
    let report = search(&criteria);
    assert_eq!(report.matches.len(), 1);
    assert_eq!(
        report.matches[0].patient_name,
        "Hong^Gildong=洪^吉洞=홍^길동"
    );
    assert_eq!(
        report.matches[0].items[0].value_string,
        "Hong^Gildong=洪^吉洞=홍^길동"
    );
    assert_eq!(
        report.matches[0].items[0].buffer,
        "Hong^Gildong=洪^吉洞=홍^길동".as_bytes()
    );

    let all_text_criteria = SearchCriteria {
        search_path: directory.path().into(),
        search_text: "홍".into(),
        ..Default::default()
    };
    let report = search(&all_text_criteria);
    assert_eq!(report.matches.len(), 1);
    assert_eq!(report.matches[0].items.len(), 3);
    assert!(
        report.matches[0]
            .items
            .iter()
            .any(|item| item.tag == tags::PATIENT_ID && item.value_string == "홍길동")
    );
    assert!(
        report.matches[0]
            .items
            .iter()
            .any(|item| { item.tag == tags::PATIENT_COMMENTS && item.value_string == "홍" })
    );

    for (file_name, declaration, encoded_name, expected) in [
        ("utf8.dcm", r"\ISO_IR 192", &b"Jos\xc3\xa9"[..], "José"),
        ("gb18030.dcm", r"\GB18030", &b"\xd6\xd0\xce\xc4"[..], "中文"),
        (
            "multiple.dcm",
            r"\ISO 2022 IR 100\ISO 2022 IR 149",
            &b"Jos\x1b-A\xe9\x1b$)C\xc8\xab"[..],
            "José홍",
        ),
        (
            "japanese.dcm",
            r"\ISO 2022 IR 87",
            &b"\x1b$B\x46\x7c\x4b\x5c\x1b(B"[..],
            "日本",
        ),
    ] {
        let path = directory.path().join(file_name);
        let patient_name = encoded_name
            .iter()
            .copied()
            .map(char::from)
            .collect::<String>();
        let mut object = sample_object(&patient_name);
        object.put(DataElement::new(
            tags::SPECIFIC_CHARACTER_SET,
            VR::CS,
            declaration,
        ));
        write_object(&path, object, uids::EXPLICIT_VR_LITTLE_ENDIAN);

        let criteria = SearchCriteria {
            search_tag: Some(tags::PATIENT_NAME),
            search_text: expected.into(),
            ..Default::default()
        };
        let result = SearchService::inspect_file(&criteria, &path)
            .unwrap()
            .unwrap_or_else(|| panic!("{file_name} did not match"));
        assert_eq!(result.patient_name, expected, "{file_name}");
        assert_eq!(result.items[0].value_string, expected, "{file_name}");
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

mod cli {
    use super::*;
    use std::process::{Command, Output};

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
        let output = Command::new(&executable)
            .arg("--dir")
            .arg(directory.path())
            .args([
                "--tag",
                "(0011,xx01)",
                "--private-creator",
                "ACME",
                "--value",
                "SEARCH-ME",
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output);
        assert!(stdout(&output).contains("match.dcm"));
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
        ] {
            assert!(stdout(&output).contains(option), "missing {option}");
        }
        let output = command().arg("--version").output().unwrap();
        assert!(output.status.success());
        assert!(stdout(&output).contains(env!("CARGO_PKG_VERSION")));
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
}
