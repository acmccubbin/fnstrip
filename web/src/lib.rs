//! fnstrip's own drawing code for the project page: the page calls these functions and
//! shows the pixels, so its bar is drawn exactly as the renderer draws the real one.
//!
//! Exported with C names for WebAssembly, so the page needs no generated glue. The page
//! sets the state (theme, colours, extras buttons, levels, the pressed button) and feeds
//! the live faces (meter samples, audio, the camera picture), then asks for a row; each
//! `row` or `intro` call returns where its RGBA frame (2170x60) starts.

use std::cell::RefCell;
use std::time::Duration;

use fnstrip::about::{AboutButton, AboutPage, Tone};
use fnstrip::config::{SaverArt, SaverColours};
use fnstrip::framebuffer::{Rectangle, Rgb, Xrgb8888Frame};
use fnstrip::intro::Intro;
use fnstrip::meters::Meter;
use fnstrip::saver_page::{SaverButton, SaverPage};
use fnstrip::scenes::Scenes;
use fnstrip::spectrum::{FFT_SIZE, Spectrum, draw_mic_spectrum, face_bars};
use fnstrip::stock_slice::{
    ExtraIcon, FunctionKey, Layer, StockAction, StockBar, StockCapabilities, StockLevels,
};
use fnstrip::theme::{FaceTint, Theme};

const WIDTH: u32 = 2_170;
const HEIGHT: u32 = 60;
const BYTES: usize = (WIDTH * HEIGHT * 4) as usize;
/// An extras plate (and the play/pause button): 182x60.
const PLATE: usize = 182;
/// `ExtraIcon::NAMES` indexes the page feeds by name.
const BATTERY: usize = 7;
const TEMPERATURE: usize = 8;
const FAN: usize = 9;

struct Page {
    theme: Theme,
    extras: Vec<ExtraIcon>,
    levels: StockLevels,
    pressed: Option<StockAction>,
    /// Esc held towards the About page: how full its plate is, in thousandths.
    esc_hold: Option<u32>,
    /// One meter per meter icon (and the VPN), by `ExtraIcon::NAMES` index, fed by the page.
    meters: Vec<Option<Meter>>,
    /// Whether the battery is on power (for its lit look).
    powered: bool,
    /// The mic and the speakers (what's playing): their latest samples and spectra.
    audio: [(Vec<f32>, Spectrum); 2],
    /// The camera picture for its button, RGBA from the page, and whether there is one.
    camera: Vec<u8>,
    camera_ready: bool,
    /// The screensaver that was last started.
    saver: Option<(SaverArt, Scenes)>,
    /// The last row drawn (XRGB8888), for the startup animation to play over.
    row: Vec<u8>,
    /// What the page reads: RGBA.
    out: Vec<u8>,
    intro: Intro,
}

thread_local! {
    static PAGE: RefCell<Page> = RefCell::new(Page {
        theme: Theme::DEFAULT,
        extras: Vec::new(),
        levels: StockLevels::default(),
        pressed: None,
        esc_hold: None,
        meters: (0..ExtraIcon::NAMES.len())
            .map(|index| icon_at(index).and_then(|icon| Meter::new(icon, None, PLATE)))
            .collect(),
        powered: false,
        audio: [
            (vec![0.0; FFT_SIZE], Spectrum::new(face_bars(PLATE))),
            (vec![0.0; FFT_SIZE], Spectrum::new(face_bars(PLATE))),
        ],
        camera: vec![0; PLATE * HEIGHT as usize * 4],
        camera_ready: false,
        saver: None,
        row: vec![0; BYTES],
        out: vec![0; BYTES],
        intro: Intro::new(WIDTH, HEIGHT),
    });
}

// The page's clock (`performance.now()`, imported as `env.now_ms`): WebAssembly has none.
#[link(wasm_import_module = "env")]
unsafe extern "C" {
    safe fn now_ms() -> f64;
}

fn page_now() -> f64 {
    now_ms()
}

/// Call once after loading: gives fnstrip's code the page's clock.
#[unsafe(no_mangle)]
pub extern "C" fn start() {
    fnstrip::clock::set_source(page_now);
}

