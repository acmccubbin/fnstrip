//! `bar_brightness` and `dim_after`: how brightly the bar shows. `T1Bridge` has no brightness for the
//! Touch Bar, so its finished pictures are drawn darker. The panel is an OLED: a darker picture is
//! less light, and less wear.

use std::time::Duration;

/// It takes this long to dim; the light comes back at once.
const FADE: Duration = Duration::from_secs(1);
/// Every colour as it was drawn.
const FULL: u16 = 256;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Dimming {
    /// In percent, as is what it dims to.
    brightness: u8,
    dimmed_to: u8,
    after: Option<Duration>,
    /// When the bar was last used, in session time.
    used: Duration,
    advanced: Duration,
    /// How far it has dimmed, up to [`FULL`].
    dimmed: u16,
}

impl Dimming {
    /// `dimmed_to`: never brighter than `brightness`.
    pub(crate) const fn new(brightness: u8, dimmed_to: u8, after: Option<Duration>) -> Self {
        Self {
            brightness,
            dimmed_to: if dimmed_to < brightness {
                dimmed_to
            } else {
                brightness
            },
            after,
            used: Duration::ZERO,
            advanced: Duration::ZERO,
            dimmed: 0,
        }
    }

    /// The bar is in use. Not every desktop hears of that.
    pub(crate) const fn used(&mut self, now: Duration) {
        self.used = now;
    }

    /// `idle`: the desktop has had no input for `dim_after`. True if the bar has to be drawn again.
    pub(crate) fn advance(&mut self, now: Duration, idle: bool) -> bool {
        let elapsed = now.saturating_sub(self.advanced);
        self.advanced = now;
        let before = self.dimmed;
        let dims = self
            .after
            .is_some_and(|after| idle && now.saturating_sub(self.used) >= after);
        self.dimmed = if dims {
            // The first step is a small one, however long the bar stood still before it.
            let elapsed = if before == 0 { Duration::ZERO } else { elapsed };
            let step = elapsed.as_millis() * u128::from(FULL) / FADE.as_millis();
            let step = u16::try_from(step).unwrap_or(FULL).max(1);
            self.dimmed.saturating_add(step).min(FULL)
        } else {
            0
        };
        self.dimmed != before
    }

    pub(crate) const fn fading(&self) -> bool {
        self.dimmed > 0 && self.dimmed < FULL
    }

    /// How much of each colour shows, of [`FULL`]. A Touch ID prompt has all of it, as far as it has
    /// faded in; a screensaver only shows when nobody's there, so it doesn't dim.
    pub(crate) fn scale(&self, prompt: u8, saver: bool) -> u16 {
        let usual = u16::from(self.brightness) * FULL / 100;
        let dimmed = if saver { 0 } else { self.dimmed };
        let least = u16::from(self.dimmed_to) * FULL / 100;
        let scale = usual - part(usual - least, dimmed, FULL);
        scale + part(FULL - scale, u16::from(prompt), 255)
    }
}

/// `whole * some / of`
fn part(whole: u16, some: u16, of: u16) -> u16 {
    u16::try_from(u32::from(whole) * u32::from(some) / u32::from(of)).unwrap_or(whole)
}

/// Darkens a finished picture.
pub(crate) fn darken(pixels: &mut [u8], scale: u16) {
    if scale >= FULL {
        return;
    }
    for byte in pixels {
        *byte = ((u16::from(*byte) * scale + FULL / 2) >> 8) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn s(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn every_percentage_is_its_share_of_each_colour() {
        for percent in 1..=100_u8 {
            let scale = Dimming::new(percent, 40, None).scale(0, false);
            let mut pixels: Vec<u8> = (0..=255).collect();
            darken(&mut pixels, scale);
            for (before, after) in (0..=255_u8).zip(&pixels) {
                let exact = f64::from(before) * f64::from(percent) / 100.0;
                assert!(
                    (f64::from(*after) - exact).abs() <= 1.6,
                    "{percent}% {before}"
                );
            }
            assert!(pixels.is_sorted() && pixels[0] == 0 && pixels[255] > 0);
        }
        let mut same: Vec<u8> = (0..=255).collect();
        darken(&mut same, Dimming::new(100, 40, None).scale(0, false));
        assert!(same.iter().copied().eq(0..=255));
    }

    #[test]
    fn it_dims_when_idle_and_is_back_at_once() {
        let mut bar = Dimming::new(50, 20, Some(s(60)));
        bar.used(s(10));
        // The desktop has been idle, but the bar hasn't.
        assert!(!bar.advance(s(69), true));
        assert_eq!(bar.scale(0, false), 128);
        for quarter in 0..=4 {
            bar.advance(s(70) + Duration::from_millis(250 * quarter), true);
            assert_eq!(bar.fading(), quarter < 4);
        }
        assert_eq!(bar.scale(0, false), 51, "20%");
        assert!(!bar.advance(s(100), true), "nothing more to draw");
        assert_eq!(bar.scale(255, false), FULL, "a prompt shows as ever");
        assert_eq!(bar.scale(0, true), 128, "and a screensaver as usual");
        assert!(bar.advance(s(101), false));
        assert_eq!(bar.scale(0, false), 128);

        bar.advance(s(200), true);
        bar.used(s(201));
        assert!(bar.advance(s(201), true), "a touch does it too");
        assert_eq!(bar.scale(0, false), 128);
    }

    #[test]
    fn dimmed_is_never_brighter() {
        for (brightness, dimmed_to, shown) in
            [(100, 40, 40), (50, 50, 50), (30, 40, 30), (1, 100, 1)]
        {
            let mut bar = Dimming::new(brightness, dimmed_to, Some(s(1)));
            for second in 1..=4 {
                bar.advance(s(second), true);
            }
            assert_eq!(
                bar.scale(0, false),
                shown * FULL / 100,
                "{brightness} {dimmed_to}"
            );
        }
    }

    #[test]
    fn without_the_setting_it_never_dims() {
        let mut bar = Dimming::new(100, 40, None);
        assert!(!bar.advance(s(100_000), true));
        assert_eq!(bar.scale(0, false), FULL);
    }
}
