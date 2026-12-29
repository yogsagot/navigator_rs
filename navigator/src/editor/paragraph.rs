//! Paragraph formatting: DOS Navigator's `FormatBlock` (`EDITOR.PAS`).
//! Python's `navigator/editor/paragraph.py`.
//!
//! The lines of a block are one paragraph: their words, gathered with every
//! run of blanks between them made one (`DelDoubles`), are laid out afresh
//! between the margins.  A line takes another word while `length + word +
//! blank` stays *under* the room it has -- `right - left`, or `right - indent`
//! for a justified paragraph's first line -- and is then placed:
//!
//! * [`Format::Left`]: at the left margin;
//! * [`Format::Right`]: so that it ends against the right margin
//!   (`RightSide - Length`), at the left margin if it does not fit;
//! * [`Format::Center`]: midway in the room, from the left margin;
//! * [`Format::Justify`]: widened to the full room by one blank at a time,
//!   gap by gap from the left and round again, then put at the left margin --
//!   the first line at the paragraph indent -- except the last line, which is
//!   left as it is.
//!
//! A blank line in the block is no break: DN reflowed the whole block, so a
//! block is one paragraph.  Words are what blanks separate; a tab is part of a
//! word.  Lengths are counted in characters, as Python's `len` counts them,
//! an escaped byte being one.

use crate::editor::document::{Code, Text};

const BLANK: Code = Code::of(' ');

/// How `FormatBlock` lays a paragraph out: Python's mode strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Justify,
    Right,
    Left,
    Center,
}

/// Every word of `lines`, in order.
pub fn words(lines: &[Text]) -> Vec<&[Code]> {
    lines
        .iter()
        .flat_map(|line| line.split(|&code| code == BLANK))
        .filter(|word| !word.is_empty())
        .collect()
}

/// `n` blanks; none for a count below one, as Python's `" " * n`.
fn blanks(n: i64) -> Text {
    vec![BLANK; usize::try_from(n).unwrap_or(0)]
}

fn length(text: &[Code]) -> i64 {
    i64::try_from(text.len()).unwrap_or(i64::MAX)
}

/// `WriteLeft`'s justify: blanks added gap by gap, from the left and round
/// again, until the line is `room` long.
fn justify(line: &[Code], room: i64) -> Text {
    let parts: Vec<&[Code]> = line.split(|&code| code == BLANK).collect();
    if parts.len() < 2 {
        return line.to_vec();
    }
    let mut gaps = vec![1; parts.len() - 1];
    let mut width = length(line);
    let mut at = 0;
    while width < room {
        gaps[at] += 1;
        width += 1;
        at = (at + 1) % gaps.len();
    }
    let mut out = Text::new();
    for (number, part) in parts.iter().enumerate() {
        out.extend_from_slice(part);
        if let Some(&gap) = gaps.get(number) {
            out.extend(blanks(gap));
        }
    }
    out
}

/// The paragraph in `lines`, laid out as `format` says between the margins.
pub fn format_lines(
    lines: &[Text],
    format: Format,
    left: i64,
    right: i64,
    indent: i64,
) -> Vec<Text> {
    let found = words(lines);
    if found.is_empty() {
        return Vec::new();
    }
    let mut room = if format == Format::Justify {
        right - indent
    } else {
        right - left
    };
    let mut current = Text::new();
    let mut pending: Vec<(Text, i64)> = Vec::new();
    for word in found {
        let joiner = i64::from(!current.is_empty());
        if length(&current) + length(word) + joiner < room {
            if !current.is_empty() {
                current.push(BLANK);
            }
            current.extend_from_slice(word);
            continue;
        }
        if !current.is_empty() {
            pending.push((std::mem::take(&mut current), room));
        }
        current = word.to_vec();
        room = right - left;
    }
    pending.push((current, room));
    let count = pending.len();
    pending
        .into_iter()
        .enumerate()
        .map(|(number, (line, room))| {
            let (mut out, text) = match format {
                Format::Right => {
                    let gap = right - length(&line);
                    (blanks(if gap > 0 { gap } else { left }), line)
                }
                Format::Left => (blanks(left), line),
                Format::Center => (
                    blanks(left + ((room - length(&line)).div_euclid(2)).max(0)),
                    line,
                ),
                Format::Justify => {
                    let text = if number == count - 1 {
                        line
                    } else {
                        justify(&line, room)
                    };
                    (blanks(if number == 0 { indent } else { left }), text)
                }
            };
            out.extend(text);
            out
        })
        .collect()
}

