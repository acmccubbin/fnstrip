//! Pictures for custom buttons (`image`): a PNG file, or an emoji, whose picture comes from the
//! computer's emoji font. A small PNG reader, so the crate stays std-only.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, LazyLock};

use crate::custom::expand_path;

/// The room for a picture on a plate, in native pixels.
const HEIGHT: usize = 40;
const MAX_WIDTH: usize = 120;
/// Larger files and pictures than these aren't meant for a button.
const MAX_FILE: u64 = 8 << 20;
const MAX_SIDE: usize = 4096;

/// A picture scaled for a button: blue, green, red (already multiplied by alpha) and alpha.
#[derive(Debug, Eq, PartialEq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[u8; 4]>,
}

/// The picture that `image` names: a path ending in `.png`, or an emoji.
///
/// # Errors
///
/// Says why there's no picture.
pub fn load(image: &str) -> Result<Arc<Picture>, String> {
    let image = image.trim();
    let png = if is_path(image) {
        let path = expand_path(image);
        read_file(&path).map_err(|error| format!("image {}: {error}", path.display()))?
    } else {
        emoji(image).map_err(|error| format!("image {image}: {error}"))?
    };
    let (width, height, pixels) =
        decode(&png).map_err(|error| format!("image {image}: {error}"))?;
    Ok(Arc::new(scale(width, height, &pixels)))
}

fn is_path(image: &str) -> bool {
    image.is_ascii() || image.contains('/')
}

fn read_file(path: &std::path::Path) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut data = Vec::new();
    file.take(MAX_FILE + 1)
        .read_to_end(&mut data)
        .map_err(|error| error.to_string())?;
    if data.len() as u64 > MAX_FILE {
        return Err("larger than 8 MB".to_owned());
    }
    Ok(data)
}

/// Scales to fit the room, each new pixel the average of the ones it covers.
fn scale(width: usize, height: usize, pixels: &[[u8; 4]]) -> Picture {
    let mut to_height = HEIGHT;
    let mut to_width = (width * HEIGHT).div_ceil(height).max(1);
    if to_width > MAX_WIDTH {
        to_width = MAX_WIDTH;
        to_height = (height * MAX_WIDTH / width).max(1);
    }
    let mut out = Vec::with_capacity(to_width * to_height);
    for y in 0..to_height {
        let top = y * height / to_height;
        let bottom = ((y + 1) * height)
            .div_ceil(to_height)
            .clamp(top + 1, height);
        for x in 0..to_width {
            let left = x * width / to_width;
            let right = ((x + 1) * width).div_ceil(to_width).clamp(left + 1, width);
            let mut sums = [0_u64; 4];
            for row in top..bottom {
                for pixel in &pixels[row * width + left..row * width + right] {
                    let alpha = u64::from(pixel[3]);
                    for (sum, channel) in sums.iter_mut().zip(&pixel[..3]) {
                        *sum += u64::from(*channel) * alpha;
                    }
                    sums[3] += alpha * 255;
                }
            }
            let count = ((bottom - top) * (right - left)) as u64 * 255;
            out.push(sums.map(|sum| u8::try_from((sum + count / 2) / count).unwrap_or(u8::MAX)));
        }
    }
    Picture {
        width: to_width,
        height: to_height,
        pixels: out,
    }
}

// ---- The emoji font ------------------------------------------------------------------------

/// Where the font keeps its pictures (a colour bitmap font, as Noto Color Emoji is).
struct EmojiFont {
    path: PathBuf,
    cmap: Vec<u8>,
    index: Vec<u8>,
    pictures: u64,
}

static FONT: LazyLock<Result<EmojiFont, String>> = LazyLock::new(find_font);

fn find_font() -> Result<EmojiFont, String> {
    let output = Command::new("fc-match")
        .args(["-f", "%{file}", "Noto Color Emoji"])
        .output()
        .map_err(|error| format!("emojis need fontconfig's fc-match: {error}"))?;
    let path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    open_font(path.clone()).ok_or_else(|| {
        format!(
            "emojis need the font Noto Color Emoji, in the version with bitmaps; {} isn't it",
            path.display()
        )
    })
}

