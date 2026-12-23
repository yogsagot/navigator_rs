//! What the terminal on the other end can actually do.
//!
//! [`TerminalInfo`] is a set of flags and the decisions that follow from
//! them.  It exists so that those decisions are made **once, at the edge**,
//! rather than being spread through the code that draws: a widget asks for
//! the colour it wants, a stylesheet records the colour the original asked
//! for, and only the last step before bytes reach the tty asks whether this
//! terminal can express it.
//!
//! That order matters for the themes in particular.  Eight of DOS Navigator's
//! eleven palettes reprogram the sixteen VGA colour registers, so the only
//! honest transcription of one is the exact `#rrggbb` it asked for --
//! `BW.PAL` is a greyscale ramp whose *blue* register holds a grey, and
//! writing `blue` in the sheet would come back a real blue on any terminal.
//! Baking a sixteen-colour approximation into the `.nss` at generation time
//! would throw the original away for good, and on a terminal that can show
//! it, for nothing.  Keeping the palette exact and quantising here gives the
//! same result on a sixteen-colour terminal and the right one everywhere else.
//!
//! An *index* is the other half of the same question.  A sheet that says
//! `blue` is not asking for whatever blue the terminal's own theme paints: it
//! is the transcription of a palette that left the VGA colour registers alone,
//! and those registers held values.  [`TerminalInfo::palette`] is where a
//! caller says so.  Set it and an index resolves to the colour the adapter
//! really held, before the quantiser runs -- which costs nothing on a
//! sixteen-colour terminal, where the result quantises straight back to the
//! index it came from, and is what makes a theme look the same everywhere
//! rather than only on terminals whose own palette happens to resemble a VGA
//! one.  Left unset -- the default, because the kit knows nothing about DOS
//! -- an index is passed through as it always was.
//!
//! Detection is deliberately conservative.  A terminal that does not say it
//! supports more is assumed to do sixteen colours, because being downgraded
//! on a capable terminal is a disappointment and being upgraded on an
//! incapable one is a screenful of unreadable escape sequences.
//! `NAVKIT_COLORS` overrides the guess when the guess is wrong.

// The glyph tiers are re-exported so that a caller reading one kind of
// capability off this module can read the other from it too.  They are
// defined in `crate::glyphs`, with the character sets they govern.
use crate::glyphs::tier_named;
pub use crate::glyphs::{GLYPHS_ASCII, GLYPHS_NERD, GLYPHS_UNICODE};
use crate::style::{Color, Style};

/// Colour depths, as the number of distinct colours the terminal can name.
/// Compared with `>=` throughout, so the exact values only have to be ordered.
pub const MONOCHROME: u32 = 2;
pub const ANSI: u32 = 8;
pub const ANSI_BRIGHT: u32 = 16;
pub const EXTENDED: u32 = 256;
pub const TRUECOLOR: u32 = 1 << 24;

/// What `NAVKIT_COLORS` accepts, beyond a plain number.
const DEPTH_NAMES: [(&str, u32); 10] = [
    ("mono", MONOCHROME),
    ("monochrome", MONOCHROME),
    ("none", MONOCHROME),
    ("8", ANSI),
    ("ansi", ANSI),
    ("16", ANSI_BRIGHT),
    ("256", EXTENDED),
    ("truecolor", TRUECOLOR),
    ("24bit", TRUECOLOR),
    ("full", TRUECOLOR),
];

/// A colour as `(r, g, b)`, eight bits per channel.
pub type Rgb = (u8, u8, u8);

/// Sixteen colours: what each of the terminal's palette indices means.
pub type Palette = [Rgb; 16];

/// The sixteen ANSI colours as most terminals render them, in **navkit's**
/// index order -- which is ANSI's, where 1 is red and 4 is blue, and not the
/// DOS order the palettes are written in.  Only a reference for quantising: a
/// terminal's own theme decides what it really paints, which is exactly why
/// an index is left alone whenever the terminal can name it.
const ANSI_RGB: [Rgb; 16] = [
    (0, 0, 0),
    (170, 0, 0),
    (0, 170, 0),
    (170, 85, 0),
    (0, 0, 170),
    (170, 0, 170),
    (0, 170, 170),
    (170, 170, 170),
    (85, 85, 85),
    (255, 85, 85),
    (85, 255, 85),
    (255, 255, 85),
    (85, 85, 255),
    (255, 85, 255),
    (85, 255, 255),
    (255, 255, 255),
];

