//! The glyph vocabularies: which characters a named set resolves to.

use navkit::glyphs::{
    ASCII_BOX, ASCII_JOINS, ASCII_MARKS, ASCII_SCROLLBAR, BOX_CHARSETS, BOX_JOINS, DOS_MARKS,
    DOS_SCROLLBAR, DOUBLE_BOX, DOUBLE_JOINS, GLYPHS_ASCII, GLYPHS_NERD, GLYPHS_UNICODE, ROUND_BOX,
    SINGLE_BOX, charset, joins, marks, scrollbar, tier_named,
};
use navkit::glyphs::{ASCII_SPINNER, BRAILLE_SPINNER, DOS_SPINNER, spinner};
use navkit::screen::char_width;
use navkit::widget::Geometry;
use navkit::{Declarations, Frame};

const NAMES: [&str; 4] = ["single", "double", "round", "ascii"];

/// Nothing above US-ASCII survives the bottom tier, whatever was asked for.
#[test]
fn every_set_collapses_to_ascii_below_unicode() {
    for name in NAMES {
        assert_eq!(charset(name, GLYPHS_ASCII), ASCII_BOX, "{name}");
    }
}

#[test]
fn a_named_set_is_itself_once_unicode_is_available() {
    let expected = [SINGLE_BOX, DOUBLE_BOX, ROUND_BOX, ASCII_BOX];
    for (name, expected) in NAMES.iter().zip(expected) {
        assert_eq!(charset(name, GLYPHS_UNICODE), expected, "{name}");
    }
}

/// The tier matters at the ASCII boundary and nowhere above it.
///
/// Box drawing is ordinary Unicode; a Nerd Font earns its place on icons,
/// which are the application's vocabulary rather than the kit's.
#[test]
fn a_nerd_font_adds_nothing_to_box_drawing() {
    for name in NAMES {
        assert_eq!(charset(name, GLYPHS_NERD), charset(name, GLYPHS_UNICODE));
    }
}

/// A sheet is a file a person edits, so a typo must not stop the program.
#[test]
fn an_unknown_name_degrades_rather_than_raising() {
    assert_eq!(charset("dotted", GLYPHS_UNICODE), SINGLE_BOX);
    assert_eq!(charset("dotted", GLYPHS_ASCII), ASCII_BOX);
}

// Python's `test_every_set_is_six_characters` is the type here: a set is a
// `[char; 6]`, so a short one does not compile.

#[test]
fn tier_named_reads_the_vocabulary() {
    let cases = [
        ("ascii", GLYPHS_ASCII),
        ("unicode", GLYPHS_UNICODE),
        ("utf8", GLYPHS_UNICODE),
        ("nerd", GLYPHS_NERD),
        ("  NERD  ", GLYPHS_NERD),
        ("nerd-font", GLYPHS_NERD),
    ];
    for (name, expected) in cases {
        assert_eq!(tier_named(name), Some(expected), "{name:?}");
    }
}

/// As with NAVKIT_COLORS: an unreadable environment is ignored, not fatal.
#[test]
fn tier_named_falls_back_on_a_name_it_cannot_read() {
    assert_eq!(tier_named("lots").unwrap_or(GLYPHS_UNICODE), GLYPHS_UNICODE);
    assert_eq!(tier_named("").unwrap_or(GLYPHS_NERD), GLYPHS_NERD);
    assert_eq!(tier_named("wat"), None);
}

// -- the widget library's vocabularies ----------------------------------------

/// One table keyed by the frame's own name, so the two cannot disagree.
#[test]
fn every_box_set_has_joins_that_match_it() {
    let charsets: Vec<&str> = BOX_CHARSETS.iter().map(|(name, _)| *name).collect();
    let joined: Vec<&str> = BOX_JOINS.iter().map(|(name, _)| *name).collect();
    assert_eq!(charsets, joined);
}

/// The whole reason joins are keyed by the frame rather than standing alone.
#[test]
fn a_double_frame_takes_double_joins() {
    assert_eq!(joins("double", GLYPHS_UNICODE), ['╟', '╢', '╤', '╧', '┼']);
    assert_eq!(joins("single", GLYPHS_UNICODE), ['├', '┤', '┬', '┴', '┼']);
}

/// Each vocabulary as plain strings, so one test covers all three: the
/// lookup at a tier, and the name it is asked for.
type Lookup = fn(&str, u8) -> String;

fn vocabularies() -> Vec<(&'static str, Lookup, &'static str)> {
    vec![
        (
            "joins",
            |name, tier| joins(name, tier).iter().collect(),
            "double",
        ),
        (
            "scrollbar",
            |name, tier| scrollbar(name, tier).iter().collect(),
            "dos",
        ),
        (
            "marks",
            |name, tier| marks(name, tier).iter().collect(),
            "dos",
        ),
    ]
}