/// Theme `index` (in `Theme::NAMES` order), with no colour changes.
#[unsafe(no_mangle)]
pub extern "C" fn theme(index: u32) {
    let name = Theme::NAMES
        .get(index as usize)
        .copied()
        .unwrap_or("default");
    PAGE.with_borrow_mut(|page| page.theme = Theme::named(name).unwrap_or_default());
}

/// One `[colors]` change on top of the theme: `key` in `Theme::COLOR_NAMES` order, the
/// colour as 0xRRGGBB.
#[unsafe(no_mangle)]
pub extern "C" fn color(key: u32, rgb: u32) {
    let Some(name) = Theme::COLOR_NAMES.get(key as usize) else {
        return;
    };
    PAGE.with_borrow_mut(|page| {
        let _ = page.theme.set(name, &format!("#{:06x}", rgb & 0x00ff_ffff));
    });
}

/// The extras buttons, left to right in config order: `count` icons, each a 4-bit index
/// into `ExtraIcon::NAMES`, the first five in `first` (lowest bits first), the rest in
/// `rest`.
#[unsafe(no_mangle)]
pub extern "C" fn extras(count: u32, first: u32, rest: u32) {
    let icons = (0..count.min(10))
        .filter_map(|index| {
            let packed = if index < 5 { first } else { rest };
            icon_at(((packed >> ((index % 5) * 4)) & 0xf) as usize)
        })
        .collect();
    PAGE.with_borrow_mut(|page| page.extras = icons);
}

/// The levels, in percent (above 100: none). `flags`: bit 0 muted, bit 1 media playing,
/// bit 2 play/pause shows the speakers' spectrum.
#[unsafe(no_mangle)]
pub extern "C" fn levels(brightness: u32, keyboard: u32, volume: u32, flags: u32) {
    let percent = |value: u32| u8::try_from(value).ok().filter(|value| *value <= 100);
    PAGE.with_borrow_mut(|page| {
        page.levels.display_brightness = percent(brightness);
        page.levels.keyboard_backlight = percent(keyboard);
        page.levels.volume = percent(volume);
        page.levels.muted = flags & 1 != 0;
        page.levels.playing = flags & 2 != 0;
        page.levels.media_live = flags & 4 != 0;
    });
}

/// The extras row's state: bit `i` of `on` lights button `i` (the battery lights itself on
/// power); bit `i` of `live` shows its live face (meters, a lit VPN, camera, mic).
#[unsafe(no_mangle)]
pub extern "C" fn extras_state(on: u32, live: u32) {
    PAGE.with_borrow_mut(|page| {
        page.levels.extras_on = u16::try_from(on & 0x3ff).unwrap_or(0);
        page.levels.extras_live = u16::try_from(live & 0x3ff).unwrap_or(0);
    });
}

/// The button being touched: 0 none, 1 Esc, 2 previous, 3 play/pause, 4 next, 10 + n for
/// Fn key n (1 to 12), 100 + i for extras button i.
#[unsafe(no_mangle)]
pub extern "C" fn pressed(code: u32) {
    const KEYS: [FunctionKey; 12] = [
        FunctionKey::F1,
        FunctionKey::F2,
        FunctionKey::F3,
        FunctionKey::F4,
        FunctionKey::F5,
        FunctionKey::F6,
        FunctionKey::F7,
        FunctionKey::F8,
        FunctionKey::F9,
        FunctionKey::F10,
        FunctionKey::F11,
        FunctionKey::F12,
    ];
    let action = match code {
        1 => Some(StockAction::Escape),
        2 => Some(StockAction::MediaPrevious),
        3 => Some(StockAction::MediaPlayPause),
        4 => Some(StockAction::MediaNext),
        11..=22 => Some(StockAction::Function(KEYS[(code - 11) as usize])),
        100..=109 => u8::try_from(code - 100).ok().map(StockAction::Extra),
        _ => None,
    };
    PAGE.with_borrow_mut(|page| page.pressed = action);
}

// ---- Feeding the live faces ---------------------------------------------------------------

/// A sample for meter `icon` (`ExtraIcon::NAMES` index), in the meter's own units (see
/// `Meter::push_sample`).
#[unsafe(no_mangle)]
pub extern "C" fn meter_sample(icon: u32, first: f64, second: f64) {
    with_meter(icon as usize, |meter| meter.push_sample([first, second]));
}

