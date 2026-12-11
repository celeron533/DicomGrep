use dicom_core::VR;

pub fn reinterpret_value(bytes: &[u8], vr: &str) -> Result<String, String> {
    use VR::*;

    fn format_chunks<T>(
        bytes: &[u8],
        vr: &str,
        width: usize,
        decode: impl Fn(&[u8]) -> T,
    ) -> Result<String, String>
    where
        T: std::fmt::Display,
    {
        if bytes.len() % width != 0 {
            return Err(format!("{vr} requires a multiple of {width} bytes"));
        }
        Ok(bytes
            .chunks_exact(width)
            .map(decode)
            .map(|value| value.to_string())
            .collect::<Vec<_>>()
            .join("\\"))
    }

    fn hex_bytes(bytes: &[u8]) -> String {
        bytes
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    let vr = vr
        .parse::<VR>()
        .map_err(|_| format!("Invalid DICOM VR: {vr}"))?;
    if bytes.is_empty() {
        return Err("The selected value has no primitive bytes".into());
    }

    match vr {
        AE | AS | CS | DA | DS | DT | IS | LO | LT | PN | SH | ST | TM | UC | UI | UR | UT => {
            std::str::from_utf8(bytes)
                .map(|value| value.trim_end_matches(['\0', ' ']).to_owned())
                .map_err(|error| format!("{vr} contains invalid UTF-8: {error}"))
        }
        AT => {
            if bytes.len() % 4 != 0 {
                return Err("AT requires a multiple of 4 bytes".into());
            }
            Ok(bytes
                .chunks_exact(4)
                .map(|tag| {
                    let group = u16::from_ne_bytes([tag[0], tag[1]]);
                    let element = u16::from_ne_bytes([tag[2], tag[3]]);
                    format!("({group:04X},{element:04X})")
                })
                .collect::<Vec<_>>()
                .join("\\"))
        }
        FL | OF => format_chunks(bytes, vr.to_string(), 4, |part| {
            f32::from_ne_bytes([part[0], part[1], part[2], part[3]])
        }),
        FD | OD => format_chunks(bytes, vr.to_string(), 8, |part| {
            f64::from_ne_bytes([
                part[0], part[1], part[2], part[3], part[4], part[5], part[6], part[7],
            ])
        }),
        SL => format_chunks(bytes, "SL", 4, |part| {
            i32::from_ne_bytes([part[0], part[1], part[2], part[3]])
        }),
        UL | OL => format_chunks(bytes, vr.to_string(), 4, |part| {
            u32::from_ne_bytes([part[0], part[1], part[2], part[3]])
        }),
        SS => format_chunks(bytes, "SS", 2, |part| {
            i16::from_ne_bytes([part[0], part[1]])
        }),
        US => format_chunks(bytes, "US", 2, |part| {
            u16::from_ne_bytes([part[0], part[1]])
        }),
        SV => format_chunks(bytes, "SV", 8, |part| {
            i64::from_ne_bytes([
                part[0], part[1], part[2], part[3], part[4], part[5], part[6], part[7],
            ])
        }),
        UV | OV => format_chunks(bytes, vr.to_string(), 8, |part| {
            u64::from_ne_bytes([
                part[0], part[1], part[2], part[3], part[4], part[5], part[6], part[7],
            ])
        }),
        OW => {
            if bytes.len() % 2 != 0 {
                return Err("OW requires a multiple of 2 bytes".into());
            }
            Ok(bytes
                .chunks_exact(2)
                .map(|part| format!("{:04X}", u16::from_ne_bytes([part[0], part[1]])))
                .collect::<Vec<_>>()
                .join("\\"))
        }
        OB | UN => Ok(hex_bytes(bytes)),
        SQ => Err("Sequence values cannot be reinterpreted as primitive values".into()),
    }
}
