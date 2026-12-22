//! The screen a child program paints on.
//!
//! This is the other half of [`crate::terminal`].  There, bytes arriving from
//! the user are decoded into events; here, bytes arriving from a program
//! Navigator started are decoded into cells.  Having them -- rather than
//! letting them go straight to the terminal -- is the whole point: DOS
//! Navigator could show the last program's output behind its panels because
//! in DOS there was one screen and the output was still sitting in it.  A
//! terminal will not hand its cells back, so the only way to have them is to
//! have been the one who received them.
//!
//! The emulation itself is the `vt100` crate, a complete VT implementation
//! and -- with `libc` for the pty -- the run-time dependency this costs.  What
//! lives here is the translation between its idea of a screen and navkit's:
//!
//! * its colours are a default, an index or an `(r, g, b)` triple, where
//!   [`Style`] wants a palette index or a triple.  [`color_of`] is the whole
//!   of that seam.
//! * its grid is reached a cell at a time; navkit's is a list of rows.  The
//!   mirror below is a real [`ScreenBuffer`], brought up to date once per
//!   change, so painting the console costs one bulk row copy per frame.
//!
//! The two happen to agree on the thing that would have been painful to
//! reconcile: a double-width character occupies its own cell plus a following
//! cell holding `""`.

use std::io::Read;
use std::num::NonZeroU16;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use compact_str::CompactString;

use crate::screen::{Cell, Region, ScreenBuffer, Surface};
use crate::style::{Color, DEFAULT_STYLE, Style};

/// How many lines of scrollback a console keeps by default.
pub const DEFAULT_HISTORY: usize = 2000;

/// How much of a page one scroll moves, as Python's pyte has it: half.
const PAGE_RATIO: f64 = 0.5;

/// The first sixteen entries of the 256-colour table, as xterm (and pyte)
/// define them.  A colour that arrives as one of these triples -- through an
/// index above 15 or as true colour -- folds back onto its index, because pyte
/// carries colours as hex strings and looks them up in exactly this table.
/// Without the fold `ESC [ 38;5;16 m` would step around a pinned palette, so
/// the same black would come out two different colours depending on which
/// escape asked for it.
const FIRST_SIXTEEN: [(u8, u8, u8); 16] = [
    (0x00, 0x00, 0x00),
    (0xcd, 0x00, 0x00),
    (0x00, 0xcd, 0x00),
    (0xcd, 0xcd, 0x00),
    (0x00, 0x00, 0xee),
    (0xcd, 0x00, 0xcd),
    (0x00, 0xcd, 0xcd),
    (0xe5, 0xe5, 0xe5),
    (0x7f, 0x7f, 0x7f),
    (0xff, 0x00, 0x00),
    (0x00, 0xff, 0x00),
    (0xff, 0xff, 0x00),
    (0x5c, 0x5c, 0xff),
    (0xff, 0x00, 0xff),
    (0x00, 0xff, 0xff),
    (0xff, 0xff, 0xff),
];

/// The levels of one axis of the 6x6x6 colour cube.
const CUBE_LEVELS: [u8; 6] = [0x00, 0x5f, 0x87, 0xaf, 0xd7, 0xff];

/// The triple behind entry `index` of the 256-colour table.
fn indexed_rgb(index: u8) -> (u8, u8, u8) {
    match index {
        0..=15 => FIRST_SIXTEEN[index as usize],
        16..=231 => {
            let cube = index - 16;
            (
                CUBE_LEVELS[(cube / 36) as usize],
                CUBE_LEVELS[(cube / 6 % 6) as usize],
                CUBE_LEVELS[(cube % 6) as usize],
            )
        }
        _ => {
            let level = 8 + (index - 232) * 10;
            (level, level, level)
        }
    }
}

/// A triple as navkit has it: an index if it is one of the sixteen.
fn fold(red: u8, green: u8, blue: u8) -> Color {
    match FIRST_SIXTEEN
        .iter()
        .position(|rgb| *rgb == (red, green, blue))
    {
        Some(index) => Color::Indexed(index as u8),
        None => Color::Rgb(red, green, blue),
    }
}

