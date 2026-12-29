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

    #[test]
    fn impossible_margins_are_put_right_as_set_format_did() {
        assert_eq!(fix_margins(30, 20, 5), (0, 20, 5));
        assert_eq!(fix_margins(-1, 1, 0), (0, 2, 0));
        assert_eq!(fix_margins(4, 40, 40), (4, 40, 4));
    }
}