/// A temperature sample in °C.
#[unsafe(no_mangle)]
pub extern "C" fn meter_celsius(celsius: f64) {
    with_meter(TEMPERATURE, |meter| meter.push_celsius(celsius));
}

/// The battery: charge 0 to 1, on power (0 or 1), hours to empty or full (below 0: not
/// known). Also adds the charge as a sample.
#[unsafe(no_mangle)]
pub extern "C" fn battery(level: f64, powered: u32, hours: f64) {
    with_meter(BATTERY, |meter| {
        meter.set_battery(level, powered != 0, (hours >= 0.0).then_some(hours));
        meter.push_sample([level, 0.0]);
    });
    PAGE.with_borrow_mut(|page| page.powered = powered != 0);
}

/// The fans' ranges in rpm.
#[unsafe(no_mangle)]
pub extern "C" fn fan_ranges(min1: f64, max1: f64, min2: f64, max2: f64) {
    with_meter(FAN, |meter| {
        meter.set_fan_ranges(&[(min1, max1), (min2, max2)]);
    });
}

/// The temperature in °F (1) or °C (0).
#[unsafe(no_mangle)]
pub extern "C" fn fahrenheit(on: u32) {
    PAGE.with_borrow_mut(|page| {
        if let Some(slot) = page.meters.get_mut(TEMPERATURE)
            && let Some(meter) = slot.take()
        {
            *slot = Some(meter.in_fahrenheit(on != 0));
        }
    });
}

/// Where the page writes the latest `FFT_SIZE` samples (mono, 48 kHz) of `which` audio:
/// 0 the mic, 1 the speakers.
#[unsafe(no_mangle)]
pub extern "C" fn audio_buffer(which: u32) -> *mut f32 {
    PAGE.with_borrow_mut(|page| page.audio[(which as usize).min(1)].0.as_mut_ptr())
}

/// Analyses `which` audio's samples, `dt` seconds after the last time.
#[unsafe(no_mangle)]
pub extern "C" fn audio_update(which: u32, dt: f32) {
    PAGE.with_borrow_mut(|page| {
        let which = (which as usize).min(1);
        let (samples, spectrum) = &mut page.audio[which];
        spectrum.analyse(samples);
        spectrum.settle_by(dt);
    });
}

/// Where the page writes the camera picture for its button: RGBA, 182x60.
#[unsafe(no_mangle)]
pub extern "C" fn camera_buffer() -> *mut u8 {
    PAGE.with_borrow_mut(|page| page.camera.as_mut_ptr())
}

/// Whether the camera buffer holds a picture.
#[unsafe(no_mangle)]
pub extern "C" fn camera_ready(ready: u32) {
    PAGE.with_borrow_mut(|page| page.camera_ready = ready != 0);
}

// ---- Drawing ------------------------------------------------------------------------------