/// Translate one emulator colour into a navkit colour.
///
/// `None` for the default -- meaning the terminal's own -- an index where the
/// colour came from the sixteen, and an `(r, g, b)` triple otherwise.  An SGR
/// 30-37 or 90-97 arrives as an index 0-15, so `ESC [ 33 m` lands on index 3:
/// the register, not a colour, which is what a pinned palette resolves.
pub fn color_of(color: vt100::Color) -> Option<Color> {
    match color {
        vt100::Color::Default => None,
        vt100::Color::Idx(index @ 0..=15) => Some(Color::Indexed(index)),
        vt100::Color::Idx(index) => {
            let (red, green, blue) = indexed_rgb(index);
            Some(fold(red, green, blue))
        }
        vt100::Color::Rgb(red, green, blue) => Some(fold(red, green, blue)),
    }
}

/// The [`Style`] an emulator cell is asking for.
///
/// Blink and strike-through have nowhere to go -- `Style` carries the
/// attributes a DOS Navigator cell could have, and those are not among them.
/// Neither does dim, which pyte never decoded.
pub fn style_of(cell: &vt100::Cell) -> Style {
    Style {
        fg: color_of(cell.fgcolor()),
        bg: color_of(cell.bgcolor()),
        bold: cell.bold(),
        italic: cell.italic(),
        underline: cell.underline(),
        reverse: cell.inverse(),
        // The program asked for the terminal's colours, not DOS Navigator's.
        terminal_palette: true,
        ..DEFAULT_STYLE
    }
}

fn non_zero(value: i32) -> NonZeroU16 {
    NonZeroU16::new(value.clamp(1, i32::from(u16::MAX)) as u16).unwrap_or(NonZeroU16::MIN)
}

/// What the emulator hands back to Navigator: the questions a program asks
/// the terminal.
///
/// Python's `_Screen` had more to do -- pyte recorded mode 1049 and did
/// nothing about it, handed a private `CSI ?` to handlers that crashed on it,
/// and read xterm's `CSI > 4 ; 2 m` as underline and bold.  vt100 keeps an
/// alternate grid with no scrollback and dispatches on the intermediates, so
/// a form it does not know reaches [`vt100::Callbacks::unhandled_csi`] and
/// draws nothing.  What is left is the answers, which pyte wrote to a
/// `write_process_input` it left a no-op and vt100 does not write at all.
/// Kept here until [`ConsoleScreen::take_answers`] -- where Python calls a
/// `respond` callback -- so the screen stays `Send` and the owner of the pty
/// writes them.
#[derive(Default)]
struct Answers {
    pending: Vec<u8>,
}

impl vt100::Callbacks for Answers {
    /// pyte's three: device status (`CSI 5 n` -- fine), the cursor position
    /// (`CSI 6 n`), and the primary device attributes (`CSI c`, `CSI 0 c`),
    /// answered as a VT102.  A private form (`CSI ? 6 n`) is not answered, as
    /// Python's screen drops it.
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        first: Option<u8>,
        _second: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let respond = |answers: &mut Answers, data: &[u8]| answers.pending.extend_from_slice(data);
        if first.is_some() {
            return;
        }
        let parameter = params
            .first()
            .and_then(|param| param.first())
            .copied()
            .unwrap_or(0);
        match (c, parameter) {
            ('n', 5) => respond(self, b"\x1b[0n"),
            ('n', 6) => {
                let (row, column) = screen.cursor_position();
                respond(self, format!("\x1b[{};{}R", row + 1, column + 1).as_bytes());
            }
            ('c', 0) => respond(self, b"\x1b[?6c"),
            _ => {}
        }
    }
}

/// A terminal screen Navigator owns, and the cells it currently shows.
///
/// Feed it the bytes a child program writes and it keeps a [`ScreenBuffer`]
/// up to date; [`ConsoleScreen::blit_into`] paints that buffer wherever it is
/// wanted.
pub struct ConsoleScreen {
    parser: vt100::Parser<Answers>,
    /// The mirror.  The emulator's grid is the right shape for an emulator and
    /// the wrong one for a blit; keeping a real grid beside it means the
    /// per-frame cost is a row copy rather than a lookup per cell.
    mirror: ScreenBuffer,
    is_synced: bool,
}