fn open_font(path: PathBuf) -> Option<EmojiFont> {
    let mut file = File::open(&path).ok()?;
    let mut header = [0; 12];
    file.read_exact(&mut header).ok()?;
    let mut records = vec![0; usize::from(be16(&header, 4)?) * 16];
    file.read_exact(&mut records).ok()?;
    let table = |tag: &[u8; 4]| {
        let record = records.as_chunks::<16>().0.iter();
        let record = record.clone().find(|record| record.starts_with(tag))?;
        Some((u64::from(be32(record, 8)?), u64::from(be32(record, 12)?)))
    };
    let mut read = |tag| {
        let (offset, length) = table(tag)?;
        read_at(&mut file, offset, length)
    };
    Some(EmojiFont {
        cmap: read(b"cmap")?,
        index: read(b"CBLC")?,
        pictures: table(b"CBDT")?.0,
        path,
    })
}

fn read_at(file: &mut File, offset: u64, length: u64) -> Option<Vec<u8>> {
    if length > MAX_FILE {
        return None;
    }
    let mut data = vec![0; usize::try_from(length).ok()?];
    file.seek(SeekFrom::Start(offset)).ok()?;
    file.read_exact(&mut data).ok()?;
    Some(data)
}

/// The PNG of one emoji.
fn emoji(text: &str) -> Result<Vec<u8>, String> {
    // The variation selector only asks for the colour version.
    let mut chars = text.chars().filter(|char| *char != '\u{fe0f}');
    let (Some(char), None) = (chars.next(), chars.next()) else {
        return Err(
            "only emojis of a single character work (no flags, skin tones or families); for \
             others, use a PNG file"
                .to_owned(),
        );
    };
    let font = FONT.as_ref().map_err(Clone::clone)?;
    font.glyph(u32::from(char))
        .and_then(|glyph| font.png(glyph))
        .ok_or_else(|| "the emoji font doesn't have it".to_owned())
}

impl EmojiFont {
    /// The glyph for `char`, from the character map (format 12: groups of characters).
    fn glyph(&self, char: u32) -> Option<u32> {
        let cmap = &self.cmap;
        let map = (0..usize::from(be16(cmap, 2)?)).find_map(|table| {
            let offset = be32(cmap, 8 + table * 8)? as usize;
            (be16(cmap, offset)? == 12).then_some(offset)
        })?;
        (0..be32(cmap, map + 12)? as usize).find_map(|group| {
            let at = map + 16 + group * 12;
            let (first, last) = (be32(cmap, at)?, be32(cmap, at + 4)?);
            if !(first..=last).contains(&char) {
                return None;
            }
            be32(cmap, at + 8)?.checked_add(char - first)
        })
    }

    /// The PNG of `glyph`, from the font's first (for Noto, only) size.
    fn png(&self, glyph: u32) -> Option<Vec<u8>> {
        let index = &self.index;
        let sizes = be32(index, 8)? as usize;
        (0..be32(index, 16)? as usize).find_map(|entry| {
            let at = sizes + entry * 8;
            let first = u32::from(be16(index, at)?);
            let last = u32::from(be16(index, at + 2)?);
            if !(first..=last).contains(&glyph) {
                return None;
            }
            let table = sizes + be32(index, at + 4)? as usize;
            let nth = (glyph - first) as usize;
            let offset = |nth: usize| match be16(index, table)? {
                1 => be32(index, table + 8 + nth * 4),
                3 => be16(index, table + 8 + nth * 2).map(u32::from),
                _ => None,
            };
            // Its measurements, the PNG's length, and the PNG.
            let measures = match be16(index, table + 2)? {
                17 => 5,
                18 => 8,
                _ => return None,
            };
            let (start, end) = (offset(nth)?, offset(nth + 1)?);
            let at = self.pictures + u64::from(be32(index, table + 4)?) + u64::from(start);
            let mut file = File::open(&self.path).ok()?;
            let data = read_at(&mut file, at, u64::from(end.checked_sub(start)?))?;
            let length = be32(&data, measures)? as usize;
            Some(data.get(measures + 4..)?.get(..length)?.to_vec())
        })
    }
}

