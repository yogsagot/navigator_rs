//! What the terminal's font can draw, and the character sets that follow.
//!
//! The character half of [`crate::capabilities`].  Colour has one question --
//! how many colours can this terminal name -- and this is the other one: which
//! *characters* will actually arrive as shapes rather than as replacement
//! boxes.
//!
//! Three tiers, ordered, compared with `>=` exactly as the colour depths are:
//!
//! - [`GLYPHS_ASCII`]: nothing above US-ASCII can be relied on.  A pipe, a
//!   `dumb` terminal, or a locale that is not UTF-8.
//! - [`GLYPHS_UNICODE`]: the box-drawing and block ranges are safe.  This is
//!   what any terminal on a UTF-8 locale gets, and what the kit assumes when it
//!   has nobody to ask.
//! - [`GLYPHS_NERD`]: the Private Use Area carries the Nerd Font icon set.
//!
//! The last of those cannot be *detected*, only argued about, and it is worth
//! being blunt about why.  No escape sequence reports the font a terminal is
//! using.  The usual trick -- print a glyph, ask for the cursor column with
//! `CSI 6n`, infer from how far it moved -- measures the terminal's own width
//! table and not whether the font has an outline for the codepoint, so on the
//! terminals where the answer is genuinely unknown it reports the same thing
//! either way.  [`crate::capabilities::TerminalInfo::detect_from`] therefore
//! names the terminals that *ship* a Nerd Font fallback and leaves everything
//! else to say so itself.
//!
//! Box character sets are held here rather than in [`crate::screen`] because
//! they are a vocabulary, and a vocabulary is what a stylesheet names.
//! `screen` takes the six characters and draws them; it never learns their
//! names, which is what keeps the buffer free of any knowledge of
//! capabilities.
//!
//! The widget library's vocabularies -- frame joins, scrollbar characters,
//! check and radio marks -- sit beside the box sets for the same reason, and
//! every one of them answers the same three questions a box set does.  **The
//! third answer is the same for all of them: a Nerd Font improves on none of
//! them.**  Every shape here is box-drawing, block-element or geometric-shape,
//! all of which [`GLYPHS_UNICODE`] already guarantees; the Private Use Area
//! carries icons and no better arrow, shade or tee.  The one case with a real
//! candidate is a check box, where `nf-fa-check_square` is a single glyph --
//! and it is refused because it collapses three cells into one and would move
//! every caption in a cluster.  Icons remain the application's vocabulary, and
//! `navigator/src/icons.rs` records why they are the project's one deliberate
//! departure rather than a licence for more.

/// The glyph repertoires, as ordered tiers.  Compared with `>=` throughout,
/// so only their order is meaningful.
pub const GLYPHS_ASCII: u8 = 1;
pub const GLYPHS_UNICODE: u8 = 2;
pub const GLYPHS_NERD: u8 = 3;

/// What `NAVKIT_GLYPHS` and `--glyphs` accept.
pub const GLYPH_NAMES: [(&str, u8); 7] = [
    ("ascii", GLYPHS_ASCII),
    ("unicode", GLYPHS_UNICODE),
    ("utf8", GLYPHS_UNICODE),
    ("utf-8", GLYPHS_UNICODE),
    ("nerd", GLYPHS_NERD),
    ("nerdfont", GLYPHS_NERD),
    ("nerd-font", GLYPHS_NERD),
];

/// A box character set: six characters, in the order
/// [`crate::screen::Surface::draw_box`] unpacks them -- top-left, top-right,
/// bottom-left, bottom-right, horizontal, vertical.
pub type BoxCharset = [char; 6];

pub const SINGLE_BOX: BoxCharset = ['┌', '┐', '└', '┘', '─', '│'];
pub const DOUBLE_BOX: BoxCharset = ['╔', '╗', '╚', '╝', '═', '║'];
pub const ROUND_BOX: BoxCharset = ['╭', '╮', '╰', '╯', '─', '│'];
pub const ASCII_BOX: BoxCharset = ['+', '+', '+', '+', '-', '|'];