/// `SetFormat`'s corrections: a left margin past the right, or below 0, is 0;
/// a right margin under 2 is 2; an indent at or past the right margin, or
/// below 0, is the left margin.
pub fn fix_margins(mut left: i64, mut right: i64, mut indent: i64) -> (i64, i64, i64) {
    if left > right || left < 0 {
        left = 0;
    }
    if right < 2 {
        right = 2;
    }
    if indent >= right || indent < 0 {
        indent = left;
    }
    (left, right, indent)
}

/// What `SplitString` may break a line after, besides a blank.
pub const WRAP_BREAKS: &[char] = &[' ', ',', ':', '.', '?', '!', '+', ';'];

fn is_wrap_break(code: Code) -> bool {
    WRAP_BREAKS.iter().any(|&char| code.is(char))
}

/// `text` without its trailing blanks.
fn trim_end(text: &[Code]) -> &[Code] {
    let keep = text
        .iter()
        .rposition(|&code| code != BLANK)
        .map_or(0, |last| last + 1);
    &text[..keep]
}

/// `text` without its leading blanks.
fn trim_start(text: &[Code]) -> &[Code] {
    let skip = text
        .iter()
        .position(|&code| code != BLANK)
        .unwrap_or(text.len());
    &text[skip..]
}

/// What [`wrap_line`] answers: the line that stays, the new line, and the
/// cursor's place -- `(0, index)` on the first, `(1, index)` on the new one.
pub type Wrapped = (Text, Text, (usize, usize));

/// `SplitString`: `text` split where typing has pushed it past the right
/// margin.
///
/// Trailing blanks go first; a line no longer past the margin is not split
/// (None).  Otherwise the line is cut after the last blank or `,:.?!+;` at or
/// before the margin, the part after it -- its leading blanks dropped -- put
/// on a new line under the left margin; with `justify` the part that stays
/// is widened to the margin as `AutoJustify` widened it.  `cursor` is an
/// index in `text`.
///
/// A departure, as Python's: a line with no break before the margin is cut at
/// the margin, where DN's search for a break stopped at the first character
/// and kept it.
pub fn wrap_line(
    text: &[Code],
    cursor: usize,
    left: i64,
    right: i64,
    justify: bool,
) -> Option<Wrapped> {
    let stripped = trim_end(text);
    // A right margin is at least 2 once `fix_margins` has seen it; one a
    // hand-edited file made negative wraps at the line's start.
    let right_index = usize::try_from(right).unwrap_or(0);
    if stripped.len() <= right_index {
        return None;
    }
    let mut cut = right_index;
    while cut > 0 && !is_wrap_break(stripped[cut - 1]) {
        cut -= 1;
    }
    if cut == 0 || trim_start(&stripped[..cut]).is_empty() {
        cut = right_index;
    }
    let mut head = trim_end(&stripped[..cut]).to_vec();
    let rest = &stripped[cut..];
    let tail = trim_start(rest);
    let tail_start = cut + (rest.len() - tail.len());
    if justify {
        head = justify_to(&head, right);
    }
    let left_blanks = usize::try_from(left).unwrap_or(0);
    let mut new = blanks(left);
    new.extend_from_slice(tail);
    let place = if cursor >= tail_start {
        (1, left_blanks + cursor.min(stripped.len()) - tail_start)
    } else if cursor > head.len() {
        (1, left_blanks)
    } else {
        (0, cursor)
    };
    Some((head, new, place))
}

