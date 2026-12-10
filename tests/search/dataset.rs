use super::common::{sample_object, search, write_dicom, write_object};
use dicom_core::{DataElement, Length, PrimitiveValue, Tag, VR, value::Value};
use dicom_dictionary_std::{tags, uids};
use dicom_grep_core::{PrivateTag, SearchCriteria};
use dicom_object::InMemDicomObject;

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