/// The sets a stylesheet may name in a `border` declaration.
pub const BOX_CHARSETS: [(&str, BoxCharset); 4] = [
    ("single", SINGLE_BOX),
    ("double", DOUBLE_BOX),
    ("round", ROUND_BOX),
    ("ascii", ASCII_BOX),
];

/// The names of [`BOX_CHARSETS`]: the vocabulary `Widget`'s `border`
/// declares, so `border: dubble` fails at its `.nss` line.
pub const BOX_CHARSET_NAMES: [&str; BOX_CHARSETS.len()] = {
    let mut names = [""; BOX_CHARSETS.len()];
    let mut index = 0;
    while index < names.len() {
        names[index] = BOX_CHARSETS[index].0;
        index += 1;
    }
    names
};

/// The frame a widget draws when nothing says otherwise, and what [`charset`]
/// falls back to for a name it does not know.  A sheet can no longer be the
/// source of such a name -- [`crate::widget::BORDER`] declares this
/// vocabulary, so `border: dubble` fails at its `.nss` line -- but [`charset`]
/// is callable directly and still answers rather than panicking, the posture
/// `NAVKIT_COLORS` takes towards a depth it cannot read.
pub const DEFAULT_BOX: &str = "single";

fn named_box(name: &str) -> Option<BoxCharset> {
    BOX_CHARSETS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, chars)| *chars)
}

/// The named box character set, degraded to what `tier` can render.
///
/// No tier above [`GLYPHS_UNICODE`] changes the answer: box drawing is
/// ordinary Unicode and a Nerd Font adds nothing to it.  The tier matters at
/// the *lower* boundary, where every set collapses to [`ASCII_BOX`] because
/// nothing else would arrive as a shape.  Icons are where [`GLYPHS_NERD`]
/// earns its place, and they are the application's vocabulary rather than the
/// kit's.
pub fn charset(name: &str, tier: u8) -> BoxCharset {
    if tier < GLYPHS_UNICODE {
        return ASCII_BOX;
    }
    named_box(name).unwrap_or(SINGLE_BOX)
}

// -- the widget library's vocabularies ---------------------------------------

/// Where an inner rule meets a frame: left tee, right tee, top tee, bottom
/// tee, cross.
pub type BoxJoins = [char; 5];

/// Keyed by the **frame's** name rather than standing alone, because a tee
/// has to line up with the corners around it -- a single divider descending
/// from a double top edge is `╤` and not `┬`.  Every divider DOS Navigator
/// draws is single, which is what makes one table enough instead of a matrix
/// of frame against rule.
pub const SINGLE_JOINS: BoxJoins = ['├', '┤', '┬', '┴', '┼'];
pub const DOUBLE_JOINS: BoxJoins = ['╟', '╢', '╤', '╧', '┼'];
pub const ROUND_JOINS: BoxJoins = ['├', '┤', '┬', '┴', '┼'];
pub const ASCII_JOINS: BoxJoins = ['+', '+', '+', '+', '+'];

/// Parallel to [`BOX_CHARSETS`], one entry per key.  A widget reads it
/// through the same `border` property, so the two cannot disagree: there is
/// deliberately no `joins` declaration a sheet could set on its own, because
/// `border: double` with `+` tees is a bug and not a preference.
pub const BOX_JOINS: [(&str, BoxJoins); 4] = [
    ("single", SINGLE_JOINS),
    ("double", DOUBLE_JOINS),
    ("round", ROUND_JOINS),
    ("ascii", ASCII_JOINS),
];

/// A scrollbar's six characters, in the order a scrollbar draws them: up,
/// down, left, right, track, thumb.
pub type ScrollbarChars = [char; 6];