impl ConsoleScreen {
    pub fn new(columns: i32, lines: i32) -> ConsoleScreen {
        ConsoleScreen::with_history(columns, lines, DEFAULT_HISTORY)
    }

    pub fn with_history(columns: i32, lines: i32, history: usize) -> ConsoleScreen {
        let (columns, lines) = (columns.max(1), lines.max(1));
        ConsoleScreen {
            parser: vt100::Parser::new_with_callbacks(
                non_zero(lines),
                non_zero(columns),
                history,
                Answers::default(),
            ),
            mirror: ScreenBuffer::new(columns, lines, DEFAULT_STYLE),
            is_synced: false,
        }
    }

    // -- geometry -------------------------------------------------------------

    pub fn columns(&self) -> i32 {
        i32::from(self.parser.screen().size().1.get())
    }

    pub fn lines(&self) -> i32 {
        i32::from(self.parser.screen().size().0.get())
    }

    pub fn resize(&mut self, columns: i32, lines: i32) {
        let (columns, lines) = (columns.max(1), lines.max(1));
        if (columns, lines) == (self.columns(), self.lines()) {
            return;
        }
        self.parser
            .screen_mut()
            .set_size(non_zero(lines), non_zero(columns));
        self.mirror.resize(columns, lines, DEFAULT_STYLE);
        self.is_synced = false;
    }

    // -- input ----------------------------------------------------------------

    /// Decode `data` onto the screen.
    ///
    /// The parser keeps whatever it cannot yet decode, so a UTF-8 character
    /// or an escape sequence split across two reads is handled once the rest
    /// arrives -- the same guarantee the input decoder gives in the other
    /// direction.  New output snaps the view back to the live screen.
    pub fn feed(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        self.parser.screen_mut().set_scrollback(0);
        self.parser.process(data);
        self.is_synced = false;
    }

    pub fn reset(&mut self) {
        self.parser.process(b"\x1bc");
        self.parser.screen_mut().clear_scrollback();
        self.is_synced = false;
    }

    // -- what the program asked the terminal for -------------------------------

