//! ANSI terminal handling: raw mode, screen setup and input decoding.
//!
//! [`Terminal`] owns the tty -- putting it into raw mode on the way in and
//! restoring it on the way out.  crossterm decodes the input byte stream;
//! [`from_crossterm`] turns what it reports into [`crate::events`] values
//! with navkit's own key names.

use std::fmt::Write as _;
use std::io::{self, IsTerminal, Write};
use std::sync::{Mutex, Once};

use crossterm::event as ct;

use crate::capabilities::{Palette, TerminalInfo};
use crate::events::{
    Event, KeyEvent, KeyReleaseEvent, Modifiers, ModifiersEvent, MouseAction, MouseButton,
    MouseClickEvent, PasteEvent, ResizeEvent,
};

pub const ALT_SCREEN_ON: &str = "\x1b[?1049h";
pub const ALT_SCREEN_OFF: &str = "\x1b[?1049l";
pub const HIDE_CURSOR: &str = "\x1b[?25l";
pub const SHOW_CURSOR: &str = "\x1b[?25h";
/// Cursor shapes, as DECSCUSR (`CSI Ps SP q`) spells them.  `default` is the
/// terminal's own configured shape, and is what navkit asks for unless a
/// widget says otherwise -- a caret that ignored the user's setting for no
/// reason would be the rudest thing in the library.
pub const CURSOR_SHAPES: [(&str, u8); 7] = [
    ("default", 0),
    ("blink-block", 1),
    ("block", 2),
    ("blink-underline", 3),
    ("underline", 4),
    ("blink-bar", 5),
    ("bar", 6),
];
/// [`CURSOR_SHAPES`]' names, the vocabulary of [`crate::widget::CARET`].
pub const CURSOR_SHAPE_NAMES: [&str; 7] = [
    CURSOR_SHAPES[0].0,
    CURSOR_SHAPES[1].0,
    CURSOR_SHAPES[2].0,
    CURSOR_SHAPES[3].0,
    CURSOR_SHAPES[4].0,
    CURSOR_SHAPES[5].0,
    CURSOR_SHAPES[6].0,
];
pub const CURSOR_SHAPE_RESET: &str = "\x1b[0 q";
pub const AUTOWRAP_OFF: &str = "\x1b[?7l";
pub const AUTOWRAP_ON: &str = "\x1b[?7h";

/// Put the terminal's own cursor at `x`, `y` and show it.
///
/// Zero-based, like everything else in navkit; the escape is one-based.  The
/// shape is emitted first, because a terminal that does not know DECSCUSR
/// ignores it and one that does should have applied it before the cursor
/// appears.  An unknown shape is the default.
pub fn place_cursor(x: i32, y: i32, shape: &str) -> String {
    let code = CURSOR_SHAPES
        .iter()
        .find(|(name, _)| *name == shape)
        .map_or(0, |(_, code)| *code);
    let mut out = String::new();
    if code != 0 {
        out.push_str(&format!("\x1b[{code} q"));
    }
    out.push_str(&move_cursor(x, y));
    out.push_str(SHOW_CURSOR);
    out
}

/// Move the terminal's cursor to `x`, `y` (zero-based) without showing it.
pub fn move_cursor(x: i32, y: i32) -> String {
    format!("\x1b[{};{}H", y + 1, x + 1)
}
// 1000: report button presses, 1002: also report drags, 1003: also report plain
// motion, 1006: report them in the unambiguous SGR format.  Plain motion is
// what makes `:hovered` possible; the application keeps it to itself, so no
// widget sees the extra traffic.
pub const MOUSE_ON: &str = "\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h";
pub const MOUSE_OFF: &str = "\x1b[?1006l\x1b[?1003l\x1b[?1002l\x1b[?1000l";
pub const PASTE_ON: &str = "\x1b[?2004h";
pub const PASTE_OFF: &str = "\x1b[?2004l";

/// OSC 52: set the clipboard (`c`) or the primary selection (`p`).
pub fn clipboard_osc(text: &str, primary: bool) -> String {
    let selection = if primary { 'p' } else { 'c' };
    format!(
        "\x1b]52;{selection};{}\x07",
        crate::base64::encode(text.as_bytes())
    )
}

/// OSC 52 with `?`: the terminal answers with the text, or not at all.
pub fn clipboard_query(primary: bool) -> String {
    let selection = if primary { 'p' } else { 'c' };
    format!("\x1b]52;{selection};?\x07")
}

/// What follows `ESC ]` in a terminal's answer to [`clipboard_query`].
const CLIPBOARD_HEAD: &str = "52;";

/// An answer larger than this is not waited for any further: what it sent so
/// far is dropped rather than held while the terminal keeps sending.
pub const CLIPBOARD_REPLY_MAX: usize = 16 * 1024 * 1024;

