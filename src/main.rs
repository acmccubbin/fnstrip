//! Touch Bar renderer selected via ~/.config/t1bridge/renderer.
//! t1bridge's launcher falls back to its own built-in renderer if this process exits.
//!
//! t1bridge starts it with no arguments and no terminal: it renders. Run by hand in a
//! terminal, it checks the setup instead (see `doctor`), so it never draws next to the
//! renderer t1bridge is running.

use std::env;
use std::ffi::OsString;
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::process::ExitCode;

use fnstrip::builtin_renderer;
use fnstrip::config::{self, Config};
use fnstrip::desktop_provider::{PROVIDER_ENVIRONMENT, resolve_provider_path};
use fnstrip::doctor::{self, Mode};
use fnstrip::{
    BUILD, DEVELOPMENT, RELEASE_SOURCE, SOURCE, T1BRIDGE, VERSION, instance, measure, new_config,
    preview, row_request, stop,
};

const PREVIEW_FILE: &str = "fnstrip-preview.png";

fn help() -> String {
    format!(
        "fnstrip {BUILD}: a Touch Bar renderer for T1 MacBook Pros, on T1Bridge {T1BRIDGE}.\n\n\
         T1Bridge starts it through ~/.config/t1bridge/renderer. Run by hand in a terminal, it\n\
         says whether the bar is running, or if it isn't set up yet, does what --setup does.\n\n\
         Settings: ~/.config/fnstrip/config.toml (fnstrip --print-default-config explains them).\n\
         Log: journalctl --user -u t1-touchbar.service\n\n\
         Options:\n\
         \x20 --check [CONFIG]          check this machine (and CONFIG instead of your config);\n\
         \x20                           no questions, exits 1 if something's wrong\n\
         \x20 --setup                   the same check, then offers to fix what's missing, asking\n\
         \x20                           before each change\n\
         \x20 --preview [CONFIG] [-o FILE]\n\
         \x20                           draw the rows of your config (or CONFIG) to a PNG\n\
         \x20                           (default {PREVIEW_FILE}), without the Touch Bar\n\
         \x20 --measure [SECONDS] [SCREENSAVER]...\n\
         \x20                           what the bar costs in CPU and how smoothly it runs, as it\n\
         \x20                           is and with your screensaver, or others: all, \"plasma:2 ocean\"\n\
         \x20 --new-config [FOLDER]     copy your config folder (to ~/.config/fnstrip-new, or FOLDER),\n\
         \x20                           and add the settings yours doesn't have, explained and\n\
         \x20                           commented out, and [[extras]] written as [[button]]; your own\n\
         \x20                           folder isn't changed\n\
         \x20 --print-default-config    print the built-in default config, every setting explained\n\
         \x20 --restart                 restart the running fnstrip: it reads the config again,\n\
         \x20                           and runs a newly installed fnstrip (also on the About page:\n\
         \x20                           double-tap Fn, hold, tap About)\n\
         \x20 --row [NAME]              show a row until Fn is tapped, for a script or a keybinding: one of\n\
         \x20                           yours, extras, menu, controls or function (F1-F12); without\n\
         \x20                           NAME, leave the row that shows\n\
         \x20 --stop                    show T1Bridge's own bar instead, until --start\n\
         \x20 --start                   start fnstrip again after --stop\n\
         \x20 --render                  render even in a terminal (for debugging, with T1Bridge's\n\
         \x20                           own renderer stopped)\n\
         \x20 -V, --version             print the version\n\
         \x20 -h, -?, --help            print this"
    )
}

fn main() -> ExitCode {
    let arguments: Vec<OsString> = env::args_os().skip(1).collect();
    let first = arguments.first().and_then(|argument| argument.to_str());
    match first {
        Some("--version" | "-V") => {
            let source = if RELEASE_SOURCE {
                format!("the {VERSION} release's source")
            } else if DEVELOPMENT {
                "a development build, not a release".to_owned()
            } else {
                format!("modified source, not {VERSION}'s release")
            };
            println!("fnstrip {BUILD} (for T1Bridge {T1BRIDGE})\nsource {SOURCE}: {source}");
            ExitCode::SUCCESS
        }
        Some("--help" | "-h" | "-?") => {
            println!("{}", help());
            ExitCode::SUCCESS
        }
        Some("--print-default-config") => {
            print!("{}", config::DEFAULT_CONFIG);
            ExitCode::SUCCESS
        }
        Some("--check") => {
            let given = arguments.get(1).map(PathBuf::from);
            if arguments.len() > 2 {
                return usage("--check takes at most one config file");
            }
            if doctor::run(Mode::Report, given.as_deref()) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Some("--preview") => preview_command(&arguments[1..]),
        Some("--measure") => {
            let words: Vec<String> = arguments[1..]
                .iter()
                .map(|word| word.to_string_lossy().into_owned())
                .collect();
            measure::run(&words)
        }
        Some("--restart") if arguments.len() == 1 => restart_command(),
        Some("--new-config") => {
            if arguments.len() > 2 {
                return usage("--new-config takes at most one folder");
            }
            let folder = arguments.get(1).map(PathBuf::from);
            let odd = |name: &str| name.is_empty() || name.starts_with('-');
            if folder
                .as_ref()
                .and_then(|name| name.to_str())
                .is_some_and(odd)
            {
                return usage("--new-config takes the name of a new folder");
            }
            tell(new_config::run(folder.as_deref()))
        }
        Some("--row") => row_command(&arguments[1..]),
        Some("--stop") if arguments.len() == 1 => tell(stop::stop()),
        Some("--start") if arguments.len() == 1 => tell(stop::start()),
        Some("--render") if arguments.len() == 1 => render(false),
        // How a restarting fnstrip starts its replacement.
        Some("--render") if arguments.len() == 2 && arguments[1] == "--restarted" => render(true),
        Some("--setup") if arguments.len() == 1 => {
            let _ = doctor::run(Mode::Interactive, None);
            ExitCode::SUCCESS
        }
        None if io::stdin().is_terminal() => {
            // Set up already: a short answer. If not, that's what it was run for.
            if let Some(answer) = doctor::at_a_glance() {
                println!("{answer}");
            } else {
                let _ = doctor::run(Mode::Interactive, None);
            }
            ExitCode::SUCCESS
        }
        None => render(false),
        Some(_) => usage(&format!(
            "unknown option {}",
            arguments[0].to_string_lossy()
        )),
    }
}

fn tell(outcome: Result<String, String>) -> ExitCode {
    match outcome {
        Ok(done) => {
            println!("{done}");
            ExitCode::SUCCESS
        }
        Err(problem) => {
            eprintln!("fnstrip: {problem}");
            ExitCode::FAILURE
        }
    }
}

fn row_command(arguments: &[OsString]) -> ExitCode {
    let row = match arguments {
        [] => None,
        [name] => match name.to_str() {
            Some(name) if !name.is_empty() && !name.starts_with('-') && !name.contains('\n') => {
                Some(name)
            }
            _ => return usage("--row takes the name of a row"),
        },
        _ => return usage("--row takes at most one name"),
    };
    match row_request::run(row) {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("fnstrip: {problem}");
            ExitCode::FAILURE
        }
    }
}

