//! The Screensaver page (from the About page, or a button with `opens = "screensaver"`):
//! whether the bar's screensaver starts by itself, which one it is, and its colours. A tap on
//! one plays it. Drawing and hit-testing only, shared with the project page's bar; the renderer
//! acts on taps and keeps the choice.

use crate::config::SaverArt;
use crate::framebuffer::{FramebufferError, Rectangle, Rgb, Xrgb8888Frame};
use crate::stock_art;
use crate::stock_slice::StockBar;
use crate::text::{LABEL, TEXT};
use crate::theme::Theme;

const NATIVE_WIDTH: u32 = 2_170;
const NATIVE_HEIGHT: u32 = 60;
const PLATE_RADIUS: u32 = 8;
const GAP: u32 = 10;
const TEXT_MARGIN: u32 = 26;
const LABEL_PADDING: u32 = 24;
const SWITCH_WIDTH: u32 = 150;
/// Room for the longest name, so that the others don't move as it changes.
const COLOURS_WIDTH: u32 = 280;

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
pub enum SaverButton {
    /// Back to where the page was opened from.
    Back,
    /// Whether it starts by itself.
    Switch,
    /// Choose this one, and play it.
    Art(SaverArt),
    /// The next colours, for when one plays.
    Colours,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SaverPage {
    /// It starts with the desktop's screensaver.
    pub on: bool,
    pub art: SaverArt,
    /// The name of its colours.
    pub colours: String,
    /// Omarchy's can be shown here.
    pub omarchy: bool,
    /// fnstrip can tell when the desktop's screensaver runs.
    pub by_itself: bool,
    /// The button under the finger.
    pub pressed: Option<SaverButton>,
}

impl SaverPage {
    /// The plates, left to right.
    #[must_use]
    pub fn buttons(&self, bar: StockBar) -> Vec<(SaverButton, Rectangle)> {
        let width = bar.width();
        let scaled = |value: u32| scale(value, width, NATIVE_WIDTH);
        let back = bar.escape_plate();
        let plate = |x: u32, width: u32| Rectangle { x, width, ..back };
        let mut buttons = vec![
            (SaverButton::Back, back),
            (
                SaverButton::Switch,
                plate(back.x + back.width + scaled(GAP), scaled(SWITCH_WIDTH)),
            ),
        ];
        let mut right = width.saturating_sub(scaled(COLOURS_WIDTH));
        let mut others = vec![(SaverButton::Colours, plate(right, width - right))];
        for art in SaverArt::ALL.into_iter().rev() {
            if art == SaverArt::Omarchy && !self.omarchy {
                continue;
            }
            let wide = LABEL.width(art.label()) + 2 * scaled(LABEL_PADDING);
            right = right.saturating_sub(scaled(GAP) + wide);
            others.push((SaverButton::Art(art), plate(right, wide)));
        }
        others.reverse();
        buttons.extend(others);
        buttons
    }

    /// The button at `x`, anywhere in its column.
    #[must_use]
    pub fn button_at(&self, bar: StockBar, x: f64) -> Option<SaverButton> {
        self.buttons(bar)
            .into_iter()
            .find(|(_, bounds)| x >= f64::from(bounds.x) && x < f64::from(bounds.x + bounds.width))
            .map(|(button, _)| button)
    }

    fn label(&self, button: SaverButton) -> String {
        match button {
            SaverButton::Back => "back".to_owned(),
            SaverButton::Switch => if self.on { "On" } else { "Off" }.to_owned(),
            SaverButton::Art(art) => art.label().to_owned(),
            SaverButton::Colours if self.art == SaverArt::Omarchy => "Own colours".to_owned(),
            SaverButton::Colours => format!("Colours: {}", self.colours),
        }
    }