/// The same sixteen under the name that says what they *are*: the IBM VGA
/// adapter's default DAC.  A DOS palette that reprograms no register is asking
/// for exactly these.  `tools/palconv` carries them too, as the six-bit values
/// a `.PAL` stores and in DOS's index order; here they are widened (`42 ->
/// 170`, `21 -> 85`, `63 -> 255`) and in ANSI's.  One table serves both jobs
/// -- the reference the quantiser measures against, and the meaning an index
/// has when a caller pins one.
pub const VGA_PALETTE: Palette = ANSI_RGB;

/// The 6x6x6 colour cube's per-channel levels.
const CUBE_LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// Entry `index` of the 256-colour palette: 16 system colours, a 6x6x6 cube,
/// then 24 greys.
fn xterm_256(index: u8) -> Rgb {
    match index {
        0..=15 => ANSI_RGB[usize::from(index)],
        16..=231 => {
            let cube = index - 16;
            (
                CUBE_LEVELS[usize::from(cube / 36)],
                CUBE_LEVELS[usize::from(cube / 6 % 6)],
                CUBE_LEVELS[usize::from(cube % 6)],
            )
        }
        _ => {
            let level = 8 + (index - 232) * 10;
            (level, level, level)
        }
    }
}

/// Squared "redmean" distance -- cheap, and much closer to the eye than RGB.
///
/// Plain Euclidean distance in RGB puts a saturated blue and a mid grey
/// nearer each other than either is to what they look like, which shows up as
/// the wrong sixteen-colour approximation for exactly the dark blues these
/// palettes are full of.
fn distance(a: Rgb, b: Rgb) -> i64 {
    let (ar, ag, ab) = (i64::from(a.0), i64::from(a.1), i64::from(a.2));
    let (br, bg, bb) = (i64::from(b.0), i64::from(b.1), i64::from(b.2));
    let mean = (ar + br) / 2;
    let (dr, dg, db) = (ar - br, ag - bg, ab - bb);
    (((512 + mean) * dr * dr) >> 8) + 4 * dg * dg + (((767 - mean) * db * db) >> 8)
}

/// The index of the closest of the first `count` palette entries to `rgb`;
/// the lowest index wins a tie.
///
/// Indices 0-15 are skipped when quantising into the 256-colour palette: what
/// a terminal paints for those is its own theme's business, so picking one
/// would make the result depend on something we cannot see.  The cube and
/// the grey ramp are fixed, and are what the extended palette is for.
fn nearest(rgb: Rgb, count: u32) -> u8 {
    let start = if count > ANSI_BRIGHT { 16 } else { 0 };
    let last = u8::try_from(count - 1).unwrap_or(u8::MAX);
    let mut best = (start, distance(rgb, xterm_256(start)));
    for index in start + 1..=last {
        let candidate = distance(rgb, xterm_256(index));
        if candidate < best.1 {
            best = (index, candidate);
        }
    }
    best.0
}

/// `color` as an `(r, g, b)` triple, resolving a palette index.
pub fn rgb_of(color: Color) -> Rgb {
    match color {
        Color::Rgb(r, g, b) => (r, g, b),
        Color::Indexed(index) => xterm_256(index),
    }
}

