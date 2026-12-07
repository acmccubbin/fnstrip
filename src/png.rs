//! A minimal PNG writer for `fnstrip --preview`: 8-bit RGB, no compression (deflate's
//! "stored" blocks), so the crate stays std-only. A 2170x196 preview is about 1.3 MB.

use std::io::{self, Write};

/// Writes `rgb` (`width` * `height` pixels, 3 bytes each, rows top to bottom) as a PNG.
///
/// # Errors
///
/// Fails if writing fails, or if `rgb` isn't `width` * `height` * 3 bytes.
pub fn write_rgb(out: &mut impl Write, width: u32, height: u32, rgb: &[u8]) -> io::Result<()> {
    let row = width as usize * 3;
    if rgb.len() != row * height as usize || width == 0 || height == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "bad image size",
        ));
    }
    out.write_all(b"\x89PNG\r\n\x1a\n")?;

    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    // 8 bits per channel, RGB, deflate, adaptive filtering, no interlace.
    header.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(out, *b"IHDR", &header)?;

    // Each row starts with its filter type (0: none).
    let mut raw = Vec::with_capacity((row + 1) * height as usize);
    for line in rgb.chunks_exact(row) {
        raw.push(0);
        raw.extend_from_slice(line);
    }
    chunk(out, *b"IDAT", &zlib_stored(&raw))?;
    chunk(out, *b"IEND", &[])
}

fn chunk(out: &mut impl Write, kind: [u8; 4], data: &[u8]) -> io::Result<()> {
    let length = u32::try_from(data.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "image too large"))?;
    out.write_all(&length.to_be_bytes())?;
    out.write_all(&kind)?;
    out.write_all(data)?;
    let crc = crc32(crc32(!0, &kind), data);
    out.write_all(&(!crc).to_be_bytes())
}

/// A zlib stream of uncompressed deflate blocks (at most 65535 bytes each).
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 65_535 * 5 + 11);
    out.extend_from_slice(&[0x78, 0x01]);
    let mut blocks = data.chunks(65_535).peekable();
    if blocks.peek().is_none() {
        out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    while let Some(block) = blocks.next() {
        let last = u8::from(blocks.peek().is_none());
        // Fits: chunks are at most 65535 bytes.
        let length = u16::try_from(block.len()).unwrap_or(u16::MAX);
        out.push(last);
        out.extend_from_slice(&length.to_le_bytes());
        out.extend_from_slice(&(!length).to_le_bytes());
        out.extend_from_slice(block);
    }
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

/// CRC-32 (PNG's), continuing from `crc` (start with `!0`, finish with `!`).
fn crc32(mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1_u32, 0_u32);
    for chunk in data.chunks(5_552) {
        for &byte in chunk {
            a += u32::from(byte);
            b += a;
        }
        a %= 65_521;
        b %= 65_521;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_match_known_values() {
        assert_eq!(!crc32(!0, b"123456789"), 0xcbf4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
    }

    #[test]
    fn writes_a_well_formed_png() {
        let rgb = vec![200_u8; 70_000 * 3];
        let mut png = Vec::new();
        write_rgb(&mut png, 700, 100, &rgb).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR"));
        assert!(png.ends_with(b"IEND\xae\x42\x60\x82"));
        // Rows with their filter bytes, the zlib header and checksum, and block headers.
        let raw = 100 * (700 * 3 + 1);
        assert!(png.len() > raw + 6 && png.len() < raw + 200);
    }

    #[test]
    fn rejects_a_wrong_size() {
        assert!(write_rgb(&mut Vec::new(), 10, 10, &[0; 299]).is_err());
    }
}
