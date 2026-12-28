//! The bar's screensavers, all but Omarchy's: they need nothing but the time, so the project
//! page's bar has them too.

// Pixel maths is f32; every float-to-int cast is clamped or wrapped into range first.
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]

use std::time::Duration;

use crate::config::{SaverArt, SaverColours};
use crate::theme::Theme;

/// In seconds: before the time is too large to be exact, which would show.
const STARTS_AGAIN: f32 = 3.0 * 3_600.0;
const PALETTE_SIZE: usize = 1024;
const STAR_COUNT: usize = 450;
const FIRE_STEPS_PER_SECOND: f32 = 60.0;

pub struct Scenes {
    width: usize,
    height: usize,
    stride: usize,
    /// The colours of the plasma and the ribbons, round and round.
    rainbow: Vec<[u8; 4]>,
    /// The fire's, from cold to hot.
    flame: Vec<[u8; 4]>,
    columns: Vec<f32>,
    ribbons: Vec<RibbonColumn>,
    stars: Vec<Star>,
    heat: Vec<u8>,
    fire_steps: u64,
    rng: u32,
}

#[derive(Clone, Copy, Default)]
struct RibbonColumn {
    centre: [f32; 3],
    colour: [[f32; 3]; 3],
}

struct Star {
    colour: [f32; 3],
}

impl Scenes {
    /// In these colours; `theme` is the bar's.
    #[must_use]
    pub fn new(width: usize, height: usize, colours: &SaverColours, theme: Theme) -> Self {
        let mut scenes = Self::plain(width, height);
        match colours {
            SaverColours::Own => {}
            SaverColours::Theme => scenes.set_colours(&theme.round()),
            SaverColours::These(colours) => scenes.set_colours(colours),
        }
        scenes
    }

    /// Draws `art` on the whole bar, `since` its start, at `speed` percent. There's no Omarchy
    /// here, so that's plasma.
    pub fn draw(&mut self, art: SaverArt, pixels: &mut [u8], since: Duration, speed: u32) {
        // What suits each on the bar, in percent of the speed it was written with.
        let calm = match art {
            SaverArt::Plasma | SaverArt::Omarchy => 25,
            SaverArt::Ribbons | SaverArt::Fire => 50,
            SaverArt::Starfield => 100,
        };
        let t = (since * speed * calm / 10_000).as_secs_f32() % STARTS_AGAIN;
        match art {
            SaverArt::Plasma | SaverArt::Omarchy => self.plasma(pixels, t),
            SaverArt::Ribbons => self.ribbons(pixels, t),
            SaverArt::Starfield => self.starfield(pixels, t),
            SaverArt::Fire => self.fire(pixels, t),
        }
    }

    fn plain(width: usize, height: usize) -> Self {
        let mut rng = 0x9E37_79B9;
        let stars = (0..STAR_COUNT)
            .map(|_| {
                let depth = unit(&mut rng);
                let hue = unit(&mut rng);
                let [blue, green, red, _] = hsv(hue, 0.35 * (1.0 - depth), 1.0);
                let brightness = 0.35 + 0.65 * depth;
                Star {
                    colour: [
                        f32::from(blue) * brightness,
                        f32::from(green) * brightness,
                        f32::from(red) * brightness,
                    ],
                }
            })
            .collect();
        Self {
            width,
            height,
            stride: width * 4,
            rainbow: (0..PALETTE_SIZE)
                .map(|i| hsv(i as f32 / PALETTE_SIZE as f32, 0.9, 1.0))
                .collect(),
            flame: (0..=255).map(flame_colour).collect(),
            columns: vec![0.0; width],
            ribbons: vec![RibbonColumn::default(); width],
            stars,
            heat: vec![0; width * height],
            fire_steps: 0,
            rng,
        }
    }

    /// Has them in these colours (red, green, blue), if there are any: the plasma and the
    /// ribbons go round them, the fire goes from black through them, and each star has one.
    fn set_colours(&mut self, colours: &[[u8; 3]]) {
        let Some(first) = colours.first() else {
            return;
        };
        let mut round = colours.to_vec();
        round.push(*first);
        for (i, colour) in self.rainbow.iter_mut().enumerate() {
            *colour = between(&round, i as f32 / PALETTE_SIZE as f32);
        }
        let mut up = vec![[0; 3]];
        up.extend_from_slice(colours);
        for (heat, colour) in self.flame.iter_mut().enumerate() {
            *colour = between(&up, heat as f32 / 255.0);
        }
        for (star, [red, green, blue]) in self.stars.iter_mut().zip(colours.iter().cycle()) {
            // As bright as it was.
            let brightness = star.colour.iter().copied().fold(0.0, f32::max) / 255.0;
            star.colour = [*blue, *green, *red].map(|value| f32::from(value) * brightness);
        }
    }