/// What this terminal supports, and what to do about it.
///
/// Every field is a plain flag so that a caller may state one outright rather
/// than discovering it -- `TerminalInfo { colors: ANSI_BRIGHT, ..default }`
/// in a test, or [`TerminalInfo::detect`] in an application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TerminalInfo {
    /// How many distinct colours the terminal can name.  One of the constants
    /// above; compared with `>=`, never for equality.
    pub colors: u32,
    /// Whether `\x1b[?1049h` will be honoured.  False leaves the scrollback
    /// alone, which is what a pipe or a `dumb` terminal wants.
    pub alt_screen: bool,
    /// Whether to ask for mouse reports at all.
    pub mouse: bool,
    /// Whether to ask for bracketed paste, so a paste arrives as one event.
    pub bracketed_paste: bool,
    /// Whether `OSC 0` sets something a user can see.
    pub title: bool,
    /// What a palette index *means* -- sixteen `(r, g, b)` triples, or `None`
    /// to leave that to the terminal's own theme.  See [`TerminalInfo::adapt`].
    pub palette: Option<Palette>,
    /// Which characters will arrive as shapes: one of the `GLYPHS_*` tiers,
    /// compared with `>=`.  Unicode is the assumption when nobody has said
    /// otherwise, box drawing being safe on any terminal of the last thirty
    /// years that reads UTF-8.
    pub glyphs: u8,
    /// Whether to push the kitty keyboard protocol, the only way a terminal
    /// reports a bare modifier and a release -- what lets a key bar follow a
    /// held Alt.  Pushed without a query, since a terminal that does not know
    /// it ignores it; `NAVKIT_KEYBOARD=legacy` is the way out if one does
    /// not.
    pub kitty_keyboard: bool,
    /// Whether to put the keypad in application mode (DECKPAM), so a legacy
    /// terminal reports its `+` and `-` as keys of their own (`SS3 k`).
    ///
    /// **Never detected**, where Python's is on for every interactive
    /// terminal: crossterm reads input, and it drops an `SS3` sequence it
    /// does not know -- the keypad's operators and its Enter (`SS3 M`) --
    /// without an event, so DECKPAM would lose those keys rather than name
    /// them.  The kitty protocol reports the keypad by its own codes, which
    /// crossterm does mark; on a legacy terminal Gray `+` arrives as a plain
    /// `+`, which nav binds too.  Kept so a caller that reads its own input
    /// can ask for it.
    pub keypad: bool,
    /// Whether a cell's [`Style::link`] is written as an OSC 8 hyperlink.  A
    /// terminal that does not know OSC 8 swallows it as an unknown OSC, which
    /// is nearly all of them -- the Linux console is the exception, and
    /// prints the tail of it as text.
    pub hyperlinks: bool,
    /// Whether a copy is written to the terminal's clipboard as OSC 52, and a
    /// paste asked of it.  Off only where the sequence would be printed rather
    /// than swallowed; a terminal that knows it but refuses it -- VTE, most of
    /// all -- costs a few bytes, which is why [`crate::clipboard`] offers the
    /// copy to the desktop's own tools as well.
    pub clipboard: bool,
}

/// How far a dimmed foreground is mixed toward its background.  Lighter than
/// Ghostty's `faint-opacity` default of 0.5, because the background dims too.
pub const DIM_FOREGROUND: f64 = 0.35;
/// What a dimmed background is scaled by.  SGR 2 never touches a background.
pub const DIM_BACKGROUND: f64 = 0.75;

/// `color`'s exact value, or `None` if only the terminal knows it.
///
/// An index below 16 is the terminal's theme's business --
/// [`TerminalInfo::adapt`] has already resolved one when a palette is pinned
/// -- and the cube and the grey ramp above it are fixed.
fn known_rgb(color: Option<Color>) -> Option<Rgb> {
    match color? {
        Color::Rgb(r, g, b) => Some((r, g, b)),
        Color::Indexed(index) if u32::from(index) >= ANSI_BRIGHT => {
            Some(rgb_of(Color::Indexed(index)))
        }
        Color::Indexed(_) => None,
    }
}

/// Python's `round`: half to even, which is what makes the two ports agree
/// on a channel that lands on `.5` (`170 * 0.75`).
fn channel(value: f64) -> u8 {
    value.round_ties_even().clamp(0.0, 255.0) as u8
}

/// Faint as colours: `fg`, `bg`, and whether SGR 2 is still needed.
///
/// **SGR 2 is not a colour, and terminals disagree about it.**  VTE -- and so
/// xfce4-terminal, GNOME Terminal and every other terminal built on it --
/// dims only a foreground named by *index*, and draws a direct-RGB one at full
/// strength.  Ghostty and JediTerm dim both.  A pinned palette on a truecolor
/// terminal sends nothing but direct RGB, so on VTE a faint frame came out
/// exactly as bright as the frame before it.  And none of them dims a
/// background at all.
///
/// So wherever the colour is known it is dimmed here: the background scaled
/// toward black, the foreground mixed toward that dimmed background (or toward
/// black when the background is the terminal's default).  SGR 2 is kept only
/// for a foreground whose value only the terminal knows -- its default, or an
/// unpinned index -- which is the one case every terminal does dim.  Only a
/// truecolor terminal comes here: below it a computed colour would be
/// quantised to something coarser than the dimming itself.
pub fn dim_colors(fg: Option<Color>, bg: Option<Color>) -> (Option<Color>, Option<Color>, bool) {
    let mut bg = bg;
    let bg_rgb = known_rgb(bg).map(|(r, g, b)| {
        let scale = |c: u8| channel(f64::from(c) * DIM_BACKGROUND);
        (scale(r), scale(g), scale(b))
    });
    if let Some((r, g, b)) = bg_rgb {
        bg = Some(Color::Rgb(r, g, b));
    }
    let Some((r, g, b)) = known_rgb(fg) else {
        return (fg, bg, true);
    };
    let (tr, tg, tb) = bg_rgb.unwrap_or((0, 0, 0));
    let mix = |c: u8, t: u8| {
        let c = f64::from(c);
        channel(c + (f64::from(t) - c) * DIM_FOREGROUND)
    };
    (
        Some(Color::Rgb(mix(r, tr), mix(g, tg), mix(b, tb))),
        bg,
        false,
    )
}