/// How long the head of a clipboard answer may stay unfinished before it is
/// taken for the keys it looks like: Python's `ESCAPE_TIMEOUT`.
pub const CLIPBOARD_HEAD_WAIT: std::time::Duration = std::time::Duration::from_millis(50);
/// How soon a second Esc must follow the first to be the same key: Python's
/// `ESCAPE_TIMEOUT`, the wait its parser gives a lone `ESC` before it reports
/// one, in which a second `ESC` joins it.
pub const ESCAPE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(50);
/// The kitty keyboard protocol, pushed onto the terminal's own stack of flags
/// and popped again: 1 disambiguates, 2 reports releases and repeats, 4 the
/// shifted key, 8 every key -- a bare modifier included -- as an escape, 16
/// the text a key produces.  2 and 8 are the point: they are the only way a
/// terminal says a modifier is *held*.  A terminal that does not know the
/// sequence ignores it, so it is pushed without asking first.  Focus
/// reporting (1004) comes with it, because a release that happens in another
/// window never arrives, and losing the focus is the cue to forget what was
/// held.
pub const KEYBOARD_ON: &str = "\x1b[>31u\x1b[?1004h";
pub const KEYBOARD_OFF: &str = "\x1b[?1004l\x1b[<u";
/// Application keypad mode (DECKPAM) and back (DECKPNM): the only way a
/// terminal without the kitty protocol tells the keypad's `+` from the other
/// one, by sending `SS3 k` instead of the character.  Written only where
/// [`TerminalInfo::keypad`](crate::capabilities::TerminalInfo::keypad) says,
/// which detection never does: crossterm drops an `SS3` it does not know.
pub const KEYPAD_ON: &str = "\x1b=";
pub const KEYPAD_OFF: &str = "\x1b>";
pub const CLEAR_SCREEN: &str = "\x1b[H\x1b[2J";
// OSC 4 rewrites one of the sixteen colour registers, OSC 104 with no argument
// puts all of them back.  This is the terminal's answer to what a DOS palette
// did to the VGA DAC, and the only way to reach a terminal that names nothing
// but the sixteen: pinning a colour cannot help when the terminal has no way
// to be told what the colour is.
pub const PALETTE_RESET: &str = "\x1b]104\x1b\\";

/// The OSC 4 sequences setting the terminal's colour registers to `palette`.
pub fn palette_sgr(palette: &Palette) -> String {
    let mut out = String::new();
    for (index, (r, g, b)) in palette.iter().enumerate() {
        let _ = write!(out, "\x1b]4;{index};rgb:{r:02x}/{g:02x}/{b:02x}\x1b\\");
    }
    out
}

/// What [`Terminal::stop`] would write for the terminal started last, for
/// the panic hook, which cannot reach the terminal object.  Set by `start`,
/// so a panic undoes exactly what was asked for and nothing else.
static RESTORE: Mutex<String> = Mutex::new(String::new());

/// What a named key is sent back out as -- the inverse of the naming in
/// [`from_crossterm`], in the form a terminal in its normal (rather than
/// application) cursor mode emits.  `enter` is a carriage return because that
/// is what a tty in raw mode actually delivers, whatever the key is named.
const KEY_SEQUENCES: [(&str, &str); 27] = [
    ("up", "\x1b[A"),
    ("down", "\x1b[B"),
    ("right", "\x1b[C"),
    ("left", "\x1b[D"),
    ("home", "\x1b[H"),
    ("end", "\x1b[F"),
    ("insert", "\x1b[2~"),
    ("delete", "\x1b[3~"),
    ("pageup", "\x1b[5~"),
    ("pagedown", "\x1b[6~"),
    ("f1", "\x1bOP"),
    ("f2", "\x1bOQ"),
    ("f3", "\x1bOR"),
    ("f4", "\x1bOS"),
    ("f5", "\x1b[15~"),
    ("f6", "\x1b[17~"),
    ("f7", "\x1b[18~"),
    ("f8", "\x1b[19~"),
    ("f9", "\x1b[20~"),
    ("f10", "\x1b[21~"),
    ("f11", "\x1b[23~"),
    ("f12", "\x1b[24~"),
    ("tab", "\t"),
    ("enter", "\r"),
    ("backspace", "\x7f"),
    ("escape", "\x1b"),
    ("space", " "),
];

/// The control bytes 0x1C-0x1F, by the symbol on the key that sends them.
const CTRL_SYMBOLS: [(&str, u8); 4] = [("\\", 0x1C), ("]", 0x1D), ("^", 0x1E), ("_", 0x1F)];

fn key_sequence(key: &str) -> Option<&'static str> {
    KEY_SEQUENCES
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, sequence)| *sequence)
}

/// Turn a key press back into the bytes a terminal would have sent.
///
/// The inverse of the input decoding, and needed for the same reason
/// [`crate::console`] exists: a child program on a pty this application owns
/// has to be typed at, and what it expects is bytes, not events.
///
/// Alt is the ESC prefix, which is how the decoder recognises it coming the
/// other way.  A key with no encoding -- a bare modifier, or a name the
/// decoder never produces -- produces nothing rather than guessing.
///
/// The keys as a terminal in normal cursor mode sends them; see
/// [`encode_key_with`] for a program that turned application mode on.
pub fn encode_key(event: &KeyEvent) -> Vec<u8> {
    encode_key_with(event, false)
}

/// The keys DECCKM (application cursor mode) moves from `CSI` to `SS3`.
const CURSOR_KEYS: [&str; 6] = ["up", "down", "right", "left", "home", "end"];

/// `sequence` carrying xterm's modifier parameter, `1 + shift + 2*alt + 4*ctrl`.
///
/// `CSI A` becomes `CSI 1 ; m A`, `CSI 15 ~` becomes `CSI 15 ; m ~`, and
/// `SS3 P` -- F1 to F4 -- becomes `CSI 1 ; m P`, which is what xterm sends
/// and what every curses terminfo entry for it expects.
fn with_modifiers(sequence: &str, modifier: u8) -> String {
    if let Some(rest) = sequence.strip_prefix("\x1bO") {
        return format!("\x1b[1;{modifier}{rest}");
    }
    if let Some(rest) = sequence.strip_suffix('~') {
        return format!("{rest};{modifier}~");
    }
    let last = sequence.chars().last().unwrap_or_default();
    format!("\x1b[1;{modifier}{last}")
}