/// `AutoJustify`: blanks added after each word in turn, from the first,
/// until `line` reaches `width`; a line of one word, or leading blanks only,
/// stays.
fn justify_to(line: &[Code], width: i64) -> Text {
    let body = trim_start(line);
    let indent = line.len() - body.len();
    if !body.contains(&BLANK) {
        return line.to_vec();
    }
    let mut out = vec![BLANK; indent];
    out.extend(justify(body, width - length(&line[..indent])));
    out
}

#[cfg(test)]
mod tests {
    //! Python's `tests/test_paragraph.py`.

    use super::*;
    use crate::editor::document::text;

    fn strings(lines: Vec<Text>) -> Vec<String> {
        lines
            .iter()
            .map(|line| line.iter().filter_map(|code| code.char()).collect())
            .collect()
    }

    fn lay(format: Format) -> Vec<String> {
        let lines = [
            text("The quick brown fox  jumps over"),
            text(""),
            text("the lazy dog and keeps running far away."),
        ];
        strings(format_lines(&lines, format, 2, 24, 5))
    }

    #[test]
    fn left_fills_lines_from_the_left_margin_under_the_room() {
        assert_eq!(
            lay(Format::Left),
            [
                "  The quick brown fox",
                "  jumps over the lazy",
                "  dog and keeps running",
                "  far away."
            ]
        );
    }

    #[test]
    fn right_ends_each_line_against_the_right_margin() {
        let lines = lay(Format::Right);
        assert!(lines.iter().all(|line| line.chars().count() == 24));
        assert_eq!(lines.last().unwrap(), "               far away.");
    }

    #[test]
    fn center_puts_each_line_midway_from_the_left_margin() {
        assert_eq!(lay(Format::Center).last().unwrap(), "        far away.");
    }

    #[test]
    fn justify_widens_every_line_but_the_last_and_indents_the_first() {
        let lines = lay(Format::Justify);
        // The indent, then the full width.
        assert_eq!(lines[0], "     The   quick   brown");
        assert!(
            lines[..lines.len() - 1]
                .iter()
                .all(|line| line.chars().count() == 24)
        );
        assert_eq!(lines.last().unwrap(), "  running far away.");
    }

    #[test]
    fn a_block_with_no_words_lays_out_as_nothing() {
        assert!(format_lines(&[text(""), text("   ")], Format::Left, 0, 10, 0).is_empty());
    }

    // Beyond Python's: mutations showed these uncaught.

    #[test]
    fn a_one_word_line_is_left_as_it_is_when_justified() {
        let lines = [text("aaaa bbbbbbbbbb")];
        assert_eq!(
            strings(format_lines(&lines, Format::Justify, 0, 8, 0)),
            ["aaaa", "bbbbbbbbbb"]
        );
    }

    #[test]
    fn a_word_too_long_for_the_room_starts_at_the_left_margin() {
        let lines = [text("abcdefgh")];
        assert_eq!(
            strings(format_lines(&lines, Format::Right, 2, 5, 0)),
            ["  abcdefgh"]
        );
        assert_eq!(
            strings(format_lines(&lines, Format::Center, 2, 6, 0)),
            ["  abcdefgh"]
        );
    }

    #[test]
    fn a_negative_indent_is_the_left_margin() {
        assert_eq!(fix_margins(4, 40, -1), (4, 40, 4));
    }

    // -- SplitString: autowrap -----------------------------------------------

    fn wrap(
        line: &str,
        cursor: usize,
        left: i64,
        justify: bool,
    ) -> Option<(String, String, (usize, usize))> {
        wrap_line(&text(line), cursor, left, 20, justify).map(|(head, tail, place)| {
            let mut lines = strings(vec![head, tail]).into_iter();
            (lines.next().unwrap(), lines.next().unwrap(), place)
        })
    }

    fn owned(
        head: &str,
        tail: &str,
        place: (usize, usize),
    ) -> Option<(String, String, (usize, usize))> {
        Some((head.to_string(), tail.to_string(), place))
    }

    #[test]
    fn a_line_past_the_margin_is_cut_after_its_last_break_before_it() {
        assert_eq!(
            wrap("the quick brown fox jumps", 25, 0, false),
            owned("the quick brown fox", "jumps", (1, 5))
        );
    }

