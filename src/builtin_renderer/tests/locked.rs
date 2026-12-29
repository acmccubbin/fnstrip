use super::*;
use std::sync::atomic::{AtomicU8, Ordering};

const UNLOCKED: u8 = 0;
const LOCKED: u8 = 1;
const SILENT: u8 = 2;

/// A bar on Omarchy, say, with a lock screen the test turns on and off: the watcher only asks
/// again by itself after a second, so a test sees the bar as it is before that.
struct Bar {
    session: RendererSession,
    screen: Arc<AtomicU8>,
    ms: u64,
    marker: std::path::PathBuf,
    connection: HardwareConnection,
    /// The service's end, open so that keys can be sent.
    _service: OwnedFd,
}

/// The middle of the extras row's only button, and of the padlock's plate.
const BUTTON: u32 = 280;
const PADLOCK: u32 = 1_300;
const VOLUME: u32 = 1_900;
const ESC: u32 = 60;

impl Bar {
    fn new(name: &str) -> Self {
        let all = StockCapabilities::DISPLAY_BRIGHTNESS
            | StockCapabilities::KEYBOARD_BACKLIGHT
            | StockCapabilities::AUDIO
            | StockCapabilities::MEDIA;
        let mut session = RendererSession::new(
            DisplayDimensions::new(2_170, 60).expect("bar size"),
            RequestIds { next: 2 },
            all,
        )
        .expect("session");
        // Not this machine's, which can change during a test.
        session.light = |_| Some(50);
        let marker =
            std::env::temp_dir().join(format!("fnstrip-lock-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let (config, problems) = Config::parse(&format!(
            "[[extras]]\nicon = \"mic\"\ncommand = \"touch '{}'\"\n",
            marker.display()
        ));
        assert!(problems.is_empty(), "{problems:?}");
        session.set_rows(
            &[("main".to_owned(), Extras::start("main", config.extras))],
            false,
        );
        let screen = Arc::new(AtomicU8::new(UNLOCKED));
        let asked = Arc::clone(&screen);
        session.lock = LockWatch::with("%H:%M", move || match asked.load(Ordering::SeqCst) {
            SILENT => Err("test".to_owned()),
            state => Ok(state == LOCKED),
        })
        .map(Arc::new);
        assert!(!session.check_lock());
        let (connection, service) = t1_platform::seqpacket::pair_for_test().expect("socket pair");
        Self {
            session,
            screen,
            ms: 1_000,
            marker,
            connection: HardwareConnection::new(connection),
            _service: service,
        }
    }

    fn screen(&self, state: u8) {
        self.screen.store(state, Ordering::SeqCst);
    }

    /// As the main loop does, `ms` later.
    fn wait(&mut self, ms: u64) {
        self.ms += ms;
        self.session
            .advance(Duration::from_millis(self.ms), &self.connection, None)
            .expect("advance");
    }

    fn input(&mut self, fn_pressed: bool, touch: Option<u32>) -> Vec<StockAction> {
        self.wait(20);
        let contacts = touch.map(|x| contact(1, x, 30)).into_iter().collect();
        let outcome = self
            .session
            .observe_input(raw_input(self.ms * 1_000_000, fn_pressed, contacts))
            .expect("input");
        if outcome.blocked {
            self.session.shake();
        }
        for &action in &outcome.actions {
            self.session
                .dispatch(action, &self.connection, None)
                .expect("dispatch");
        }
        outcome.actions
    }

    fn tap(&mut self, x: u32) -> Vec<StockAction> {
        let mut actions = self.input(false, Some(x));
        actions.extend(self.input(false, None));
        actions
    }

    fn double_tap_fn(&mut self) {
        for pressed in [true, false, true, false] {
            self.input(pressed, None);
        }
    }