fn usage(message: &str) -> ExitCode {
    eprintln!("fnstrip: {message}; see fnstrip --help");
    ExitCode::from(2)
}

fn preview_command(arguments: &[OsString]) -> ExitCode {
    let mut given = None;
    let mut output = None;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument == "-o" {
            let Some(path) = rest.next() else {
                return usage("-o needs a file name");
            };
            output = Some(PathBuf::from(path));
        } else if given.is_none() {
            given = Some(PathBuf::from(argument));
        } else {
            return usage("--preview takes one config file");
        }
    }
    let config = match given.as_ref() {
        Some(path) => match std::fs::read_to_string(path) {
            Ok(text) => {
                let (config, problems) = Config::parse(&text);
                for problem in problems {
                    eprintln!("fnstrip: {}: {problem}; skipped", path.display());
                }
                config
            }
            Err(error) => {
                eprintln!("fnstrip: {}: {error}", path.display());
                return ExitCode::FAILURE;
            }
        },
        // Your config, or the built-in default; its mistakes are reported as it's read.
        None => Config::load(),
    };
    let output = output.unwrap_or_else(|| PathBuf::from(PREVIEW_FILE));
    // Another config's commands aren't run: it may be one you haven't read yet.
    match preview::write(&config, given.is_none(), &output) {
        Ok(()) => {
            println!("fnstrip: wrote {}", output.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("fnstrip: {}: {error}", output.display());
            ExitCode::FAILURE
        }
    }
}

/// Asks the running renderer to restart, and waits (briefly) for it to take the request.
fn restart_command() -> ExitCode {
    let Some(holder) = instance::holder() else {
        if stop::stopped() {
            eprintln!("fnstrip: it's stopped; to start it: fnstrip --start");
            return ExitCode::FAILURE;
        }
        eprintln!(
            "fnstrip: no fnstrip is running (to start T1Bridge's: \
             systemctl --user restart t1-touchbar.service)"
        );
        return ExitCode::FAILURE;
    };
    let Some(trigger) = instance::restart_trigger_path() else {
        eprintln!("fnstrip: no XDG_RUNTIME_DIR, so no way to reach the running fnstrip");
        return ExitCode::FAILURE;
    };
    if let Err(error) = std::fs::write(&trigger, b"") {
        eprintln!("fnstrip: {}: {error}", trigger.display());
        return ExitCode::FAILURE;
    }
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if !trigger.exists() {
            println!(
                "fnstrip: restarting fnstrip {} (PID {})",
                holder.version, holder.pid
            );
            return ExitCode::SUCCESS;
        }
    }
    let _ = std::fs::remove_file(&trigger);
    eprintln!(
        "fnstrip: fnstrip {} (PID {}) didn't answer; it may be older than 0.4.0 \
         (systemctl --user restart t1-touchbar.service restarts any version)",
        holder.version, holder.pid
    );
    ExitCode::FAILURE
}

fn render(restarted: bool) -> ExitCode {
    eprintln!(
        "fnstrip {BUILD} {} (for T1Bridge {T1BRIDGE})",
        if restarted { "restarted" } else { "starting" }
    );
    // Never two renderers at once: wait while another one runs.
    let _instance = instance::acquire(BUILD);
    // What's missing on this machine, one line each, in the journal.
    let _ = doctor::run(Mode::Startup, None);
    let provider_value = env::var_os(PROVIDER_ENVIRONMENT);
    let provider_path = resolve_provider_path(provider_value.as_deref());
    builtin_renderer::run_forever(provider_path.as_deref());
}
