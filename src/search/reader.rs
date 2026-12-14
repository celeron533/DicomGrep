use super::{
    CompiledTagExpression, ResultDicomFile, SearchError,
    dataset::{prefix_sop_class_mismatch, search_dataset, search_dataset_expression},
};
use crate::{SearchCriteria, criteria::ValueMatcher};
use dicom_core::{Tag, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::{DicomCollectorOptions, InMemDicomObject, OpenFileOptions, meta::FileMetaTable};
use std::{
    fs::File,
    io::{BufReader, Read, Seek},
    path::Path,
};

pub(super) fn search_file(
    filename: &Path,
    criteria: &SearchCriteria,
    matcher: &ValueMatcher,
    is_summary: bool,
) -> Result<Option<ResultDicomFile>, SearchError> {
    search_file_impl(filename, criteria, |object, meta| {
        search_dataset(filename, criteria, matcher, object, meta, is_summary)
    })
}

pub(super) fn search_file_expression(
    filename: &Path,
    criteria: &SearchCriteria,
    matcher: &CompiledTagExpression<'_>,
    is_summary: bool,
) -> Result<Option<ResultDicomFile>, SearchError> {
    search_file_impl(filename, criteria, |object, meta| {
        search_dataset_expression(filename, criteria, matcher, object, meta, is_summary)
    })
}

#[allow(deprecated)] // Explicit VR Big Endian is retired but still encountered in data sets.
fn search_file_impl(
    filename: &Path,
    criteria: &SearchCriteria,
    search_dataset: impl Fn(
        &InMemDicomObject,
        Option<&FileMetaTable>,
    ) -> Result<Option<ResultDicomFile>, SearchError>,
) -> Result<Option<ResultDicomFile>, SearchError> {
    let mut reader = BufReader::new(File::open(filename)?);
    let mut header = Vec::with_capacity(132);
    reader.by_ref().take(132).read_to_end(&mut header)?;
    reader.rewind()?;
    let has_file_meta =
        header.starts_with(b"DICM") || (header.len() >= 132 && &header[128..132] == b"DICM");
    let filter_sop_class = !criteria.search_sop_class_uid.trim().is_empty();
    if header.len() < 8 || (has_file_meta && !filter_sop_class) {
        let object = dicom_object::from_reader(reader)?;
        return search_dataset(&object, Some(object.meta()));
    }

    let options = if has_file_meta {
        DicomCollectorOptions::new()
    } else {
        let explicit = VR::from_binary([header[4], header[5]]).is_some();
        let big_endian = explicit && header[0] == 0 && header[1] != 0;
        let transfer_syntax = match (explicit, big_endian) {
            (false, _) => uids::IMPLICIT_VR_LITTLE_ENDIAN,
            (true, false) => uids::EXPLICIT_VR_LITTLE_ENDIAN,
            (true, true) => uids::EXPLICIT_VR_BIG_ENDIAN,
        };
        DicomCollectorOptions::new().expected_ts(transfer_syntax)
    };
    let mut collector = options.from_reader(reader);
    if has_file_meta {
        let transfer_syntax = collector.read_file_meta()?.transfer_syntax();
        if matches!(
            transfer_syntax,
            uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN
                | uids::JPIP_REFERENCED_DEFLATE
                | uids::JPIPHTJ2K_REFERENCED_DEFLATE
        ) {
            // The collector does not apply dataset-level transfer syntax adapters.
            let mut reader = BufReader::new(File::open(filename)?);
            let prefix = OpenFileOptions::new()
                .read_to(tags::SOP_CLASS_UID)
                .from_reader(&mut reader)?;
            if prefix_sop_class_mismatch(&prefix, criteria)? {
                return Ok(None);
            }
            reader.rewind()?;
            let object = dicom_object::from_reader(reader)?;
            return search_dataset(&object, Some(object.meta()));
        }
    }
    let mut object = InMemDicomObject::new_empty();
    if filter_sop_class {
        // The stop tag is exclusive, so use the tag immediately after SOP Class UID.
        collector.read_dataset_up_to(Tag(0x0008, 0x0017), &mut object)?;
        if prefix_sop_class_mismatch(&object, criteria)? {
            return Ok(None);
        }
    }
    collector.read_dataset_to_end(&mut object)?;
    let mut meta = collector.take_file_meta();
    if let Some(meta) = &mut meta {
        for (tag, value) in [
            (tags::SOP_CLASS_UID, &mut meta.media_storage_sop_class_uid),
            (
                tags::SOP_INSTANCE_UID,
                &mut meta.media_storage_sop_instance_uid,
            ),
        ] {
            if value.is_empty()
                && let Ok(element) = object.element(tag)
            {
                *value = element
                    .value()
                    .to_str()
                    .map_err(|error| SearchError::TextDecode(error.to_string()))?
                    .into_owned();
            }
        }
    }
    search_dataset(&object, meta.as_ref())
}
