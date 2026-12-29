//! The editor's search: DOS Navigator's `SearchData` and `TFileEditor.Search`
//! (`MICROED.PAS`).  Python's `navigator/editor/search.py`.
//!
//! Line by line, as DN searched: a match never spans a line break.  Forward,
//! a line is searched from a place onwards and the match may start there;
//! backward, the match has to end at or before the place, which is what lets
//! the cursor left at a match's start find the one before it.  *Case
//! sensitive* off compares without case (`UpCaseStr`), and *Whole words only*
//! wants a [`BREAK_CHARS`] character or the line's edge on either side.  The
//! scope limits each line to the part of it a block covers; a line outside it
//! is passed over.
//!
//! [`search_data`] is the dialog's record, kept from one search to the next
//! as DN's typed constant was -- `Options: 4` (prompt on replace), forward,
//! global, from the start.  Python's module `SEARCH` is the thread's here, as
//! `history::shared` is, so each test starts from DN's defaults.

use std::cell::RefCell;

use crate::editor::document::{Code, Pos, Text};

/// DN's `BreakChars` (`ADVANCE.PAS`): what ends a word for Ctrl+Left,
/// Ctrl+Right, the word deletes and *Whole words only* -- less DOS's
/// end-of-file mark `^Z`.
pub const BREAK_CHARS: &str = ", []{}():;.^&*!#$/\\'\"%><-+=|?\r\n\t\x0c";

/// Whether `code` ends a word.
pub fn is_break(code: Code) -> bool {
    code.char().is_some_and(|char| BREAK_CHARS.contains(char))
}

/// `TSearchData`: what the Find and Replace dialogs fill in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchData {
    /// `Line`: the text to find.
    pub text: String,
    /// `What`: the text to put in its place, or None for a plain search
    /// (`#0`).
    pub new: Option<String>,
    /// `Options` bits 1, 2 and 4.
    pub case: bool,
    pub whole: bool,
    pub prompt: bool,
    /// `Dir`: forward, or backward.
    pub backward: bool,
    /// `Scope`: global, or the selected text.
    pub selected: bool,
    /// `Origin`: the entire scope, or from the cursor.
    pub from_cursor: bool,
}

impl Default for SearchData {
    fn default() -> SearchData {
        SearchData {
            text: String::new(),
            new: None,
            case: false,
            whole: false,
            prompt: true,
            backward: false,
            selected: false,
            from_cursor: false,
        }
    }
}

thread_local! {
    static SEARCH: RefCell<SearchData> = RefCell::new(SearchData::default());
}

/// The search the dialogs last set up, which F7 shows and Shift+F7 repeats.
pub fn search_data() -> SearchData {
    SEARCH.with(|data| data.borrow().clone())
}

/// Keep `data` for the next search.
pub fn set_search_data(data: SearchData) {
    SEARCH.with(|cell| *cell.borrow_mut() = data);
}

/// A code as `re.IGNORECASE` compares it: a character's single-character
/// lower case, else itself; an escaped byte as it is.
fn folded(code: Code) -> u32 {
    match code.char() {
        Some(char) => {
            let mut lower = char.to_lowercase();
            match (lower.next(), lower.next()) {
                (Some(one), None) => one as u32,
                _ => char as u32,
            }
        }
        None => code.value(),
    }
}

fn whole_at(line: &[Code], start: usize, end: usize) -> bool {
    (start == 0 || is_break(line[start - 1])) && (end >= line.len() || is_break(line[end]))
}

/// The first match of `text` lying within `line[start..stop]`, or the last if
/// `backward`: its start and end, or None.
pub fn find_in_line(
    line: &[Code],
    text: &[Code],
    start: usize,
    stop: usize,
    case: bool,
    whole: bool,
    backward: bool,
) -> Option<(usize, usize)> {
    let stop = stop.min(line.len());
    if text.is_empty() || stop < start || stop - start < text.len() {
        return None;
    }
    let same = |a: Code, b: Code| {
        if case { a == b } else { folded(a) == folded(b) }
    };
    let mut found = None;
    for at in start..=stop - text.len() {
        let end = at + text.len();
        if !line[at..end].iter().zip(text).all(|(&a, &b)| same(a, b)) {
            continue;
        }
        if whole && !whole_at(line, at, end) {
            continue;
        }
        if !backward {
            return Some((at, end));
        }
        found = Some((at, end));
    }
    found
}

/// The part of a line the scope covers, as indices, or None for a line
/// outside it.
pub type Bounds<'a> = &'a dyn Fn(usize) -> Option<(usize, usize)>;