/// [`encode_key`] for a program in the cursor mode it asked for: Python's
/// `encode_key(event, application_cursor=)`.
///
/// `application_cursor` is the child's DECCKM, which a full-screen program
/// turns on with its keypad (`smkx`): the arrows, Home and End then send
/// `SS3` rather than `CSI`, and a curses program recognises only the
/// spelling its terminfo entry names -- so an arrow sent the other way does
/// nothing at all in `htop` or `mc`.
///
/// A special key held with Shift, Alt or Ctrl carries xterm's modifier
/// parameter rather than losing the modifier.  Alt on anything else is the
/// ESC prefix.
pub fn encode_key_with(event: &KeyEvent, application_cursor: bool) -> Vec<u8> {
    let key = event.key.as_str();
    if key == "tab" && event.shift && !(event.ctrl || event.alt) {
        return b"\x1b[Z".to_vec();
    }
    let special = key_sequence(key).unwrap_or("");
    if special.starts_with('\x1b') && special.len() > 1 {
        let modifier =
            1 + u8::from(event.shift) + 2 * u8::from(event.alt) + 4 * u8::from(event.ctrl);
        if modifier > 1 {
            return with_modifiers(special, modifier).into_bytes();
        }
        if application_cursor && CURSOR_KEYS.contains(&key) {
            let last = special.chars().last().unwrap_or_default();
            return format!("\x1bO{last}").into_bytes();
        }
        return special.as_bytes().to_vec();
    }
    let mut single = key.chars();
    let only = match (single.next(), single.next()) {
        (Some(char), None) => Some(char),
        _ => None,
    };
    let text: String = if event.ctrl {
        if let Some(letter @ 'a'..='z') = only {
            char::from(letter as u8 - b'a' + 1).to_string()
        } else if key == "space" {
            "\0".to_string()
        } else if let Some((_, byte)) = CTRL_SYMBOLS.iter().find(|(symbol, _)| *symbol == key) {
            char::from(*byte).to_string()
        } else {
            key_sequence(key).unwrap_or("").to_string()
        }
    } else if let Some(sequence) = key_sequence(key) {
        sequence.to_string()
    } else if let Some(char) = event.char {
        char.to_string()
    } else if let Some(char) = only {
        char.to_string()
    } else {
        String::new()
    };
    if text.is_empty() {
        return Vec::new();
    }
    let text = if event.alt {
        format!("\x1b{text}")
    } else {
        text
    };
    text.into_bytes()
}

/// The button number a mouse report carries, before modifiers and motion.
fn mouse_code(button: MouseButton) -> Option<u32> {
    match button {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        MouseButton::WheelUp => Some(64),
        MouseButton::WheelDown => Some(65),
        MouseButton::WheelLeft => Some(66),
        MouseButton::WheelRight => Some(67),
        MouseButton::None => None,
    }
}

/// Turn a mouse action back into the report a program on a pty asked for.
///
/// The mouse half of [`encode_key`].  `tracking` is the mode the program
/// turned on -- 9 reports presses only, 1000 presses and releases, 1002 a
/// held button's moves as well, 1003 every move -- and an action the mode
/// does not report encodes to nothing.  `sgr` is mode 1006: `CSI < b;x;y M`
/// for a press and `m` for a release, which carries any column; without it
/// the legacy `CSI M` form, which cannot name a column past 222.
/// Coordinates are `event`'s, zero-based, in whatever the program's screen
/// is -- the caller shifts them.
pub fn encode_mouse(event: &MouseClickEvent, tracking: u32, sgr: bool) -> Vec<u8> {
    if ![9, 1000, 1002, 1003].contains(&tracking) {
        return Vec::new();
    }
    let button = mouse_code(event.button);
    let mut code = match (event.action, button) {
        (MouseAction::Move, button) => {
            if tracking == 1003 || (tracking == 1002 && button.is_some()) {
                button.unwrap_or(3) + 32
            } else {
                return Vec::new();
            }
        }
        (_, None) => return Vec::new(),
        (MouseAction::Release, Some(button)) => {
            if tracking == 9 || button >= 64 {
                return Vec::new();
            }
            if sgr { button } else { 3 }
        }
        (MouseAction::Press, Some(button)) => button,
    };
    if tracking != 9 {
        code += 4 * u32::from(event.shift) + 8 * u32::from(event.alt) + 16 * u32::from(event.ctrl);
    }
    let (x, y) = (event.x + 1, event.y + 1);
    if sgr {
        let last = if event.action == MouseAction::Release {
            'm'
        } else {
            'M'
        };
        return format!("\x1b[<{code};{x};{y}{last}").into_bytes();
    }
    if !(1..=223).contains(&x) || !(1..=223).contains(&y) {
        return Vec::new();
    }
    vec![
        0x1b,
        b'[',
        b'M',
        (32 + code) as u8,
        (32 + x) as u8,
        (32 + y) as u8,
    ]
}

/// What the application draws on and reads its size from.
///
/// [`Terminal`] is the real tty; tests put a fake in its place.
pub trait TerminalDevice {
    /// True if input comes from a tty, so the application reads it.
    fn is_tty(&self) -> bool;

    /// Current `(columns, lines)`.
    fn size(&self) -> (i32, i32);

    /// What this terminal supports: one fixed answer for its whole life, so
    /// that every frame quantises colours the same way.
    fn info(&self) -> TerminalInfo;

    fn start(&mut self);

    fn stop(&mut self);

    fn set_title(&mut self, title: &str);

    /// Queue `text` for output; nothing reaches the tty until `flush`.
    fn write(&mut self, text: &str);

    fn flush(&mut self);

    /// The byte the tty's line discipline erases with -- `stty erase`,
    /// termios `VERASE` -- as read by [`TerminalDevice::start`] before raw
    /// mode; `None` before then or without a tty.  It is what the terminal
    /// sends for Backspace, because a terminal and its tty are set up to
    /// agree on it, and it is the only place that answer is written down.
    fn erase(&self) -> Option<u8> {
        None
    }

    /// Put `text` on the terminal's clipboard, or its primary selection.
    fn set_clipboard(&mut self, text: &str, primary: bool) {
        if self.info().clipboard {
            self.write(&clipboard_osc(text, primary));
            self.flush();
        }
    }

    /// Ask for the clipboard; the answer arrives as a paste, if at all.
    fn query_clipboard(&mut self, primary: bool) {
        if self.info().clipboard {
            self.write(&clipboard_query(primary));
            self.flush();
        }
    }

