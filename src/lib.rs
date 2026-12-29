//! A customizable Touch Bar renderer, forked from t1bridge's `t1-touchbar` crate at v0.1.12
//! (MIT, <https://github.com/standardagents/t1bridge>, see LICENSES/t1bridge-MIT.txt).
//! The modules below started as byte-identical copies of upstream; changes are ours.
//!
//! The hardware-facing modules are left out of WebAssembly builds: there, `web/` uses the
//! drawing code (rows, icons, themes, meters, startup animation) for the project page.

// The browser build uses only the drawing code; the rest of the hardware side goes unused there.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

/// This fnstrip's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The fingerprint of the source this binary was built from (see `build.rs`).
pub const SOURCE: &str = env!("FNSTRIP_SOURCE");
/// Built from the source of the release `VERSION`, unchanged (`RELEASE-SOURCE` names it).
pub const RELEASE_SOURCE: bool = matches!(env!("FNSTRIP_RELEASE_SOURCE").as_bytes(), b"yes");
/// A build on the way to a release: its version ends in `-dev` (`0.7.0-dev` leads up to 0.7.0).
pub const DEVELOPMENT: bool = is_development(VERSION);
/// How this fnstrip names itself: its version; for a development build, with `+<fingerprint>`,
/// which tells two of them apart; and for a build from a release's source with changes (a patch,
/// say), with `+modified.<fingerprint>`, so a report from it says so.
pub const BUILD: &str = if RELEASE_SOURCE {
    VERSION
} else if DEVELOPMENT {
    concat!(env!("CARGO_PKG_VERSION"), "+", env!("FNSTRIP_SOURCE"))
} else {
    concat!(
        env!("CARGO_PKG_VERSION"),
        "+modified.",
        env!("FNSTRIP_SOURCE")
    )
};

const fn is_development(version: &str) -> bool {
    matches!(version.as_bytes(), [.., b'-', b'd', b'e', b'v'])
}

/// The `t1bridge` release this is built against: the tag in `Cargo.toml` (a test keeps them in step).
pub const T1BRIDGE: &str = "v0.1.12";

pub mod about;
#[cfg(not(target_arch = "wasm32"))]
mod activity;
#[cfg(not(target_arch = "wasm32"))]
mod bar_saver;
#[cfg(not(target_arch = "wasm32"))]
mod brightness;
#[cfg(not(target_arch = "wasm32"))]
mod browser;
#[cfg(not(target_arch = "wasm32"))]
pub mod builtin_renderer;
pub mod clock;
pub mod config;
#[cfg(not(target_arch = "wasm32"))]
mod config_watch;
#[cfg(not(target_arch = "wasm32"))]
pub mod custom;
#[cfg(test)]
mod demo_media;
#[cfg(not(target_arch = "wasm32"))]
mod desktop_env;
#[cfg(not(target_arch = "wasm32"))]
pub mod desktop_provider;
#[cfg(not(target_arch = "wasm32"))]
mod dimming;
#[cfg(not(target_arch = "wasm32"))]
pub mod doctor;
#[cfg(not(target_arch = "wasm32"))]
pub mod extras;
pub mod framebuffer;
pub mod gesture;
#[cfg(not(target_arch = "wasm32"))]
mod input_watch;
#[cfg(not(target_arch = "wasm32"))]
pub mod instance;
pub mod intro;
#[cfg(not(target_arch = "wasm32"))]
mod live;
#[cfg(not(target_arch = "wasm32"))]
mod lock;
#[cfg(not(target_arch = "wasm32"))]
mod locked_bar;
#[cfg(not(target_arch = "wasm32"))]
pub mod measure;
#[cfg(not(target_arch = "wasm32"))]
mod media;
pub mod meters;
#[cfg(not(target_arch = "wasm32"))]
pub mod new_config;
#[cfg(not(target_arch = "wasm32"))]
mod overlay_labels;
#[cfg(not(target_arch = "wasm32"))]
pub mod overlay_state;
#[cfg(not(target_arch = "wasm32"))]
pub mod picture;
#[cfg(not(target_arch = "wasm32"))]
mod png;
#[cfg(not(target_arch = "wasm32"))]
pub mod preview;
#[cfg(not(target_arch = "wasm32"))]
mod record;
#[cfg(not(target_arch = "wasm32"))]
pub mod row_request;
#[cfg(not(target_arch = "wasm32"))]
mod saver_choice;
pub mod saver_page;
pub mod scenes;
#[cfg(not(target_arch = "wasm32"))]
mod screen;
pub mod spectrum;
mod stock_art;
mod stock_icons;
mod stock_labels;
pub mod stock_slice;
#[cfg(not(target_arch = "wasm32"))]
pub mod stop;
mod text;
mod text_glyphs;
#[cfg(not(target_arch = "wasm32"))]
#[rustfmt::skip]
mod text_more;
pub mod theme;
#[cfg(not(target_arch = "wasm32"))]
pub mod touch_id_overlay;
mod value_glyphs;
mod wordmark;