/// The next match of `data` from `at`, forward or `backward`: where it starts
/// and ends.
///
/// `bounds` gives the part of a line the scope covers; without it every line
/// is searched whole.
pub fn find(
    lines: &[Text],
    at: Pos,
    data: &SearchData,
    backward: bool,
    bounds: Option<Bounds<'_>>,
) -> Option<(Pos, Pos)> {
    let text = crate::editor::document::text(&data.text);
    let count = lines.len();
    let part = |number: usize| match bounds {
        None => Some((0, lines[number].len())),
        Some(bounds) => bounds(number),
    };
    let search = |number: usize, low: usize, high: usize| {
        find_in_line(
            &lines[number],
            &text,
            low,
            high,
            data.case,
            data.whole,
            backward,
        )
        .map(|(start, end)| (Pos::new(number, start), Pos::new(number, end)))
    };
    if !backward {
        let (mut line, mut start) = (at.line, at.index);
        while line < count {
            if let Some((low, high)) = part(line)
                && let Some(found) = search(line, start.max(low), high)
            {
                return Some(found);
            }
            line += 1;
            start = 0;
        }
        return None;
    }
    if at.line >= count {
        return None;
    }
    let (mut line, mut stop) = (at.line, at.index);
    loop {
        if let Some((low, high)) = part(line)
            && let Some(found) = search(line, low, stop.min(high))
        {
            return Some(found);
        }
        if line == 0 {
            return None;
        }
        line -= 1;
        stop = lines[line].len();
    }
}

#[cfg(test)]
mod tests {
    //! Python's `tests/test_editor_search.py`.

    use super::*;
    use crate::editor::document::text;

    fn lines() -> Vec<Text> {
        ["the cat", "scatter cat", "Cat dog"]
            .iter()
            .map(|line| text(line))
            .collect()
    }

    fn data(find: &str) -> SearchData {
        SearchData {
            text: find.to_string(),
            ..SearchData::default()
        }
    }

    fn at(line: usize, index: usize) -> Pos {
        Pos::new(line, index)
    }

    #[test]
    fn forward_finds_from_the_place_on_and_crosses_lines() {
        let lines = lines();
        let data = data("cat");
        assert_eq!(
            find(&lines, at(0, 0), &data, false, None),
            Some((at(0, 4), at(0, 7)))
        );
        assert_eq!(
            find(&lines, at(0, 7), &data, false, None),
            Some((at(1, 1), at(1, 4)))
        );
    }

    #[test]
    fn without_case_upper_and_lower_are_one() {
        let lines = lines();
        let mut data = data("cat");
        assert_eq!(
            find(&lines, at(1, 9), &data, false, None),
            Some((at(2, 0), at(2, 3)))
        );
        data.case = true;
        assert_eq!(find(&lines, at(1, 9), &data, false, None), None);
    }

    #[test]
    fn whole_words_need_a_break_on_either_side() {
        let lines = lines();
        let data = SearchData {
            whole: true,
            ..data("cat")
        };
        assert_eq!(
            find(&lines, at(1, 0), &data, false, None),
            Some((at(1, 8), at(1, 11)))
        );
    }

    #[test]
    fn backward_finds_a_match_ending_at_or_before_the_place() {
        let lines = lines();
        let data = data("cat");
        assert_eq!(
            find(&lines, at(1, 8), &data, true, None),
            Some((at(1, 1), at(1, 4)))
        );
        assert_eq!(
            find(&lines, at(1, 1), &data, true, None),
            Some((at(0, 4), at(0, 7)))
        );
        assert_eq!(find(&lines, at(0, 4), &data, true, None), None);
    }

    #[test]
    fn a_line_outside_the_bounds_is_passed_over() {
        let lines = lines();
        let data = data("cat");
        let length = lines[2].len();
        let only_last = move |number: usize| (number == 2).then_some((0, length));
        assert_eq!(
            find(&lines, at(0, 0), &data, false, Some(&only_last)),
            Some((at(2, 0), at(2, 3)))
        );
    }

    // Beyond Python's: mutations showed these uncaught.

    #[test]
    fn a_whole_word_needs_a_break_after_it_as_well_as_before() {
        let line = text("cats cat");
        let cat = text("cat");
        assert_eq!(
            find_in_line(&line, &cat, 0, 8, true, true, false),
            Some((5, 8))
        );
        let line = text("scat cat");
        assert_eq!(
            find_in_line(&line, &cat, 0, 8, true, true, false),
            Some((5, 8))
        );
    }

    #[test]
    fn a_stop_past_the_line_is_its_end() {
        let line = text("abc");
        assert_eq!(
            find_in_line(&line, &text("abc"), 0, 10, true, false, false),
            Some((0, 3))
        );
        assert_eq!(
            find_in_line(&line, &text("abc"), 0, 10, true, false, true),
            Some((0, 3))
        );
    }

    #[test]
    fn backward_from_past_the_last_line_finds_nothing() {
        assert_eq!(find(&lines(), at(5, 0), &data("cat"), true, None), None);
    }

    #[test]
    fn a_match_must_lie_inside_the_part_searched() {
        let line = text("abcabc");
        let abc = text("abc");
        assert_eq!(find_in_line(&line, &abc, 1, 5, true, false, false), None);
        assert_eq!(
            find_in_line(&line, &abc, 1, 6, true, false, false),
            Some((3, 6))
        );
    }
}