    /// Classic sine plasma over the whole bar: two column waves, a row wave, and moving rings,
    /// per pixel.
    fn plasma(&mut self, pixels: &mut [u8], t: f32) {
        for (x, column) in self.columns.iter_mut().enumerate() {
            let x = x as f32;
            *column = (x * 0.009 + t * 0.9).sin() + (x * 0.0031 - t * 0.43).sin();
        }
        let stride = self.stride;
        let height = self.height;
        let centre_x = self.columns.len() as f32 * (0.5 + 0.42 * (t * 0.23).sin());
        let centre_y = height as f32 * (0.5 + 0.5 * (t * 0.71).cos());
        let shift = t * 0.08;
        for (y, row) in pixels.chunks_exact_mut(stride).enumerate() {
            let dy = y as f32 - centre_y;
            let row_wave = (y as f32 * 0.07 + t * 1.7).sin();
            for (x, (pixel, column)) in row
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(&self.columns)
                .enumerate()
            {
                let dx = x as f32 - centre_x;
                let rings = ((dx * dx + dy * dy).sqrt() * 0.025 - t * 2.2).sin();
                let value = (column + row_wave + rings) / 8.0 + shift;
                *pixel = self.rainbow[palette_index(value)];
            }
        }
    }

    /// Three glowing sine ribbons drifting through the spectrum.
    fn ribbons(&mut self, pixels: &mut [u8], t: f32) {
        const RIBBONS: [(f32, f32, f32); 3] =
            [(0.004, 0.7, 0.0), (0.0061, -0.9, 2.1), (0.0023, 1.3, 4.2)];
        let middle = self.height as f32 / 2.0;
        for (x, column) in self.ribbons.iter_mut().enumerate() {
            let x = x as f32;
            for (i, (frequency, speed, phase)) in RIBBONS.into_iter().enumerate() {
                column.centre[i] = middle
                    + middle * 0.8 * (x * frequency + t * speed + phase).sin()
                    + 3.0 * (x * 0.031 - t * 3.0 + phase).sin();
                let hue = i as f32 / 3.0 + x / self.width as f32 * 0.5 + t * 0.05;
                let [blue, green, red, _] = self.rainbow[palette_index(hue)];
                column.colour[i] = [f32::from(blue), f32::from(green), f32::from(red)];
            }
        }
        for (y, row) in pixels
            .chunks_exact_mut(self.stride)
            .take(self.height)
            .enumerate()
        {
            let y = y as f32;
            for (pixel, column) in row.as_chunks_mut::<4>().0.iter_mut().zip(&self.ribbons) {
                let mut sum = [24.0, 6.0, 8.0];
                for (centre, colour) in column.centre.iter().zip(&column.colour) {
                    let distance = y - centre;
                    let glow = 1.0 / (1.0 + distance * distance * 0.04);
                    for (channel, value) in sum.iter_mut().zip(colour) {
                        *channel += value * glow;
                    }
                }
                *pixel = [
                    sum[0].min(255.0) as u8,
                    sum[1].min(255.0) as u8,
                    sum[2].min(255.0) as u8,
                    0,
                ];
            }
        }
    }

    /// Stars flying out from the middle to both ends, faster and brighter as they come nearer.
    fn starfield(&self, pixels: &mut [u8], t: f32) {
        /// How far one gets towards the viewer in a second, of the whole way.
        const RATE: f32 = 0.12;
        /// The way its tail shows, of the whole way.
        const TAIL: f32 = 0.018;
        /// How near one comes: 1 is where it starts.
        const NEAREST: f32 = 0.1;
        pixels.fill(0);
        let (middle, centre) = (self.width as f32 / 2.0, self.height as f32 / 2.0);
        for (index, star) in self.stars.iter().take(STAR_COUNT).enumerate() {
            // Each starts at its own time, and somewhere else each time round.
            let way = t * RATE + index as f32 / STAR_COUNT as f32;
            let mut place = (index as u32 + 1).wrapping_mul(0x9E37_79B1)
                ^ (way as u32 + 1).wrapping_mul(0x85EB_CA6B);
            place |= 1;
            for _ in 0..3 {
                next_random(&mut place);
            }
            let across = (unit(&mut place) - 0.5) * middle * 0.6;
            let up = (unit(&mut place) - 0.5) * centre * 0.6;
            let far = 1.0 - way.fract() * (1.0 - NEAREST);
            let at = |far: f32| (middle + across / far, centre + up / far);
            let ((x, y), (from_x, from_y)) = (at(far), at((far + TAIL).min(1.0)));
            let steps = (x - from_x).abs().ceil().clamp(1.0, 200.0);
            let near = 1.0 - far;
            for step in 0..=steps as usize {
                let along = step as f32 / steps;
                let x = from_x + (x - from_x) * along;
                let y = from_y + (y - from_y) * along;
                if x < 0.0 || y < 0.0 || x as usize >= self.width || y as usize >= self.height {
                    continue;
                }
                let (x, y) = (x as usize, y as usize);
                let light = (near * 1.6).min(1.0) * along;
                add_pixel(pixels, self.stride, x, y, star.colour, light);
                if near > 0.5 && y + 1 < self.height {
                    add_pixel(pixels, self.stride, x, y + 1, star.colour, light * 0.7);
                }
            }
        }
    }

