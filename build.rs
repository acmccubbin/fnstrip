//! Fingerprints the source this fnstrip is built from, so a changed build says so.
//!
//! The fingerprint covers every file that goes into the binary (see `INPUTS`). The release
//! commit records its fingerprint in `RELEASE-SOURCE` (`<version> <fingerprint>`, a file
//! the fingerprint leaves out). A build whose source matches that line is "release
//! source"; any other, such as a release with a patch applied or a build between releases,
//! is "modified", and shows `+modified.<fingerprint>` after its version wherever fnstrip
//! names itself (`--version`, `--check`, the About page, the journal). So a bug report
//! from a patched fnstrip says it's one.
//!
//! The hash is 64-bit FNV-1a over each file's path and contents, in path order: it tells
//! builds apart, it doesn't defend against forgery (anyone can edit `RELEASE-SOURCE`).
//! `fnstrip --version` prints it; see CONTRIBUTING.md (releasing) for recording it.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

/// Files and folders (taken whole) that make the binary. A test in `src/lib.rs` checks
/// that every `include_str!`/`include_bytes!` in `src/` is covered.
const INPUTS: [&str; 6] = [
    "Cargo.toml",
    "Cargo.lock",
    "build.rs",
    "src",
    "config/default.toml",
    "contrib/desktop-provider/fnstrip-desktop-provider",
];
const RELEASE_RECORD: &str = "RELEASE-SOURCE";

fn main() {
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for input in INPUTS {
        println!("cargo:rerun-if-changed={input}");
        collect(&root.join(input), &mut files);
    }
    println!("cargo:rerun-if-changed={RELEASE_RECORD}");
    files.sort();
    let mut hash = Fnv::new();
    for path in &files {
        let name = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        let contents = fs::read(path).unwrap_or_default();
        hash.frame(name.as_bytes());
        hash.frame(&contents);
    }
    let fingerprint = format!("{:016x}", hash.0);
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let release = fs::read_to_string(root.join(RELEASE_RECORD))
        .is_ok_and(|text| recorded(&text, &version, &fingerprint));
    println!("cargo:rustc-env=FNSTRIP_SOURCE={fingerprint}");
    println!(
        "cargo:rustc-env=FNSTRIP_RELEASE_SOURCE={}",
        if release { "yes" } else { "no" }
    );
}

/// `RELEASE-SOURCE` names this version with this fingerprint (`#` starts a comment).
fn recorded(text: &str, version: &str, fingerprint: &str) -> bool {
    text.lines()
        .map(|line| {
            line.split('#')
                .next()
                .unwrap_or("")
                .split_whitespace()
                .collect::<Vec<_>>()
        })
        .any(|words| words == [version, fingerprint])
}

/// Every file under `path` (or `path` itself), skipping editor leftovers.
fn collect(path: &Path, files: &mut Vec<PathBuf>) {
    let Ok(metadata) = fs::metadata(path) else {
        return;
    };
    if metadata.is_file() {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let patch_leftover = path
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|extension| matches!(extension, "orig" | "rej"));
        if !(name.starts_with('.') || name.ends_with('~') || patch_leftover) {
            files.push(path.to_owned());
        }
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        collect(&entry.path(), files);
    }
}

/// 64-bit FNV-1a; each piece is framed by its length, so no two inputs run together.
struct Fnv(u64);

impl Fnv {
    const fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn frame(&mut self, bytes: &[u8]) {
        for byte in (bytes.len() as u64).to_le_bytes().iter().chain(bytes) {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}
