//! `fnstrip --new-config`: a copy of your config folder whose `config.toml` also has the
//! settings that yours doesn't mention, each explained, commented out and at its default. (An
//! active one would keep today's default for good.) In its files, `[[extras]]` becomes `[[button]]`.
//!
//! Your folder is only read. The copy is written beside it, read back with the renderer's own
//! parser, and offered only if both mean the same. Swapping them is up to you.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::{self, Config, DEFAULT_CONFIG, SETTINGS};

const COLOURS: &str = "[colors]";

/// The rows in `examples/rows/` on fnstrip's GitHub page.
const EXAMPLES: [&str; 10] = [
    "meetings",
    "music",
    "agents",
    "focus",
    "weather",
    "clocks",
    "screenshots",
    "languages",
    "apps",
    "home",
];

/// Those that go with this version: newer ones may need a newer fnstrip.
fn examples_page() -> String {
    let version = if crate::DEVELOPMENT {
        "main".to_owned()
    } else {
        format!("v{}", crate::VERSION)
    };
    format!("https://github.com/acmccubbin/fnstrip/tree/{version}/examples/rows")
}

/// The settings that `text`, a `config.toml`, says nothing about, not even in a comment.
pub(crate) fn missing(text: &str) -> Vec<&'static str> {
    let lines: Vec<&str> = text
        .lines()
        .map(|line| line.trim_start_matches(|char: char| char == '#' || char.is_whitespace()))
        .collect();
    let has = |name: &str| {
        lines.iter().any(|line| {
            line.strip_prefix(name)
                .is_some_and(|rest| rest.trim_start().starts_with('='))
        })
    };
    let settings = SETTINGS.iter().map(|(name, _)| *name);
    let mut missing: Vec<&str> = settings.filter(|name| !has(name)).collect();
    if !lines.iter().any(|line| line.starts_with(COLOURS)) {
        missing.push(COLOURS);
    }
    missing
}

/// What the default config's comments say about a setting, as comments.
fn explanation(name: &str) -> String {
    let (start, end) = if name == COLOURS {
        (format!("# {name}:"), "# [[button]]")
    } else {
        (format!("# {name} = "), "#")
    };
    let lines = DEFAULT_CONFIG
        .lines()
        .skip_while(|line| !line.starts_with(&start))
        .take_while(|line| {
            if end == "#" {
                *line != end
            } else {
                !line.starts_with(end)
            }
        });
    let mut text = lines.collect::<Vec<_>>().join("\n");
    text.truncate(text.trim_end_matches(['#', '\n']).len());
    text
}

/// `text` with these settings added above its first section, all as comments.
fn with_settings(text: &str, names: &[&str]) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    // Above the first section, and above the comment that belongs to it.
    let mut at = lines
        .iter()
        .position(|line| line.trim_start().starts_with('['))
        .unwrap_or(lines.len());
    if at < lines.len() {
        while at > 0 && lines[at - 1].trim_start().starts_with('#') {
            at -= 1;
        }
    }
    let mut new = lines[..at].concat();
    if !new.is_empty() {
        new.push_str(if new.ends_with('\n') { "\n" } else { "\n\n" });
    }
    let _ = write!(
        new,
        "# ---- Added by fnstrip {}: settings this file didn't have ----\n\
         # They change nothing as they are. To use one, remove the # in front of its last line, and change\n\
         # what's between the quotes. Where these say \"below\", and for all that\n\
         # buttons can do: fnstrip --print-default-config\n\n",
        crate::VERSION
    );
    for name in names {
        new.push_str(&explanation(name));
        new.push('\n');
        if let Some((_, value)) = SETTINGS.iter().find(|(known, _)| known == name) {
            let _ = writeln!(new, "#{name} = {value}");
        }
        new.push('\n');
    }
    new.push_str("# ---- End of what was added ----\n\n");
    new.push_str(&lines[at..].concat());
    new
}

/// Copies what's in `from` to the new folder `to`: files with their permissions, and links as links.
fn copy_folder(from: &Path, to: &Path) -> Result<(), String> {
    let failed = |path: &Path, error: &io::Error| format!("{}: {error}", path.display());
    for entry in fs::read_dir(from).map_err(|error| failed(from, &error))? {
        let entry = entry.map_err(|error| failed(from, &error))?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type().map_err(|error| failed(&source, &error))?;
        let copied = if kind.is_symlink() {
            fs::read_link(&source).and_then(|link| symlink(link, &target))
        } else if kind.is_dir() {
            fs::create_dir(&target).map_err(|error| failed(&target, &error))?;
            copy_folder(&source, &target)?;
            fs::metadata(&source).and_then(|data| fs::set_permissions(&target, data.permissions()))
        } else if kind.is_file() {
            fs::copy(&source, &target).map(drop)
        } else {
            return Err(format!("{}: not a file or a folder", source.display()));
        };
        copied.map_err(|error| failed(&source, &error))?;
    }
    Ok(())
}