fn be16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

// ---- PNG -----------------------------------------------------------------------------------

type Decoded = (usize, usize, Vec<[u8; 4]>);

/// A PNG's size, and its pixels as blue, green, red, alpha.
fn decode(png: &[u8]) -> Result<Decoded, String> {
    let broken = || "a damaged PNG".to_owned();
    let mut rest = png
        .strip_prefix(b"\x89PNG\r\n\x1a\n")
        .ok_or("not a PNG (other kinds, such as SVG and JPEG, don't work)")?;
    let (mut header, mut palette, mut clear, mut packed) = (None, &[][..], &[][..], Vec::new());
    while let Some(length) = be32(rest, 0) {
        let length = length as usize;
        let kind = rest.get(4..8).ok_or_else(broken)?;
        let data = rest.get(8..).and_then(|data| data.get(..length));
        let data = data.ok_or_else(broken)?;
        match kind {
            b"IHDR" => header = Some(data),
            b"PLTE" => palette = data,
            b"tRNS" => clear = data,
            b"IDAT" => packed.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        rest = rest.get(length + 12..).unwrap_or_default();
    }
    let header = header.filter(|header| header.len() == 13);
    let header = header.ok_or_else(broken)?;
    let side = |at| be32(header, at).map_or(0, |side| side as usize);
    let (width, height) = (side(0), side(4));
    if width == 0 || height == 0 {
        return Err(broken());
    }
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(format!("larger than {MAX_SIDE} pixels"));
    }
    let (depth, colour) = (usize::from(header[8]), header[9]);
    let channels = match (colour, depth) {
        (0, 1 | 2 | 4 | 8 | 16) | (3, 1 | 2 | 4 | 8) => 1,
        (2, 8 | 16) => 3,
        (4, 8 | 16) => 2,
        (6, 8 | 16) => 4,
        _ => return Err(broken()),
    };
    if header[12] != 0 {
        return Err("an interlaced PNG; save it without interlacing".to_owned());
    }
    let row = (width * channels * depth).div_ceil(8);
    let mut raw = inflate(packed.get(2..).unwrap_or_default(), (row + 1) * height)
        .filter(|raw| raw.len() == (row + 1) * height)
        .ok_or_else(broken)?;
    unfilter(&mut raw, row, (channels * depth).div_ceil(8)).ok_or_else(broken)?;

    let mut pixels = Vec::with_capacity(width * height);
    for line in raw.chunks_exact(row + 1).map(|line| &line[1..]) {
        // A sample as stored, and as 8 bits.
        let sample = |at: usize| match depth {
            16 => usize::from(line[at * 2]) << 8 | usize::from(line[at * 2 + 1]),
            8 => usize::from(line[at]),
            _ => {
                let shift = 8 - depth - at * depth % 8;
                usize::from(line[at * depth / 8]) >> shift & ((1 << depth) - 1)
            }
        };
        let most = (1 << depth) - 1;
        let byte = |value: usize| u8::try_from(value * 255 / most).unwrap_or(u8::MAX);
        // The one colour that's see-through, in a picture without alpha.
        let is_clear = |at: usize| {
            clear.len() >= channels * 2
                && (0..channels)
                    .all(|c| be16(clear, c * 2).is_some_and(|v| usize::from(v) == sample(at + c)))
        };
        for x in 0..width {
            let at = x * channels;
            let value = |channel: usize| byte(sample(at + channel));
            let opaque = |at: usize| if is_clear(at) { 0 } else { 255 };
            pixels.push(match colour {
                0 => [value(0), value(0), value(0), opaque(at)],
                2 => [value(2), value(1), value(0), opaque(at)],
                4 => [value(0), value(0), value(0), value(1)],
                6 => [value(2), value(1), value(0), value(3)],
                _ => {
                    let entry = sample(at);
                    let rgb = palette.get(entry * 3..entry * 3 + 3).ok_or_else(broken)?;
                    let alpha = clear.get(entry).copied().unwrap_or(255);
                    [rgb[2], rgb[1], rgb[0], alpha]
                }
            });
        }
    }
    Ok((width, height, pixels))
}

