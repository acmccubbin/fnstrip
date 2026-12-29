//! `fnstrip --preview`: a config's rows drawn to a PNG by the renderer's own drawing
//! code, without the Touch Bar (to try a layout before installing it, or to show one in a
//! bug report). The meters show their plain plates; levels are made up. Custom buttons show
//! what their sources hold.

use std::fs::File;
use std::io::{self, BufWriter};
use std::path::Path;

use crate::config::{self, Config, CustomSource, ExtraConfig};
use crate::custom::{self, Face, Reader};
use crate::extras::{Faces, LiveFaces};
use crate::framebuffer::Xrgb8888Frame;
use crate::png;
use crate::stock_slice::{Layer, Menu, StockBar, StockCapabilities, StockLevels};

const WIDTH: u32 = 2_170;
const HEIGHT: u32 = 60;
/// Space between the rows, in the page's background grey.
const GAP: u32 = 8;
const GAP_RGB: [u8; 3] = [40, 40, 44];

/// The rows in the order the bar shows them: the default row, the other one (Fn held),
/// then the extras (Fn double-tapped; the menu and the config's further rows follow it).
#[must_use]
pub fn rows(config: &Config) -> [Layer; 3] {
    if config.function_row_first {
        [Layer::Function, Layer::Controls, Layer::Extras]
    } else {
        [Layer::Controls, Layer::Function, Layer::Extras]
    }
}

/// The custom buttons' faces, by row and button. One whose source is a command is only run with
/// `run_commands`; without, it shows its icon.
#[must_use]
pub fn faces(config: &Config, run_commands: bool) -> Vec<Vec<Option<Face>>> {
    config
        .all_rows()
        .map(|(name, extras)| row_faces(name, extras, run_commands))
        .collect()
}

fn row_faces(name: &str, extras: &[ExtraConfig], run_commands: bool) -> Vec<Option<Face>> {
    (1..)
        .zip(extras)
        .map(|(number, extra)| {
            let button = extra.custom.as_ref()?;
            if !run_commands && matches!(button.source, CustomSource::Command(_)) {
                eprintln!(
                    "fnstrip: row {name}, button {number}: its source_command is only run from your \
                     own config, so it shows no values"
                );
                return None;
            }
            let (face, error) = Reader::default().face(button, custom::now());
            if let Some(error) = error {
                eprintln!("fnstrip: row {name}, button {number}: {error}");
            }
            Some(face)
        })
        .collect()
}

/// The rows, stacked, as RGB: `WIDTH` wide, `height(config)` high.
///
/// # Errors
///
/// Only if the drawing code rejects the frame, which it doesn't at the bar's size.
pub fn render(config: &Config, faces: Vec<Vec<Option<Face>>>) -> Result<Vec<u8>, String> {
    let all = StockCapabilities::DISPLAY_BRIGHTNESS
        | StockCapabilities::KEYBOARD_BACKLIGHT
        | StockCapabilities::AUDIO
        | StockCapabilities::MEDIA;
    let base = StockBar::new(WIDTH, HEIGHT, all)
        .map_err(|error| format!("{error:?}"))?
        .with_theme(config.theme)
        .with_function_row_first(config.function_row_first)
        .with_level_buttons(config.level_buttons);
    let levels = StockLevels {
        display_brightness: Some(70),
        keyboard_backlight: Some(40),
        volume: Some(55),
        battery_bars: 3,
        ..StockLevels::default()
    };
    let mut rgb = Vec::with_capacity((WIDTH * height(config) * 3) as usize);
    let mut pixels = vec![0; (WIDTH * HEIGHT * 4) as usize];
    let mut faces = faces.into_iter();
    let fixed = rows(config).map(|layer| (layer, config.extras.as_slice()));
    let menu_buttons = config.menu_buttons();
    let menu = if menu_buttons.is_empty() {
        Menu::Empty
    } else {
        Menu::Rows
    };
    let menu = (Layer::Extras, menu_buttons.as_slice(), false, menu);
    let further = config.rows.iter().map(|row| {
        let subrow = row.name.contains('/');
        (Layer::Extras, row.extras.as_slice(), subrow, Menu::No)
    });
    let further = std::iter::once(menu).chain(further);
    let fixed = fixed.map(|(layer, extras)| (layer, extras, false, Menu::No));
    for (index, (layer, extras, subrow, menu)) in fixed.into_iter().chain(further).enumerate() {
        let icons: Vec<_> = extras.iter().map(|extra| extra.icon).collect();
        let bar = base
            .with_extras(&icons)
            .with_sides(config::sides(extras))
            .with_back(subrow)
            .with_menu(menu);
        let faces = match layer {
            Layer::Extras if menu != Menu::No => row_faces(config::MENU_ROW, extras, false),
            Layer::Extras => faces.next().unwrap_or_default(),
            Layer::Controls | Layer::Function | Layer::Locked => Vec::new(),
        };
        let custom: Vec<u8> = (0..)
            .zip(&faces)
            .filter(|(_, face)| face.is_some())
            .map(|(index, _)| index)
            .collect();
        let mut live_faces = LiveFaces::default();
        live_faces.set_theme(config.theme);
        live_faces.set_custom(Faces {
            generation: 1,
            faces,
        });
        let levels = StockLevels {
            extras_live: custom.iter().fold(0, |bits, index| bits | (1 << index)),
            ..levels
        };
        if index > 0 {
            for _ in 0..WIDTH * GAP {
                rgb.extend_from_slice(&GAP_RGB);
            }
        }
        let mut frame = Xrgb8888Frame::new(WIDTH, HEIGHT, WIDTH * 4, &mut pixels)
            .map_err(|error| format!("{error:?}"))?;
        bar.render_pressed(&mut frame, layer, levels, None)
            .map_err(|error| format!("{error:?}"))?;
        if layer == Layer::Extras {
            for &index in &custom {
                if let Some(bounds) = bar.extra_bounds(index) {
                    live_faces.draw(&mut pixels, WIDTH as usize * 4, index, bounds, WIDTH);
                }
            }
            let mut frame = Xrgb8888Frame::new(WIDTH, HEIGHT, WIDTH * 4, &mut pixels)
                .map_err(|error| format!("{error:?}"))?;
            bar.render_live_extras(&mut frame, levels, None)
                .map_err(|error| format!("{error:?}"))?;
        }
        // XRGB8888 is stored blue, green, red, unused.
        for &[blue, green, red, _] in pixels.as_chunks::<4>().0 {
            rgb.extend_from_slice(&[red, green, blue]);
        }
    }
    Ok(rgb)
}

