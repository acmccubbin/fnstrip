//! Text the bar writes itself (the About page), in the generated fonts of
//! `text_glyphs.rs`: printable ASCII and a few symbols, laid out on one line with each
//! glyph's own advance (no kerning).

use crate::framebuffer::{Rectangle, Rgb, Xrgb8888Frame};

/// One character: its ink, cropped, `left` and `top` from the pen (top of the line).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Glyph {
    pub char: char,
    pub advance: u32,
    pub left: i32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
    pub pixels: &'static [u8],
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Font {
    pub ascent: u32,
    pub descent: u32,
    pub glyphs: &'static [Glyph],
}

pub(crate) use crate::text_glyphs::{LABEL, TEXT};

const ELLIPSIS: char = '…';

impl Font {
    /// The glyph for `char`, or `?` for one the font doesn't have.
    pub(crate) fn glyph(self, char: char) -> Option<&'static Glyph> {
        self.glyphs
            .iter()
            .find(|glyph| glyph.char == char)
            .or_else(|| self.more().iter().find(|glyph| glyph.char == char))
            .or_else(|| self.glyphs.iter().find(|glyph| glyph.char == '?'))
    }

    /// Letters of other languages, which only `TEXT` has, and not in the browser build.
    #[cfg(not(target_arch = "wasm32"))]
    const fn more(self) -> &'static [Glyph] {
        if self.ascent == TEXT.ascent {
            crate::text_more::MORE
        } else {
            &[]
        }
    }

    #[cfg(target_arch = "wasm32")]
    const fn more(self) -> &'static [Glyph] {
        let _ = self;
        &[]
    }

    /// The line's height: ascent and descent.
    pub(crate) const fn height(self) -> u32 {
        self.ascent + self.descent
    }

    /// How wide `text` is.
    pub(crate) fn width(self, text: &str) -> u32 {
        text.chars()
            .filter_map(|char| self.glyph(char))
            .map(|glyph| glyph.advance)
            .sum()
    }

    /// `text`, or as much of it as fits in `width` followed by "…".
    pub(crate) fn fit(self, text: &str, width: u32) -> String {
        if self.width(text) <= width {
            return text.to_owned();
        }
        let room = width.saturating_sub(self.width(&ELLIPSIS.to_string()));
        let mut fitted = String::new();
        let mut used = 0;
        for char in text.chars() {
            let advance = self.glyph(char).map_or(0, |glyph| glyph.advance);
            if used + advance > room {
                break;
            }
            used += advance;
            fitted.push(char);
        }
        fitted.truncate(fitted.trim_end().len());
        fitted.push(ELLIPSIS);
        fitted
    }

    /// Draws `text` with its pen starting at `x`, the line's top at `y`; ink outside the
    /// frame is clipped. Returns where the pen ends.
    pub(crate) fn draw(
        self,
        frame: &mut Xrgb8888Frame<'_>,
        x: u32,
        y: u32,
        text: &str,
        color: Rgb,
    ) -> u32 {
        let mut pen = x;
        for char in text.chars() {
            let Some(glyph) = self.glyph(char) else {
                continue;
            };
            draw_glyph(frame, glyph, i64::from(pen), i64::from(y), color);
            pen += glyph.advance;
        }
        pen
    }
}

/// One glyph, clipped to the frame (pixel by pixel: glyphs are small).
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    reason = "glyphs are tens of pixels; positions are clamped to the frame first"
)]
fn draw_glyph(frame: &mut Xrgb8888Frame<'_>, glyph: &Glyph, pen: i64, line_top: i64, color: Rgb) {
    let left = pen + i64::from(glyph.left);
    let top = line_top + i64::from(glyph.top);
    let (frame_width, frame_height) = (i64::from(frame.width()), i64::from(frame.height()));
    let width = glyph.width as usize;
    for row in 0..glyph.height as usize {
        let y = top + row as i64;
        if !(0..frame_height).contains(&y) {
            continue;
        }
        // The run of this row that's inside the frame.
        let first = (-left).clamp(0, glyph.width.into()) as usize;
        let last = (frame_width - left).clamp(0, glyph.width.into()) as usize;
        if first >= last {
            continue;
        }
        let mask = &glyph.pixels[row * width + first..row * width + last];
        let place = Rectangle {
            x: (left + first as i64) as u32,
            y: y as u32,
            width: (last - first) as u32,
            height: 1,
        };
        let _ = frame.blend_mask(place, mask, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_size_has_ascii_and_the_symbols() {
        for font in [LABEL, TEXT] {
            for char in (32_u8..127).map(char::from).chain("·…°✓✗→–—•".chars()) {
                assert!(
                    font.glyphs.iter().any(|glyph| glyph.char == char),
                    "{char:?} missing"
                );
            }
            for glyph in font.glyphs {
                assert_eq!(glyph.pixels.len(), (glyph.width * glyph.height) as usize);
                assert!(glyph.top + glyph.height <= font.height());
            }
        }
    }

    #[test]
    fn fits_long_text_with_an_ellipsis() {
        let text = "config: line 12: unknown theme `camo`";
        assert_eq!(TEXT.fit(text, 10_000), text);
        let fitted = TEXT.fit(text, 120);
        assert!(fitted.ends_with('…'), "{fitted}");
        assert!(TEXT.width(&fitted) <= 120);
    }

    #[test]
    fn has_the_letters_of_other_languages() {
        for char in "éñüßøłžΩλЖяі€♪▶⏸⏹⏮⏭↺".chars() {
            assert_eq!(TEXT.glyph(char).map(|glyph| glyph.char), Some(char));
        }
        // Not in the font at all.
        assert_eq!(TEXT.glyph('日').map(|glyph| glyph.char), Some('?'));
    }

    #[test]
    fn draws_ink_and_clips_at_the_edges() {
        let mut pixels = vec![0_u8; 200 * 40 * 4];
        let mut frame = Xrgb8888Frame::new(200, 40, 800, &mut pixels).unwrap();
        let white = Rgb {
            red: 255,
            green: 255,
            blue: 255,
        };
        let end = TEXT.draw(&mut frame, 0, 0, "Hello", white);
        assert_eq!(end, TEXT.width("Hello"));
        // Off the right edge and the bottom: clipped, no panic.
        TEXT.draw(&mut frame, 190, 30, "Wide text", white);
        assert!(pixels.contains(&255));
    }
}
