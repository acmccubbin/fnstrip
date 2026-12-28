//! The bar while the computer is locked: Esc and the sliders of the controls row, with a
//! padlock, the time and the battery where the media buttons were. A tap on anything that's
//! blocked shakes the padlock; unlocking springs it open, and the row that showed before comes
//! back up from below. Drawing only: `lock` says when, and the renderer keeps taps away.

use std::time::Duration;

use crate::framebuffer::{FramebufferError, Rectangle, Rgb, Xrgb8888Frame};
use crate::lock::Facts;
use crate::stock_art::{self, Symbol};
use crate::stock_slice::StockBar;
use crate::text::LABEL;

/// The bar's native height, which the layout is measured in.
const NATIVE_HEIGHT: u32 = 60;
const PLATE_RADIUS: u32 = 8;
const MARGIN: u32 = 28;
/// The padlock's column, and between it and "Locked", or the battery and its level.
const PADLOCK_WIDTH: u32 = 24;
const GAP: u32 = 14;
/// Between the time and the battery.
const FACTS_GAP: u32 = 30;
/// The battery without its bolt, and with it.
const BATTERY_WIDTH: u32 = 40;
const BATTERY_ON_POWER_WIDTH: u32 = 52;

const SHAKE: Duration = Duration::from_millis(420);
const SHAKE_REACH: f64 = 7.0;
const SHAKE_SWINGS: f64 = 3.5;
/// The padlock springs open, then the row slides in.
const SPRING: Duration = Duration::from_millis(480);
const SLIDE: Duration = Duration::from_millis(260);

/// How the padlock looks at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Padlock {
    /// To the right, in native pixels.
    offset: f64,
    /// 0 shut, 1 open.
    open: f64,
    unlocked: bool,
}

impl Padlock {
    /// Shaken `since` ago; None once it's still again.
    pub(crate) fn shaken(since: Duration) -> Option<Self> {
        let along = progress(since, SHAKE)?;
        Some(Self {
            offset: (along * SHAKE_SWINGS * std::f64::consts::TAU).sin()
                * SHAKE_REACH
                * (1.0 - along),
            ..Self::default()
        })
    }
}

/// A moment of the bar unlocking.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Opening {
    Spring(Padlock),
    /// The row has come up this far, from 0 to 1.
    Slide(Padlock, f64),
}

impl Opening {
    /// Unlocked `since` ago; None once the row is in place.
    pub(crate) fn at(since: Duration) -> Option<Self> {
        let open = |open| Padlock {
            open,
            unlocked: true,
            ..Padlock::default()
        };
        if let Some(along) = progress(since, SPRING) {
            // Past its end and back (the first half of the time; then it rests, open).
            let t = (along * 2.0).min(1.0) - 1.0;
            return Some(Self::Spring(open(1.0 + 2.7 * t.powi(3) + 1.7 * t.powi(2))));
        }
        let along = progress(since.checked_sub(SPRING)?, SLIDE)?;
        Some(Self::Slide(open(1.0), 1.0 - (1.0 - along).powi(3)))
    }
}

/// How much of `whole` has gone, from 0 to 1; None after its end.
fn progress(since: Duration, whole: Duration) -> Option<f64> {
    (since < whole).then_some(since.as_secs_f64() / whole.as_secs_f64())
}

/// Draws the padlock's plate over a locked bar's Esc and sliders.
pub(crate) fn draw(
    frame: &mut Xrgb8888Frame<'_>,
    bar: StockBar,
    facts: &Facts,
    padlock: Padlock,
) -> Result<(), FramebufferError> {
    let theme = bar.theme();
    let bounds = bar.lock_bounds();
    let scaled = |value: u32| value * bounds.height / NATIVE_HEIGHT;
    let plate = if padlock.unlocked {
        theme.lit
    } else {
        theme.plate_colour(theme.plate, bounds.x, bar.width())
    };
    let radius = scaled(PLATE_RADIUS).max(1);
    stock_art::draw_rounded_plate(frame, bounds, radius, plate)?;

    let home = bounds.x + scaled(MARGIN);
    let column = Rectangle {
        x: shifted(home, padlock.offset * f64::from(bounds.height) / 60.0),
        width: scaled(PADLOCK_WIDTH).max(1),
        ..bounds
    };
    let right = bounds.x + bounds.width;
    if column.x + column.width > right {
        return Ok(()); // a bar too small for it
    }
    stock_art::draw_padlock(frame, column, padlock.open, theme.label)?;
    if LABEL.height() > bounds.height {
        return Ok(()); // or for text
    }

    let top = bounds.y + (bounds.height - LABEL.height()) / 2;
    let word = if padlock.unlocked {
        "Unlocked"
    } else {
        "Locked"
    };
    let word_x = home + scaled(PADLOCK_WIDTH) + scaled(GAP);
    let word_end = LABEL.draw(frame, word_x, top, word, theme.label);
    let left = word_end + scaled(FACTS_GAP);
    let end = draw_battery(frame, bounds, facts, (left, top), theme.label)?;
    // The clock takes what's left (its format is the user's, so it can be long).
    let room = end.saturating_sub(left);
    let time = LABEL.fit(&facts.time, room);
    let width = LABEL.width(&time);
    if !facts.time.is_empty() && width <= room {
        LABEL.draw(frame, end - width, top, &time, theme.label);
    }
    Ok(())
}