#[cfg(test)]
mod tests {
    /// Every file `include_str!`/`include_bytes!` pulls into the binary is one `build.rs`
    /// fingerprints, so a change to it shows as a modified build.
    #[test]
    fn the_source_fingerprint_covers_every_included_file() {
        let build = include_str!("../build.rs");
        let inputs: Vec<&str> = build
            .split_once("const INPUTS")
            .and_then(|(_, rest)| rest.split_once("];"))
            .map(|(list, _)| list.split('"').skip(1).step_by(2).collect())
            .unwrap_or_default();
        assert!(inputs.contains(&"src"), "{inputs:?}");
        let mut pending = vec![std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src"
        ))];
        while let Some(path) = pending.pop() {
            if path.is_dir() {
                pending.extend(
                    std::fs::read_dir(&path)
                        .unwrap()
                        .flatten()
                        .map(|entry| entry.path()),
                );
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            for (_, rest) in text
                .match_indices("include_")
                .map(|(at, _)| text.split_at(at))
            {
                let Some(argument) = rest
                    .strip_prefix("include_str!(\"")
                    .or_else(|| rest.strip_prefix("include_bytes!(\""))
                    .and_then(|rest| rest.split_once('"'))
                    .map(|(argument, _)| argument)
                else {
                    continue;
                };
                // Relative to the file; inputs are relative to the crate root.
                let included = path.parent().unwrap().join(argument);
                let included = included.canonicalize().unwrap_or(included);
                let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .canonicalize()
                    .unwrap();
                let relative = included.strip_prefix(&root).unwrap_or(&included);
                assert!(
                    inputs.iter().any(|input| relative.starts_with(input)),
                    "{} includes {}, which build.rs doesn't fingerprint: add it to INPUTS",
                    path.display(),
                    relative.display()
                );
            }
        }
    }

    #[test]
    fn a_modified_build_says_so_in_its_name() {
        if super::RELEASE_SOURCE {
            assert_eq!(super::BUILD, super::VERSION);
        } else if super::DEVELOPMENT {
            assert_eq!(
                super::BUILD,
                format!("{}+{}", super::VERSION, super::SOURCE)
            );
        } else {
            assert_eq!(
                super::BUILD,
                format!("{}+modified.{}", super::VERSION, super::SOURCE)
            );
        }
        assert_eq!(super::SOURCE.len(), 16);
        assert!(super::is_development("0.7.0-dev"));
        assert!(!super::is_development("0.7.0"));
    }

    #[test]
    fn t1bridge_version_matches_cargo_toml() {
        let manifest = include_str!("../Cargo.toml");
        assert!(
            manifest.contains(&format!("tag = \"{}\"", super::T1BRIDGE)),
            "update T1BRIDGE in src/lib.rs to the tag in Cargo.toml"
        );
    }
}