#[must_use]
pub fn height(config: &Config) -> u32 {
    let further = u32::try_from(config.rows.len()).unwrap_or(0);
    HEIGHT * 4 + GAP * 3 + (HEIGHT + GAP) * further
}

/// Draws `config` into a PNG at `path`; `run_commands`: see [`faces`].
///
/// # Errors
///
/// Fails if the file can't be written.
pub fn write(config: &Config, run_commands: bool, path: &Path) -> io::Result<()> {
    let rgb = render(config, faces(config, run_commands)).map_err(io::Error::other)?;
    let mut out = BufWriter::new(File::create(path)?);
    png::write_rgb(&mut out, WIDTH, height(config), &rgb)?;
    io::Write::flush(&mut out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_the_rows_of_the_default_config_and_the_menu() {
        let mut config = Config::default_config();
        let rgb = render(&config, Vec::new()).unwrap();
        assert_eq!(rgb.len(), (WIDTH * height(&config) * 3) as usize);
        config.rows.push(config::RowConfig {
            file: "more.toml".into(),
            name: "more".to_owned(),
            settings: config::RowSettings::default(),
            extras: config.extras.clone(),
        });
        let taller = render(&config, Vec::new()).unwrap();
        assert_eq!(taller.len(), (WIDTH * 332 * 3) as usize);
        // Every row has something drawn on it, not just background.
        let row_bytes = (WIDTH * 3) as usize;
        for row in 0..4_usize {
            let top = row * (HEIGHT + GAP) as usize * row_bytes;
            let pixels = &rgb[top..top + HEIGHT as usize * row_bytes];
            assert!(
                pixels.iter().any(|&value| value > 150),
                "row {row} is empty"
            );
        }
    }

    #[test]
    fn custom_buttons_are_drawn_and_only_your_own_commands_run() {
        let (config, problems) = Config::parse(
            "[[extras]]\nicon = \"custom\"\nsource_command = \"echo load=97\"\n\
             label = \"load\"\nbar1 = \"{load}\"\nalert = 95\nside = \"left\"\n",
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(faces(&config, false), [[None]]);
        let drawn = faces(&config, true);
        assert_eq!(drawn[0][0].as_ref().unwrap().describe(), "load; 97%");
        // The alert's red, on the left half of the extras row.
        let rgb = render(&config, drawn).unwrap();
        let row_bytes = (WIDTH * 3) as usize;
        let last = &rgb[2 * (HEIGHT + GAP) as usize * row_bytes..][..HEIGHT as usize * row_bytes];
        assert!(last.chunks_exact(row_bytes).any(|row| {
            row[..row_bytes / 2]
                .as_chunks::<3>()
                .0
                .contains(&[235, 75, 60])
        }));
    }

    #[test]
    fn the_function_row_goes_first_when_configured() {
        let (config, problems) = Config::parse("default_row = \"function\"\n");
        assert!(problems.is_empty());
        assert_eq!(rows(&config)[0], Layer::Function);
    }
}