    /// Give the screen back -- the normal screen, the modes off -- but stay
    /// raw: for an application that relays another program on the real
    /// terminal, as Midnight Commander does its subshell.  Every byte typed
    /// still comes to the application unchanged, and the tty's line
    /// discipline neither echoes nor cooks it.  Nothing by default.
    fn suspend(&mut self) {}

    /// Take the screen back after [`TerminalDevice::suspend`], blank: the
    /// caller repaints all of it.  Nothing by default.
    fn resume(&mut self) {}

    /// Write `data` as it is, now: a relayed program's own output, which
    /// need not be UTF-8 and is not this terminal's to re-encode.  Dropped by
    /// default.
    fn write_bytes(&mut self, data: &[u8]) {
        let _ = data;
    }
}

/// The tty the application draws on.
///
/// [`Terminal::start`] switches to the alternate screen in raw mode;
/// [`Terminal::stop`] puts everything back.  Both are idempotent and `Drop`
/// calls `stop`, so an application that dies mid-frame still leaves a usable
/// terminal behind.
pub struct Terminal {
    /// What this terminal supports.  Detected from the environment unless
    /// stated outright, and detected at construction rather than on first
    /// use so that it is one fixed answer for the life of the terminal -- a
    /// frame that quantised colours differently from the one before it would
    /// show up as the diff repainting cells nothing had changed.
    pub info: TerminalInfo,
    /// Asked for only if wanted *and* supported: a caller says whether it
    /// wants mouse input at all, `info` says whether asking is any use.
    pub mouse: bool,
    /// Whether to rewrite the terminal's own sixteen colour registers, so
    /// that even a terminal naming nothing else paints the pinned palette.
    /// Off by default: it changes colours outside this application's cells
    /// for as long as it runs, and a process killed outright leaves them
    /// changed until something resets them.
    pub reprogram_palette: bool,
    /// Where output goes instead of stdout; such a terminal is never a tty.
    output: Option<Box<dyn Write>>,
    started: bool,
    /// Between [`TerminalDevice::suspend`] and [`TerminalDevice::resume`]:
    /// raw, but the screen and its modes given back.
    suspended: bool,
    raw: bool,
    /// See [`TerminalDevice::erase`].
    erase: Option<u8>,
    pending: String,
}

/// `VERASE` of the tty on standard input, or `None` if it has none.
fn erase_byte() -> Option<u8> {
    // SAFETY: `tcgetattr` writes into `attributes`, ours, and reads fd 0.
    unsafe {
        let mut attributes: libc::termios = std::mem::zeroed();
        (libc::tcgetattr(libc::STDIN_FILENO, &mut attributes) == 0)
            .then(|| attributes.c_cc[libc::VERASE])
    }
}

impl Terminal {
    /// The process's own tty, its capabilities read from the environment.
    pub fn new(mouse: bool) -> Terminal {
        Terminal::detected(mouse, None)
    }

    /// The process's own tty, its capabilities read from the environment
    /// with `palette` as the caller's own answer to what an index means.
    pub fn detected(mouse: bool, palette: Option<Palette>) -> Terminal {
        Terminal::with_info(mouse, TerminalInfo::detect(is_a_tty(), palette, None))
    }

    /// The process's own tty, with `info` stated rather than detected.
    pub fn with_info(mouse: bool, info: TerminalInfo) -> Terminal {
        Terminal {
            info,
            mouse: mouse && info.mouse,
            reprogram_palette: false,
            output: None,
            started: false,
            suspended: false,
            raw: false,
            erase: None,
            pending: String::new(),
        }
    }

    /// A terminal writing into `output` -- a file, a pipe or a test's buffer
    /// -- with `info` stated.  Not a tty, so it never touches raw mode.
    pub fn with_output(output: impl Write + 'static, mouse: bool, info: TerminalInfo) -> Terminal {
        let mut terminal = Terminal::with_info(mouse, info);
        terminal.output = Some(Box::new(output));
        terminal
    }

    /// Rewrite the terminal's colour registers while running, if `reprogram`
    /// -- and only if there is a palette to write and a screen of our own to
    /// write it for.
    pub fn reprogramming_palette(mut self, reprogram: bool) -> Terminal {
        self.reprogram_palette = reprogram && self.info.palette.is_some() && self.info.alt_screen;
        self
    }

    /// Everything [`Terminal::start`] turned on, turned off in the reverse
    /// order.  Each is guarded by the same flag, so a feature that was never
    /// asked for is never cancelled either -- sending the reset regardless
    /// would be harmless on a real terminal and noise in a pipe.
    fn restore_sequence(&self) -> String {
        let mut out = String::new();
        if self.reprogram_palette {
            out.push_str(PALETTE_RESET);
        }
        if self.info.keypad {
            out.push_str(KEYPAD_OFF);
        }
        if self.info.kitty_keyboard {
            out.push_str(KEYBOARD_OFF);
        }
        if self.info.bracketed_paste {
            out.push_str(PASTE_OFF);
        }
        if self.mouse {
            out.push_str(MOUSE_OFF);
        }
        // The shape reset is unconditional, like the SGR reset beside it: a
        // widget may have changed it at any point in the run, and the flag
        // that would say so belongs to a frame rather than to the terminal.
        out.push_str(&[AUTOWRAP_ON, CURSOR_SHAPE_RESET, SHOW_CURSOR, "\x1b[0m"].concat());
        if self.info.alt_screen {
            out.push_str(ALT_SCREEN_OFF);
        }
        out
    }
}

/// True if both standard input and output are a terminal.
///
/// A free function and not only [`TerminalDevice::is_tty`], because the answer
/// is wanted *before* a terminal exists: an application that states its own
/// capabilities has to call [`TerminalInfo::detect`] first, and that needs to
/// know.
pub fn is_a_tty() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