/// The row files below `folder` that have the older name for a button. Not links: what they
/// lead to isn't in the copy.
fn old_rows(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let (path, kind) = (entry.path(), entry.file_type());
        if kind.as_ref().is_ok_and(fs::FileType::is_dir) {
            found.extend(old_rows(&path));
        } else if kind.is_ok_and(|kind| kind.is_file())
            && path.extension().is_some_and(|end| end == "toml")
            && fs::read_to_string(&path).is_ok_and(|text| config::has_old_buttons(&text))
        {
            found.push(path);
        }
    }
    found
}

/// Writes the newer name into the rows of the copy, which may be read-only.
fn rename_buttons(rows: &Path) -> io::Result<()> {
    for path in old_rows(rows) {
        let text = config::with_new_buttons(&fs::read_to_string(&path)?);
        let permissions = fs::metadata(&path)?.permissions();
        fs::remove_file(&path)?;
        fs::write(&path, text)?;
        fs::set_permissions(&path, permissions)?;
    }
    Ok(())
}

/// What the config in `directory` means, and what's wrong in it, whichever folder it's in and
/// whatever line it's on.
fn meaning(directory: &Path) -> (Config, Vec<String>) {
    let (mut config, problems) = Config::read_from(&directory.join("config.toml"));
    for row in config.rows.iter_mut().chain(&mut config.menu_file) {
        if let Ok(file) = row.file.strip_prefix(directory) {
            row.file = file.to_owned();
        }
    }
    let place = directory.display().to_string();
    let problems = problems.iter().map(|problem| {
        let message = &problem.message;
        let message = match message
            .strip_prefix("line ")
            .and_then(|m| m.split_once(": "))
        {
            Some((_, message)) => message,
            None => message,
        };
        format!("{}: {message}", problem.path.display()).replace(&place, "")
    });
    let problems = problems.collect();
    (config, problems)
}

/// Writes the copy of `old` to `new`, which mustn't exist yet.
fn write(old: &Path, new: &Path, text: &str) -> Result<(), String> {
    // Fails if anything is there, so all that's in it from here on is ours to delete.
    fs::create_dir(new).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            format!(
                "{} is there already, so nothing was written.\nDelete or rename it, or name another \
                 folder: fnstrip --new-config FOLDER",
                shown(new)
            )
        } else {
            format!("{}: {error}", new.display())
        }
    })?;
    let config = new.join("config.toml");
    let written = copy_folder(old, new)
        .and_then(|()| {
            // A new file even if yours is a link: writing through it would change yours.
            rename_buttons(&new.join("rows"))
                .and_then(|()| fs::remove_file(&config))
                .and_then(|()| fs::write(&config, text))
                .and_then(|()| fs::metadata(old.join("config.toml")))
                .and_then(|data| fs::set_permissions(&config, data.permissions()))
                .and_then(|()| fs::metadata(old))
                .and_then(|data| fs::set_permissions(new, data.permissions()))
                .map_err(|error| format!("{}: {error}", config.display()))
        })
        .and_then(|()| {
            if meaning(old) == meaning(new) {
                Ok(())
            } else {
                Err("the copy wouldn't mean the same as your config".to_owned())
            }
        });
    written.map_err(|error| {
        let _ = fs::remove_dir_all(new);
        format!("{error}\nNothing was written, and your config is as it was.")
    })
}

/// A path for a shell command, and to read: with `~` where it can have one.
fn shown(path: &Path) -> String {
    let text = path.display().to_string();
    let plain = |text: &str| {
        text.chars()
            .all(|char| char.is_alphanumeric() || "/._-+".contains(char))
    };
    if !plain(&text) {
        return format!("'{}'", text.replace('\'', "'\\''"));
    }
    let home = env::var("HOME").unwrap_or_default();
    match text.strip_prefix(home.trim_end_matches('/')) {
        Some(rest) if !home.is_empty() && rest.starts_with('/') => format!("~{rest}"),
        _ => text,
    }
}

