//! `fnstrip --preview`: a config's three rows drawn to a PNG by the renderer's own drawing
//! code, without the Touch Bar (to try a layout before installing it, or to show one in a
//! bug report). The meters show their plain plates; levels are made up.

use std::fs::File;
use std::io::{self, BufWriter};
use std::path::Path;

use crate::config::Config;
use crate::framebuffer::Xrgb8888Frame;
use crate::png;
use crate::stock_slice::{Layer, StockBar, StockCapabilities, StockLevels};

const WIDTH: u32 = 2_170;
const HEIGHT: u32 = 60;
/// Space between the rows, in the page's background grey.
const GAP: u32 = 8;
const GAP_RGB: [u8; 3] = [40, 40, 44];

/// The rows in the order the bar shows them: the default row, the other one (Fn held),
/// then the extras (Fn double-tapped).
#[must_use]
pub fn rows(config: &Config) -> [Layer; 3] {
    if config.function_row_first {
        [Layer::Function, Layer::Controls, Layer::Extras]
    } else {
        [Layer::Controls, Layer::Function, Layer::Extras]
    }
}

/// The three rows, stacked, as RGB: `WIDTH` wide, `height()` high.
///
/// # Errors
///
/// Only if the drawing code rejects the frame, which it doesn't at the bar's size.
pub fn render(config: &Config) -> Result<Vec<u8>, String> {
    let all = StockCapabilities::DISPLAY_BRIGHTNESS
        | StockCapabilities::KEYBOARD_BACKLIGHT
        | StockCapabilities::AUDIO
        | StockCapabilities::MEDIA;
    let icons: Vec<_> = config.extras.iter().map(|extra| extra.icon).collect();
    let bar = StockBar::new(WIDTH, HEIGHT, all)
        .map_err(|error| format!("{error:?}"))?
        .with_theme(config.theme)
        .with_function_row_first(config.function_row_first)
        .with_extras(&icons);
    let levels = StockLevels {
        display_brightness: Some(70),
        keyboard_backlight: Some(40),
        volume: Some(55),
        battery_bars: 3,
        ..StockLevels::default()
    };
    let mut rgb = Vec::with_capacity((WIDTH * height() * 3) as usize);
    let mut pixels = vec![0; (WIDTH * HEIGHT * 4) as usize];
    for (index, layer) in rows(config).into_iter().enumerate() {
        if index > 0 {
            for _ in 0..WIDTH * GAP {
                rgb.extend_from_slice(&GAP_RGB);
            }
        }
        let mut frame = Xrgb8888Frame::new(WIDTH, HEIGHT, WIDTH * 4, &mut pixels)
            .map_err(|error| format!("{error:?}"))?;
        bar.render_pressed(&mut frame, layer, levels, None)
            .map_err(|error| format!("{error:?}"))?;
        // XRGB8888 is stored blue, green, red, unused.
        for &[blue, green, red, _] in pixels.as_chunks::<4>().0 {
            rgb.extend_from_slice(&[red, green, blue]);
        }
    }
    Ok(rgb)
}

#[must_use]
pub const fn height() -> u32 {
    HEIGHT * 3 + GAP * 2
}

/// Draws `config` into a PNG at `path`.
///
/// # Errors
///
/// Fails if the file can't be written.
pub fn write(config: &Config, path: &Path) -> io::Result<()> {
    let rgb = render(config).map_err(io::Error::other)?;
    let mut out = BufWriter::new(File::create(path)?);
    png::write_rgb(&mut out, WIDTH, height(), &rgb)?;
    io::Write::flush(&mut out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_three_rows_of_the_default_config() {
        let rgb = render(&Config::default_config()).unwrap();
        assert_eq!(rgb.len(), (WIDTH * height() * 3) as usize);
        // Every row has something drawn on it, not just background.
        let row_bytes = (WIDTH * 3) as usize;
        for row in 0..3_usize {
            let top = row * (HEIGHT + GAP) as usize * row_bytes;
            let pixels = &rgb[top..top + HEIGHT as usize * row_bytes];
            assert!(
                pixels.iter().any(|&value| value > 150),
                "row {row} is empty"
            );
        }
    }

    #[test]
    fn the_function_row_goes_first_when_configured() {
        let (config, problems) = Config::parse("default_row = \"function\"\n");
        assert!(problems.is_empty());
        assert_eq!(rows(&config)[0], Layer::Function);
    }
}