impl TerminalDevice for Terminal {
    fn is_tty(&self) -> bool {
        self.output.is_none() && is_a_tty()
    }

    /// Current `(columns, lines)`, falling back to 80x24.
    fn size(&self) -> (i32, i32) {
        match crossterm::terminal::size() {
            Ok((columns, lines)) => (i32::from(columns).max(1), i32::from(lines).max(1)),
            Err(_) => (80, 24),
        }
    }

    fn info(&self) -> TerminalInfo {
        self.info
    }

    fn erase(&self) -> Option<u8> {
        self.erase
    }

    fn start(&mut self) {
        if self.started {
            return;
        }
        self.started = true;
        if self.output.is_none() {
            *RESTORE
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = self.restore_sequence();
            install_panic_hook();
        }
        if self.is_tty() {
            self.erase = erase_byte();
            self.raw = crossterm::terminal::enable_raw_mode().is_ok();
        }
        self.enter_modes();
    }

    fn stop(&mut self) {
        if !self.started {
            return;
        }
        self.started = false;
        if !self.suspended {
            self.leave_modes();
        }
        self.suspended = false;
        if self.raw {
            let _ = crossterm::terminal::disable_raw_mode();
            self.raw = false;
        }
    }

    fn suspend(&mut self) {
        if !self.started || self.suspended {
            return;
        }
        self.suspended = true;
        self.leave_modes();
    }

    fn resume(&mut self) {
        if !self.started || !self.suspended {
            return;
        }
        self.suspended = false;
        self.enter_modes();
    }

    fn write_bytes(&mut self, data: &[u8]) {
        self.flush();
        // A closed tty is not worth crashing over.
        let _ = match &mut self.output {
            Some(output) => output.write_all(data).and_then(|()| output.flush()),
            None => {
                let mut out = io::stdout().lock();
                out.write_all(data).and_then(|()| out.flush())
            }
        };
    }

    fn set_title(&mut self, title: &str) {
        if self.info.title {
            self.write(&format!("\x1b]0;{title}\x07"));
        }
    }

    /// Queue `text` for output; nothing reaches the tty until [`Terminal::flush`].
    fn write(&mut self, text: &str) {
        self.pending.push_str(text);
    }

    fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let data = std::mem::take(&mut self.pending);
        // A closed tty is not worth crashing over.
        let _ = match &mut self.output {
            Some(output) => output
                .write_all(data.as_bytes())
                .and_then(|()| output.flush()),
            None => {
                let mut out = io::stdout().lock();
                out.write_all(data.as_bytes()).and_then(|()| out.flush())
            }
        };
    }
}

impl Terminal {
    /// The screen and every mode [`TerminalDevice::start`] asks for.
    fn enter_modes(&mut self) {
        if self.info.alt_screen {
            self.write(ALT_SCREEN_ON);
        }
        self.write(&[AUTOWRAP_OFF, HIDE_CURSOR, CLEAR_SCREEN].concat());
        if self.mouse {
            self.write(MOUSE_ON);
        }
        if self.info.bracketed_paste {
            self.write(PASTE_ON);
        }
        if self.info.kitty_keyboard {
            self.write(KEYBOARD_ON);
        }
        if self.info.keypad {
            self.write(KEYPAD_ON);
        }
        if self.reprogram_palette
            && let Some(palette) = self.info.palette
        {
            self.write(&palette_sgr(&palette));
        }
        self.flush();
    }

    /// Everything [`Terminal::enter_modes`] turned on, turned off.
    fn leave_modes(&mut self) {
        let restore = self.restore_sequence();
        self.write(&restore);
        self.flush();
    }
}

impl Default for Terminal {
    fn default() -> Terminal {
        Terminal::new(true)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Restore the terminal before a panic message is printed, so it is readable
/// and not lost on the alternate screen.
fn install_panic_hook() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let _ = crossterm::terminal::disable_raw_mode();
            let restore = RESTORE.lock().map_or_else(
                |poisoned| poisoned.into_inner().clone(),
                |held| held.clone(),
            );
            let mut out = io::stdout().lock();
            let _ = out.write_all(restore.as_bytes()).and_then(|()| out.flush());
            drop(out);
            previous(info);
        }));
    });
}