impl Default for TerminalInfo {
    fn default() -> TerminalInfo {
        TerminalInfo {
            colors: ANSI_BRIGHT,
            alt_screen: true,
            mouse: true,
            bracketed_paste: true,
            title: true,
            palette: None,
            glyphs: GLYPHS_UNICODE,
            kitty_keyboard: true,
            keypad: false,
            hyperlinks: true,
            clipboard: true,
        }
    }
}

/// Terminals that **bundle** a Nerd Font symbol fallback, so the icons render
/// whatever font the user configured.  That is a fact about the emulator
/// rather than a guess about the font, which is what makes it safe to act on;
/// every other terminal has to say so itself.
const NERD_TERM_PROGRAMS: [&str; 2] = ["wezterm", "ghostty"];
const NERD_TERM_FRAGMENTS: [&str; 2] = ["kitty", "ghostty"];
const NERD_MARKERS: [&str; 3] = ["KITTY_WINDOW_ID", "WEZTERM_PANE", "GHOSTTY_RESOURCES_DIR"];

/// Whether Nerd Font glyphs can be expected to arrive as shapes.
///
/// Two kinds of evidence, and neither is a guess about which font the user
/// picked.  `NERD_FONT` is the de-facto variable a user already sets to say
/// so; the rest name terminals that ship the symbol fallback themselves.
///
/// A multiplexer hides all of it -- inside tmux or screen `TERM` becomes
/// `screen-256color` and the marker variables are not forwarded -- so a
/// session there reports Unicode and `NAVKIT_GLYPHS=nerd` is the answer.
fn is_nerd_font(get: &impl Fn(&str) -> String) -> bool {
    if matches!(
        get("NERD_FONT").trim().to_lowercase().as_str(),
        "1" | "true" | "yes"
    ) {
        return true;
    }
    if NERD_TERM_PROGRAMS.contains(&get("TERM_PROGRAM").trim().to_lowercase().as_str()) {
        return true;
    }
    let term = get("TERM");
    if NERD_TERM_FRAGMENTS
        .iter()
        .any(|fragment| term.contains(fragment))
    {
        return true;
    }
    NERD_MARKERS.iter().any(|marker| !get(marker).is_empty())
}

/// Whether the locale says this terminal is reading UTF-8.
///
/// Most specific first, as POSIX orders them: `LC_ALL` overrides `LC_CTYPE`,
/// which overrides `LANG`.
fn is_utf8(get: &impl Fn(&str) -> String) -> bool {
    for name in ["LC_ALL", "LC_CTYPE", "LANG"] {
        let value = get(name).to_lowercase();
        if !value.is_empty() {
            return value.contains("utf-8") || value.contains("utf8");
        }
    }
    false
}

/// Everything on, for a caller that has no terminal to ask -- rendering to a
/// string, a test, a buffer someone else will decide what to do with.
pub const FULL: TerminalInfo = TerminalInfo {
    colors: TRUECOLOR,
    alt_screen: true,
    mouse: true,
    bracketed_paste: true,
    title: true,
    palette: None,
    glyphs: GLYPHS_NERD,
    kitty_keyboard: true,
    keypad: false,
    hyperlinks: true,
    clipboard: true,
};

impl TerminalInfo {
    /// Only `TerminalInfo` at depth `colors`, everything else as the default.
    pub fn with_colors(colors: u32) -> TerminalInfo {
        TerminalInfo {
            colors,
            ..TerminalInfo::default()
        }
    }

    pub fn is_truecolor(&self) -> bool {
        self.colors >= TRUECOLOR
    }

    pub fn is_monochrome(&self) -> bool {
        self.colors < ANSI
    }

    pub fn is_nerd_font(&self) -> bool {
        self.glyphs >= GLYPHS_NERD
    }

