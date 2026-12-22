//! The desktop's clipboard, through the tools that own it.
//!
//! A terminal application has two ways to reach a clipboard, and neither is
//! enough alone.  **OSC 52** asks the terminal to do it
//! ([`crate::terminal::clipboard_osc`]), which works over ssh and inside tmux
//! and needs nothing installed -- but VTE (GNOME Terminal, Tilix) and
//! JetBrains' JediTerm ignore it, and most terminals that honour a *write*
//! refuse a *read* or ask the user first.  **The desktop's own tools** --
//! `wl-copy`/`wl-paste` on Wayland, `xclip` or `xsel` on X -- work whatever the
//! terminal, but only on the machine whose display it is, and only if one is
//! installed.
//!
//! So a copy goes both ways ([`crate::Application::copy_to_clipboard`]), and a
//! paste tries the tool first and asks the terminal only if there is none
//! ([`crate::Application::request_clipboard`]).  Everything here blocks,
//! briefly, and is run on a thread of its own; nothing here knows an
//! application exists.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long a tool may take before it is given up on.  `xclip` serving a
/// selection forks and its parent returns at once; a tool that does not is
/// talking to a display that is not answering.
pub const TIMEOUT: Duration = Duration::from_secs(2);

fn tools(
    paste: bool,
    primary: bool,
    environment: &dyn Fn(&str) -> Option<String>,
    which: &dyn Fn(&str) -> Option<PathBuf>,
) -> Vec<Vec<String>> {
    let set = |name: &str| environment(name).is_some_and(|value| !value.is_empty());
    let mut candidates: Vec<Vec<&str>> = Vec::new();
    if set("WAYLAND_DISPLAY") {
        let mut argv = if paste {
            vec!["wl-paste", "--no-newline"]
        } else {
            vec!["wl-copy"]
        };
        if primary {
            argv.push("--primary");
        }
        candidates.push(argv);
    }
    if set("DISPLAY") {
        let selection = if primary { "primary" } else { "clipboard" };
        let xsel = if primary { "--primary" } else { "--clipboard" };
        if paste {
            candidates.push(vec!["xclip", "-selection", selection, "-o"]);
            candidates.push(vec!["xsel", xsel, "--output"]);
        } else {
            candidates.push(vec!["xclip", "-selection", selection]);
            candidates.push(vec!["xsel", xsel, "--input"]);
        }
    }
    candidates
        .into_iter()
        .filter(|argv| which(argv[0]).is_some())
        .map(|argv| argv.into_iter().map(str::to_string).collect())
        .collect()
}

/// `name` on `PATH`, as `shutil.which` finds it.
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(name))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

fn process_environment(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The command that puts its standard input on the clipboard, if there is
/// one, as `environment` and `which` find it.
pub fn copy_command_with(
    primary: bool,
    environment: &dyn Fn(&str) -> Option<String>,
    which: &dyn Fn(&str) -> Option<PathBuf>,
) -> Option<Vec<String>> {
    tools(false, primary, environment, which).into_iter().next()
}

/// The command that prints the clipboard, if there is one.
pub fn paste_command_with(
    primary: bool,
    environment: &dyn Fn(&str) -> Option<String>,
    which: &dyn Fn(&str) -> Option<PathBuf>,
) -> Option<Vec<String>> {
    tools(true, primary, environment, which).into_iter().next()
}

/// [`copy_command_with`] this process's environment and `PATH`.
pub fn copy_command(primary: bool) -> Option<Vec<String>> {
    copy_command_with(primary, &process_environment, &which)
}

/// [`paste_command_with`] this process's environment and `PATH`.
pub fn paste_command(primary: bool) -> Option<Vec<String>> {
    paste_command_with(primary, &process_environment, &which)
}

/// Hand `text` to the desktop's clipboard tool; whether one took it.
pub fn copy(text: &str, primary: bool) -> bool {
    let Some(argv) = copy_command(primary) else {
        return false;
    };
    run(&argv, Some(text.as_bytes().to_vec())).is_some_and(|(is_success, _)| is_success)
}

/// What the desktop's clipboard holds, or `None` if no tool could say.
pub fn paste(primary: bool) -> Option<String> {
    let argv = paste_command(primary)?;
    match run(&argv, None)? {
        (true, output) => Some(String::from_utf8_lossy(&output).into_owned()),
        (false, _) => None,
    }
}

/// Run `argv` with `input` on its standard input (else none), for at most
/// [`TIMEOUT`]: whether it succeeded, and what it printed.  `None` if it
/// could not be started or did not finish in time, and was killed.
fn run(argv: &[String], input: Option<Vec<u8>>) -> Option<(bool, Vec<u8>)> {
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(if input.is_some() {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // Both ends on threads of their own: a tool that stops reading or keeps
    // writing must not hold this one past the deadline.
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }
    let reader = child.stdout.take().map(|mut stdout| {
        std::thread::spawn(move || {
            let mut output = Vec::new();
            let _ = stdout.read_to_end(&mut output);
            output
        })
    });
    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let output = reader
        .and_then(|reader| reader.join().ok())
        .unwrap_or_default();
    Some((status.success(), output))
}
