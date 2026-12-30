//! Where a line's characters land on screen, and back.
//!
//! The same rules the viewer paints by ([`crate::viewer`]'s cells), over
//! [`Code`]s instead of bytes: a tab runs to the next stop, a wide character
//! takes two columns, a combining mark takes none and is not drawn, and a
//! control character or a byte that was not UTF-8 is its CP437 glyph.
//!
//! **The cursor lives in columns, not in indices**, as it did in DN, where the
//! two were the same thing because `ReadBlock` had expanded every tab.  A
//! column may lie past a line's end -- Turbo Vision's editor let the cursor go
//! anywhere, and typing there pads with blanks -- and a column inside a tab or
//! a wide character belongs to that character.

use navkit::screen::char_width;

use crate::editor::document::{Code, Text};
use crate::viewer::{FILTERED, cp437};

/// DN's hard-coded tab stop (`and cx,7` in `ReadBlock`).
pub const TAB: usize = 8;

/// What `code` is drawn as, and how many columns it takes; a width of 0 is
/// not drawn at all.
///
/// A tab is not answered here: its width depends on where it starts.
/// Python tells a combining mark (not drawn) from any other zero-width
/// character (drawn as `·`) with `unicodedata`, which no allowed crate has:
/// here a C1 control is the `·`, as in the viewer, and every other
/// character [`char_width`] gives no columns is not drawn.
pub fn glyph(code: Code) -> (char, usize) {
    if let Some(byte) = code.escaped_byte() {
        return (cp437(byte), 1);
    }
    let Some(char) = code.char() else {
        return ('?', 1);
    };
    let value = code.value();
    if value < 0x20 || value == 0x7F {
        return (cp437(value as u8), 1);
    }
    if value < 0x7F {
        return (char, 1);
    }
    match char_width(char) {
        0 if (0x80..0xA0).contains(&value) => (FILTERED, 1),
        0 => (char, 0),
        width => (char, width as usize),
    }
}

/// How many columns `code` takes when it starts at `column`.
pub fn advance(code: Code, column: usize, tab: usize) -> usize {
    if code.is('\t') {
        return tab - column % tab;
    }
    glyph(code).1
}

/// How many columns `line` takes.
pub fn width(line: &[Code], tab: usize) -> usize {
    line.iter()
        .fold(0, |column, &code| column + advance(code, column, tab))
}

/// The column the character at `index` starts in; past the end, the end.
pub fn column_of(line: &[Code], index: usize, tab: usize) -> usize {
    width(&line[..index.min(line.len())], tab)
}

/// The index a `column` falls on, and how far past the end it is.
///
/// A column inside a tab or a wide character gives that character's index.
/// Past the line's end the index is the line's length and the second value
/// says how many blanks typing there would need first.
pub fn index_at(line: &[Code], column: usize, tab: usize) -> (usize, usize) {
    let mut at = 0;
    for (index, &code) in line.iter().enumerate() {
        let step = advance(code, at, tab);
        if step > 0 && column < at + step {
            return (index, 0);
        }
        at += step;
    }
    (line.len(), column.saturating_sub(at))
}

/// One `(glyph, index)` per column, as the viewer's line cells are.
///
/// The second column of a wide character is `(None, index)`, and a tab is as
/// many blanks as it covers.  Stops once `limit` columns are known.
pub fn cells(line: &[Code], tab: usize, limit: Option<usize>) -> Vec<(Option<char>, usize)> {
    let mut out = Vec::new();
    for (index, &code) in line.iter().enumerate() {
        if limit.is_some_and(|limit| out.len() >= limit) {
            break;
        }
        if code.is('\t') {
            let blanks = tab - out.len() % tab;
            out.extend(std::iter::repeat_n((Some(' '), index), blanks));
            continue;
        }
        let (shown, columns) = glyph(code);
        if columns == 0 {
            continue;
        }
        out.push((Some(shown), index));
        if columns == 2 {
            out.push((None, index));
        }
    }
    out
}

/// The indices of the characters that start in columns `left` to `right`.
///
/// What a column block holds of `line`: a tab or a wide character belongs to
/// the column it starts in, so one straddling `left` stays outside.  Past the
/// line's end both are its length.
pub fn span(line: &[Code], left: usize, right: usize, tab: usize) -> (usize, usize) {
    let (mut column, mut first) = (0, None);
    for (index, &code) in line.iter().enumerate() {
        if first.is_none() && column >= left {
            first = Some(index);
        }
        if column >= right {
            return (first.unwrap_or(index), index);
        }
        column += advance(code, column, tab);
    }
    (first.unwrap_or(line.len()), line.len())
}

/// `line` as DN's `CompressString` wrote it under *Optimal fill*.
///
/// Chunk by chunk of `tab` columns from the line's start, a chunk ending in
/// two blanks or more has that run made one tab; a lone blank, and a last
/// chunk the line ends inside, are left as they are.  A tab already there is
/// kept, and a wide character counts two columns -- DN met neither, having
/// expanded tabs on loading and had no wide characters.
pub fn optimal_fill(line: &[Code], tab: usize) -> Text {
    let blank = Code::of(' ');
    let mut out = Text::with_capacity(line.len());
    let mut blanks = 0;
    let mut column = 0;
    for &code in line {
        if code == blank {
            blanks += 1;
            column += 1;
            if column % tab == 0 {
                if blanks >= 2 {
                    out.push(Code::of('\t'));
                } else {
                    out.extend(std::iter::repeat_n(blank, blanks));
                }
                blanks = 0;
            }
            continue;
        }
        out.extend(std::iter::repeat_n(blank, blanks));
        blanks = 0;
        out.push(code);
        column += advance(code, column, tab);
    }
    out.extend(std::iter::repeat_n(blank, blanks));
    out
}