    pub fn is_unicode(&self) -> bool {
        self.glyphs >= GLYPHS_UNICODE
    }

    /// Read the process environment for what this terminal admits to; see
    /// [`TerminalInfo::detect_from`].
    pub fn detect(is_tty: bool, palette: Option<Palette>, glyphs: Option<u8>) -> TerminalInfo {
        TerminalInfo::detect_from(|name| std::env::var(name).ok(), is_tty, palette, glyphs)
    }

    /// Read `environment` for what this terminal admits to.
    ///
    /// The rules, most specific first:
    ///
    /// - `NAVKIT_COLORS` wins outright, being the escape hatch for when the
    ///   rest of this guesses wrong.  It takes a depth name or a number.
    /// - `NO_COLOR` set to anything means no colour, per no-color.org.
    /// - `COLORTERM` is the only reliable statement of truecolor support.
    /// - `TERM` carrying `256color` means the extended palette; `dumb` or
    ///   nothing at all means a terminal that cannot be assumed to do
    ///   anything, and the interactive features are switched off with it.
    /// - Anything else gets sixteen colours, which has been safe since about
    ///   1990 and is the conservative half of a guess that has to be made.
    ///
    /// `palette` is the caller's own answer to what an index means -- an
    /// application that transcribes a fixed palette states it here rather
    /// than discovering it, since no environment variable could say.
    /// `NAVKIT_PALETTE` overrides it either way: `dos` or `vga` pins the VGA
    /// registers, `terminal` (or `none`, `off`) hands the question back to
    /// the terminal's own theme.
    ///
    /// `glyphs` is the same arrangement for the character repertoire, and
    /// `NAVKIT_GLYPHS` (`ascii`, `unicode`, `nerd`) overrides it.  Left to
    /// itself the guess runs: a plain terminal gets ASCII, one of the
    /// emulators [`is_nerd_font`] knows gets the Nerd tier, a UTF-8 locale
    /// gets Unicode, and anything else gets ASCII -- conservative in the same
    /// direction as the colour guess, since a missing glyph is a replacement
    /// box on every line of the frame.
    ///
    /// `NAVKIT_KEYBOARD` (`kitty`, or `legacy`) says whether to push the
    /// kitty keyboard protocol, which is otherwise pushed on any interactive
    /// terminal.
    ///
    /// `NAVKIT_HYPERLINKS` (`on` or `off`) says whether to write OSC 8
    /// hyperlinks, which are otherwise written on any interactive terminal
    /// but the Linux console.  `NAVKIT_CLIPBOARD` does the same for OSC 52.
    pub fn detect_from(
        environment: impl Fn(&str) -> Option<String>,
        is_tty: bool,
        palette: Option<Palette>,
        glyphs: Option<u8>,
    ) -> TerminalInfo {
        let get = |name: &str| environment(name).unwrap_or_default();
        let term = get("TERM");
        let is_plain = !is_tty || term.is_empty() || term == "dumb";

        let mut colors = if is_plain {
            MONOCHROME
        } else if matches!(
            get("COLORTERM").to_lowercase().as_str(),
            "truecolor" | "24bit"
        ) {
            TRUECOLOR
        } else if term.contains("256color") {
            EXTENDED
        } else {
            ANSI_BRIGHT
        };

        if !get("NO_COLOR").is_empty() {
            colors = MONOCHROME;
        }
        let requested = get("NAVKIT_COLORS").trim().to_lowercase();
        if let Some((_, depth)) = DEPTH_NAMES.iter().find(|(name, _)| *name == requested) {
            colors = *depth;
        } else if !requested.is_empty() && requested.chars().all(|char| char.is_ascii_digit()) {
            // A number past any depth is as good as truecolor.
            colors = requested.parse().unwrap_or(u32::MAX);
        }

        let glyphs = glyphs.unwrap_or_else(|| {
            if is_plain {
                GLYPHS_ASCII
            } else if is_nerd_font(&get) {
                GLYPHS_NERD
            } else if is_utf8(&get) {
                GLYPHS_UNICODE
            } else {
                GLYPHS_ASCII
            }
        });
        let glyphs = tier_named(&get("NAVKIT_GLYPHS")).unwrap_or(glyphs);

        let kitty_keyboard = match get("NAVKIT_KEYBOARD").trim().to_lowercase().as_str() {
            "legacy" | "none" | "off" => false,
            "kitty" => true,
            _ => !is_plain,
        };

        let hyperlinks = match get("NAVKIT_HYPERLINKS").trim().to_lowercase().as_str() {
            "on" | "yes" | "1" => true,
            "off" | "no" | "0" | "none" => false,
            _ => !is_plain && get("TERM") != "linux",
        };

        let clipboard = match get("NAVKIT_CLIPBOARD").trim().to_lowercase().as_str() {
            "on" | "yes" | "1" => true,
            "off" | "no" | "0" | "none" => false,
            _ => !is_plain && get("TERM") != "linux",
        };

        let palette = match get("NAVKIT_PALETTE").trim().to_lowercase().as_str() {
            "dos" | "vga" => Some(VGA_PALETTE),
            "terminal" | "none" | "off" => None,
            _ => palette,
        };

        TerminalInfo {
            colors,
            palette,
            glyphs,
            alt_screen: !is_plain,
            mouse: !is_plain,
            bracketed_paste: !is_plain,
            title: !is_plain,
            kitty_keyboard,
            keypad: false,
            hyperlinks,
            clipboard,
        }
    }

