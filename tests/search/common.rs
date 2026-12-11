use dicom_core::{DataElement, PrimitiveValue, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_grep_core::{CancellationToken, SearchCriteria, SearchService};
use dicom_object::{FileMetaTableBuilder, InMemDicomObject};
use std::path::Path;

pub(super) fn write_dicom(path: &Path, patient: &str) {
    write_object(
        path,
        sample_object(patient),
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
    );
}

pub(super) fn sample_object(patient: &str) -> InMemDicomObject {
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

pub(super) fn write_object(path: &Path, object: InMemDicomObject, transfer_syntax: &str) {
    object
        .with_meta(FileMetaTableBuilder::new().transfer_syntax(transfer_syntax))
        .unwrap()
        .write_to_file(path)
        .unwrap();
}

pub(super) fn search(criteria: &SearchCriteria) -> dicom_grep_core::SearchReport {
    SearchService::default()
        .search(criteria, &CancellationToken::default())
        .unwrap()
}
