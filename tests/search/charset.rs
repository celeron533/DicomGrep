use super::common::{sample_object, search, write_object};
use dicom_core::{DataElement, Length, VR, value::Value};
use dicom_dictionary_std::{tags, uids};
use dicom_grep_core::{CancellationToken, SearchCriteria, SearchProgressEvent, SearchService};
use dicom_object::InMemDicomObject;
use std::sync::Mutex;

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
    let filtered_criteria = SearchCriteria {
        search_sop_class_uid: uids::CT_IMAGE_STORAGE.into(),
        ..all_text_criteria.clone()
    };
    let filtered = search(&filtered_criteria);
    assert!(filtered.issues.is_empty(), "{:?}", filtered.issues);
    assert_eq!(filtered.matches, report.matches);
    let observed = Mutex::new(None);
    let summary = SearchService::default()
        .search_streaming_with_options(
            &filtered_criteria,
            &CancellationToken::default(),
            true,
            |event| {
                if let SearchProgressEvent::FileCompleted {
                    result: Some(result),
                    ..
                } = event
                {
                    *observed.lock().unwrap() =
                        Some((result.patient_name.clone(), result.match_count));
                }
            },
        )
        .unwrap();
    assert!(summary.issues.is_empty());
    assert_eq!(summary.match_file_count, 1);
    assert_eq!(
        observed.into_inner().unwrap(),
        Some(("Hong^Gildong=洪^吉洞=홍^길동".into(), 3))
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
        let filtered_criteria = SearchCriteria {
            search_sop_class_uid: uids::CT_IMAGE_STORAGE.into(),
            ..criteria
        };
        assert_eq!(
            SearchService::inspect_file(&filtered_criteria, &path).unwrap(),
            Some(result),
            "{file_name}"
        );
    }
}