/// Translate a crossterm event into a navkit one, or `None` if navkit has no
/// use for it (focus changes, key releases).
/// What the keyboard has said is held, turning crossterm's reports into
/// navkit events: Python's `InputParser.modifiers` and its kitty half.
///
/// crossterm decodes the kitty keyboard protocol itself -- `CSI u` keys,
/// releases and repeats, a bare modifier as [`ct::KeyCode::Modifier`], focus
/// in and out -- so what is left here is the held set.  A release is no key;
/// a bare modifier moves the set and nothing else; a kitty press or release
/// carries the whole set, so each one also corrects a release that went
/// missing; losing the focus forgets what was held, since its release happens
/// somewhere this application will never hear about.
///
/// **Legacy input never holds a modifier**: a legacy Ctrl+F5 is followed by
/// no release, so believing it would leave Ctrl held for good.  Python tells
/// the kitty form by its bytes (a `u`, an event type after a `:`); crossterm's
/// press looks the same either way, so a press is trusted only once this
/// state has seen something only the kitty protocol sends -- a bare modifier,
/// a repeat or a release.  Holding Alt is a bare modifier, so in practice the
/// first press that matters is already trusted.
///
/// **It also reads the terminal's answer to [`clipboard_query`]**, Python's
/// `InputParser._clipboard_reply`.  crossterm decodes no OSC: `ESC ] 52 ; c ;
/// <base64> BEL` reaches here as Alt+], the characters, and Ctrl+G (an `ESC
/// \` end as Alt+\\).  So an Alt+] is held while what follows spells `52;`,
/// the rest is gathered to the end, and the whole is one [`PasteEvent`] -- an
/// empty answer, none.  A head that stops matching, or that nothing finishes
/// for [`CLIPBOARD_HEAD_WAIT`] ([`KeyboardState::flush`]), is the keys it
/// looked like after all.
///
/// **A doubled Esc is one Escape key** (Python's `1213dfd7d`): some terminals
/// send the pair for a single press, and Midnight Commander's habit of
/// double-tapping Esc lands both inside the timeout, where two keys would
/// close a drop-down and then the dialog under it.  crossterm already reads
/// `ESC ESC` in one read as one Esc; a legacy Esc within [`ESCAPE_TIMEOUT`]
/// of one just reported -- the pair split across reads, or the double tap --
/// is dropped here.  crossterm decides a lone `ESC` by whether more input is
/// waiting, not by Python's timeout, so two corners differ: three in one read
/// are one key here (crossterm's pair, then a lone one inside the window)
/// and two in Python, and `ESC ESC [ A` is Esc, `[`, `A` here (crossterm
/// reports the pair before it sees the `[`) where Python reads Esc, Up.
#[derive(Debug, Clone, Default)]
pub struct KeyboardState {
    /// The modifiers held down, as far as the kitty protocol has said.
    pub modifiers: Modifiers,
    /// Whether anything only the kitty protocol sends has arrived.
    is_kitty: bool,
    /// Whether 0x08 is Ctrl+H rather than Backspace.  A legacy terminal
    /// sends one byte for Backspace and 0x08 for Ctrl+H, and which byte
    /// Backspace is depends on the terminal: 0x7F almost everywhere now
    /// (VTE, xterm, konsole), 0x08 on some.  Unknown, 0x08 stays Backspace,
    /// as it always was; the application sets this from
    /// [`TerminalDevice::erase`] once the tty has said.  Only legacy input
    /// asks: once the kitty protocol has shown itself, Backspace arrives as
    /// a key of its own and a Ctrl+H is always one.
    pub ctrl_h: bool,
    /// A clipboard answer arriving: what was held of it, and its text so far.
    reply: Option<ClipboardReply>,
    /// When the last Esc was reported, unless a second has joined it since.
    escape_at: Option<std::time::Instant>,
}

#[derive(Debug, Clone)]
struct ClipboardReply {
    /// The events held while the head still matched, to give back if it stops.
    held: Vec<ct::Event>,
    /// What followed `ESC ]`.
    text: String,
    since: std::time::Instant,
}

/// A character typed with no Ctrl or Alt (a capital's Shift aside).
fn plain_char(event: &ct::Event) -> Option<char> {
    match event {
        ct::Event::Key(key)
            if key.kind == ct::KeyEventKind::Press
                && !key
                    .modifiers
                    .intersects(ct::KeyModifiers::CONTROL | ct::KeyModifiers::ALT) =>
        {
            match key.code {
                ct::KeyCode::Char(c) => Some(c),
                _ => None,
            }
        }
        _ => None,
    }
}

/// `event` is `char` pressed with exactly `modifiers`.
fn is_key(event: &ct::Event, char: char, modifiers: ct::KeyModifiers) -> bool {
    matches!(event, ct::Event::Key(key)
        if key.kind == ct::KeyEventKind::Press
            && key.code == ct::KeyCode::Char(char)
            && key.modifiers == modifiers)
}

impl KeyboardState {
    /// What `event` means to navkit: none, one or two events -- a
    /// [`ModifiersEvent`] when the held set moved, then the key, if any --
    /// or, at the end of a clipboard answer, the paste.
    pub fn translate(&mut self, event: ct::Event) -> Vec<Event> {
        self.translate_at(event, std::time::Instant::now())
    }

    /// [`KeyboardState::translate`], `event` having arrived at `now`: the
    /// one clock the doubled-Esc rule reads, given so a test can.
    pub fn translate_at(&mut self, event: ct::Event, now: std::time::Instant) -> Vec<Event> {
        let is_escape = matches!(&event, ct::Event::Key(key)
            if key.code == ct::KeyCode::Esc
                && key.modifiers.is_empty()
                && key.kind == ct::KeyEventKind::Press);
        let before = self.escape_at.take();
        if !is_escape || self.reply.is_some() || self.is_kitty {
            return self.decode(event);
        }
        if before.is_some_and(|at| now.saturating_duration_since(at) <= ESCAPE_TIMEOUT) {
            // The second of a pair: the same key.
            return Vec::new();
        }
        self.escape_at = Some(now);
        self.decode(event)
    }

    fn decode(&mut self, event: ct::Event) -> Vec<Event> {
        if let Some(mut reply) = self.reply.take() {
            let char = plain_char(&event);
            if reply.text.len() < CLIPBOARD_HEAD.len() {
                if let Some(char) = char {
                    let head = format!("{}{char}", reply.text);
                    if CLIPBOARD_HEAD.starts_with(&head) {
                        reply.text = head;
                        reply.held.push(event);
                        self.reply = Some(reply);
                        return Vec::new();
                    }
                }
                // Not an answer after all: what was held is the keys it was.
                let mut out = self.release(reply.held);
                out.extend(self.decode(event));
                return out;
            }
            if is_key(&event, 'g', ct::KeyModifiers::CONTROL)
                || is_key(&event, '\\', ct::KeyModifiers::ALT)
            {
                let data = &reply.text[CLIPBOARD_HEAD.len()..];
                let data = data.split_once(';').map_or("", |(_, data)| data);
                let text = crate::base64::decode(data.as_bytes())
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                    .unwrap_or_default();
                return if text.is_empty() {
                    Vec::new()
                } else {
                    vec![Event::Paste(PasteEvent { text })]
                };
            }
            if let Some(char) = char {
                reply.text.push(char);
                if reply.text.len() <= CLIPBOARD_REPLY_MAX {
                    self.reply = Some(reply);
                }
                return Vec::new();
            }
            // Something no answer holds: the answer is abandoned.
            return self.decode(event);
        }
        if is_key(&event, ']', ct::KeyModifiers::ALT) {
            self.reply = Some(ClipboardReply {
                held: vec![event],
                text: String::new(),
                since: std::time::Instant::now(),
            });
            return Vec::new();
        }
        self.translate_key(event)
    }

