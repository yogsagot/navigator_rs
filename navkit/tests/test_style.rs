//! Styles and the escape sequences they render as.
//!
//! Python's immutability test has no counterpart: a `Style` is a `Copy`
//! value, so changing one never changes another.

use navkit::style::{BLUE, Color, DEFAULT_STYLE, RED, Style, WHITE};

fn fg(color: Color) -> Style {
    Style {
        fg: Some(color),
        ..DEFAULT_STYLE
    }
}

fn bg(color: Color) -> Style {
    Style {
        bg: Some(color),
        ..DEFAULT_STYLE
    }
}

#[test]
fn default_style_only_resets() {
    assert_eq!(Style::default().sgr(), "\x1b[0m");
    assert_eq!(DEFAULT_STYLE, Style::default());
}

#[test]
fn colour_sequences() {
    let cases = [
        (fg(RED), "\x1b[0;31m"),
        (bg(BLUE), "\x1b[0;44m"),
        (fg(WHITE), "\x1b[0;97m"), // bright colours use the 90/100 range
        (bg(WHITE), "\x1b[0;107m"),
        (fg(Color::Indexed(200)), "\x1b[0;38;5;200m"), // 256-colour palette
        (bg(Color::Indexed(200)), "\x1b[0;48;5;200m"),
        (fg(Color::Rgb(1, 2, 3)), "\x1b[0;38;2;1;2;3m"), // true colour
        (bg(Color::Rgb(1, 2, 3)), "\x1b[0;48;2;1;2;3m"),
        (Style::new(RED, BLUE), "\x1b[0;31;44m"),
    ];
    for (style, expected) in cases {
        assert_eq!(style.sgr(), expected, "{style:?}");
    }
}

#[test]
fn attribute_sequences() {
    let cases = [
        (
            Style {
                bold: true,
                ..DEFAULT_STYLE
            },
            "\x1b[0;1m",
        ),
        (
            Style {
                dim: true,
                ..DEFAULT_STYLE
            },
            "\x1b[0;2m",
        ),
        (
            Style {
                italic: true,
                ..DEFAULT_STYLE
            },
            "\x1b[0;3m",
        ),
        (
            Style {
                underline: true,
                ..DEFAULT_STYLE
            },
            "\x1b[0;4m",
        ),
        (
            Style {
                reverse: true,
                ..DEFAULT_STYLE
            },
            "\x1b[0;7m",
        ),
        (
            Style {
                bold: true,
                underline: true,
                ..fg(RED)
            },
            "\x1b[0;1;4;31m",
        ),
    ];
    for (style, expected) in cases {
        assert_eq!(style.sgr(), expected, "{style:?}");
    }
}

#[test]
fn sequences_are_self_contained() {
    // Every sequence starts with a reset, so the renderer can emit one
    // without knowing what was in effect before it.
    for style in [
        DEFAULT_STYLE,
        fg(RED),
        Style {
            bold: true,
            ..bg(BLUE)
        },
    ] {
        assert!(style.sgr().starts_with("\x1b[0"));
    }
}

#[test]
fn deriving_returns_a_new_style() {
    let base = fg(RED);
    let derived = Style {
        bg: Some(BLUE),
        bold: true,
        ..base
    };
    assert_eq!(
        derived,
        Style {
            bold: true,
            ..Style::new(RED, BLUE)
        }
    );
    assert_eq!(base, fg(RED)); // unchanged
}

#[test]
fn styles_are_comparable() {
    assert_eq!(fg(RED), fg(RED));
    assert_ne!(fg(RED), fg(BLUE));
}