/// Undoes each row's filter (its first byte), which stores differences from its neighbours.
fn unfilter(raw: &mut [u8], row: usize, step: usize) -> Option<()> {
    let mut above = vec![0; row];
    for line in raw.chunks_exact_mut(row + 1) {
        let (filter, line) = line.split_first_mut()?;
        for at in 0..row {
            let left = at.checked_sub(step).map_or(0, |at| line[at]);
            let corner = at.checked_sub(step).map_or(0, |at| above[at]);
            let up = above[at];
            let guess = match *filter {
                0 => 0,
                1 => left,
                2 => up,
                3 => left.midpoint(up),
                4 => {
                    let (a, b, c) = (i16::from(left), i16::from(up), i16::from(corner));
                    let near = |value: i16| (a + b - c - value).abs();
                    if near(a) <= near(b) && near(a) <= near(c) {
                        left
                    } else if near(b) <= near(c) {
                        up
                    } else {
                        corner
                    }
                }
                _ => return None,
            };
            line[at] = line[at].wrapping_add(guess);
        }
        above.copy_from_slice(line);
    }
    Some(())
}

/// Reads bits, the lowest of each byte first.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> Option<usize> {
        let byte = *self.data.get(self.at / 8)?;
        let bit = byte >> (self.at % 8) & 1;
        self.at += 1;
        Some(usize::from(bit))
    }

    fn take(&mut self, count: usize) -> Option<usize> {
        (0..count).try_fold(0, |value, place| Some(value | self.bit()? << place))
    }
}

/// A Huffman code: how many codes there are of each length, and their symbols in order.
struct Codes {
    counts: [usize; 16],
    symbols: Vec<usize>,
}

impl Codes {
    fn new(lengths: &[usize]) -> Self {
        let mut counts = [0; 16];
        for length in lengths {
            counts[*length] += 1;
        }
        counts[0] = 0;
        let mut symbols: Vec<usize> = (0..lengths.len()).filter(|at| lengths[*at] > 0).collect();
        symbols.sort_by_key(|at| lengths[*at]);
        Self { counts, symbols }
    }

