use super::{ResultDicomFile, SearchError, dataset::search_dataset};
use crate::{SearchCriteria, criteria::ValueMatcher};
use dicom_core::VR;
use dicom_dictionary_std::uids;
use dicom_object::{DicomCollectorOptions, InMemDicomObject};
use std::{
    fs::File,
    io::{BufReader, Read, Seek},
    path::Path,
};

#[allow(deprecated)] // Explicit VR Big Endian is retired but still encountered in data sets.
pub(super) fn search_file(
    filename: &Path,
    criteria: &SearchCriteria,
    matcher: &ValueMatcher,
    is_summary: bool,
) -> Result<Option<ResultDicomFile>, SearchError> {
    let mut reader = BufReader::new(File::open(filename)?);
    let mut header = Vec::with_capacity(132);
    reader.by_ref().take(132).read_to_end(&mut header)?;
    reader.rewind()?;
    let has_file_meta =
        header.starts_with(b"DICM") || (header.len() >= 132 && &header[128..132] == b"DICM");
    if has_file_meta || header.len() < 8 {
        let object = dicom_object::from_reader(reader)?;
        return search_dataset(
            filename,
            criteria,
            matcher,
            &object,
            Some(object.meta()),
            is_summary,
        );
    }

    let explicit = VR::from_binary([header[4], header[5]]).is_some();
    let big_endian = explicit && header[0] == 0 && header[1] != 0;
    let transfer_syntax = match (explicit, big_endian) {
        (false, _) => uids::IMPLICIT_VR_LITTLE_ENDIAN,
        (true, false) => uids::EXPLICIT_VR_LITTLE_ENDIAN,
        (true, true) => uids::EXPLICIT_VR_BIG_ENDIAN,
    };
    let mut collector = DicomCollectorOptions::new()
        .expected_ts(transfer_syntax)
        .from_reader(reader);
    let mut object = InMemDicomObject::new_empty();
    collector.read_dataset_to_end(&mut object)?;
    search_dataset(filename, criteria, matcher, &object, None, is_summary)
}