/// Turbo Vision keeps the same characters in `TScrollBar.Chars` and DOS
/// Navigator inherits them unchanged -- CP437 30, 31, 17, 16 for the arrows,
/// 177 for the shaded track and 254 for the thumb.
pub const DOS_SCROLLBAR: ScrollbarChars = ['▲', '▼', '◄', '►', '▒', '■'];
pub const ASCII_SCROLLBAR: ScrollbarChars = ['^', 'v', '<', '>', ':', '#'];

/// The sets a `chars` declaration may name on a scrollbar.
pub const SCROLLBARS: [(&str, ScrollbarChars); 2] =
    [("dos", DOS_SCROLLBAR), ("ascii", ASCII_SCROLLBAR)];
pub const DEFAULT_SCROLLBAR: &str = "dos";

/// A gauge's two characters, done and to go: `StrGrd`'s CP437 219 and 177,
/// the full block and the shade the scroll bar's track is drawn in too.
pub type GaugeChars = [char; 2];

pub const DOS_GAUGE: GaugeChars = ['█', '▒'];
pub const ASCII_GAUGE: GaugeChars = ['#', '.'];

/// The sets a `chars` declaration may name on a progress bar.
pub const GAUGES: [(&str, GaugeChars); 2] = [("dos", DOS_GAUGE), ("ascii", ASCII_GAUGE)];
pub const DEFAULT_GAUGE: &str = "dos";

/// The names of [`GAUGES`]: the vocabulary of a progress bar's `chars`.
pub const GAUGE_NAMES: [&str; GAUGES.len()] = {
    let mut names = [""; GAUGES.len()];
    let mut index = 0;
    while index < names.len() {
        names[index] = GAUGES[index].0;
        index += 1;
    }
    names
};

/// A spinner's frames, drawn one after another in one cell.  DOS Navigator
/// had none -- its boxes said *Reading file* and stood still -- so the default
/// is drawn from CP437's half blocks, which every VGA and Linux console font
/// has, going round as a quarter turn each frame.  Braille spins more smoothly
/// where the font has it; the Linux console's does not, so `auto` takes it only
/// at the Nerd tier -- every Nerd Font draws braille.  Frames are `&str`s: the
/// sets differ in length.
pub const DOS_SPINNER: &str = "▌▀▐▄";
pub const BRAILLE_SPINNER: &str = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏";
pub const ASCII_SPINNER: &str = "|/-\\";

/// The sets a spinner's `frames` declaration may name.  `auto`, the default, is
/// braille where the Nerd tier says the font is a full one, and the half blocks
/// otherwise: its entry here is the half blocks, which [`spinner`] overrules.
pub const SPINNERS: [(&str, &str); 4] = [
    ("auto", DOS_SPINNER),
    ("dos", DOS_SPINNER),
    ("braille", BRAILLE_SPINNER),
    ("ascii", ASCII_SPINNER),
];
pub const DEFAULT_SPINNER: &str = "auto";

/// The names of [`SPINNERS`]: the vocabulary of a spinner's `frames`.
pub const SPINNER_NAMES: [&str; SPINNERS.len()] = {
    let mut names = [""; SPINNERS.len()];
    let mut index = 0;
    while index < names.len() {
        names[index] = SPINNERS[index].0;
        index += 1;
    }
    names
};

/// The names of [`SCROLLBARS`]: the vocabulary of the `chars` property a
/// scroll bar and an input line declare.
pub const SCROLLBAR_NAMES: [&str; SCROLLBARS.len()] = {
    let mut names = [""; SCROLLBARS.len()];
    let mut index = 0;
    while index < names.len() {
        names[index] = SCROLLBARS[index].0;
        index += 1;
    }
    names
};

/// Four marks: check box off, check box on, radio off, radio on.
pub type Marks = [char; 4];

