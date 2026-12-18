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