    /// When the head of a clipboard answer began arriving, while it is
    /// unfinished: past [`CLIPBOARD_HEAD_WAIT`] the caller [`flush`]es it.
    ///
    /// [`flush`]: KeyboardState::flush
    pub fn pending_since(&self) -> Option<std::time::Instant> {
        self.reply
            .as_ref()
            .filter(|reply| reply.text.len() < CLIPBOARD_HEAD.len())
            .map(|reply| reply.since)
    }

    /// The head of a clipboard answer that never came: Alt+], and whatever
    /// followed it typed as it was.
    pub fn flush(&mut self) -> Vec<Event> {
        match self.reply.take() {
            Some(reply) if reply.text.len() < CLIPBOARD_HEAD.len() => self.release(reply.held),
            other => {
                self.reply = other;
                Vec::new()
            }
        }
    }

    fn release(&mut self, held: Vec<ct::Event>) -> Vec<Event> {
        held.into_iter()
            .flat_map(|event| self.translate_key(event))
            .collect()
    }

    fn translate_key(&mut self, event: ct::Event) -> Vec<Event> {
        let key = match &event {
            ct::Event::FocusLost => return self.hold(Modifiers::NONE),
            ct::Event::Key(key) => *key,
            _ => return from_crossterm(event).into_iter().collect(),
        };
        if let ct::KeyCode::Modifier(code) = key.code {
            self.is_kitty = true;
            return self.modifier_key(code, &key);
        }
        if key.kind != ct::KeyEventKind::Press {
            self.is_kitty = true;
        }
        if !self.is_kitty {
            return key_event_with(key, self.ctrl_h)
                .map(Event::Key)
                .into_iter()
                .collect();
        }
        let mut out = self.hold(self.held_by(&key));
        // A kitty key: a release is its own event, and a press promises one.
        // Under the kitty protocol Backspace is its own key (`CSI 127u`), so
        // a Ctrl+H is a Ctrl+H whatever the tty's erase byte.
        let press = key_event_with(
            ct::KeyEvent {
                kind: ct::KeyEventKind::Press,
                ..key
            },
            true,
        );
        if let Some(press) = press {
            out.push(if key.kind == ct::KeyEventKind::Release {
                Event::KeyRelease(KeyReleaseEvent::of(&press))
            } else {
                Event::Key(KeyEvent {
                    releases: true,
                    ..press
                })
            });
        }
        out
    }

    /// A bare modifier pressed or released: the held set, and only that.
    ///
    /// The report's own modifier field is taken as the rest of the state,
    /// and the key's own modifier is then forced to what the event says,
    /// because the protocol leaves open whether a modifier counts itself
    /// (crossterm always counts it).  Super, Hyper, Meta and the level shifts
    /// are not modifiers navkit names, and change nothing.
    fn modifier_key(&mut self, code: ct::ModifierKeyCode, key: &ct::KeyEvent) -> Vec<Event> {
        use ct::ModifierKeyCode as Code;
        let mut held = modifiers_of(key.modifiers);
        let pressed = key.kind != ct::KeyEventKind::Release;
        match code {
            Code::LeftShift | Code::RightShift => held.shift = pressed,
            Code::LeftControl | Code::RightControl => held.ctrl = pressed,
            Code::LeftAlt | Code::RightAlt => held.alt = pressed,
            _ => {}
        }
        self.hold(held)
    }

    /// What a kitty key report says is held.
    ///
    /// crossterm folds Shift into the key when the terminal sends the shifted
    /// character (flag 4): `CSI 97:65;2u` arrives as `A` with no Shift.  A
    /// capital says Shift is down; any other character that is no lower-case
    /// letter or digit is taken as leaving Shift where it was.
    fn held_by(&self, key: &ct::KeyEvent) -> Modifiers {
        let mut held = modifiers_of(key.modifiers);
        if !held.shift
            && let ct::KeyCode::Char(c) = key.code
        {
            held.shift = c.is_uppercase()
                || (self.modifiers.shift && !c.is_lowercase() && !c.is_ascii_digit() && c != ' ');
        }
        held
    }

    /// Make `held` the held set, and say so if that changed it.
    fn hold(&mut self, held: Modifiers) -> Vec<Event> {
        if held == self.modifiers {
            return Vec::new();
        }
        self.modifiers = held;
        vec![Event::Modifiers(ModifiersEvent { modifiers: held })]
    }
}

/// The three modifiers navkit names, out of crossterm's set.
fn modifiers_of(modifiers: ct::KeyModifiers) -> Modifiers {
    Modifiers {
        ctrl: modifiers.contains(ct::KeyModifiers::CONTROL),
        alt: modifiers.contains(ct::KeyModifiers::ALT),
        shift: modifiers.contains(ct::KeyModifiers::SHIFT),
    }
}

pub fn from_crossterm(event: ct::Event) -> Option<Event> {
    match event {
        ct::Event::Key(key) => key_event(key).map(Event::Key),
        ct::Event::Mouse(mouse) => Some(Event::MouseClick(mouse_event(mouse))),
        ct::Event::Resize(width, height) => Some(Event::Resize(ResizeEvent {
            width: i32::from(width).max(1),
            height: i32::from(height).max(1),
        })),
        ct::Event::Paste(text) => Some(Event::Paste(PasteEvent { text })),
        ct::Event::FocusGained | ct::Event::FocusLost => None,
    }
}

fn key_event(key: ct::KeyEvent) -> Option<KeyEvent> {
    key_event_with(key, false)
}

