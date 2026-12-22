//! Show what the terminal sends while it is in Navigator's modes.
//!
//! ```text
//! cargo run -p navkit --example keyprobe -- [--legacy] [--no-mouse]
//! ```
//!
//! Raw mode, SGR mouse tracking, bracketed paste and the kitty keyboard flags
//! Navigator pushes -- the same escapes [`navkit::Terminal`] writes -- and then
//! every event is printed as crossterm decoded it and as what navkit makes of
//! it.  Press `q` twice in a row, or Ctrl+C, to quit.
//!
//! It exists for the questions only a real terminal can answer: whether a key
//! the terminal binds for itself (Ctrl+Shift+V, Shift+Insert) reaches the
//! application as a paste or as a key, and what changes when the kitty flags
//! are not pushed (`--legacy`) or the mouse is not tracked (`--no-mouse`).
//! Python's `tools/keyprobe.py` prints the bytes of each read as well; here
//! crossterm reads them, and gives only what it decoded.

use std::io::Write;

use navkit::Event;
use navkit::terminal::{
    KEYBOARD_OFF, KEYBOARD_ON, KeyboardState, MOUSE_OFF, MOUSE_ON, PASTE_OFF, PASTE_ON,
};

fn main() -> std::io::Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    for argument in &arguments {
        if !["--legacy", "--no-mouse"].contains(&argument.as_str()) {
            eprintln!("usage: keyprobe [--legacy] [--no-mouse]");
            std::process::exit(2);
        }
    }
    let legacy = arguments.iter().any(|argument| argument == "--legacy");
    let no_mouse = arguments.iter().any(|argument| argument == "--no-mouse");
    let on = format!(
        "{PASTE_ON}{}{}",
        if no_mouse { "" } else { MOUSE_ON },
        if legacy { "" } else { KEYBOARD_ON }
    );
    let off = format!(
        "{}{}{PASTE_OFF}",
        if legacy { "" } else { KEYBOARD_OFF },
        if no_mouse { "" } else { MOUSE_OFF }
    );
    let mut out = std::io::stdout();
    crossterm::terminal::enable_raw_mode()?;
    let outcome = (|| -> std::io::Result<()> {
        write!(
            out,
            "{on}Navigator's modes are on.  Press keys, paste, click; q twice or Ctrl+C quits.\r\n"
        )?;
        out.flush()?;
        let mut keyboard = KeyboardState::default();
        let mut quits = 0;
        loop {
            let event = crossterm::event::read()?;
            let decoded = format!("{event:?}");
            let events = keyboard.translate(event);
            let names = if events.is_empty() {
                "(nothing yet)".to_string()
            } else {
                events
                    .iter()
                    .map(|event| format!("{event:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            write!(out, "{decoded}\r\n    -> {names}\r\n")?;
            out.flush()?;
            // Judged on the decoded keys, not crossterm's events: with the
            // kitty flags pushed a release follows every press, and is no key.
            for event in &events {
                let Event::Key(key) = event else {
                    continue;
                };
                if key.matches(&["ctrl+c"]) {
                    return Ok(());
                }
                quits = if key.matches(&["q"]) { quits + 1 } else { 0 };
            }
            if quits >= 2 {
                return Ok(());
            }
        }
    })();
    write!(out, "{off}")?;
    out.flush()?;
    crossterm::terminal::disable_raw_mode()?;
    outcome
}
