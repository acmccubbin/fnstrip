//! The About page (from the menu: Fn double-tapped and held): which fnstrip this is,
//! what state the config and setup are in, and the tools: restart (reads the config again,
//! and runs a newly installed fnstrip) and the Screensaver page; the logo and text link to the
//! project's page. Drawing and hit-testing only; the renderer fills in the facts and acts on taps.

use crate::framebuffer::{Rectangle, Rgb, Xrgb8888Frame};
use crate::stock_art;
use crate::stock_slice::StockBar;
use crate::text::{LABEL, TEXT};
use crate::theme::Theme;
use crate::wordmark::WORDMARK;

/// The bar's native size, which the layout is measured in.
const NATIVE_WIDTH: u32 = 2_170;
const NATIVE_HEIGHT: u32 = 60;
const PLATE_RADIUS: u32 = 8;
/// Between plates, and around the wordmark and the text.
const GAP: u32 = 10;
const WORDMARK_MARGIN: u32 = 34;
const TEXT_MARGIN: u32 = 26;
/// A button's label, from each side of its plate.
const LABEL_PADDING: u32 = 34;
const MIN_BUTTON: u32 = 190;

const CYAN: [f32; 3] = [0.0, 0.78, 1.0];
const MAGENTA: [f32; 3] = [1.0, 0.24, 0.78];
const GOOD: Rgb = Rgb {
    red: 120,
    green: 214,
    blue: 140,
};
const WARN: Rgb = Rgb {
    red: 240,
    green: 176,
    blue: 60,
};
const SOFT: Rgb = Rgb {
    red: 150,
    green: 150,
    blue: 160,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AboutButton {
    /// Back to the bar.
    Done,
    /// The wordmark and the text: the project's home page, in the browser.
    Website,
    Restart,
    Screensaver,
}

/// How the status line reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tone {
    Good,
    /// Something to fix.
    Warn,
    /// Something a restart applies (the Restart button lights up).
    Restart,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AboutPage {
    /// "0.4.0 · for t1bridge v0.1.12", say.
    pub version: String,
    pub status: String,
    pub tone: Tone,
    /// The button under the finger.
    pub pressed: Option<AboutButton>,
}

impl AboutPage {
    /// The plates, left to right.
    #[must_use]
    pub fn buttons(&self, bar: StockBar) -> Vec<(AboutButton, Rectangle)> {
        let (width, height) = (bar.width(), bar.height());
        let done = bar.escape_plate();
        let mut buttons = vec![(AboutButton::Done, done)];
        let gap = scale(GAP, width, NATIVE_WIDTH);
        let mut right = width;
        let mut tools = Vec::new();
        for button in [AboutButton::Screensaver, AboutButton::Restart] {
            let label_width = LABEL.width(Self::label(button));
            let plate_width = (label_width + 2 * scale(LABEL_PADDING, width, NATIVE_WIDTH))
                .max(scale(MIN_BUTTON, width, NATIVE_WIDTH));
            let x = right.saturating_sub(plate_width);
            tools.push((
                button,
                Rectangle {
                    x,
                    y: done.y,
                    width: right - x,
                    height: done.height.min(height),
                },
            ));
            right = x.saturating_sub(gap);
        }
        tools.reverse();
        buttons.extend(tools);
        buttons
    }

    /// The wordmark and the two lines of text, between "done" and the tools: a touch there
    /// is [`AboutButton::Website`].
    #[must_use]
    pub fn website_area(&self, bar: StockBar) -> Rectangle {
        let buttons = self.buttons(bar);
        let width = bar.width();
        let done = buttons[0].1;
        let margin = scale(GAP, width, NATIVE_WIDTH);
        let left = done.x + done.width + margin;
        let right = buttons
            .get(1)
            .map_or(width, |(_, bounds)| bounds.x)
            .saturating_sub(margin)
            .max(left + 1);
        Rectangle {
            x: left,
            y: done.y,
            width: right - left,
            height: done.height,
        }
    }

    /// The button at `x` (anywhere in its column), or the website area.
    #[must_use]
    pub fn button_at(&self, bar: StockBar, x: f64) -> Option<AboutButton> {
        if x < 0.0 {
            return None;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let x = x as u32;
        let inside = |bounds: &Rectangle| x >= bounds.x && x < bounds.x + bounds.width;
        self.buttons(bar)
            .into_iter()
            .find(|(_, bounds)| inside(bounds))
            .map(|(button, _)| button)
            .or_else(|| inside(&self.website_area(bar)).then_some(AboutButton::Website))
    }

    const fn label(button: AboutButton) -> &'static str {
        match button {
            AboutButton::Done => "done",
            AboutButton::Website => "",
            AboutButton::Restart => "Restart",
            AboutButton::Screensaver => "Screensaver",
        }
    }

    /// Draws the page over the whole frame.
    ///
    /// # Errors
    ///
    /// Only if the frame isn't the bar's size.
    pub fn draw(
        &self,
        frame: &mut Xrgb8888Frame<'_>,
        bar: StockBar,
        theme: Theme,
    ) -> Result<(), crate::framebuffer::FramebufferError> {
        let (width, height) = (frame.width(), frame.height());
        frame.clear(theme.background);
        let radius = scale(PLATE_RADIUS, height, NATIVE_HEIGHT).max(1);
        let buttons = self.buttons(bar);
        for (button, bounds) in &buttons {
            let pressed = self.pressed == Some(*button);
            let base = if *button == AboutButton::Restart && self.tone == Tone::Restart {
                if pressed {
                    theme.lit_pressed
                } else {
                    theme.lit
                }
            } else if pressed {
                theme.pressed
            } else {
                theme.plate
            };
            let colour = if *button == AboutButton::Restart && self.tone == Tone::Restart {
                base
            } else {
                theme.plate_colour(base, bounds.x, width)
            };
            stock_art::draw_rounded_plate(frame, *bounds, radius, colour)?;
            let label = Self::label(*button);
            let label_width = LABEL.width(label);
            let x = bounds.x + bounds.width.saturating_sub(label_width) / 2;
            let y = bounds.y + bounds.height.saturating_sub(LABEL.height()) / 2;
            LABEL.draw(frame, x, y, label, theme.label);
        }

        // The wordmark, then two lines of text, between "done" and the tools; on a plate
        // while pressed (it opens the website).
        if self.pressed == Some(AboutButton::Website) {
            let area = self.website_area(bar);
            let colour = theme.plate_colour(theme.pressed, area.x, width);
            stock_art::draw_rounded_plate(frame, area, radius, colour)?;
        }
        let done = buttons[0].1;
        let wordmark_x = done.x + done.width + scale(WORDMARK_MARGIN, width, NATIVE_WIDTH);
        let wordmark_y = height.saturating_sub(WORDMARK.height) / 2;
        draw_wordmark(frame, wordmark_x, wordmark_y);
        let text_x = wordmark_x + WORDMARK.width + scale(TEXT_MARGIN, width, NATIVE_WIDTH);
        let text_right = buttons
            .get(1)
            .map_or(width, |(_, bounds)| bounds.x)
            .saturating_sub(scale(TEXT_MARGIN, width, NATIVE_WIDTH));
        let room = text_right.saturating_sub(text_x);
        let line = TEXT.height();
        let top = (height / 2).saturating_sub(line);
        TEXT.draw(frame, text_x, top, &TEXT.fit(&self.version, room), SOFT);
        let tone = match self.tone {
            Tone::Good => GOOD,
            Tone::Warn | Tone::Restart => WARN,
        };
        TEXT.draw(
            frame,
            text_x,
            top + line,
            &TEXT.fit(&self.status, room),
            tone,
        );
        Ok(())
    }
}

/// `value` (native) at a bar `actual` wide or high instead of `native`.
fn scale(value: u32, actual: u32, native: u32) -> u32 {
    u32::try_from(u64::from(value) * u64::from(actual) / u64::from(native.max(1))).unwrap_or(value)
}

/// The "fnstrip" wordmark in the startup animation's cyan-to-magenta.
fn draw_wordmark(frame: &mut Xrgb8888Frame<'_>, left: u32, top: u32) {
    let (mask_width, mask_height) = (WORDMARK.width, WORDMARK.height);
    for column in 0..mask_width {
        let x = left + column;
        if x >= frame.width() {
            break;
        }
        #[allow(clippy::cast_precision_loss)]
        let across = column as f32 / mask_width as f32;
        let colour = Rgb {
            red: channel(0, across),
            green: channel(1, across),
            blue: channel(2, across),
        };
        let height = mask_height.min(frame.height().saturating_sub(top));
        if height == 0 {
            return;
        }
        let mask: Vec<u8> = (0..height)
            .map(|row| WORDMARK.pixels[(row * mask_width + column) as usize])
            .collect();
        let place = Rectangle {
            x,
            y: top,
            width: 1,
            height,
        };
        let _ = frame.blend_mask(place, &mask, colour);
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn channel(index: usize, across: f32) -> u8 {
    let value = CYAN[index] + (MAGENTA[index] - CYAN[index]) * across;
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stock_slice::StockCapabilities;

    fn bar() -> StockBar {
        StockBar::new(NATIVE_WIDTH, NATIVE_HEIGHT, StockCapabilities::default()).unwrap()
    }

    fn page() -> AboutPage {
        AboutPage {
            version: "0.4.0 · for T1Bridge v0.1.12".to_owned(),
            status: "config ✓ · 10 buttons · setup ✓".to_owned(),
            tone: Tone::Good,
            pressed: None,
        }
    }

    /// A modified build's long name is what a bug report needs: it must not be cut short.
    #[test]
    fn a_modified_builds_name_fits() {
        let done = page().buttons(bar())[0].1;
        let next = page().buttons(bar())[1].1;
        let room = next.x
            - TEXT_MARGIN
            - (done.x + done.width + WORDMARK_MARGIN)
            - WORDMARK.width
            - TEXT_MARGIN;
        let name = "10.10.10+modified.0123456789abcdef · for T1Bridge v0.1.12";
        assert_eq!(TEXT.fit(name, room), name);
    }

    #[test]
    fn buttons_fit_in_order_without_overlapping() {
        let buttons = page().buttons(bar());
        let order: Vec<AboutButton> = buttons.iter().map(|(button, _)| *button).collect();
        assert_eq!(
            order,
            [
                AboutButton::Done,
                AboutButton::Restart,
                AboutButton::Screensaver
            ]
        );
        for pair in buttons.windows(2) {
            assert!(pair[0].1.x + pair[0].1.width <= pair[1].1.x, "{pair:?}");
        }
        let last = buttons.last().unwrap().1;
        assert_eq!(last.x + last.width, NATIVE_WIDTH);
        // Room for the wordmark and text between "done" and the first tool.
        assert!(buttons[1].1.x > buttons[0].1.width + WORDMARK.width + 400);
    }

    #[test]
    fn finds_the_button_under_a_touch() {
        let page = page();
        let bar = bar();
        let buttons = page.buttons(bar);
        for (button, bounds) in &buttons {
            let middle = f64::from(bounds.x + bounds.width / 2);
            assert_eq!(page.button_at(bar, middle), Some(*button));
        }
        // The wordmark and the text open the website, right up to the first tool.
        let area = page.website_area(bar);
        for x in [buttons[0].1.width + 300, area.x, area.x + area.width - 1] {
            assert_eq!(
                page.button_at(bar, f64::from(x)),
                Some(AboutButton::Website)
            );
        }
        assert!(area.x + area.width < buttons[1].1.x);
        assert!(area.x > buttons[0].1.width);
    }

    #[test]
    fn draws_every_tone_and_a_pressed_button() {
        let mut pixels = vec![0_u8; (NATIVE_WIDTH * NATIVE_HEIGHT * 4) as usize];
        for tone in [Tone::Good, Tone::Warn, Tone::Restart] {
            let mut frame =
                Xrgb8888Frame::new(NATIVE_WIDTH, NATIVE_HEIGHT, NATIVE_WIDTH * 4, &mut pixels)
                    .unwrap();
            let page = AboutPage {
                tone,
                pressed: Some(AboutButton::Screensaver),
                ..page()
            };
            page.draw(&mut frame, bar(), Theme::DEFAULT).unwrap();
        }
        assert!(pixels.iter().any(|&value| value > 200));
    }
}

/// `FNSTRIP_ABOUT_PNG=dir cargo test about_png`: the page in each tone, for checking the look.
#[cfg(test)]
mod pictures {
    use super::*;
    use crate::stock_slice::StockCapabilities;

    #[test]
    fn about_png() {
        let Some(directory) = std::env::var_os("FNSTRIP_ABOUT_PNG") else {
            return;
        };
        let bar = StockBar::new(NATIVE_WIDTH, NATIVE_HEIGHT, StockCapabilities::default()).unwrap();
        let pages = [
            (Tone::Good, "config ✓ · 10 buttons · setup ✓", None),
            (
                Tone::Warn,
                "config: line 12: unknown theme `camo` (and 1 more)",
                Some(AboutButton::Screensaver),
            ),
            (
                Tone::Restart,
                "A new fnstrip is installed: Restart to use it",
                Some(AboutButton::Website),
            ),
        ];
        let mut rgb = Vec::new();
        for (tone, status, pressed) in pages {
            let mut pixels = vec![0_u8; (NATIVE_WIDTH * NATIVE_HEIGHT * 4) as usize];
            let mut frame =
                Xrgb8888Frame::new(NATIVE_WIDTH, NATIVE_HEIGHT, NATIVE_WIDTH * 4, &mut pixels)
                    .unwrap();
            AboutPage {
                version: "0.4.0 · for T1Bridge v0.1.12".to_owned(),
                status: status.to_owned(),
                tone,
                pressed,
            }
            .draw(&mut frame, bar, Theme::DEFAULT)
            .unwrap();
            for &[blue, green, red, _] in pixels.as_chunks::<4>().0 {
                rgb.extend_from_slice(&[red, green, blue]);
            }
            rgb.extend(std::iter::repeat_n(40, (NATIVE_WIDTH * 8 * 3) as usize));
        }
        let height = (NATIVE_HEIGHT + 8) * 3;
        let mut out =
            std::fs::File::create(std::path::Path::new(&directory).join("about.png")).unwrap();
        crate::png::write_rgb(&mut out, NATIVE_WIDTH, height, &rgb).unwrap();
    }
}