    /// Whether the button's command ran, given time to.
    fn ran(&self) -> bool {
        let deadline = Instant::now() + Duration::from_millis(700);
        while Instant::now() < deadline {
            if self.marker.exists() {
                let _ = std::fs::remove_file(&self.marker);
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn pixels(&mut self) -> Vec<u8> {
        self.session.render().expect("frame");
        self.session.frame.as_mut_slice().to_vec()
    }
}

/// What happened on 2026-12-28: the lid opens on the row that showed, and a tap comes before
/// the bar has heard that the computer is locked.
#[test]
fn a_tap_before_the_bar_knows_its_locked_runs_nothing() {
    let mut bar = Bar::new("gap");
    bar.double_tap_fn();
    assert_eq!(bar.tap(BUTTON), [StockAction::Extra(0)]);
    assert!(bar.ran(), "unlocked, it works");

    bar.screen(LOCKED);
    assert!(!bar.session.locked, "it hasn't heard");
    assert_eq!(bar.tap(BUTTON), [StockAction::Extra(0)]);
    assert!(bar.session.locked, "the tap asked");
    assert!(!bar.ran());
}

#[test]
fn a_tap_runs_nothing_once_the_answers_stop() {
    let mut bar = Bar::new("silent");
    bar.double_tap_fn();
    bar.screen(SILENT);
    bar.tap(BUTTON);
    assert!(!bar.ran());
}

#[test]
fn locked_only_esc_and_the_sliders_work() {
    let mut bar = Bar::new("bar");
    bar.double_tap_fn();
    bar.screen(LOCKED);
    assert!(bar.session.check_lock());
    assert!(!bar.session.extras_visible || bar.session.input.layer() == Layer::Locked);

    // Where the button was: brightness now.
    let actions = bar.tap(BUTTON);
    assert!(
        actions
            .iter()
            .all(|action| matches!(action, StockAction::SetLevel(SliderKind::Brightness, _))),
        "{actions:?}"
    );
    assert!(!bar.ran());
    assert!(matches!(
        bar.tap(VOLUME)[..],
        [StockAction::SetLevel(SliderKind::Volume, _)]
    ));
    assert_eq!(bar.tap(ESC), [StockAction::Escape]);
    assert_eq!(bar.session.shaken_at, None);

    assert!(bar.tap(PADLOCK).is_empty());
    assert!(bar.session.shaken_at.is_some());
    assert!(!bar.session.is_idle());
    bar.wait(1_000);
    assert_eq!(bar.session.shaken_at, None);

    // Neither Fn's rows and menu, nor About.
    bar.double_tap_fn();
    assert_eq!(bar.session.input.layer(), Layer::Locked);
    bar.input(false, Some(ESC));
    bar.wait(5_000);
    assert!(bar.session.about.is_none());
    assert_eq!(bar.input(false, None), [StockAction::Escape]);
    // Held, Fn has the F-keys, as on a keyboard.
    bar.input(true, None);
    assert_eq!(bar.session.input.layer(), Layer::Function);
}

#[test]
fn unlocking_opens_the_padlock_and_the_row_comes_back() {
    let mut bar = Bar::new("opening");
    bar.double_tap_fn();
    let row = bar.pixels();
    bar.screen(LOCKED);
    bar.session.check_lock();
    let locked = bar.pixels();
    assert_ne!(locked, row);
    // Under a Touch ID prompt, which has to fade first.
    bar.session
        .set_overlay(Some(OverlayState::Authenticate), None);
    bar.wait(500);
    bar.screen(UNLOCKED);
    assert!(!bar.session.check_lock());
    bar.wait(20);
    assert_eq!(bar.session.opening, Some(OpeningBar::Waiting));
    bar.session.set_overlay(None, None);
    bar.wait(200);
    bar.wait(20);
    assert!(matches!(bar.session.opening, Some(OpeningBar::Since(_))));
    bar.wait(100);
    assert_ne!(bar.pixels(), row);
    bar.wait(1_000);
    assert_eq!(bar.session.opening, None);
    assert_eq!(bar.session.input.layer(), Layer::Extras);
    assert_eq!(bar.pixels(), row);
    bar.tap(BUTTON);
    assert!(bar.ran());
}

#[test]
fn a_touch_skips_the_opening_and_presses_nothing() {
    let mut bar = Bar::new("skip");
    bar.double_tap_fn();
    bar.screen(LOCKED);
    bar.session.check_lock();
    bar.screen(UNLOCKED);
    bar.session.check_lock();
    assert!(bar.tap(BUTTON).is_empty());
    assert_eq!(bar.session.opening, None);
    assert!(!bar.ran());
}

#[test]
fn locking_closes_about_and_the_screensaver_page() {
    let mut bar = Bar::new("about");
    bar.session.open_about();
    assert!(bar.session.about.is_some());
    bar.screen(LOCKED);
    // Its buttons ask too.
    bar.session.about_action(AboutButton::Screensaver);
    assert!(bar.session.about.is_none() && bar.session.saver_page.is_none());
    bar.session.open_about();
    assert!(bar.session.about.is_none());

    bar.screen(UNLOCKED);
    bar.session.check_lock();
    bar.session.open_saver_page(true);
    assert!(bar.session.saver_page.is_some());
    bar.screen(LOCKED);
    bar.session.saver_action(SaverButton::Art(SaverArt::Fire));
    assert!(bar.session.saver_page.is_none() && !bar.session.saver_shows());
    assert_eq!(bar.session.saver_choice.look.art, SaverArt::Plasma);
}

#[test]
fn a_dark_bar_stays_dark_when_it_locks() {
    let mut bar = Bar::new("dark");
    bar.session.set_desktop_state(DesktopState {
        capabilities: DesktopCapabilities::DISPLAY_POWER,
        display_off: true,
        ..DesktopState::default()
    });
    bar.screen(LOCKED);
    bar.session.check_lock();
    assert!(bar.pixels().iter().all(|byte| *byte == 0));
    bar.screen(UNLOCKED);
    bar.session.check_lock();
    assert_eq!(bar.session.opening, None);
    assert!(bar.pixels().iter().all(|byte| *byte == 0));
}

/// 2026-12-28, 09:38:13: the driver lost the one frame that would have lit the bar again.
#[test]
fn a_frame_is_sent_again_in_case_the_panel_lost_it() {
    let mut bar = Bar::new("repeat");
    bar.session.registered = true;
    let mut sent = 0;
    for _ in 0..1_000 {
        bar.wait(20);
        if bar.session.in_flight.take().is_some() {
            sent += 1;
        }
        bar.session.pending.clear();
    }
    assert_eq!(sent, 1 + REPEATS.len());
    assert!(bar.session.is_idle());
}

/// 2026-12-28, 09:52:10: the frame that locked the bar was lost, and so were the next ones, for
/// seconds: the row from before stayed.
#[test]
fn a_lost_frame_is_sent_again_until_one_gets_through() {
    let mut bar = Bar::new("lost");
    bar.session.registered = true;
    let mut sent = 0;
    for _ in 0..110 {
        bar.wait(10);
        if bar.session.in_flight.take().is_some() {
            sent += 1;
            bar.session.frame_came_back(Duration::from_millis(3));
        }
        bar.session.pending.clear();
    }
    assert!(sent >= 100, "{sent}");
    // Then less often, and the bar may rest in between.
    assert!(bar.session.lost >= LOST_IN_A_ROW && bar.session.is_idle());

    bar.wait(250);
    assert!(bar.session.in_flight.take().is_some());
    bar.session.frame_came_back(Duration::from_millis(18));
    assert_eq!(bar.session.lost, 0);
    bar.wait(25);
    assert!(bar.session.in_flight.is_none(), "it got through");
}

/// Omarchy asks for a finger as soon as it locks, so the prompt can't take the whole bar.
#[test]
fn a_touch_id_prompt_leaves_the_padlock_and_sliders() {
    let mut bar = Bar::new("prompt");
    bar.screen(LOCKED);
    bar.session.check_lock();
    bar.session
        .set_overlay(Some(OverlayState::Authenticate), None);
    bar.wait(500);
    let prompt = bar.pixels();
    // The same moment without it.
    let shown = std::mem::take(&mut bar.session.overlay_visual_state);
    let opacity = std::mem::take(&mut bar.session.overlay_opacity);
    let locked = bar.pixels();
    bar.session.overlay_visual_state = shown;
    bar.session.overlay_opacity = opacity;
    assert_ne!(prompt, locked);
    let from = bar.session.stock.lock_right();
    let row = bar.session.stride as usize;
    for (a, b) in locked.chunks(row).zip(prompt.chunks(row)) {
        assert_eq!(a[..from as usize * 4], b[..from as usize * 4]);
    }

    let brightness = bar.tap(BUTTON);
    assert!(
        matches!(
            brightness[..],
            [StockAction::SetLevel(SliderKind::Brightness, _)]
        ),
        "{brightness:?}"
    );
    assert_eq!(bar.tap(ESC), [StockAction::Escape]);
    assert!(bar.tap(PADLOCK).is_empty());
    assert!(bar.session.shaken_at.is_some());
    // The volume is under the prompt.
    for x in [from + 5, 1_700, VOLUME] {
        assert!(bar.tap(x).is_empty(), "at {x}");
        // The tap may have hidden it (see below): the next one is for a prompt, too.
        bar.session.prompt_hidden = false;
        bar.session
            .set_overlay(Some(OverlayState::Authenticate), None);
    }
    // The F-keys don't show, so they don't work.
    bar.input(true, None);
    assert!(bar.input(true, Some(PADLOCK)).is_empty());
    assert!(bar.input(true, None).is_empty());
    bar.input(false, None);

    // Unlocked, a prompt has all but Esc again.
    bar.session.set_overlay(None, None);
    bar.screen(UNLOCKED);
    bar.session.check_lock();
    bar.wait(500);
    bar.wait(2_000);
    bar.session
        .set_overlay(Some(OverlayState::Authenticate), None);
    bar.wait(500);
    assert!(bar.tap(BUTTON).is_empty());
}

/// 2026-12-28: its ✕ seemed to do nothing, as Omarchy's lock screen asks again at once.
#[test]
fn a_tap_on_a_locked_bars_prompt_hides_it() {
    let asks = |bar: &mut Bar| {
        // As the renderer does all the time, and the lock screen after each try.
        for state in [
            None,
            Some(OverlayState::Retry),
            Some(OverlayState::Authenticate),
        ] {
            bar.session.set_overlay(state, None);
            bar.wait(50);
        }
        bar.session.overlay_state
    };
    let volume_up = [StockAction::StepVolume(StepDirection::Up)];
    let prompt = Some(OverlayState::Authenticate);
    // On the prompt's words, over the volume's + button.
    let words = 2_050;
    let mut bar = Bar::new("hide");
    bar.session.set_level_buttons(LevelButtons {
        volume: true,
        ..LevelButtons::default()
    });
    bar.screen(LOCKED);
    bar.session.check_lock();
    assert_eq!(asks(&mut bar), prompt);

    // The tap that hides it does nothing else, however long it takes.
    assert!(bar.input(false, Some(words)).is_empty());
    assert_eq!(bar.session.overlay_state, None);
    for _ in 0..10 {
        bar.wait(100);
        assert!(bar.input(false, Some(words)).is_empty());
        assert!(bar.session.input.pressed().is_none());
    }
    assert!(bar.input(false, None).is_empty());
    assert_eq!(asks(&mut bar), None, "it stays hidden");
    assert_eq!(bar.tap(words), volume_up);
    // It's as locked as before.
    assert!(bar.tap(PADLOCK).is_empty());
    assert!(bar.session.locked && bar.session.shaken_at.is_some());

    // Without the prompt, the F-keys show while Fn is held, and only then.
    bar.session.input.fn_taps.hold_stays = true;
    bar.input(true, None);
    assert_eq!(bar.session.input.layer(), Layer::Function);
    bar.wait(2_000);
    bar.input(false, None);
    assert_eq!(bar.session.input.layer(), Layer::Locked);
    bar.double_tap_fn();
    assert_eq!(bar.session.input.layer(), Layer::Locked);

    // The screen went off: whoever wakes it sees the prompt.
    screen_power(&mut bar, DesktopCapabilities::DISPLAY_POWER, true);
    screen_power(&mut bar, DesktopCapabilities::DISPLAY_POWER, false);
    assert_eq!(asks(&mut bar), prompt);

    // So does the next lock.
    bar.tap(words);
    assert_eq!(asks(&mut bar), None);
    bar.screen(UNLOCKED);
    bar.session.check_lock();
    bar.screen(LOCKED);
    bar.session.check_lock();
    assert_eq!(asks(&mut bar), prompt);

    // Unlocked, it's a real cancel, and the prompt goes when T1Bridge says so.
    bar.screen(UNLOCKED);
    bar.session.check_lock();
    bar.wait(3_000);
    assert_eq!(asks(&mut bar), prompt);
    bar.input(false, Some(words));
    assert_eq!(bar.session.overlay_state, prompt);
}

/// The screen locks between a tap and its command, or under a finger that holds.
#[test]
fn a_tap_that_waits_and_a_hold_run_nothing_once_locked() {
    let mut bar = Bar::new("presses");
    let marker = bar.marker.display().to_string();
    let press = |key: &str| format!("{key} = \"touch '{marker}'\"\n");
    let (config, problems) = Config::parse(&format!(
        "[[extras]]\nicon = \"mic\"\n{}{}{}",
        press("command"),
        press("hold_command"),
        press("double_tap_command")
    ));
    assert!(problems.is_empty(), "{problems:?}");
    let row = Extras::start("main", config.extras);
    bar.session.set_rows(&[("main".to_owned(), row)], false);
    for state in [LOCKED, SILENT] {
        bar.screen(UNLOCKED);
        bar.session.check_lock();
        bar.session.show_row(Some("main")).unwrap();
        // The padlock's opening begins, and ends.
        bar.wait(2_000);
        bar.wait(2_000);
        bar.tap(BUTTON);
        assert!(bar.session.presses.waiting.is_some());
        bar.screen(state);
        bar.wait(400);
        assert!(bar.session.presses.waiting.is_none());
        assert!(!bar.ran());

        bar.screen(UNLOCKED);
        bar.session.check_lock();
        bar.session.show_row(Some("main")).unwrap();
        // The padlock's opening begins, and ends.
        bar.wait(2_000);
        bar.wait(2_000);
        bar.input(false, Some(BUTTON));
        assert!(bar.session.presses.down.is_some());
        bar.screen(state);
        bar.wait(600);
        bar.input(false, None);
        assert!(!bar.ran());
    }
    // As a check of the test: unlocked, it does run.
    bar.screen(UNLOCKED);
    bar.session.check_lock();
    bar.session.show_row(Some("main")).unwrap();
    bar.wait(2_000);
    bar.wait(2_000);
    bar.input(false, Some(BUTTON));
    bar.wait(600);
    assert!(bar.ran());
}

#[test]
fn a_locked_bar_shows_no_row_from_outside() {
    let mut bar = Bar::new("row");
    for state in [LOCKED, SILENT] {
        bar.screen(state);
        for name in [Some("main"), None] {
            assert!(bar.session.show_row(name).is_err());
        }
        assert_eq!(bar.session.input.layer(), Layer::Locked);
    }
    bar.screen(UNLOCKED);
    bar.session.check_lock();
    assert_eq!(bar.session.input.fn_taps.row, None, "nor once unlocked");
    assert_eq!(bar.session.show_row(Some("main")), Ok(()));
    assert_eq!(bar.session.input.layer(), Layer::Extras);
}

/// The middle of the keyboard light's slider.
const KEYBOARD: u32 = 800;

/// How often the desktop hears of touches.
fn count_activity(bar: &mut Bar) -> std::sync::mpsc::Receiver<()> {
    let (said, heard) = std::sync::mpsc::channel();
    bar.session.activity = Activity::with(move || {
        let _ = said.send(());
        Ok(())
    })
    .map(Arc::new);
    heard
}

fn heard(activity: &std::sync::mpsc::Receiver<()>) -> bool {
    activity.recv_timeout(Duration::from_millis(100)).is_ok()
}

fn screen_power(bar: &mut Bar, capabilities: DesktopCapabilities, off: bool) {
    bar.session.set_desktop_state(DesktopState {
        capabilities,
        display_off: off,
        ..DesktopState::default()
    });
}

/// 2026-12-28: the screen went off under a finger that was moving a slider.
#[test]
fn a_touch_counts_as_using_the_computer_while_it_lasts() {
    let mut bar = Bar::new("activity");
    let activity = count_activity(&mut bar);
    bar.wait(5_000);
    assert!(!heard(&activity), "nobody's there");

    bar.input(false, Some(KEYBOARD));
    assert!(heard(&activity), "at once");
    bar.input(false, Some(KEYBOARD + 10));
    assert!(!heard(&activity), "not for every move");
    bar.wait(1_000);
    assert!(heard(&activity));
    bar.wait(1_000);
    assert!(heard(&activity), "held still");
    bar.wait(30_000);
    assert!(!heard(&activity), "something lies on the bar");
    bar.input(false, None);
    bar.wait(5_000);
    assert!(!heard(&activity));

    // The screen goes off anyway, on purpose: the finger that's there doesn't light it, but a
    // new touch does, and presses nothing.
    bar.input(false, Some(KEYBOARD));
    assert!(heard(&activity));
    screen_power(&mut bar, DesktopCapabilities::DISPLAY_POWER, true);
    bar.wait(1_500);
    assert!(!heard(&activity));
    bar.input(false, None);
    assert!(bar.input(false, Some(ESC)).is_empty());
    assert!(heard(&activity));
    assert!(bar.input(false, None).is_empty());
}

/// 2026-12-28: and the keyboard light stayed on, set by the slider after the desktop's "off".
#[test]
fn the_keyboard_light_goes_off_with_the_screen_and_comes_back() {
    let power = DesktopCapabilities::DISPLAY_POWER;
    let mut bar = Bar::new("keyboard");
    let (setter, levels) = brightness::Setter::told();
    bar.session.keyboard_light = Some(setter);
    screen_power(&mut bar, power, false);
    bar.input(false, Some(KEYBOARD));
    let level = levels.try_iter().last().expect("the slider set it");
    assert!(level > 0);

    bar.wait(1_000);
    screen_power(&mut bar, power, true);
    assert_eq!(levels.try_iter().last(), Some(0));
    // The finger's still moving.
    bar.input(false, Some(KEYBOARD + 50));
    assert_eq!(levels.try_iter().last(), None);
    bar.input(false, None);
    // Hyprland not answering isn't the screen coming on.
    screen_power(&mut bar, DesktopCapabilities::default(), false);
    assert_eq!(levels.try_iter().last(), None);
    screen_power(&mut bar, power, true);
    screen_power(&mut bar, power, false);
    assert_eq!(levels.try_iter().last(), Some(level));

    // Set long before, it's the desktop's to turn off and on.
    bar.wait(60_000);
    screen_power(&mut bar, power, true);
    screen_power(&mut bar, power, false);
    assert_eq!(levels.try_iter().last(), None);
}

/// Desktops other than the author's: the desktop provider doesn't say, or there's none.
#[test]
fn the_bar_goes_dark_by_the_kernel_if_the_desktop_doesnt_say() {
    let mut bar = Bar::new("kernel");
    bar.session.screen = || Some(true);
    bar.wait(500);
    assert!(bar.session.display_off);
    assert!(bar.pixels().iter().all(|byte| *byte == 0));
    // A provider that does say knows better.
    screen_power(&mut bar, DesktopCapabilities::DISPLAY_POWER, false);
    assert!(!bar.session.display_off);
    screen_power(&mut bar, DesktopCapabilities::AUDIO, false);
    assert!(bar.session.display_off);
    bar.session.screen = || Some(false);
    bar.wait(500);
    assert!(!bar.session.display_off);

    // Turned off, or with nobody to say, it stays lit.
    bar.session.screen = || Some(true);
    bar.session.dark_with_screen = false;
    bar.wait(500);
    assert!(!bar.session.display_off);
    bar.session.dark_with_screen = true;
    bar.session.screen = || None;
    bar.wait(500);
    assert!(!bar.session.display_off);
}

/// The bar's screensaver runs exactly when the desktop's does; a dark screen, the lock and a
/// Touch ID prompt come first.
#[test]
fn the_bars_screensaver_follows_the_desktops() {
    let mut bar = Bar::new("saver");
    bar.double_tap_fn();
    let row = bar.pixels();
    bar.session.saver = BarSaver::tried("plasma", 2_170);
    bar.session.set_saver(true);
    bar.wait(40);
    assert!(bar.session.saver_shows() && !bar.session.is_idle());
    let plasma = bar.pixels();
    assert_ne!(plasma, row);
    bar.wait(40);
    assert_ne!(bar.pixels(), plasma, "it moves");

    screen_power(&mut bar, DesktopCapabilities::DISPLAY_POWER, true);
    assert!(bar.pixels().iter().all(|byte| *byte == 0));
    screen_power(&mut bar, DesktopCapabilities::DISPLAY_POWER, false);
    assert!(bar.session.saver_shows(), "woken, and it's still running");

    bar.session
        .set_overlay(Some(OverlayState::Authenticate), None);
    assert!(!bar.session.saver_shows());
    bar.session.set_overlay(None, None);
    bar.wait(1_000);
    assert!(bar.session.saver_shows());

    bar.screen(LOCKED);
    bar.session.check_lock();
    assert!(!bar.session.saver_shows());
    bar.session.set_saver(false);
    bar.screen(UNLOCKED);
    bar.session.check_lock();
    bar.wait(20);
    bar.wait(1_000);
    assert_eq!(bar.pixels(), row);
}

#[test]
fn a_touch_or_fn_ends_the_bars_screensaver_and_presses_nothing() {
    let mut bar = Bar::new("saver-touch");
    bar.session.saver = BarSaver::tried("plasma", 2_170);
    bar.double_tap_fn();
    let activity = count_activity(&mut bar);
    bar.session.set_saver(true);
    assert!(bar.tap(BUTTON).is_empty());
    assert!(!bar.ran());
    assert!(heard(&activity), "the desktop can end its own");
    assert!(!bar.session.saver_shows());
    // The desktop's runs on: the bar's still there to use.
    assert_eq!(bar.tap(BUTTON), [StockAction::Extra(0)]);
    assert!(bar.ran());

    bar.session.set_saver(false);
    bar.session.set_saver(true);
    assert!(bar.session.saver_shows(), "the next time, it's back");
    while heard(&activity) {}
    bar.input(true, None);
    assert!(!bar.session.saver_shows());
    assert!(heard(&activity), "Fn too ends the desktop's");
}