    #[test]
    fn a_line_within_the_margin_is_not_cut() {
        assert_eq!(wrap("the quick brown fox   ", 22, 0, false), None);
    }

    #[test]
    fn the_new_line_starts_at_the_left_margin_and_justify_widens_the_old() {
        assert_eq!(
            wrap("the quick brown fox jumps", 25, 2, true),
            owned("the  quick brown fox", "  jumps", (1, 7))
        );
    }

    #[test]
    fn punctuation_is_a_break_too_and_the_cursor_stays_on_the_first_line_if_it_was_there() {
        assert_eq!(
            wrap("the quick, brown fox jumps", 5, 0, false),
            owned("the quick, brown", "fox jumps", (0, 5))
        );
    }

    #[test]
    fn a_word_with_no_break_is_cut_at_the_margin() {
        let a = "a".repeat(26);
        assert_eq!(
            wrap(&a, 26, 0, false),
            owned(&"a".repeat(20), &"a".repeat(6), (1, 6))
        );
    }

    // Beyond Python's: mutations showed these uncaught.

    #[test]
    fn every_wrap_break_is_one() {
        for mark in [',', ':', '.', '?', '!', '+', ';'] {
            let line = format!("aaaa{mark}bbbb{mark}cccc{mark}dddd{mark}eeee");
            let wrapped = wrap_line(&text(&line), 0, 0, 12, false).unwrap();
            assert_eq!(
                strings(vec![wrapped.0]),
                [format!("aaaa{mark}bbbb{mark}")],
                "{mark}"
            );
        }
    }

    #[test]
    fn a_line_exactly_at_the_margin_is_not_cut() {
        assert_eq!(wrap(&format!("{}   ", "a".repeat(20)), 23, 0, false), None);
    }

    #[test]
    fn blanks_alone_before_the_last_break_cut_at_the_margin() {
        let line = format!("    {}", "a".repeat(20));
        assert_eq!(
            wrap_line(&text(&line), 24, 0, 10, false)
                .map(|(head, tail, place)| (strings(vec![head, tail]), place)),
            Some((
                vec![format!("    {}", "a".repeat(6)), "a".repeat(14)],
                (1, 14)
            ))
        );
    }

    #[test]
    fn the_blanks_after_the_cut_are_dropped_and_the_cursor_follows() {
        assert_eq!(
            wrap("the quick brown fox  jumps", 26, 0, false),
            owned("the quick brown fox", "jumps", (1, 5))
        );
    }

    #[test]
    fn a_cursor_in_the_trailing_blanks_ends_the_new_line() {
        assert_eq!(
            wrap("the quick brown fox jumps   ", 28, 0, false),
            owned("the quick brown fox", "jumps", (1, 5))
        );
    }

    #[test]
    fn a_cursor_at_the_end_of_what_stays_stays_there() {
        assert_eq!(
            wrap("the quick brown fox jumps", 19, 0, false),
            owned("the quick brown fox", "jumps", (0, 19))
        );
    }

    #[test]
    fn justify_on_wrap_keeps_an_indent_and_widens_to_the_margin() {
        assert_eq!(
            wrap("  the quick brown fox jumps", 27, 0, true),
            owned("  the   quick  brown", "fox jumps", (1, 9))
        );
    }

    #[test]
    fn a_negative_right_margin_cuts_at_the_line_s_start() {
        // Python's slices count back from the end for a negative margin,
        // which only a hand-edited file can give: here the line moves down
        // whole.
        assert_eq!(
            wrap_line(&text("ab"), 2, 0, -1, false)
                .map(|(head, tail, place)| (strings(vec![head, tail]), place)),
            Some((vec![String::new(), "ab".to_string()], (1, 2)))
        );
    }

    #[test]
    fn impossible_margins_are_put_right_as_set_format_did() {
        assert_eq!(fix_margins(30, 20, 5), (0, 20, 5));
        assert_eq!(fix_margins(-1, 1, 0), (0, 2, 0));
        assert_eq!(fix_margins(4, 40, 40), (4, 40, 4));
    }
}