/// The lower boundary is where a tier matters, exactly as for a box set.
#[test]
fn every_vocabulary_degrades_at_the_same_boundary() {
    let expected: [(String, String); 3] = [
        (DOUBLE_JOINS.iter().collect(), ASCII_JOINS.iter().collect()),
        (
            DOS_SCROLLBAR.iter().collect(),
            ASCII_SCROLLBAR.iter().collect(),
        ),
        (DOS_MARKS.iter().collect(), ASCII_MARKS.iter().collect()),
    ];
    for ((label, lookup, name), (unicode_form, ascii_form)) in
        vocabularies().into_iter().zip(expected)
    {
        assert_eq!(lookup(name, GLYPHS_ASCII), ascii_form, "{label}");
        assert_eq!(lookup(name, GLYPHS_UNICODE), unicode_form, "{label}");
    }
}

/// The third answer each new set owed, and it is the same one every time.
///
/// Box drawing, block elements and geometric shapes are all ordinary
/// Unicode.  The Private Use Area carries icons, and an icon is a
/// *replacement* for one of these rather than a better version of it -- a
/// single-glyph check box would collapse three cells into one and move every
/// caption beside it.
#[test]
fn a_nerd_font_improves_on_none_of_them() {
    for (label, lookup, name) in vocabularies() {
        assert_eq!(
            lookup(name, GLYPHS_NERD),
            lookup(name, GLYPHS_UNICODE),
            "{label}"
        );
    }
}

/// The posture `charset` already takes towards a name it cannot read.
#[test]
fn an_unknown_name_answers_rather_than_panicking() {
    let fallbacks = ["single", "dos", "dos"];
    for ((label, lookup, _), fallback) in vocabularies().into_iter().zip(fallbacks) {
        assert_eq!(
            lookup("nonsense", GLYPHS_UNICODE),
            lookup(fallback, GLYPHS_UNICODE),
            "{label}"
        );
    }
}

/// A cluster paints `[`, a mark and `]`, so a wide mark would misalign it.
#[test]
fn the_marks_are_four_single_cells() {
    for chars in [DOS_MARKS, ASCII_MARKS] {
        assert!(chars.iter().all(|char| char_width(*char) == 1), "{chars:?}");
    }
}

/// A spinner degrades to ASCII below the Unicode tier whatever its name, and
/// an unknown name is the default's, `auto`: braille with a Nerd Font.
#[test]
fn a_spinner_degrades_to_ascii_and_defaults_to_auto() {
    assert_eq!(spinner("braille", GLYPHS_UNICODE), BRAILLE_SPINNER);
    assert_eq!(spinner("dos", GLYPHS_NERD), DOS_SPINNER);
    assert_eq!(spinner("nonsense", GLYPHS_UNICODE), DOS_SPINNER);
    assert_eq!(spinner("nonsense", GLYPHS_NERD), BRAILLE_SPINNER);
    assert_eq!(spinner("auto", GLYPHS_NERD), BRAILLE_SPINNER);
    assert_eq!(spinner("auto", GLYPHS_UNICODE), DOS_SPINNER);
    assert_eq!(spinner("ascii", GLYPHS_NERD), ASCII_SPINNER);
    assert_eq!(spinner("braille", GLYPHS_ASCII), ASCII_SPINNER);
    assert_eq!(spinner("dos", GLYPHS_ASCII), ASCII_SPINNER);
    let frames = [DOS_SPINNER, BRAILLE_SPINNER, ASCII_SPINNER];
    assert!(
        frames
            .iter()
            .all(|frames| frames.chars().all(|c| char_width(c) == 1))
    );
}

/// Up, down, left, right, track, thumb -- one cell each, in that order.
#[test]
fn the_scrollbar_is_six_single_cells() {
    for chars in [DOS_SCROLLBAR, ASCII_SCROLLBAR] {
        assert!(chars.iter().all(|char| char_width(*char) == 1), "{chars:?}");
    }
}

#[test]
fn a_widget_reads_its_joins_from_the_border_it_already_has() {
    let geometry = Geometry::new(Frame::default());
    assert_eq!(geometry.box_joins(), joins("single", GLYPHS_UNICODE));
    geometry
        .inline_style
        .set(Declarations::parse("border: double").unwrap());
    assert_eq!(geometry.box_charset(), DOUBLE_BOX);
    assert_eq!(geometry.box_joins(), joins("double", GLYPHS_UNICODE));
}