/// The battery and its level at the plate's right end, if there's room right of `left`.
/// Returns where what's left of it ends.
fn draw_battery(
    frame: &mut Xrgb8888Frame<'_>,
    bounds: Rectangle,
    facts: &Facts,
    (left, top): (u32, u32),
    color: Rgb,
) -> Result<u32, FramebufferError> {
    let scaled = |value: u32| value * bounds.height / NATIVE_HEIGHT;
    let end = (bounds.x + bounds.width).saturating_sub(scaled(MARGIN));
    let Some((level, charging)) = facts.battery else {
        return Ok(end);
    };
    let text = format!("{level}%");
    let text_x = end.saturating_sub(LABEL.width(&text));
    // The symbol keeps room for the bolt, which only needs it on power.
    let shown = scaled(if charging {
        BATTERY_ON_POWER_WIDTH
    } else {
        BATTERY_WIDTH
    });
    let symbol_x = text_x.saturating_sub(scaled(GAP) + shown);
    if symbol_x < left {
        return Ok(end);
    }
    LABEL.draw(frame, text_x, top, &text, color);
    let bars = ((u32::from(level.min(100)) * 4 + 50) / 100).min(4);
    stock_art::draw_symbol(
        frame,
        Rectangle {
            x: symbol_x,
            width: scaled(BATTERY_ON_POWER_WIDTH).max(1),
            ..bounds
        },
        Symbol::Battery {
            bars: u8::try_from(bars).unwrap_or(4),
            charging,
        },
        color,
    )?;
    Ok(symbol_x.saturating_sub(scaled(FACTS_GAP)))
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn shifted(x: u32, by: f64) -> u32 {
    (f64::from(x) + by).round().max(0.0) as u32
}

/// Moves the row in `pixels` up into place, `along` of the way (0 to 1), pushing the locked bar
/// out at the top. Left of `from`, Esc stays: both have it there.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a share of the bar's 60 rows"
)]
pub(crate) fn slide(pixels: &mut [u8], locked: &[u8], stride: usize, from: usize, along: f64) {
    if stride == 0 || pixels.len() != locked.len() {
        return;
    }
    let height = pixels.len() / stride;
    let risen = ((height as f64 * along).round() as usize).min(height);
    let start = (from * 4).min(stride);
    // From the bottom up, so each line moves before it's written over.
    for line in (0..height).rev() {
        let target = line * stride + start..(line + 1) * stride;
        if let Some(own) = (line + risen).checked_sub(height) {
            pixels.copy_within(own * stride + start..(own + 1) * stride, target.start);
        } else {
            let gone = (line + risen) * stride;
            pixels[target].copy_from_slice(&locked[gone + start..gone + stride]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stock_slice::{Layer, StockCapabilities, StockLevels};
    use crate::theme::Theme;

    fn bar() -> StockBar {
        let all = StockCapabilities::DISPLAY_BRIGHTNESS
            | StockCapabilities::KEYBOARD_BACKLIGHT
            | StockCapabilities::AUDIO
            | StockCapabilities::MEDIA;
        StockBar::new(2_170, 60, all).unwrap()
    }

    fn drawn(bar: StockBar, facts: &Facts, padlock: Padlock) -> Vec<u8> {
        let mut pixels = vec![0; (bar.width() * bar.height() * 4) as usize];
        let mut frame =
            Xrgb8888Frame::new(bar.width(), bar.height(), bar.width() * 4, &mut pixels).unwrap();
        let levels = StockLevels {
            display_brightness: Some(70),
            keyboard_backlight: Some(40),
            volume: Some(55),
            playing: true,
            ..StockLevels::default()
        };
        bar.render_pressed(&mut frame, Layer::Locked, levels, None)
            .unwrap();
        draw(&mut frame, bar, facts, padlock).unwrap();
        pixels
    }

    fn facts(time: &str, battery: Option<(u8, bool)>) -> Facts {
        Facts {
            time: time.to_owned(),
            battery,
        }
    }

    /// Whatever the clock's format, nothing leaves the padlock's plate.
    #[test]
    fn only_the_padlocks_plate_changes_with_the_facts() {
        let bar = bar();
        let plate = bar.lock_bounds();
        let plain = drawn(bar, &Facts::default(), Padlock::default());
        for time in [
            "14:05",
            "12:45 PM",
            "Wednesday 31 December 2026, 12:45:59 PM",
        ] {
            for battery in [None, Some((7, false)), Some((100, true))] {
                let other = drawn(bar, &facts(time, battery), Padlock::default());
                assert_ne!(plain, other);
                for (index, (a, b)) in plain.iter().zip(&other).enumerate() {
                    let x = u32::try_from(index / 4).unwrap() % bar.width();
                    let inside = x >= plate.x && x < plate.x + plate.width;
                    assert!(inside || a == b, "{time}: changed at {x}");
                }
            }
        }
    }

    #[test]
    fn a_shake_ends_and_an_opening_brings_the_row_in() {
        assert!(Padlock::shaken(Duration::from_millis(30)).unwrap().offset > 1.0);
        assert_eq!(Padlock::shaken(SHAKE), None);
        let Some(Opening::Spring(start)) = Opening::at(Duration::ZERO) else {
            panic!("starts shut");
        };
        assert!(start.open.abs() < 1e-9);
        let Some(Opening::Slide(open, along)) = Opening::at(SPRING) else {
            panic!("then slides");
        };
        assert!((open.open - 1.0).abs() < 1e-9 && along.abs() < 1e-9);
        assert_eq!(Opening::at(SPRING + SLIDE), None);
    }

    #[test]
    fn a_slide_goes_from_the_locked_bar_to_the_row_and_leaves_esc() {
        // Two pixels wide, four high; the first column is Esc's.
        let locked: Vec<u8> = (0..32).collect();
        let row: Vec<u8> = (100..132).collect();
        let slid = |along| {
            let mut pixels = row.clone();
            slide(&mut pixels, &locked, 8, 1, along);
            pixels
        };
        assert_eq!(slid(1.0), row);
        let (start, half) = (slid(0.0), slid(0.5));
        for line in 0..4 {
            let at = line * 8;
            assert_eq!(start[at..at + 4], row[at..at + 4]);
            assert_eq!(start[at + 4..at + 8], locked[at + 4..at + 8]);
        }
        assert_eq!(half[4..8], locked[20..24]);
        assert_eq!(half[20..24], row[4..8]);
        assert_eq!(half[28..32], row[12..16]);
    }

    #[test]
    fn a_tiny_bar_is_no_problem() {
        let bar = StockBar::new(130, 20, StockCapabilities::default()).unwrap();
        drawn(bar, &facts("14:05", Some((50, true))), Padlock::default());
    }

    /// For looking at: `FNSTRIP_LOCKED_PNG=FILE cargo test locked_bar -- --ignored`.
    #[test]
    #[ignore = "writes a picture"]
    fn picture() {
        let Some(path) = std::env::var_os("FNSTRIP_LOCKED_PNG") else {
            return;
        };
        let spring = |ms| match Opening::at(Duration::from_millis(ms)) {
            Some(Opening::Spring(padlock) | Opening::Slide(padlock, _)) => padlock,
            None => Padlock::default(),
        };
        let mut rows = vec![
            drawn(
                bar(),
                &facts("14:05", Some((85, false))),
                Padlock::default(),
            ),
            drawn(
                bar(),
                &facts("12:45 PM", Some((100, true))),
                Padlock::default(),
            ),
            drawn(
                bar(),
                &facts("14:05", None),
                Padlock::shaken(Duration::from_millis(30)).unwrap(),
            ),
            drawn(bar(), &facts("14:05", Some((85, false))), spring(60)),
            drawn(bar(), &facts("14:05", Some((85, false))), spring(400)),
        ];
        for theme in ["pastel", "mono", "rainbow"] {
            let bar = bar().with_theme(Theme::named(theme).unwrap());
            rows.push(drawn(
                bar,
                &facts("14:05", Some((20, false))),
                Padlock::default(),
            ));
        }
        let height = u32::try_from(rows.len()).unwrap() * 60;
        let rgb: Vec<u8> = rows
            .concat()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[blue, green, red, _]| [red, green, blue])
            .collect();
        let mut file = std::fs::File::create(path).unwrap();
        crate::png::write_rgb(&mut file, 2_170, height, &rgb).unwrap();
    }
}