    fn next(&self, bits: &mut Bits<'_>) -> Option<usize> {
        let (mut code, mut first, mut index) = (0, 0, 0);
        for count in &self.counts[1..] {
            code |= bits.bit()?;
            if code < first + count {
                return self.symbols.get(index + code - first).copied();
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

const LENGTH_BASE: [usize; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [usize; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DISTANCE_BASE: [usize; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
/// The order in which a block gives the lengths of the codes for its code lengths.
const LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// Unpacks deflate data, up to `most` bytes; None if it's damaged or longer.
fn inflate(data: &[u8], most: usize) -> Option<Vec<u8>> {
    let mut bits = Bits { data, at: 0 };
    let mut out = Vec::with_capacity(most);
    loop {
        let last = bits.take(1)? == 1;
        match bits.take(2)? {
            0 => {
                let start = bits.at.div_ceil(8);
                let length = usize::from(u16::from_le_bytes(*data.get(start..)?.first_chunk()?));
                out.extend_from_slice(data.get(start + 4..)?.get(..length)?);
                bits.at = (start + 4 + length) * 8;
            }
            1 => {
                let mut lengths = [8; 288];
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                unpack(
                    &mut bits,
                    &mut out,
                    most,
                    &Codes::new(&lengths),
                    &Codes::new(&[5; 30]),
                )?;
            }
            2 => {
                let (literals, distances) = (bits.take(5)? + 257, bits.take(5)? + 1);
                let mut order = [0; 19];
                for place in &LENGTH_ORDER[..bits.take(4)? + 4] {
                    order[*place] = bits.take(3)?;
                }
                let codes = Codes::new(&order);
                let mut lengths = Vec::new();
                while lengths.len() < literals + distances {
                    let (length, times) = match codes.next(&mut bits)? {
                        16 => (*lengths.last()?, 3 + bits.take(2)?),
                        17 => (0, 3 + bits.take(3)?),
                        18 => (0, 11 + bits.take(7)?),
                        length => (length, 1),
                    };
                    lengths.extend(std::iter::repeat_n(length, times));
                }
                let (first, second) = lengths.split_at(literals);
                unpack(
                    &mut bits,
                    &mut out,
                    most,
                    &Codes::new(first),
                    &Codes::new(second),
                )?;
            }
            _ => return None,
        }
        if out.len() > most {
            return None;
        }
        if last {
            return Some(out);
        }
    }
}

/// One compressed block: bytes as they are, and repeats of earlier ones.
fn unpack(
    bits: &mut Bits<'_>,
    out: &mut Vec<u8>,
    most: usize,
    literals: &Codes,
    distances: &Codes,
) -> Option<()> {
    loop {
        match literals.next(bits)? {
            256 => return Some(()),
            byte @ 0..256 => out.push(u8::try_from(byte).ok()?),
            symbol => {
                let nth = symbol - 257;
                let length = LENGTH_BASE.get(nth)? + bits.take(LENGTH_EXTRA[nth])?;
                let nth = distances.next(bits)?;
                let extra = (nth / 2).saturating_sub(1);
                let distance = DISTANCE_BASE.get(nth)? + bits.take(extra)?;
                let start = out.len().checked_sub(distance)?;
                for at in start..start + length {
                    out.push(out[at]);
                }
            }
        }
        if out.len() > most {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_writer_writes() {
        // Red and blue, 2 x 1, without compression.
        let mut png = Vec::new();
        crate::png::write_rgb(&mut png, 2, 1, &[255, 0, 0, 0, 0, 255]).unwrap();
        let (width, height, pixels) = decode(&png).unwrap();
        assert_eq!((width, height), (2, 1));
        assert_eq!(pixels, [[0, 0, 255, 255], [255, 0, 0, 255]]);
        // Any part of it is an error, not a crash; so is any changed byte.
        for end in 0..png.len() {
            let _ = decode(&png[..end]);
        }
        for at in 0..png.len() {
            let mut damaged = png.clone();
            damaged[at] ^= 0xff;
            let _ = decode(&damaged);
        }
        assert!(decode(b"<svg/>").unwrap_err().contains("not a PNG"));
    }

    #[test]
    fn unpacks_compressed_data() {
        // zlib's own output for these, without its two-byte header (raw deflate).
        let fixed = [0x4b, 0x4c, 0x4a, 0x4e, 0x84, 0x21, 0x00];
        assert_eq!(inflate(&fixed, 100).as_deref(), Some(&b"abcabcabcabc"[..]));
        assert_eq!(inflate(&fixed, 11), None, "longer than it may be");
        assert_eq!(inflate(&fixed[..4], 100), None, "cut short");
    }

    #[test]
    fn scales_into_the_room() {
        let size = |width, height| {
            let picture = scale(width, height, &vec![[9, 9, 9, 255]; width * height]);
            assert_eq!(picture.pixels.len(), picture.width * picture.height);
            assert!(picture.pixels.iter().all(|pixel| *pixel == [9, 9, 9, 255]));
            (picture.width, picture.height)
        };
        assert_eq!(size(136, 128), (43, 40));
        assert_eq!(size(16, 16), (40, 40));
        assert_eq!(size(1_000, 100), (120, 12));
        assert_eq!(size(1, 4_000), (1, 40));
        // See-through pixels don't darken the edges.
        let half = scale(80, 40, &[[200, 200, 200, 255], [0, 0, 0, 0]].repeat(1_600));
        assert!(
            half.pixels
                .iter()
                .all(|pixel| *pixel == [200, 200, 200, 255] || pixel[3] == 0)
        );
    }

    #[test]
    fn says_what_is_wrong() {
        assert!(
            load("/nowhere/logo.png")
                .unwrap_err()
                .contains("/nowhere/logo.png")
        );
        // A flag is two characters, joined by the font's own rules.
        assert!(load("🇨🇦").unwrap_err().contains("single character"));
    }
}