/// [`key_event`], with 0x08 -- crossterm's Ctrl+H -- read as Ctrl+H when
/// `ctrl_h`, else as Backspace; see [`KeyboardState::ctrl_h`].
fn key_event_with(key: ct::KeyEvent, ctrl_h: bool) -> Option<KeyEvent> {
    if key.kind == ct::KeyEventKind::Release {
        return None;
    }
    let ctrl = key.modifiers.contains(ct::KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(ct::KeyModifiers::ALT);
    let shift = key.modifiers.contains(ct::KeyModifiers::SHIFT);
    let named = |name: &str, char: Option<char>| KeyEvent {
        releases: false,
        key: name.to_string(),
        char,
        ctrl,
        alt,
        shift,
    };
    let event = match key.code {
        // The keypad's four operators are *not* folded: DOS Navigator's Gray
        // `+`, `-` and `*` are keys of their own, which a program binding one
        // must tell from the `+` above the letters.  Each keeps its `char`,
        // so wherever nothing binds it the key still types.  crossterm marks
        // them only from a kitty report; the rest of the keypad is folded.
        ct::KeyCode::Char(c)
            if key.state.contains(ct::KeyEventState::KEYPAD)
                && let Some(name) = keypad_operator(c) =>
        {
            named(name, Some(c))
        }
        ct::KeyCode::Char(c) if ctrl => {
            // crossterm reports the C0 bytes 0x1C-0x1F as Ctrl+4..7 and NUL
            // as Ctrl+Space; navkit names them by the symbol on the key.  In
            // raw mode BS (0x08) and LF (0x0A) arrive as Ctrl+H and Ctrl+J;
            // navkit reads them as backspace and enter, as the keys send.
            match c {
                'h' if !ctrl_h => return Some(named("backspace", None).without_ctrl()),
                'j' => return Some(named("enter", Some('\n')).without_ctrl()),
                _ => {}
            }
            let key = match c {
                ' ' => "space".to_string(),
                '4' => "\\".to_string(),
                '5' => "]".to_string(),
                '6' => "^".to_string(),
                '7' => "_".to_string(),
                c => c.to_lowercase().collect(),
            };
            let char = (c == ' ').then_some(' ');
            // Shift as the terminal said: a legacy C0 byte cannot say it, a
            // kitty report can (`CSI 91;6u`, Ctrl+Shift+[), and Python's
            // `_kitty_key` keeps it.
            KeyEvent {
                releases: false,
                key,
                char,
                ctrl,
                alt,
                shift,
            }
        }
        ct::KeyCode::Char(c) => KeyEvent {
            releases: false,
            key: c.to_lowercase().collect(),
            char: Some(c),
            ctrl,
            alt,
            shift: c.is_uppercase(),
        },
        ct::KeyCode::Enter => named("enter", Some('\n')),
        ct::KeyCode::Tab => named("tab", Some('\t')),
        ct::KeyCode::BackTab => KeyEvent {
            shift: true,
            ..named("tab", Some('\t'))
        },
        ct::KeyCode::Backspace => named("backspace", None),
        ct::KeyCode::Esc => named("escape", None),
        ct::KeyCode::Up => named("up", None),
        ct::KeyCode::Down => named("down", None),
        ct::KeyCode::Left => named("left", None),
        ct::KeyCode::Right => named("right", None),
        ct::KeyCode::Home => named("home", None),
        ct::KeyCode::End => named("end", None),
        ct::KeyCode::PageUp => named("pageup", None),
        ct::KeyCode::PageDown => named("pagedown", None),
        ct::KeyCode::Insert => named("insert", None),
        ct::KeyCode::Delete => named("delete", None),
        ct::KeyCode::KeypadBegin => named("center", None),
        ct::KeyCode::Menu => named("menu", None),
        ct::KeyCode::F(number) => named(&format!("f{number}"), None),
        ct::KeyCode::Null => KeyEvent {
            ctrl: true,
            ..named("space", Some(' '))
        },
        _ => return None,
    };
    Some(event)
}

/// The name of the keypad operator that types `char`.
fn keypad_operator(char: char) -> Option<&'static str> {
    match char {
        '/' => Some("kp_divide"),
        '*' => Some("kp_multiply"),
        '-' => Some("kp_minus"),
        '+' => Some("kp_plus"),
        _ => None,
    }
}

fn mouse_event(mouse: ct::MouseEvent) -> MouseClickEvent {
    let button = |button: ct::MouseButton| match button {
        ct::MouseButton::Left => MouseButton::Left,
        ct::MouseButton::Middle => MouseButton::Middle,
        ct::MouseButton::Right => MouseButton::Right,
    };
    let (button, action) = match mouse.kind {
        ct::MouseEventKind::Down(b) => (button(b), MouseAction::Press),
        ct::MouseEventKind::Up(b) => (button(b), MouseAction::Release),
        ct::MouseEventKind::Drag(b) => (button(b), MouseAction::Move),
        ct::MouseEventKind::Moved => (MouseButton::None, MouseAction::Move),
        ct::MouseEventKind::ScrollUp => (MouseButton::WheelUp, MouseAction::Press),
        ct::MouseEventKind::ScrollDown => (MouseButton::WheelDown, MouseAction::Press),
        ct::MouseEventKind::ScrollLeft => (MouseButton::WheelLeft, MouseAction::Press),
        ct::MouseEventKind::ScrollRight => (MouseButton::WheelRight, MouseAction::Press),
    };
    MouseClickEvent {
        x: i32::from(mouse.column),
        y: i32::from(mouse.row),
        button,
        action,
        ctrl: mouse.modifiers.contains(ct::KeyModifiers::CONTROL),
        alt: mouse.modifiers.contains(ct::KeyModifiers::ALT),
        shift: mouse.modifiers.contains(ct::KeyModifiers::SHIFT),
    }
}

impl KeyEvent {
    fn without_ctrl(self) -> KeyEvent {
        KeyEvent {
            ctrl: false,
            ..self
        }
    }
}