/// Draws row `layer` (0 controls, 1 F-keys, 2 extras), live faces included, and returns its
/// RGBA frame.
#[unsafe(no_mangle)]
pub extern "C" fn row(layer: u32) -> *const u8 {
    let layer = match layer {
        1 => Layer::Function,
        2 => Layer::Extras,
        _ => Layer::Controls,
    };
    PAGE.with_borrow_mut(|page| {
        let all = StockCapabilities::DISPLAY_BRIGHTNESS
            | StockCapabilities::KEYBOARD_BACKLIGHT
            | StockCapabilities::AUDIO
            | StockCapabilities::MEDIA;
        let bar = StockBar::new(WIDTH, HEIGHT, all)
            .expect("bar size")
            .with_theme(page.theme)
            .with_extras(&page.extras);
        let mut levels = page.levels;
        // The battery shows its charge in its icon, and lights itself on power.
        if let Some(bars) = page.meters[BATTERY].as_ref().and_then(Meter::battery_bars) {
            levels.battery_bars = bars;
            if page.powered
                && let Some(index) = page.extras.iter().position(|i| *i == ExtraIcon::Battery)
            {
                levels.extras_on |= 1 << index;
            }
        }
        if layer != Layer::Extras {
            levels.extras_live = 0;
        }
        let pressed = page.pressed;
        draw(&mut page.row, |frame| {
            bar.render_pressed(frame, layer, levels, pressed)
        });
        if levels.extras_live != 0 {
            for (index, icon) in page.extras.clone().into_iter().enumerate() {
                let index = u8::try_from(index).unwrap_or(u8::MAX);
                if levels.extras_live & (1 << index) != 0
                    && let Some(bounds) = bar.extra_bounds(index)
                {
                    page.draw_face(icon, bounds);
                }
            }
            draw(&mut page.row, |frame| {
                bar.render_live_extras(frame, levels, pressed)
            });
        }
        if layer == Layer::Controls
            && levels.media_live
            && let Some(bounds) = bar.play_pause_bounds()
        {
            let tint = page.theme.face_tint(bounds.x, WIDTH);
            let (width, height) = (bounds.width as usize, bounds.height as usize);
            let spectrum = &page.audio[1].1;
            draw_mic_spectrum(
                plate_rows(&mut page.row, bounds),
                spectrum,
                width,
                height,
                tint,
            );
            draw(&mut page.row, |frame| bar.render_live_media(frame, pressed));
        }
        if let Some(per_mille) = page.esc_hold {
            draw(&mut page.row, |frame| {
                bar.draw_escape_hold(frame, per_mille)
            });
        }
        to_rgba(&page.row, &mut page.out);
        page.out.as_ptr()
    })
}

/// Esc held towards the About page: `held` 1 and its plate `per_mille` full, for the next
/// `row`s; `held` 0: not held.
#[unsafe(no_mangle)]
pub extern "C" fn esc_hold(held: u32, per_mille: u32) {
    PAGE.with_borrow_mut(|page| page.esc_hold = (held != 0).then_some(per_mille));
}

// ---- The About page (hold Esc for 3 seconds): the renderer's own --------------------------

const ABOUT_BUTTONS: [AboutButton; 4] = [
    AboutButton::Done,
    AboutButton::Website,
    AboutButton::Restart,
    AboutButton::Screensaver,
];

fn about_bar(page: &Page) -> StockBar {
    StockBar::new(WIDTH, HEIGHT, StockCapabilities::default())
        .expect("bar size")
        .with_theme(page.theme)
}

/// The About page, RGBA. `pressed`: 0 nothing, then 1 done, 2 the website (the logo and
/// text), 3 Restart, 4 Screensaver; `restarting` 1 while Restart runs; `buttons`: how many
/// extras buttons the config has.
#[unsafe(no_mangle)]
pub extern "C" fn about(pressed: u32, restarting: u32, buttons: u32) -> *const u8 {
    PAGE.with_borrow_mut(|page| {
        let bar = about_bar(page);
        let status = if restarting != 0 {
            "Restarting…".to_owned()
        } else {
            match buttons {
                1 => "config ✓ · 1 button".to_owned(),
                count => format!("config ✓ · {count} buttons"),
            }
        };
        let about = AboutPage {
            version: format!("{} · for T1Bridge {}", fnstrip::VERSION, fnstrip::T1BRIDGE),
            status,
            tone: Tone::Good,
            pressed: pressed
                .checked_sub(1)
                .and_then(|index| ABOUT_BUTTONS.get(index as usize).copied()),
        };
        let theme = page.theme;
        draw(&mut page.row, |frame| about.draw(frame, bar, theme));
        to_rgba(&page.row, &mut page.out);
        page.out.as_ptr()
    })
}

/// What's at `x` on the About page, numbered as `about`'s `pressed` (0: nothing).
#[unsafe(no_mangle)]
pub extern "C" fn about_hit(x: u32) -> u32 {
    PAGE.with_borrow(|page| {
        let about = AboutPage {
            version: String::new(),
            status: String::new(),
            tone: Tone::Good,
            pressed: None,
        };
        about
            .button_at(about_bar(page), f64::from(x))
            .and_then(|button| ABOUT_BUTTONS.iter().position(|b| *b == button))
            .map_or(0, |index| u32::try_from(index + 1).unwrap_or(0))
    })
}

