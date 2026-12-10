use super::{Backend, lock};
use dicom_core::{DataElement, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::{FileMetaTableBuilder, InMemDicomObject};
use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};

pub(super) fn write_dicom(path: &Path, patient: &str) {
    InMemDicomObject::from_element_iter([
        DataElement::new(tags::SOP_CLASS_UID, VR::UI, uids::CT_IMAGE_STORAGE),
        DataElement::new(tags::SOP_INSTANCE_UID, VR::UI, "1.2.826.0.1.1"),
        DataElement::new(tags::PATIENT_NAME, VR::PN, patient),
    ])
    .with_meta(FileMetaTableBuilder::new().transfer_syntax(uids::EXPLICIT_VR_LITTLE_ENDIAN))
    .unwrap()
    .write_to_file(path)
    .unwrap();
}

pub(super) fn wait_for_search(backend: &Backend) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while lock(&backend.search).unwrap().working {
        assert!(Instant::now() < deadline, "search did not complete");
        thread::sleep(Duration::from_millis(10));
    }
}