    /// The screen's answers to the program's queries since the last call --
    /// where the cursor is, what the terminal is -- for the owner to write
    /// down the pty.  A curses program that asks and never hears back can sit
    /// waiting.  Python's `ConsoleScreen.respond`, turned round.
    pub fn take_answers(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.parser.callbacks_mut().pending)
    }

    /// DECCKM: the program wants its arrows as `SS3`, not `CSI`.
    pub fn application_cursor(&self) -> bool {
        self.parser.screen().application_cursor()
    }

    /// The mouse mode the program turned on (9, 1000, 1002, 1003), or 0.
    pub fn mouse_tracking(&self) -> u32 {
        use vt100::MouseProtocolMode as Mode;
        match self.parser.screen().mouse_protocol_mode() {
            Mode::None => 0,
            Mode::Press => 9,
            Mode::PressRelease => 1000,
            Mode::ButtonMotion => 1002,
            Mode::AnyMotion => 1003,
        }
    }

    /// Mode 1006: mouse reports in SGR's `CSI < b ; x ; y M/m` form.
    pub fn mouse_sgr(&self) -> bool {
        self.parser.screen().mouse_protocol_encoding() == vt100::MouseProtocolEncoding::Sgr
    }

    /// A full-screen program is on the alternate screen.
    pub fn alternate(&self) -> bool {
        self.parser.screen().alternate_screen()
    }

    /// The rows on view as text, top to bottom: pyte's `screen.display`,
    /// without the blanks a row is padded with on the right.
    pub fn display(&self) -> Vec<String> {
        let screen = self.parser.screen();
        screen.rows(0, screen.size().1.get()).collect()
    }

    // -- scrollback -----------------------------------------------------------

    /// How many lines one page of scrolling moves.
    fn page(&self) -> usize {
        (f64::from(self.lines()) * PAGE_RATIO).ceil() as usize
    }

    /// Scroll one page back into history.
    pub fn prev_page(&mut self) {
        let page = self.page();
        let screen = self.parser.screen_mut();
        let offset = screen.scrollback();
        // Clamped by the emulator to what history there is.
        screen.set_scrollback(offset + page);
        self.is_synced = false;
    }

    /// Scroll one page forward, back towards the live screen.
    pub fn next_page(&mut self) {
        let page = self.page();
        let screen = self.parser.screen_mut();
        let offset = screen.scrollback();
        screen.set_scrollback(offset.saturating_sub(page));
        self.is_synced = false;
    }

    /// True when the view is somewhere above the live screen.
    pub fn scrolled_back(&self) -> bool {
        self.parser.screen().scrollback() > 0
    }

    // -- output ---------------------------------------------------------------

    /// `(x, y, hidden)` for the child's cursor.  Hidden while the view is
    /// scrolled back too: it belongs to a screen that is not showing.
    pub fn cursor(&self) -> (i32, i32, bool) {
        let screen = self.parser.screen();
        let (row, column) = screen.cursor_position();
        let is_hidden = screen.hide_cursor() || self.scrolled_back();
        (i32::from(column), i32::from(row), is_hidden)
    }

    /// Bring the mirror up to date; return whether anything moved.
    pub fn sync(&mut self) -> bool {
        if self.is_synced {
            return false;
        }
        self.is_synced = true;
        let screen = self.parser.screen();
        let (lines, columns) = (self.lines(), self.columns());
        let mut has_moved = false;
        for y in 0..lines {
            for x in 0..columns {
                let Some(cell) = screen.cell(y as u16, x as u16) else {
                    continue;
                };
                let style = style_of(cell);
                let text = if cell.is_wide_continuation() {
                    // The trailing half of a wide character.
                    CompactString::const_new("")
                } else if cell.has_contents() {
                    CompactString::from(cell.contents())
                } else {
                    CompactString::const_new(" ")
                };
                let fresh = Cell { text, style };
                if self.mirror.get(x, y) != fresh {
                    self.mirror.put(x, y, fresh);
                    has_moved = true;
                }
            }
        }
        has_moved
    }

    /// The cells the child has painted, synced as of this call.
    pub fn surface(&mut self) -> &ScreenBuffer {
        self.sync();
        &self.mirror
    }

    /// The text shown from cell `start` through cell `end`, both `(x, y)`.
    ///
    /// Read as a terminal reads a selection: row by row from `start` to
    /// `end`, inclusive, each row with its trailing blanks dropped and the
    /// rows joined by line breaks.  The trailing half of a wide character is
    /// no character at all and is skipped.  What is shown means what is on
    /// screen now -- history, when the view is scrolled back.
    pub fn text(&mut self, start: (i32, i32), end: (i32, i32)) -> String {
        let ((sx, sy), (ex, ey)) = ordered(start, end);
        let (columns, lines) = (self.columns(), self.lines());
        let surface = self.surface();
        let mut rows = Vec::new();
        for y in sy.max(0)..=ey.min(lines - 1) {
            let left = if y == sy { sx } else { 0 };
            let right = if y == ey { ex + 1 } else { columns };
            let row: String = (left.max(0)..right.min(columns))
                .map(|x| surface.get(x, y).text.to_string())
                .collect();
            rows.push(row.trim_end().to_string());
        }
        rows.join("\n")
    }

    /// Paint the console onto `surface` at `x`, `y`.
    pub fn blit_into(&mut self, surface: &mut dyn Surface, x: i32, y: i32) {
        self.sync();
        surface.blit(&self.mirror, x, y, Region::default());
    }
}

/// Two cells in reading order: top to bottom, then left to right.
pub fn ordered(a: (i32, i32), b: (i32, i32)) -> ((i32, i32), (i32, i32)) {
    if (a.1, a.0) <= (b.1, b.0) {
        (a, b)
    } else {
        (b, a)
    }
}

/// One way of asking a host for what is on its screen: handed the number of
/// lines wanted, it returns the screen as bytes to feed, or `None`.
pub type Capture = fn(i32) -> Option<Vec<u8>>;

/// The hosts [`seed_from_host`] asks, in order.
pub const CAPTURES: [(&str, Capture); 3] = [
    ("tmux", capture_tmux),
    ("kitty", capture_kitty),
    ("vcsa", capture_vcsa),
];

