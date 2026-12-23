use std::io::{self, Read, Write};

use flate2::{Compression, read::GzDecoder, write::GzEncoder};

const MAGIC: &[u8] = b"MTCMP1\0";

pub(super) fn encode(left: &str, right: &str) -> io::Result<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
    write_text(&mut encoder, left)?;
    write_text(&mut encoder, right)?;

    let mut bundle = MAGIC.to_vec();
    bundle.extend(encoder.finish()?);
    Ok(bundle)
}

pub(super) fn decode(bytes: &[u8]) -> io::Result<(String, String)> {
    let Some(compressed) = bytes.strip_prefix(MAGIC) else {
        return Err(invalid_bundle());
    };

    let mut decoder = GzDecoder::new(compressed);
    let mut payload = Vec::new();
    decoder.read_to_end(&mut payload)?;

    let mut cursor = 0;
    let left = read_text(&payload, &mut cursor)?;
    let right = read_text(&payload, &mut cursor)?;
    if cursor != payload.len() {
        return Err(invalid_bundle());
    }

    Ok((left.to_owned(), right.to_owned()))
}

fn write_text(writer: &mut impl Write, text: &str) -> io::Result<()> {
    let length = u64::try_from(text.len()).map_err(|_| invalid_bundle())?;
    writer.write_all(&length.to_le_bytes())?;
    writer.write_all(text.as_bytes())
}

fn read_text<'a>(payload: &'a [u8], cursor: &mut usize) -> io::Result<&'a str> {
    let length_bytes = payload
        .get(*cursor..cursor.checked_add(8).ok_or_else(invalid_bundle)?)
        .ok_or_else(invalid_bundle)?;
    *cursor += 8;

    let length = usize::try_from(u64::from_le_bytes(
        length_bytes.try_into().map_err(|_| invalid_bundle())?,
    ))
    .map_err(|_| invalid_bundle())?;
    let end = cursor.checked_add(length).ok_or_else(invalid_bundle)?;
    let text_bytes = payload.get(*cursor..end).ok_or_else(invalid_bundle)?;
    *cursor = end;
    std::str::from_utf8(text_bytes).map_err(|_| invalid_bundle())
}

fn invalid_bundle() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid comparison bundle")
}