/// `directory-old-2026-12-28`, or if that's taken, with a number after it: `mv` would put the
/// folder inside one that's there.
fn old_name(directory: &Path, date: &str) -> PathBuf {
    let mut name = directory.file_name().unwrap_or_default().to_owned();
    name.push(format!("-old-{date}"));
    let first = directory.with_file_name(&name);
    let more = (2..).map(|number| {
        let mut name = name.clone();
        name.push(format!("-{number}"));
        directory.with_file_name(name)
    });
    std::iter::once(first)
        .chain(more)
        .find(|path| fs::symlink_metadata(path).is_err())
        .unwrap_or_default()
}

fn today() -> String {
    let output = Command::new("date").arg("+%F").output();
    let text = output.map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned());
    text.ok()
        .filter(|date| !date.is_empty())
        .unwrap_or_else(|| "1".to_owned())
}

/// The example rows that `config` has none of the same name as.
fn other_examples(config: &Config) -> Vec<&'static str> {
    let has = |name: &str| config.rows.iter().any(|row| row.name == name);
    EXAMPLES.into_iter().filter(|name| !has(name)).collect()
}

/// `fnstrip --new-config [FOLDER]`: what to tell the user, or what went wrong.
///
/// # Errors
///
/// If there's no config to copy, or the copy can't be made. Then nothing is left of it.
pub fn run(folder: Option<&Path>) -> Result<String, String> {
    let path = config::config_path().ok_or("no HOME: can't find ~/.config/fnstrip")?;
    make(&path, folder, &today())
}

/// How to compare the copy in `new` with the folder of `path`, and to swap the two.
fn changing_over(path: &Path, new: &Path, rows_differ: bool, date: &str) -> String {
    let old = path.parent().unwrap_or(path);
    let mut told = String::new();
    let config_file = |folder: &Path| shown(&folder.join("config.toml"));
    let _ = write!(
        told,
        "\nTo see what's new:\n  {}\n",
        if rows_differ {
            format!("diff -r {} {}", shown(old), shown(new))
        } else {
            format!("diff {} {}", config_file(old), config_file(new))
        }
    );
    let is_link = |path: &Path| fs::symlink_metadata(path).is_ok_and(|data| data.is_symlink());
    if is_link(old) || is_link(path) {
        // A swap would leave the place it leads to, such as a folder of dotfiles, behind.
        let _ = write!(
            told,
            "\nYour config is a link, so rather than swap the folders, copy the file to where it \
             leads:\n  cp {} {}\n  fnstrip --restart",
            config_file(new),
            config_file(old)
        );
    } else {
        let _ = write!(
            told,
            "\nTo change over, keeping the old one:\n  mv {} {}\n  mv {} {}\n  fnstrip --restart",
            shown(old),
            shown(&old_name(old, date)),
            shown(new),
            shown(old)
        );
    }
    told
}