    /// Cellular fire: heat rises from a flickering bottom row and cools as it climbs.
    fn fire(&mut self, pixels: &mut [u8], t: f32) {
        let target = (t * FIRE_STEPS_PER_SECOND) as u64;
        let steps = target.saturating_sub(self.fire_steps).min(4);
        self.fire_steps = target;
        for _ in 0..steps {
            self.fire_step();
        }
        for (row, heat) in pixels
            .chunks_exact_mut(self.stride)
            .take(self.height)
            .zip(self.heat.chunks_exact(self.width))
        {
            for (pixel, &heat) in row.as_chunks_mut::<4>().0.iter_mut().zip(heat) {
                *pixel = self.flame[usize::from(heat)];
            }
        }
    }

    fn fire_step(&mut self) {
        let (width, height) = (self.width, self.height);
        if width < 3 || height < 3 {
            return;
        }
        let bottom = (height - 1) * width;
        for cell in &mut self.heat[bottom..] {
            *cell = if next_random(&mut self.rng).is_multiple_of(3) {
                255
            } else {
                90
            };
        }
        for y in 0..height - 1 {
            let below = (y + 1) * width;
            let below_two = (y + 2).min(height - 1) * width;
            for x in 0..width {
                let left = if x == 0 { width - 1 } else { x - 1 };
                let right = if x + 1 == width { 0 } else { x + 1 };
                let sum = u32::from(self.heat[below + left])
                    + u32::from(self.heat[below + x])
                    + u32::from(self.heat[below + right])
                    + u32::from(self.heat[below_two + x]);
                let decay = next_random(&mut self.rng) % 6;
                self.heat[y * width + x] = (sum / 4).saturating_sub(decay) as u8;
            }
        }
    }
}

/// The colour at `position` (0 to 1) along these, as a pixel.
fn between(colours: &[[u8; 3]], position: f32) -> [u8; 4] {
    let last = colours.len() - 1;
    let along = position.clamp(0.0, 1.0) * last as f32;
    let index = (along as usize).min(last);
    let (from, to) = (colours[index], colours[(index + 1).min(last)]);
    let part = along - index as f32;
    let mix = |i: usize| {
        (f32::from(from[i]) + (f32::from(to[i]) - f32::from(from[i])) * part).round() as u8
    };
    [mix(2), mix(1), mix(0), 0]
}

fn add_pixel(pixels: &mut [u8], stride: usize, x: usize, y: usize, colour: [f32; 3], amount: f32) {
    let offset = y * stride + x * 4;
    for (channel, value) in pixels[offset..offset + 3].iter_mut().zip(colour) {
        *channel = (f32::from(*channel) + value * amount).min(255.0) as u8;
    }
}

/// Wraps any value onto the palette (period 1.0).
fn palette_index(value: f32) -> usize {
    ((value - value.floor()) * PALETTE_SIZE as f32) as usize % PALETTE_SIZE
}

/// HSV (all 0–1) to an XRGB8888 pixel (bytes B, G, R, X).
fn hsv(hue: f32, saturation: f32, value: f32) -> [u8; 4] {
    let channel = |offset: f32| {
        let k = (offset + hue * 6.0).rem_euclid(6.0);
        let ramp = (k.min(4.0 - k)).clamp(0.0, 1.0);
        ((value - value * saturation * ramp) * 255.0).round() as u8
    };
    [channel(1.0), channel(3.0), channel(5.0), 0]
}

/// Black → deep red → orange → yellow → white.
fn flame_colour(heat: usize) -> [u8; 4] {
    let heat = heat as f32 / 255.0;
    let red = (heat * 3.0).min(1.0);
    let green = (heat * 3.0 - 1.0).clamp(0.0, 1.0);
    let blue = (heat * 3.0 - 2.0).clamp(0.0, 1.0);
    [
        (blue * 255.0) as u8,
        (green * 255.0) as u8,
        (red * 255.0) as u8,
        0,
    ]
}

fn next_random(state: &mut u32) -> u32 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    *state
}

fn unit(state: &mut u32) -> f32 {
    (next_random(state) >> 8) as f32 / (1 << 24) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_replace_the_rainbow_and_the_flames() {
        let mut scenes = Scenes::plain(100, 60);
        let rainbow = scenes.rainbow.clone();
        scenes.set_colours(&[]);
        assert_eq!(scenes.rainbow, rainbow);
        scenes.set_colours(&[[200, 100, 0], [0, 0, 80]]);
        assert_eq!(scenes.rainbow[0], [0, 100, 200, 0]);
        assert_eq!(scenes.rainbow[PALETTE_SIZE / 2], [80, 0, 0, 0]);
        assert_eq!(scenes.flame[0], [0; 4]);
        assert_eq!(scenes.flame[255], [80, 0, 0, 0]);
        assert!(scenes.stars.iter().all(|star| star.colour[1] <= 100.0));
    }
}