    const fn status(&self) -> (&'static str, Rgb) {
        match (self.on, self.by_itself) {
            (true, true) => ("starts with your desktop's", GOOD),
            (true, false) => ("can't tell when to start: fnstrip --check", WARN),
            (false, _) => ("plays only when you tap one", SOFT),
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
    ) -> Result<(), FramebufferError> {
        let (width, height) = (frame.width(), frame.height());
        frame.clear(theme.background);
        let radius = scale(PLATE_RADIUS, height, NATIVE_HEIGHT).max(1);
        let buttons = self.buttons(bar);
        for (button, bounds) in &buttons {
            let pressed = self.pressed == Some(*button);
            let lit = match button {
                SaverButton::Switch => self.on,
                SaverButton::Art(art) => *art == self.art,
                _ => false,
            };
            let colour = match (lit, pressed) {
                (true, true) => theme.lit_pressed,
                (true, false) => theme.lit,
                (false, true) => theme.plate_colour(theme.pressed, bounds.x, width),
                (false, false) => theme.plate_colour(theme.plate, bounds.x, width),
            };
            stock_art::draw_rounded_plate(frame, *bounds, radius, colour)?;
            let own = *button == SaverButton::Colours && self.art == SaverArt::Omarchy;
            let label = self.label(*button);
            let x = bounds.x + bounds.width.saturating_sub(LABEL.width(&label)) / 2;
            let y = bounds.y + bounds.height.saturating_sub(LABEL.height()) / 2;
            LABEL.draw(
                frame,
                x,
                y,
                &label,
                if own { theme.dim } else { theme.label },
            );
        }
        let margin = scale(TEXT_MARGIN, width, NATIVE_WIDTH);
        let switch = buttons[1].1;
        let left = switch.x + switch.width + margin;
        let room = buttons[2].1.x.saturating_sub(left + margin / 2);
        let line = TEXT.height();
        let top = (height / 2).saturating_sub(line);
        let (status, tone) = self.status();
        TEXT.draw(frame, left, top, &TEXT.fit("Screensaver", room), SOFT);
        TEXT.draw(frame, left, top + line, &TEXT.fit(status, room), tone);
        Ok(())
    }
}

/// `value` (native) at a bar `actual` wide or high instead of `native`.
fn scale(value: u32, actual: u32, native: u32) -> u32 {
    u32::try_from(u64::from(value) * u64::from(actual) / u64::from(native.max(1))).unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stock_slice::StockCapabilities;

    fn bar() -> StockBar {
        StockBar::new(NATIVE_WIDTH, NATIVE_HEIGHT, StockCapabilities::default()).unwrap()
    }

    fn page() -> SaverPage {
        SaverPage {
            on: true,
            art: SaverArt::Plasma,
            colours: "rainbow".to_owned(),
            omarchy: true,
            by_itself: true,
            pressed: None,
        }
    }

    #[test]
    fn buttons_fit_and_are_found_under_a_touch() {
        for omarchy in [true, false] {
            let page = SaverPage { omarchy, ..page() };
            let buttons = page.buttons(bar());
            assert_eq!(buttons.len(), if omarchy { 8 } else { 7 });
            for pair in buttons.windows(2) {
                assert!(pair[0].1.x + pair[0].1.width <= pair[1].1.x, "{pair:?}");
            }
            for (button, bounds) in &buttons {
                let middle = f64::from(bounds.x + bounds.width / 2);
                assert_eq!(page.button_at(bar(), middle), Some(*button));
                assert!(LABEL.width(&page.label(*button)) < bounds.width);
            }
            let last = buttons.last().unwrap().1;
            assert_eq!(last.x + last.width, NATIVE_WIDTH);
        }
        assert_eq!(page().button_at(bar(), 400.0), None, "the text");
    }

    #[test]
    fn what_it_says_fits() {
        let buttons = page().buttons(bar());
        let left = buttons[1].1.x + buttons[1].1.width + TEXT_MARGIN;
        let room = buttons[2].1.x - left - TEXT_MARGIN / 2;
        for (on, by_itself) in [(true, true), (true, false), (false, true)] {
            let page = SaverPage {
                on,
                by_itself,
                ..page()
            };
            let (status, _) = page.status();
            assert_eq!(TEXT.fit(status, room), status);
        }
        for name in crate::config::SaverColours::NAMES
            .into_iter()
            .chain(["yours"])
        {
            assert!(
                LABEL.width(&format!("Colours: {name}")) < COLOURS_WIDTH,
                "{name}"
            );
        }
    }

    /// `FNSTRIP_ABOUT_PNG=dir cargo test saver_png`: the page as it can look.
    #[test]
    fn saver_png() {
        let Some(directory) = std::env::var_os("FNSTRIP_ABOUT_PNG") else {
            return;
        };
        let pages = [
            page(),
            SaverPage {
                on: false,
                art: SaverArt::Starfield,
                omarchy: false,
                pressed: Some(SaverButton::Art(SaverArt::Fire)),
                ..page()
            },
            SaverPage {
                art: SaverArt::Omarchy,
                by_itself: false,
                ..page()
            },
        ];
        let mut rgb = Vec::new();
        for (page, theme) in pages.iter().zip(["default", "pastel", "rainbow"]) {
            let mut pixels = vec![0_u8; (NATIVE_WIDTH * NATIVE_HEIGHT * 4) as usize];
            let mut frame =
                Xrgb8888Frame::new(NATIVE_WIDTH, NATIVE_HEIGHT, NATIVE_WIDTH * 4, &mut pixels)
                    .unwrap();
            let theme = Theme::named(theme).unwrap();
            page.draw(&mut frame, bar(), theme).unwrap();
            for &[blue, green, red, _] in pixels.as_chunks::<4>().0 {
                rgb.extend_from_slice(&[red, green, blue]);
            }
            rgb.extend(std::iter::repeat_n(40, (NATIVE_WIDTH * 8 * 3) as usize));
        }
        let mut out =
            std::fs::File::create(std::path::Path::new(&directory).join("saver.png")).unwrap();
        crate::png::write_rgb(&mut out, NATIVE_WIDTH, (NATIVE_HEIGHT + 8) * 3, &rgb).unwrap();
    }
}