fn make(path: &Path, folder: Option<&Path>, date: &str) -> Result<String, String> {
    let old = path.parent().ok_or("no config folder")?;
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(format!(
                "you have no {} yet, so the built-in default is used. To make one, with every \
                 setting explained: fnstrip --setup",
                shown(path)
            ));
        }
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let names = missing(&text);
    let old_config = config::has_old_buttons(&text);
    let rows = old_rows(&old.join("rows")).len();
    let renamed = rows + usize::from(old_config);
    if names.is_empty() && renamed == 0 {
        return Ok(format!(
            "{} has every setting there is, so there's nothing to add, and nothing was written.",
            shown(path)
        ));
    }
    let new = folder.map_or_else(
        || {
            let mut name = old.file_name().unwrap_or_default().to_owned();
            name.push("-new");
            old.with_file_name(name)
        },
        Path::to_owned,
    );
    let new = std::path::absolute(&new).map_err(|error| format!("{}: {error}", new.display()))?;
    // Where it would really be: inside your own folder, it would be copied into itself.
    let inside = new
        .parent()
        .and_then(|parent| fs::canonicalize(parent).ok())
        .zip(fs::canonicalize(old).ok())
        .is_some_and(|(parent, old)| parent.starts_with(old));
    if inside {
        return Err("the new folder can't be inside your config folder".to_owned());
    }
    let mut text = if old_config {
        config::with_new_buttons(&text)
    } else {
        text
    };
    if !names.is_empty() {
        text = with_settings(&text, &names);
    }
    write(old, &new, &text)?;

    let (config, problems) = meaning(&new);
    let count = |count: usize, what: &str| {
        let end = if count == 1 { "" } else { "s" };
        format!("{count} {what}{end}")
    };
    let mut told = format!(
        "Wrote {}: a copy of {}, which means exactly the same (checked). Your own folder is as it \
         was.\n",
        shown(&new),
        shown(old)
    );
    if !names.is_empty() {
        let _ = write!(
            told,
            "\nAdded to config.toml, explained and commented out: {}\n  {}\n",
            count(names.len(), "setting"),
            names.join(", ")
        );
    }
    if renamed > 0 {
        let _ = write!(
            told,
            "\n[[extras]] is now [[button]], its newer name, in {}. Both work, but fnstrip 0.9.0 and \
             older only\nknow [[extras]]: keep your old folder if you may go back to one.\n",
            count(renamed, "file")
        );
    }
    if !problems.is_empty() {
        told.push_str(
            "\nYour config has mistakes, and so has the copy: fnstrip --check lists them.\n",
        );
    }
    let examples = other_examples(&config);
    if !examples.is_empty() {
        let _ = write!(
            told,
            "\nExample rows you don't have: {}\n  {}\n",
            examples.join(", "),
            examples_page()
        );
    }
    told.push_str(&changing_over(path, &new, rows > 0, date));
    Ok(told)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = env::temp_dir().join(format!("fnstrip-new-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("fnstrip/rows/music")).unwrap();
        folder
    }

    /// Every file below `folder`, and what's in it.
    fn contents(folder: &Path) -> Vec<(PathBuf, String)> {
        let mut found = Vec::new();
        let mut folders = vec![folder.to_owned()];
        while let Some(next) = folders.pop() {
            for entry in fs::read_dir(next).unwrap().flatten() {
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    folders.push(path);
                } else {
                    let text = fs::read_to_string(&path).unwrap_or_default();
                    found.push((path.strip_prefix(folder).unwrap().to_owned(), text));
                }
            }
        }
        found.sort();
        found
    }

    /// The table is complete, its defaults are the defaults, and all of them are explained.
    #[test]
    fn every_setting_is_known_and_explained() {
        for (name, value) in SETTINGS {
            let (config, problems) = Config::parse(&format!("{name} = {value}"));
            assert!(problems.is_empty(), "{name}: {problems:?}");
            assert_eq!(config, Config::default(), "{name}");
            assert!(explanation(name).contains("default"), "{name}");
        }
        assert!(explanation(COLOURS).contains("lit = "));
        let source = include_str!("config.rs");
        let start = source.find("    fn set_top_level(").unwrap();
        let end = start + source[start..].find("    fn push_extra(").unwrap();
        let mut accepted: Vec<&str> = source[start..end]
            .lines()
            .filter_map(|line| line.strip_prefix("            \"")?.split_once("\" =>"))
            .map(|(name, _)| name)
            .filter(|name| !["title", "menu", "debug_gestures"].contains(name))
            .collect();
        let mut known: Vec<&str> = SETTINGS.iter().map(|(name, _)| *name).collect();
        accepted.sort_unstable();
        known.sort_unstable();
        assert_eq!(accepted, known);
        // Whoever copied the default config has them all.
        assert_eq!(missing(DEFAULT_CONFIG), Vec::<&str>::new());
    }

    #[test]
    fn the_example_rows_are_all_named() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/rows");
        let mut files: Vec<String> = config::row_files(&folder)
            .iter()
            .map(|file| file.file_stem().unwrap().to_string_lossy()[3..].to_owned())
            .collect();
        let mut named = EXAMPLES.to_vec();
        files.sort();
        named.sort_unstable();
        assert_eq!(files, named);
    }

    /// Past configs keep every line, in order, and their meaning; only comments are new.
    #[test]
    fn past_configs_only_gain_comments() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/configs");
        let mut texts: Vec<String> = Vec::new();
        for entry in fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            let path = if path.is_dir() {
                path.join("config.toml")
            } else {
                path
            };
            if path
                .extension()
                .is_some_and(|extension| extension == "toml")
                && path.exists()
            {
                texts.push(fs::read_to_string(path).unwrap());
            }
        }
        assert!(texts.len() > 8, "{}", texts.len());
        for odd in [
            "",
            "theme = \"mono\"",
            "[[extras]]\nicon = \"cpu\"",
            "# mine\n[[extras]]\nicon = \"mic\"\n",
            "theme = \"mono\"\r\n\r\n[colors]\r\nlit = \"#c0392b\"\r\n",
        ] {
            texts.push(odd.to_owned());
        }
        for text in texts {
            let names = missing(&text);
            if names.is_empty() {
                continue;
            }
            let new = with_settings(&text, &names);
            assert_eq!(Config::parse(&new).0, Config::parse(&text).0, "{text}");
            let mut old = text.lines().peekable();
            for line in new.lines() {
                if old.peek() == Some(&line) {
                    old.next();
                } else {
                    assert!(line.is_empty() || line.starts_with('#'), "{line}");
                }
            }
            assert_eq!(old.next(), None, "a line is gone: {text}");
            assert_eq!(missing(&new), Vec::<&str>::new());
            // Each works once its # is gone, wherever the file's sections are.
            for (name, value) in SETTINGS.iter().filter(|(name, _)| names.contains(name)) {
                let on = new.replace(
                    &format!("\n#{name} = {value}\n"),
                    &format!("\n{name} = {value}\n"),
                );
                assert_ne!(on, new, "{name}");
                let (before, after) = (Config::parse(&text), Config::parse(&on));
                assert_eq!(before.0, after.0, "{name}");
                assert_eq!(before.1.len(), after.1.len(), "{name}: {:?}", after.1);
            }
        }
    }

    #[test]
    fn a_config_goes_above_the_comment_of_its_first_button() {
        let new = with_settings("theme = \"mono\"\n\n# My mic\n[[extras]]\n", &["volume"]);
        assert!(
            new.starts_with("theme = \"mono\"\n\n\n# ---- Added"),
            "{new}"
        );
        assert!(
            new.contains("\n#volume = \"slider\"\n\n# ---- End"),
            "{new}"
        );
        assert!(new.ends_with("----\n\n# My mic\n[[extras]]\n"), "{new}");
    }

    #[test]
    fn the_folder_is_copied_and_yours_is_only_read() {
        let base = folder("copy");
        let (old, new) = (base.join("fnstrip"), base.join("fnstrip-new"));
        let path = old.join("config.toml");
        fs::write(&path, "double_tap = \"music\"\nnonsense = 1\n").unwrap();
        let button = "[[extras]]\nicon = \"cpu\"\n";
        fs::write(old.join("rows/02-music.toml"), button).unwrap();
        fs::write(old.join("rows/music/01-radio.toml"), button).unwrap();
        let script = old.join("rows/music.sh");
        fs::write(&script, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o750)).unwrap();
        symlink("music.sh", old.join("rows/link.sh")).unwrap();
        let before = contents(&old);

        let told = make(&path, None, "2026-12-28").unwrap();
        assert!(told.contains("fnstrip-old-2026-12-28\n"), "{told}");
        assert!(told.contains("has mistakes"), "{told}");
        assert!(told.contains("newer name, in 2 files"), "{told}");
        assert!(told.contains("diff -r"), "{told}");
        assert!(
            !told.contains("music,") && told.contains("weather"),
            "{told}"
        );
        assert_eq!(contents(&old), before);
        let copied = contents(&new);
        assert_eq!(copied.len(), before.len());
        for (was, is) in before.iter().zip(&copied) {
            assert_eq!(was.0, is.0);
            if was.0 != Path::new("config.toml") {
                assert_eq!(
                    was.1.replace("[[extras]]", "[[button]]"),
                    is.1,
                    "{:?}",
                    was.0
                );
            }
        }
        let mode = fs::metadata(new.join("rows/music.sh"))
            .unwrap()
            .permissions();
        assert_eq!(mode.mode() & 0o777, 0o750);
        assert_eq!(
            fs::read_link(new.join("rows/link.sh")).unwrap(),
            Path::new("music.sh")
        );

        // Again: what's there, perhaps edited, stays.
        fs::write(new.join("config.toml"), "# edited\n").unwrap();
        let refused = make(&path, None, "2026-12-28").unwrap_err();
        assert!(refused.contains("there already"), "{refused}");
        assert_eq!(
            fs::read_to_string(new.join("config.toml")).unwrap(),
            "# edited\n"
        );
        let inside = make(&path, Some(&old.join("copy")), "2026-12-28").unwrap_err();
        assert!(inside.contains("inside"), "{inside}");
        assert_eq!(contents(&old), before);

        // The old folder's new name is one that's free.
        assert_eq!(old_name(&old, "x"), base.join("fnstrip-old-x"));
        fs::create_dir(base.join("fnstrip-old-x")).unwrap();
        assert_eq!(old_name(&old, "x"), base.join("fnstrip-old-x-2"));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_linked_config_is_not_written_through_and_isnt_swapped() {
        let base = folder("link");
        let (old, dotfile) = (base.join("fnstrip"), base.join("dotfile.toml"));
        let path = old.join("config.toml");
        fs::write(&dotfile, "theme = \"mono\"\n").unwrap();
        symlink("../dotfile.toml", &path).unwrap();
        let told = make(&path, None, "2026-12-28").unwrap();
        assert!(
            told.contains("\n  cp ") && !told.contains("\n  mv "),
            "{told}"
        );
        assert_eq!(fs::read_to_string(&dotfile).unwrap(), "theme = \"mono\"\n");
        assert!(base.join("fnstrip-new/config.toml").is_file());
        fs::remove_dir_all(&base).unwrap();
    }

    /// The configs of past releases, with the newer name for their buttons.
    #[test]
    fn buttons_get_their_newer_name_and_mean_the_same() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/configs");
        let mut changed = 0;
        for file in old_rows(&folder) {
            let old = fs::read_to_string(&file).unwrap();
            let new = config::with_new_buttons(&old);
            assert!(!config::has_old_buttons(&new), "{file:?}");
            assert_eq!(Config::parse(&old), Config::parse(&new), "{file:?}");
            changed += 1;
        }
        assert!(changed > 8, "{changed}");
    }

    /// A config with every setting is still copied for the name; a read-only row is changed
    /// too, and a linked one, which leads to a file of yours, isn't.
    #[test]
    fn a_name_alone_is_enough_for_a_copy_and_links_are_left_alone() {
        let base = folder("names");
        let old = base.join("fnstrip");
        let path = old.join("config.toml");
        let button = "[[extras]]\nicon = \"cpu\"\n";
        fs::write(
            &path,
            DEFAULT_CONFIG.replace("\n[[button]]", "\n[[extras]]"),
        )
        .unwrap();
        fs::write(base.join("shared.toml"), button).unwrap();
        symlink("../../shared.toml", old.join("rows/linked.toml")).unwrap();
        let locked = old.join("rows/locked.toml");
        fs::write(&locked, button).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o440)).unwrap();
        let before = contents(&base);

        let told = make(&path, None, "2026-12-29").unwrap();
        assert!(
            told.contains("in 2 files") && !told.contains("Added"),
            "{told}"
        );
        let new = base.join("fnstrip-new");
        assert_eq!(
            fs::read_to_string(new.join("config.toml")).unwrap(),
            DEFAULT_CONFIG
        );
        let row = new.join("rows/locked.toml");
        assert!(fs::read_to_string(&row).unwrap().starts_with("[[button]]"));
        assert_eq!(
            fs::metadata(&row).unwrap().permissions().mode() & 0o777,
            0o440
        );
        let after: Vec<_> = contents(&base)
            .into_iter()
            .filter(|(path, _)| !path.starts_with("fnstrip-new"))
            .collect();
        assert_eq!(after, before);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn nothing_is_left_of_a_copy_that_fails() {
        let base = folder("fail");
        let (old, elsewhere) = (base.join("fnstrip"), base.join("deeper/place"));
        let path = old.join("config.toml");
        fs::create_dir_all(elsewhere.parent().unwrap()).unwrap();
        fs::write(&path, "theme = \"mono\"\n").unwrap();
        // From there, this link leads nowhere, and the row would be gone.
        fs::write(base.join("row.toml"), "[[extras]]\nicon = \"cpu\"\n").unwrap();
        symlink("../../row.toml", old.join("rows/mine.toml")).unwrap();
        let failed = make(&path, Some(&elsewhere), "2026-12-28").unwrap_err();
        assert!(failed.contains("Nothing was written"), "{failed}");
        assert!(!elsewhere.exists() && base.join("row.toml").exists());
        assert!(
            make(&path, None, "2026-12-28").is_ok(),
            "beside it, it works"
        );
        fs::remove_file(&path).unwrap();
        assert!(
            make(&path, None, "2026-12-28")
                .unwrap_err()
                .contains("--setup")
        );
        fs::write(&path, DEFAULT_CONFIG).unwrap();
        let done = make(&path, None, "2026-12-28").unwrap();
        assert!(done.contains("every setting"), "{done}");
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn paths_are_safe_to_paste() {
        assert_eq!(shown(Path::new("/x/it's $HOME")), "'/x/it'\\''s $HOME'");
        assert_eq!(
            shown(Path::new("/nowhere/fnstrip-new")),
            "/nowhere/fnstrip-new"
        );
    }
}
