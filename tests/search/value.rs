use super::common::write_object;
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_grep_core::{SearchCriteria, SearchService, reinterpret_value};
use dicom_object::InMemDicomObject;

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
