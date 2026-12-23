//! Cell styling.
//!
//! A [`Style`] is an immutable description of how a single screen cell looks.
//! It knows how to emit itself as an SGR escape sequence; nothing else in
//! navkit writes colour codes by hand.
//!
//! [`crate::stylesheet`] resolves `.nss` rules to these values.

use std::fmt::Write;

/// A colour: a palette index (0-255) or a true-colour `(r, g, b)` triple.
/// Indices 0-7 are the classic ANSI colours, 8-15 their bright variants --
/// the full palette DOS Navigator ever used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Color {
    Indexed(u8),
    Rgb(u8, u8, u8),
}

pub const BLACK: Color = Color::Indexed(0);
pub const RED: Color = Color::Indexed(1);
pub const GREEN: Color = Color::Indexed(2);
pub const BROWN: Color = Color::Indexed(3);
pub const BLUE: Color = Color::Indexed(4);
pub const MAGENTA: Color = Color::Indexed(5);
pub const CYAN: Color = Color::Indexed(6);
pub const LIGHT_GRAY: Color = Color::Indexed(7);
pub const DARK_GRAY: Color = Color::Indexed(8);
pub const LIGHT_RED: Color = Color::Indexed(9);
pub const LIGHT_GREEN: Color = Color::Indexed(10);
pub const YELLOW: Color = Color::Indexed(11);
pub const LIGHT_BLUE: Color = Color::Indexed(12);
pub const LIGHT_MAGENTA: Color = Color::Indexed(13);
pub const LIGHT_CYAN: Color = Color::Indexed(14);
pub const WHITE: Color = Color::Indexed(15);

impl Color {
    /// Append the SGR parameters selecting this colour as fore- or background.
    fn write_sgr(self, out: &mut String, background: bool) {
        match self {
            Color::Rgb(r, g, b) => {
                let base = if background { 48 } else { 38 };
                let _ = write!(out, "{base};2;{r};{g};{b}");
            }
            Color::Indexed(index @ 0..=7) => {
                let base = if background { 40 } else { 30 };
                let _ = write!(out, "{}", base + index as u32);
            }
            Color::Indexed(index @ 8..=15) => {
                let base = if background { 100 } else { 90 };
                let _ = write!(out, "{}", base + index as u32 - 8);
            }
            Color::Indexed(index) => {
                let base = if background { 48 } else { 38 };
                let _ = write!(out, "{base};5;{index}");
            }
        }
    }
}

/// How a cell is painted.  `None` means "the terminal's default".
///
/// To derive a variant, use struct update syntax:
/// `Style { bold: true, ..base }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Style {
    pub fg: Option<Color>,
    pub bg: Option<Color>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub reverse: bool,
    /// The URL this cell is a hyperlink to (OSC 8), or `None`.  Not an
    /// appearance -- [`Style::sgr`] ignores it, and no sheet can declare it --
    /// but it rides here because it is per cell, and a cell is a character
    /// and a style.  The renderer opens and closes the link as it passes from
    /// one cell to the next, exactly as it switches SGR, so a link is only as
    /// wide as the cells that carry it.
    ///
    /// A `&'static str`, where Python's is a `str`, so that a style stays
    /// `Copy`: [`link_to`] interns each address once.
    pub link: Option<&'static str>,
    /// This cell's palette indices are the *terminal's* colours, never
    /// resolved through a pinned palette.  Set on what a child program
    /// painted: a program asking for `ESC [ 34 m` means the blue the user's
    /// own theme paints, which is what it would have got outside Navigator,
    /// and a DOS register value would make its output a different -- and on
    /// a dark theme often unreadable -- colour from the same command run in
    /// the plain terminal.  Like [`Style::link`], per cell and never declared
    /// by a sheet; [`Style::sgr`] ignores it, since an unresolved index is
    /// exactly what SGR sends anyway.
    pub terminal_palette: bool,
}

/// `url` as a [`Style::link`]: the one copy of it this process keeps.
///
/// Interned rather than owned, so a style holding a link is still `Copy`.
/// Each distinct address is kept for the life of the process -- a handful, in
/// practice: the ones a widget found in its text.
pub fn link_to(url: &str) -> &'static str {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};

    static LINKS: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut links = LINKS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(&known) = links.get(url) {
        return known;
    }
    let leaked: &'static str = Box::leak(url.to_owned().into_boxed_str());
    links.insert(leaked);
    leaked
}

impl Style {
    /// A style with only the colours set.
    pub const fn new(fg: Color, bg: Color) -> Style {
        Style {
            fg: Some(fg),
            bg: Some(bg),
            bold: false,
            dim: false,
            italic: false,
            underline: false,
            reverse: false,
            link: None,
            terminal_palette: false,
        }
    }

    /// Return the full escape sequence selecting this style.
    ///
    /// The sequence always starts with a reset, so it is self-contained: the
    /// renderer can emit it without knowing what was in effect before.
    pub fn sgr(&self) -> String {
        let mut out = String::from("\x1b[0");
        for (flag, code) in [
            (self.bold, "1"),
            (self.dim, "2"),
            (self.italic, "3"),
            (self.underline, "4"),
            (self.reverse, "7"),
        ] {
            if flag {
                out.push(';');
                out.push_str(code);
            }
        }
        if let Some(fg) = self.fg {
            out.push(';');
            fg.write_sgr(&mut out, false);
        }
        if let Some(bg) = self.bg {
            out.push(';');
            bg.write_sgr(&mut out, true);
        }
        out.push('m');
        out
    }
}

/// The terminal's own colours -- what an unpainted cell looks like.
pub const DEFAULT_STYLE: Style = Style {
    fg: None,
    bg: None,
    bold: false,
    dim: false,
    italic: false,
    underline: false,
    reverse: false,
    link: None,
    terminal_palette: false,
};

/// Turbo Vision's `ShadowAttr`: dark grey on black, over whatever character
/// was there -- what a widget whose [`crate::Widget::has_shadow`] says so
/// casts.  A constant in the original too, rather than a palette slot, so
/// DOS Navigator's Colors dialog never offered it.
pub const SHADOW: Style = Style {
    fg: Some(DARK_GRAY),
    bg: Some(BLACK),
    ..DEFAULT_STYLE
};

pub const RESET_SGR: &str = "\x1b[0m";
