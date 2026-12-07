use clap::ValueEnum;
use dicom_grep_core::Dictionary;
use std::io::{self, Write};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum LookupType {
    #[value(alias = "0")]
    Dict,
    Private,
    #[value(alias = "1")]
    Uid,
}

pub(crate) fn print(
    kind: LookupType,
    dictionary: &Dictionary,
    output: impl Write,
) -> Result<(), csv::Error> {
    let mut writer = csv::WriterBuilder::new()
        .delimiter(b'|')
        .from_writer(output);
    let mut count = 0;
    if kind == LookupType::Uid {
        let mut reader = csv::Reader::from_reader(include_bytes!("../data/uids.csv").as_slice());
        writer.write_record(reader.headers()?)?;
        for record in reader.records() {
            writer.write_record(&record?)?;
            count += 1;
        }
    } else {
        let entries = if kind == LookupType::Private {
            writer.write_record([
                "PrivateCreator",
                "Tag",
                "Name",
                "Keyword",
                "VR",
                "VM",
                "IsRetired",
            ])?;
            dictionary.private_entries()
        } else {
            writer.write_record(["Tag", "Name", "Keyword", "VR", "VM", "IsRetired"])?;
            dictionary.public_entries()
        };
        for entry in entries {
            let mut record = Vec::new();
            if kind == LookupType::Private {
                record.push(entry.private_creator.unwrap_or_default());
            }
            record.extend([
                entry.tag,
                entry.name,
                entry.keyword,
                entry.vr,
                entry.vm,
                entry.retired.to_string(),
            ]);
            writer.write_record(record)?;
            count += 1;
        }
    }
    writer.flush()?;
    let mut output = writer
        .into_inner()
        .map_err(|error| csv::Error::from(io::Error::other(error.to_string())))?;
    writeln!(
        output,
        "Total {count} {}.",
        if kind != LookupType::Uid {
            "tags"
        } else {
            "UIDs"
        }
    )?;
    Ok(())
}