    /// `color` as the nearest thing this terminal can actually name.
    ///
    /// With no [`TerminalInfo::palette`] set, an index the terminal can name
    /// is returned untouched, so a sheet that says `blue` keeps whatever blue
    /// the user's own theme paints.  Only a colour it cannot name -- a
    /// truecolor triple on a sixteen-colour tty, a 256-palette index on an
    /// eight-colour one -- is quantised, and then against a fixed reference.
    ///
    /// With a palette set, an index is first resolved to the colour that
    /// palette holds for it and then treated like any other triple.  On a
    /// sixteen-colour terminal that is a round trip: the quantiser searches
    /// the very table [`VGA_PALETTE`] came from and hands back the index it
    /// started with.  So pinning only ever changes what a terminal that can
    /// do better is asked for, which is what makes it safe to do by default.
    pub fn adapt(&self, color: Option<Color>) -> Option<Color> {
        self.adapt_with(color, true)
    }

    /// [`TerminalInfo::adapt`], saying whether the palette applies: `pinned`
    /// false skips it for this colour, so an index then means what the
    /// terminal's own theme says, whatever [`TerminalInfo::palette`] holds --
    /// which is what a child program's output asks for.  Python's
    /// `adapt(color, pinned=False)`.
    pub fn adapt_with(&self, color: Option<Color>, pinned: bool) -> Option<Color> {
        let mut color = color?;
        if self.is_monochrome() {
            return None;
        }
        if pinned
            && let (Some(palette), Color::Indexed(index)) = (&self.palette, color)
            && let Some(&(r, g, b)) = palette.get(usize::from(index))
        {
            color = Color::Rgb(r, g, b);
        }
        if self.colors >= TRUECOLOR {
            return Some(color);
        }
        if let Color::Indexed(index) = color
            && u32::from(index) < self.colors.min(ANSI_BRIGHT)
        {
            return Some(color);
        }
        let rgb = rgb_of(color);
        if self.colors >= EXTENDED {
            return Some(Color::Indexed(nearest(rgb, EXTENDED)));
        }
        let nearest = nearest(rgb, ANSI_BRIGHT);
        // An eight-colour terminal has no bright half; fold onto the base hue
        // rather than dropping to the nearest of eight, which would send a
        // bright yellow to brown by way of a much longer detour.
        Some(Color::Indexed(if self.colors >= ANSI_BRIGHT {
            nearest
        } else {
            nearest % 8
        }))
    }

    /// `style` with both its colours put through [`TerminalInfo::adapt`], and
    /// its link dropped if this terminal is not to be sent one.
    ///
    /// A `dim` style is dimmed here, by colour, wherever that colour is known
    /// -- see [`dim_colors`].
    pub fn adapt_style(&self, style: Style) -> Style {
        let pinned = !style.terminal_palette;
        let (mut fg, mut bg, mut dim) = (
            self.adapt_with(style.fg, pinned),
            self.adapt_with(style.bg, pinned),
            style.dim,
        );
        if dim && self.colors >= TRUECOLOR {
            (fg, bg, dim) = dim_colors(fg, bg);
        }
        Style {
            fg,
            bg,
            dim,
            link: style.link.filter(|_| self.hyperlinks),
            ..style
        }
    }

    /// The escape sequence selecting `style` on this terminal.
    pub fn sgr(&self, style: &Style) -> String {
        self.adapt_style(*style).sgr()
    }
}