/// The brackets around a mark are *not* here.  `[ ]` and `( )` are ASCII in
/// the original too and are fixed in the widget, which is how Turbo Vision
/// spells them -- what varies between tiers is only what goes in the middle.
pub const DOS_MARKS: Marks = [' ', 'X', ' ', '\u{2022}'];
pub const ASCII_MARKS: Marks = [' ', 'X', ' ', '*'];

/// The sets a `marks` declaration may name on a cluster.
pub const MARKS: [(&str, Marks); 2] = [("dos", DOS_MARKS), ("ascii", ASCII_MARKS)];
pub const DEFAULT_MARKS: &str = "dos";

/// The names of [`MARKS`]: the vocabulary of the `look` property a cluster
/// declares.
pub const MARK_NAMES: [&str; MARKS.len()] = {
    let mut names = [""; MARKS.len()];
    let mut index = 0;
    while index < names.len() {
        names[index] = MARKS[index].0;
        index += 1;
    }
    names
};

fn named<T: Copy>(table: &[(&str, T)], name: &str, default: &str) -> T {
    let find = |wanted: &str| {
        table
            .iter()
            .find(|(known, _)| *known == wanted)
            .map(|(_, chars)| *chars)
    };
    find(name)
        .or_else(|| find(default))
        .expect("the default is in its table")
}

/// The five tee characters that match the named box set.
///
/// Takes the *frame's* name, not a name of its own, because the two have to
/// agree: a single rule meeting a double frame is `╤` and a double frame
/// drawn with `+` tees is simply wrong.  One argument makes that
/// unexpressible.
pub fn joins(name: &str, tier: u8) -> BoxJoins {
    if tier < GLYPHS_UNICODE {
        return ASCII_JOINS;
    }
    named(&BOX_JOINS, name, DEFAULT_BOX)
}

/// The named scrollbar characters, degraded to what `tier` can render.
pub fn scrollbar(name: &str, tier: u8) -> ScrollbarChars {
    if tier < GLYPHS_UNICODE {
        return ASCII_SCROLLBAR;
    }
    named(&SCROLLBARS, name, DEFAULT_SCROLLBAR)
}

/// The named gauge characters, degraded to what `tier` can render.
pub fn gauge(name: &str, tier: u8) -> GaugeChars {
    if tier < GLYPHS_UNICODE {
        return ASCII_GAUGE;
    }
    named(&GAUGES, name, DEFAULT_GAUGE)
}

/// The named spinner's frames, degraded to what `tier` can render.  `auto` --
/// and a name not known -- is braille at [`GLYPHS_NERD`], the half blocks below.
pub fn spinner(name: &str, tier: u8) -> &'static str {
    if tier < GLYPHS_UNICODE {
        return ASCII_SPINNER;
    }
    if name == "auto" || !SPINNERS.iter().any(|(known, _)| *known == name) {
        return if tier >= GLYPHS_NERD {
            BRAILLE_SPINNER
        } else {
            DOS_SPINNER
        };
    }
    named(&SPINNERS, name, DEFAULT_SPINNER)
}

/// The named check and radio marks, degraded to what `tier` can render.
///
/// Only the radio dot actually moves: `X` and the two blanks are ASCII in
/// every set, which is why the ASCII form reads as a near-copy rather than as
/// a fallback.  That is the original's doing -- CP437's check box was `[X]`
/// on a VGA text screen too.
pub fn marks(name: &str, tier: u8) -> Marks {
    if tier < GLYPHS_UNICODE {
        return ASCII_MARKS;
    }
    named(&MARKS, name, DEFAULT_MARKS)
}

/// The tier `name` stands for, or `None` if it names nothing.
///
/// An unreadable name is the caller's to ignore rather than an error, as with
/// `NAVKIT_COLORS`: the name arrives from an environment variable or a command
/// line, and a typo there must not stop the program from starting.
pub fn tier_named(name: &str) -> Option<u8> {
    let name = name.trim().to_lowercase();
    GLYPH_NAMES
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, tier)| *tier)
}
