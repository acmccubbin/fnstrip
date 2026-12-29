# Contributing

Thanks for looking. fnstrip is small and young, so the most useful help right now is
**trying it on your Mac and saying how it went.**

## Reports

[Open an issue](https://github.com/acmccubbin/fnstrip/issues/new/choose): the form asks for

- what you did, what you expected, and what happened;
- what `~/.local/bin/fnstrip --check` says: your Mac's model, your system, the versions, and
  what works (your home directory is shown as `~`). Up to 0.4.2 it doesn't list the system, so
  add the model (`cat /sys/class/dmi/id/product_name`), distribution and T1Bridge version;
- the log: `journalctl --user -u t1-touchbar.service -b -o cat` (look it over for anything
  private first).

"It works on my MacBookPro14,2" is a welcome report too.

Security problems: see [SECURITY.md](SECURITY.md), not a public issue.

A build from changed source names itself so: `fnstrip --version` and `--check` show
`0.6.0+modified.<fingerprint>` instead of `0.6.0`. If yours does and you didn't change fnstrip
yourself (a setup kit may patch it), say so, and where it came from. A version such as
`0.8.2-dev+<fingerprint>` is a development build, on the way to 0.8.2.

## Changes

- Open an issue first for anything bigger than a fix, so we can agree on the shape.
- Keep it std-only and free of `unsafe`, like the rest of the crate.
- Before a pull request: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, and
  `cargo test`. CI runs the same.
- The project page draws its bar with fnstrip's own code compiled to WebAssembly (`web/`):
  after a drawing change, `tools/build_web.sh` rebuilds it (needs the `wasm32-unknown-unknown`
  Rust target).
- Say how you tested it, and on which model. Drawing and input changes need a run on a real
  Touch Bar; the tests can't see the panel.
- AI-assisted changes are fine (fnstrip itself is written that way): say so in the pull
  request, and make sure you understand and have tested what you submit.

## Changing fnstrip for your own setup

Prefer the config to a patch: a custom button (`icon = "custom"`, see
`fnstrip --print-default-config`) shows any value from a file or a command, as text and bars,
with no code. If the config can't do what you need, open an issue: a patched build stays on
its version and misses every fix after it. If you do ship a patch, it shows as
`+modified` in `--check`, so reports from it are recognised.

## Releasing (maintainers)

Between releases the version ends in `-dev` (`0.8.2-dev` on the way to 0.8.2).

1. Set the version, without `-dev`, in `Cargo.toml` and `web/Cargo.toml`, `cargo build` (updates
   `Cargo.lock`), date the CHANGELOG section, and run
   `python3 tools/changelog_to_page.py`, which puts it on the project page. The page's "What's new" also has
   highlights, written by hand: add the new version's, and drop the oldest of the two.
2. Record the source: `cargo run --quiet -- --version` prints `source <fingerprint>`; in
   `RELEASE-SOURCE`, replace the previous release's line with `<version> <fingerprint>`, and check that
   `cargo run --quiet -- --version` now names the build without `+modified`. Any later change
   to a file the fingerprint covers (see `build.rs`) means doing this again.
3. Commit, wait for CI, and run the Release workflow by hand on `main`, which tries everything but
   publishing (a tag can't be moved afterwards). Then push an annotated tag `v<version>`. The release workflow refuses
   a tag whose build says `+modified`.

By contributing, you agree your work is released under the project's MIT license.

## Configs keep working

An update must never break or change someone's setup. So:

- Settings and row files that work today keep working, and keep meaning the same. A setting is
  never removed; one that's no longer needed is still accepted, and does nothing.
- A new feature gets a new setting, which does nothing until it's used. Without it, the bar looks
  and behaves as it did. An exception is for the maintainer to decide, needs a setting that turns it off, and
  is said at the top of the release's notes (`fn_hold`, 0.8.1).
- What can be done in the config (a button, a row, an example) isn't built into fnstrip.

`tests/configs` has the configs of past releases, and a test that loads them.
