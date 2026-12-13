//! The RIFF walking that `dls.rs` and `sf2.rs` both need: a chunk list, the two ways to find one
//! inside a list, and the little-endian reads. Kept here rather than duplicated because the two
//! readers must agree about padding — a chunk whose body is an odd length is followed by a byte that
//! is *not* counted in its size, and getting that wrong makes the next id start one byte early and
//! the whole list come back as an unknown chunk.

/// Walk one RIFF level, handing every chunk to `each` as (id, body).
pub(crate) fn walk<'a>(
    mut data: &'a [u8],
    mut each: impl FnMut(&'a [u8; 4], &'a [u8]) -> Result<(), String>,
) -> Result<(), String> {
    while data.len() >= 8 {
        let id: &[u8; 4] = data[..4].try_into().expect("four bytes");
        let length = u32::from_le_bytes(data[4..8].try_into().expect("four bytes")) as usize;
        let body = data
            .get(8..8 + length)
            .ok_or_else(|| format!("chunk {:?} claims {length} bytes and the file ends first", id))?;
        each(id, body)?;
        let advance = 8 + length + (length & 1);
        data = match data.get(advance..) {
            Some(rest) => rest,
            None => &[],
        };
    }
    Ok(())
}

/// The body of a `LIST` of `kind` at this level, if there is one.
pub(crate) fn find_list<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    let mut found = None;
    let _ = walk(data, |id, body| {
        if id == b"LIST" && body.get(..4) == Some(&kind[..]) {
            found = body.get(4..);
        }
        Ok(())
    });
    found
}

/// The body of the first chunk with this id at this level.
pub(crate) fn find_chunk<'a>(data: &'a [u8], id: &[u8; 4]) -> Option<&'a [u8]> {
    let mut found = None;
    let _ = walk(data, |chunk_id, body| {
        if chunk_id == id && found.is_none() {
            found = Some(body);
        }
        Ok(())
    });
    found
}

pub(crate) fn u16_at(bytes: &[u8], at: usize) -> Result<u16, String> {
    bytes
        .get(at..at + 2)
        .map(|slice| u16::from_le_bytes(slice.try_into().expect("two bytes")))
        .ok_or_else(|| format!("a {}-byte chunk is too short for the field at {at}", bytes.len()))
}

pub(crate) fn i16_at(bytes: &[u8], at: usize) -> Result<i16, String> {
    Ok(u16_at(bytes, at)? as i16)
}

pub(crate) fn u32_at(bytes: &[u8], at: usize) -> Result<u32, String> {
    bytes
        .get(at..at + 4)
        .map(|slice| u32::from_le_bytes(slice.try_into().expect("four bytes")))
        .ok_or_else(|| format!("a {}-byte chunk is too short for the field at {at}", bytes.len()))
}