impl Page {
    /// Extras button `icon`'s live face into its plate, as the renderer's live faces do.
    fn draw_face(&mut self, icon: ExtraIcon, bounds: Rectangle) {
        let tint = self.theme.face_tint(bounds.x, WIDTH);
        let (width, height) = (bounds.width as usize, bounds.height as usize);
        match icon {
            ExtraIcon::Camera => {
                if !self.camera_ready || width != PLATE {
                    return;
                }
                let rows = plate_rows(&mut self.row, bounds);
                for (row, source) in rows.zip(self.camera.as_chunks::<{ PLATE * 4 }>().0) {
                    for (pixel, rgba) in row
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(source.as_chunks::<4>().0)
                    {
                        let xrgb = [rgba[2], rgba[1], rgba[0], 0];
                        // A picture keeps its colours, except grey for mono.
                        *pixel = if tint == FaceTint::Grey {
                            tint.apply(xrgb)
                        } else {
                            xrgb
                        };
                    }
                }
            }
            ExtraIcon::Mic => {
                let spectrum = &self.audio[0].1;
                let rows = plate_rows(&mut self.row, bounds);
                draw_mic_spectrum(rows, spectrum, width, height, tint);
            }
            _ => {
                let Some(meter) = self
                    .meters
                    .get_mut(icon_index(icon))
                    .and_then(Option::as_mut)
                else {
                    return;
                };
                meter.set_tint(tint);
                meter.draw(plate_rows(&mut self.row, bounds), width, height);
            }
        }
    }
}

// ---- The Screensaver page (About page → Screensaver) and what it plays --------------------

/// The page has all but Omarchy's, which needs Omarchy's program.
fn saver_art(index: u32) -> SaverArt {
    SaverArt::ALL
        .get(index as usize)
        .copied()
        .filter(|art| *art != SaverArt::Omarchy)
        .unwrap_or(SaverArt::Plasma)
}

fn saver_colours(index: u32) -> &'static str {
    SaverColours::NAMES
        .get(index as usize)
        .copied()
        .unwrap_or("auto")
}

fn saver_button(code: u32) -> Option<SaverButton> {
    match code {
        1 => Some(SaverButton::Back),
        2 => Some(SaverButton::Switch),
        3 => Some(SaverButton::Colours),
        10.. => Some(SaverButton::Art(saver_art(code - 10))),
        _ => None,
    }
}

fn saver_state(on: bool, art: u32, colours: u32, pressed: u32) -> SaverPage {
    SaverPage {
        on,
        art: saver_art(art),
        colours: saver_colours(colours).to_owned(),
        omarchy: false,
        by_itself: true,
        pressed: saver_button(pressed),
    }
}

/// The Screensaver page, RGBA. `on`: 1 if it starts by itself; `art` and `colours`: which, in
/// `SaverArt::ALL` and `SaverColours::NAMES` order; `pressed`: as `saver_hit` numbers them.
#[unsafe(no_mangle)]
pub extern "C" fn saver_page(on: u32, art: u32, colours: u32, pressed: u32) -> *const u8 {
    PAGE.with_borrow_mut(|page| {
        let bar = about_bar(page);
        let theme = page.theme;
        let saver = saver_state(on != 0, art, colours, pressed);
        draw(&mut page.row, |frame| saver.draw(frame, bar, theme));
        to_rgba(&page.row, &mut page.out);
        page.out.as_ptr()
    })
}

/// What's at `x` on the Screensaver page: 0 nothing, 1 back, 2 off or on, 3 the colours,
/// 10 + n the screensaver n.
#[unsafe(no_mangle)]
pub extern "C" fn saver_hit(x: u32) -> u32 {
    PAGE.with_borrow(|page| {
        let hit = saver_state(false, 0, 0, 0).button_at(about_bar(page), f64::from(x));
        match hit {
            None => 0,
            Some(SaverButton::Back) => 1,
            Some(SaverButton::Switch) => 2,
            Some(SaverButton::Colours) => 3,
            Some(SaverButton::Art(art)) => SaverArt::ALL
                .iter()
                .position(|one| *one == art)
                .and_then(|index| u32::try_from(index).ok())
                .map_or(0, |index| index + 10),
        }
    })
}

/// How many sets of colours there are.
#[unsafe(no_mangle)]
pub extern "C" fn saver_colour_sets() -> u32 {
    u32::try_from(SaverColours::NAMES.len()).unwrap_or(1)
}

