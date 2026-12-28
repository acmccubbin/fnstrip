//! Which screensaver the bar has, and whether it starts by itself: as the config says, or as
//! chosen on the bar's Screensaver page, whichever changed last.
//!
//! The config is the user's file, so a choice on the bar isn't written there. It's kept in
//! `$XDG_STATE_HOME/fnstrip/screensaver` (by default in `~/.local/state`), along with what the
//! config said then: once the config says something else, that counts again.

use std::path::{Path, PathBuf};

use crate::bar_saver::Look;
use crate::config::{Config, SaverArt, SaverColours, saver_art, saver_art_text, saver_colours};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Choice {
    /// It starts with the desktop's.
    pub(crate) on: bool,
    pub(crate) look: Look,
}

pub(crate) fn path() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    Some(state.join("fnstrip/screensaver"))
}

/// What the config says, to compare.
fn configured(config: &Config) -> String {
    let art = config
        .screensaver
        .map_or_else(|| "off".to_owned(), saver_art_text);
    format!("{art} {}", config.screensaver_colors.text())
}

impl Choice {
    /// As the config says.
    pub(crate) fn of(config: &Config) -> Self {
        let (art, speed) = config.screensaver.unwrap_or((SaverArt::Plasma, 100));
        Self {
            on: config.screensaver.is_some(),
            look: Look {
                art,
                speed,
                colours: config.screensaver_colors.clone(),
                effects: config.screensaver_effects.clone(),
            },
        }
    }

    /// The choice made on the bar, if the config still says what it did then.
    pub(crate) fn made_on_the_bar(config: &Config, path: &Path) -> Option<Self> {
        Self::parse(config, &std::fs::read_to_string(path).ok()?)
    }

    fn parse(config: &Config, saved: &str) -> Option<Self> {
        let value = |wanted: &str| {
            saved.lines().find_map(|line| {
                let (key, value) = line.split_once('=')?;
                (key.trim() == wanted).then(|| value.trim())
            })
        };
        if value("config")? != configured(config) {
            return None;
        }
        let (art, speed) = saver_art(value("screensaver")?)?;
        Some(Self {
            on: value("on")? == "yes",
            look: Look {
                art,
                speed,
                colours: saver_colours(value("colors")?).ok()?,
                effects: config.screensaver_effects.clone(),
            },
        })
    }

    fn text(&self, config: &Config) -> String {
        format!(
            "# Chosen on the bar's Screensaver page; fnstrip writes this. It counts until the\n\
             # screensaver settings in config.toml change. Delete it to go by those now.\n\
             config = {}\non = {}\nscreensaver = {}\ncolors = {}\n",
            configured(config),
            if self.on { "yes" } else { "no" },
            saver_art_text((self.look.art, self.look.speed)),
            self.look.colours.text(),
        )
    }

    /// Whole or not at all: the bar may be switched off at any time.
    pub(crate) fn save(&self, config: &Config, path: &Path) -> std::io::Result<()> {
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        let new = path.with_extension("new");
        std::fs::write(&new, self.text(config))?;
        std::fs::rename(new, path)
    }

    /// Another one, at the speed the config has for it, if it does.
    pub(crate) fn pick(&mut self, art: SaverArt, config: &Config) {
        self.look.art = art;
        self.look.speed = config
            .screensaver
            .filter(|(configured, _)| *configured == art)
            .map_or(100, |(_, speed)| speed);
    }

    /// The next colours: the named ones, and the config's own, if it has any.
    pub(crate) fn next_colours(&mut self, config: &Config) {
        let mut all: Vec<SaverColours> = SaverColours::NAMES
            .into_iter()
            .filter_map(SaverColours::named)
            .collect();
        if !all.contains(&config.screensaver_colors) {
            all.push(config.screensaver_colors.clone());
        }
        let now = all.iter().position(|one| *one == self.look.colours);
        self.look.colours = all[now.map_or(0, |now| (now + 1) % all.len())].clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> Config {
        let (config, problems) = Config::parse(text);
        assert!(problems.is_empty(), "{problems:?}");
        config
    }

    #[test]
    fn whichever_changed_last_counts() {
        let off = config("");
        let mut choice = Choice::of(&off);
        assert!(!choice.on);
        choice.on = true;
        choice.pick(SaverArt::Fire, &off);
        choice.next_colours(&off);
        let saved = choice.text(&off);
        assert_eq!(Choice::parse(&off, &saved), Some(choice.clone()));

        // Something else in the config changed: still the bar's.
        let other = config("theme = \"mono\"");
        assert_eq!(Choice::parse(&other, &saved), Some(choice));
        // Its screensaver, or the colours: the config's.
        for changed in ["screensaver = \"plasma\"", "screensaver_colors = \"ocean\""] {
            assert_eq!(Choice::parse(&config(changed), &saved), None, "{changed}");
        }
        for broken in ["", "config = off auto\n", "nonsense"] {
            assert_eq!(Choice::parse(&off, broken), None);
        }
    }

    #[test]
    fn keeps_the_configs_speed_and_colours() {
        let config = config("screensaver = \"fire:0.5\"\nscreensaver_colors = \"#010203 #ffffff\"");
        let mut choice = Choice::of(&config);
        choice.pick(SaverArt::Ribbons, &config);
        assert_eq!(choice.look.speed, 100);
        choice.pick(SaverArt::Fire, &config);
        assert_eq!(choice.look.speed, 50);
        let mine = choice.look.colours.clone();
        assert_eq!(mine.name(), "yours");
        for _ in 0..=SaverColours::NAMES.len() {
            choice.next_colours(&config);
        }
        assert_eq!(choice.look.colours, mine, "round to the config's own");
        assert_eq!(Choice::parse(&config, &choice.text(&config)), Some(choice));
    }

    #[test]
    fn saves_and_reads_back() {
        let directory = std::env::temp_dir().join(format!("fnstrip-choice-{}", std::process::id()));
        let path = directory.join("deeper/screensaver");
        let config = config("screensaver = \"omarchy\"");
        let mut choice = Choice::of(&config);
        assert_eq!(Choice::made_on_the_bar(&config, &path), None);
        choice.on = false;
        choice.save(&config, &path).unwrap();
        assert_eq!(Choice::made_on_the_bar(&config, &path), Some(choice));
        std::fs::remove_dir_all(directory).unwrap();
    }
}
