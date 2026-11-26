//! Unpacks WOFF web fonts, the older kind, into plain sfnt data.

use crate::inflate;

/// Largest table that will be unpacked.
const MAX_TABLE: usize = 1 << 26;

/// Whether `bytes` starts with the WOFF signature.
pub fn is_woff(bytes: &[u8]) -> bool {
    bytes.starts_with(b"wOFF")
}

/// Converts a WOFF file into the equivalent sfnt font file.
///
/// Returns `None` if the data is malformed.
pub fn decode(bytes: &[u8]) -> Option<Vec<u8>> {
    if !is_woff(bytes) {
        return None;
    }
    let long = |at: usize| -> Option<usize> {
        let four: [u8; 4] = bytes.get(at..at + 4)?.try_into().ok()?;
        Some(u32::from_be_bytes(four) as usize)
    };
    let count = usize::from(u16::from_be_bytes([*bytes.get(12)?, *bytes.get(13)?]));
    let mut font = bytes.get(4..8)?.to_vec();
    font.extend((count as u16).to_be_bytes());
    font.extend([0; 6]);
    let mut at = 12 + count * 16;
    let mut body = Vec::new();
    for index in 0..count {
        let entry = 44 + index * 20;
        let (offset, packed, length) = (long(entry + 4)?, long(entry + 8)?, long(entry + 12)?);
        let data = bytes.get(offset..offset.checked_add(packed)?)?;
        let table = match packed < length {
            true if length <= MAX_TABLE => inflate::zlib(data, length)?,
            true => return None,
            false => data.to_vec(),
        };
        if table.len() != length {
            return None;
        }
        font.extend(bytes.get(entry..entry + 4)?);
        font.extend(bytes.get(entry + 16..entry + 20)?);
        font.extend((at as u32).to_be_bytes());
        font.extend((length as u32).to_be_bytes());
        at += length.next_multiple_of(4);
        body.extend(table);
        body.resize(body.len().next_multiple_of(4), 0);
    }
    font.extend(body);
    Some(font)
}
