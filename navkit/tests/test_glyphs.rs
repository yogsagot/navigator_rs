//! The glyph vocabulary: which character set a named border resolves to.

use navkit::glyphs::{
    ASCII_BOX, DOUBLE_BOX, GLYPHS_ASCII, GLYPHS_NERD, GLYPHS_UNICODE, ROUND_BOX, SINGLE_BOX,
    charset, tier_named,
};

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