/// Fill `console` with whatever was on the real screen before we started.
///
/// Best effort, and usually impossible: output printed before Navigator ran
/// belongs to the terminal, and no escape sequence asks for it back.  Where a
/// host does keep it and will say so, this is the closest thing to what DOS
/// Navigator got for free by reading video memory.  Returns the name of the
/// route that worked, or `None`.
pub fn seed_from_host(console: &mut ConsoleScreen) -> Option<&'static str> {
    seed_with(console, &CAPTURES)
}

/// [`seed_from_host`] with the routes given rather than the real ones.
pub fn seed_with(
    console: &mut ConsoleScreen,
    captures: &[(&'static str, Capture)],
) -> Option<&'static str> {
    for (name, capture) in captures {
        if let Some(data) = capture(console.lines()).filter(|data| !data.is_empty()) {
            console.feed(&data);
            return Some(name);
        }
    }
    None
}

/// Whether `program` is on `PATH`.
fn is_on_path(program: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|directory| directory.join(program).is_file())
}

/// Run `argv` and return what it printed, if it succeeded within two seconds.
fn run(argv: &[&str]) -> Option<Vec<u8>> {
    if !is_on_path(argv[0]) {
        return None;
    }
    let mut child = Command::new(argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut output = Vec::new();
        stdout.read_to_end(&mut output).map(|_| output)
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    let status = loop {
        if let Some(status) = child.try_wait().ok()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let output = reader.join().ok()?.ok()?;
    status.success().then_some(output)
}

fn is_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

pub fn capture_tmux(lines: i32) -> Option<Vec<u8>> {
    if !is_set("TMUX") {
        return None;
    }
    // -e keeps the attributes, -p writes to stdout, -S starts `lines` rows
    // above the visible region so the seed is a full screen and not a stub.
    run(&[
        "tmux",
        "capture-pane",
        "-p",
        "-e",
        "-S",
        &format!("-{lines}"),
    ])
}

pub fn capture_kitty(_lines: i32) -> Option<Vec<u8>> {
    if !is_set("KITTY_WINDOW_ID") {
        return None;
    }
    run(&["kitty", "@", "get-text", "--extent", "screen", "--ansi"])
}

/// Read a Linux virtual console straight out of the kernel.
///
/// `/dev/vcsa<n>` is this project's ancestor: four header bytes, then one
/// character byte and one attribute byte per cell -- the layout DOS Navigator
/// read at `B800:0000`.  It exists only on a real VT, and only for a process
/// that may open it.
pub fn capture_vcsa(_lines: i32) -> Option<Vec<u8>> {
    let tty = std::env::var("TTY")
        .ok()
        .filter(|tty| !tty.is_empty())
        .or_else(controlling_tty)?;
    let number = tty.strip_prefix("/dev/tty")?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let raw = std::fs::read(format!("/dev/vcsa{number}")).ok()?;
    Some(decode_vcsa(&raw)).filter(|data| !data.is_empty())
}

/// The SGR stream that repaints a `/dev/vcsa` snapshot.
pub fn decode_vcsa(raw: &[u8]) -> Vec<u8> {
    if raw.len() < 4 {
        return Vec::new();
    }
    let (rows, columns) = (usize::from(raw[0]), usize::from(raw[1]));
    let cells = &raw[4..];
    let mut out = String::new();
    for row in 0..rows {
        for column in 0..columns {
            let offset = (row * columns + column) * 2;
            if offset + 1 >= cells.len() {
                break;
            }
            let (char, attribute) = (cells[offset], cells[offset + 1]);
            // The VGA attribute byte: low nibble foreground, high nibble
            // background, with the top bit meaning bright background on a
            // console that is not blinking.
            out.push_str(&format!(
                "\x1b[0;{};{}m",
                30 + (attribute & 7),
                40 + ((attribute >> 4) & 7)
            ));
            if attribute & 0x08 != 0 {
                out.push_str("\x1b[1m");
            }
            out.push(if (32..127).contains(&char) {
                char::from(char)
            } else {
                ' '
            });
        }
        out.push_str("\x1b[0m\r\n");
    }
    out.into_bytes()
}

fn controlling_tty() -> Option<String> {
    std::fs::read_link(Path::new("/proc/self/fd/0"))
        .ok()
        .map(|path| path.to_string_lossy().into_owned())
}