/// Starts screensaver `art` in `colours`, in the theme of now.
#[unsafe(no_mangle)]
pub extern "C" fn saver_start(art: u32, colours: u32) {
    PAGE.with_borrow_mut(|page| {
        let colours = SaverColours::named(saver_colours(colours)).unwrap_or(SaverColours::Own);
        let scenes = Scenes::new(WIDTH as usize, HEIGHT as usize, &colours, page.theme);
        page.saver = Some((saver_art(art), scenes));
    });
}

/// It, `ms` milliseconds after its start (RGBA), or null when none was started.
#[unsafe(no_mangle)]
pub extern "C" fn saver_frame(ms: u32) -> *const u8 {
    PAGE.with_borrow_mut(|page| {
        let Some((art, scenes)) = page.saver.as_mut() else {
            return std::ptr::null();
        };
        let since = Duration::from_millis(u64::from(ms));
        scenes.draw(*art, &mut page.row, since, 100);
        to_rgba(&page.row, &mut page.out);
        page.out.as_ptr()
    })
}

/// The startup animation at `ms` milliseconds, over the last row drawn; RGBA frame.
#[unsafe(no_mangle)]
pub extern "C" fn intro(ms: u32) -> *const u8 {
    PAGE.with_borrow_mut(|page| {
        let mut pixels = page.row.clone();
        page.intro
            .draw_at(&mut pixels, Duration::from_millis(u64::from(ms)));
        to_rgba(&pixels, &mut page.out);
        page.out.as_ptr()
    })
}

/// The startup animation's length, in milliseconds.
#[unsafe(no_mangle)]
pub extern "C" fn intro_ms() -> u32 {
    u32::try_from(fnstrip::intro::DURATION.as_millis()).unwrap_or(1_800)
}

/// The background colour of the current theme, as 0xRRGGBB (for the page's own fills).
#[unsafe(no_mangle)]
pub extern "C" fn background() -> u32 {
    PAGE.with_borrow(|page| {
        let Rgb { red, green, blue } = page.theme.background;
        u32::from(red) << 16 | u32::from(green) << 8 | u32::from(blue)
    })
}

/// Runs a stock bar drawing call on the whole frame.
fn draw<E: std::fmt::Debug>(
    pixels: &mut [u8],
    call: impl FnOnce(&mut Xrgb8888Frame<'_>) -> Result<(), E>,
) {
    let mut frame = Xrgb8888Frame::new(WIDTH, HEIGHT, WIDTH * 4, pixels).expect("frame");
    call(&mut frame).expect("draw");
}

fn icon_at(index: usize) -> Option<ExtraIcon> {
    ExtraIcon::NAMES
        .get(index)
        .and_then(|name| ExtraIcon::from_name(name))
}

fn icon_index(icon: ExtraIcon) -> usize {
    (0..ExtraIcon::NAMES.len())
        .find(|&index| icon_at(index) == Some(icon))
        .unwrap_or(usize::MAX)
}

fn with_meter(index: usize, change: impl FnOnce(&mut Meter)) {
    PAGE.with_borrow_mut(|page| {
        if let Some(meter) = page.meters.get_mut(index).and_then(Option::as_mut) {
            change(meter);
        }
    });
}

/// The rows of `bounds` in an XRGB8888 frame `WIDTH` pixels wide.
fn plate_rows(pixels: &mut [u8], bounds: Rectangle) -> impl Iterator<Item = &mut [u8]> {
    let (left, top) = (bounds.x as usize, bounds.y as usize);
    let (width, height) = (bounds.width as usize, bounds.height as usize);
    pixels
        .as_chunks_mut::<{ WIDTH as usize * 4 }>()
        .0
        .iter_mut()
        .skip(top)
        .take(height)
        .map(move |row| &mut row[left * 4..(left + width) * 4])
}

/// XRGB8888 (B, G, R, X) to the browser's RGBA.
fn to_rgba(xrgb: &[u8], rgba: &mut [u8]) {
    for (from, to) in xrgb
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgba.as_chunks_mut::<4>().0)
    {
        *to = [from[2], from[1], from[0], 255];
    }
}
