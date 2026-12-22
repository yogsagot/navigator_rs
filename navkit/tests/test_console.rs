//! The screen a child program paints on.
//!
//! These tests are the mirror image of `test_input.rs`: there, bytes arriving
//! from the user become events; here, bytes arriving from a program become
//! cells.

use navkit::console::{ConsoleScreen, color_of, decode_vcsa, seed_with};
use navkit::screen::{ScreenBuffer, Surface};
use navkit::style::{
    BLUE, BROWN, Color, DEFAULT_STYLE, LIGHT_MAGENTA, LIGHT_RED, RED, Style, YELLOW,
};

/// The characters on one row of a console, trailing blanks removed.
fn text_of(console: &mut ConsoleScreen, row: i32) -> String {
    let columns = console.columns();
    let surface = console.surface();
    let text: String = (0..columns)
        .map(|x| {
            let text = surface.get(x, row).text;
            if text.is_empty() {
                " ".to_string()
            } else {
                text.to_string()
            }
        })
        .collect();
    text.trim_end().to_string()
}

fn feed(data: &[u8]) -> ConsoleScreen {
    let mut console = ConsoleScreen::new(20, 4);
    console.feed(data);
    console
}

fn style_at(console: &mut ConsoleScreen, x: i32, y: i32) -> Style {
    console.surface().get(x, y).style
}

// -- colours ------------------------------------------------------------------

#[test]
fn ansi_colours_keep_their_palette_index() {
    // 33 is "brown" in the SGR tables, navkit's index 3 -- the name differs,
    // the register does not, and the register is what a pinned palette
    // resolves.
    assert_eq!(color_of(vt100::Color::Idx(3)), Some(BROWN));
    assert_eq!(color_of(vt100::Color::Idx(11)), Some(YELLOW));
    assert_eq!(color_of(vt100::Color::Default), None);
    assert_eq!(style_at(&mut feed(b"\x1b[33mx"), 0, 0).fg, Some(BROWN));
    assert_eq!(style_at(&mut feed(b"\x1b[93mx"), 0, 0).fg, Some(YELLOW));
}

#[test]
fn the_bright_magenta_background_keeps_its_colour() {
    // pyte 0.8.2 misspelt it, which Python had to carry; here the escape has
    // to arrive as the register all the same.
    assert_eq!(
        style_at(&mut feed(b"\x1b[105mx"), 0, 0).bg,
        Some(LIGHT_MAGENTA)
    );
}

#[test]
fn the_indexed_form_of_a_basic_colour_stays_an_index() {
    // ESC [ 38;5;4 m and ESC [ 34 m ask for the same blue, and have to arrive
    // as the same thing, or a pinned palette would paint them differently.
    assert_eq!(text_of(&mut feed(b"\x1b[38;5;4mx"), 0), "x");
    assert_eq!(style_at(&mut feed(b"\x1b[38;5;4mx"), 0, 0).fg, Some(BLUE));
    assert_eq!(style_at(&mut feed(b"\x1b[34mx"), 0, 0).fg, Some(BLUE));
}

#[test]
fn a_cube_colour_equal_to_one_of_the_sixteen_folds_onto_it() {
    // Index 16 of the cube is pure black, which is the colour index 0
    // already was; 196 is index 9's pure red.
    assert_eq!(color_of(vt100::Color::Idx(16)), Some(Color::Indexed(0)));
    assert_eq!(color_of(vt100::Color::Idx(196)), Some(LIGHT_RED));
    assert_eq!(
        color_of(vt100::Color::Idx(17)),
        Some(Color::Rgb(0, 0, 0x5f))
    );
    assert_eq!(color_of(vt100::Color::Idx(232)), Some(Color::Rgb(8, 8, 8)));
}

#[test]
fn true_colour_becomes_a_triple() {
    assert_eq!(
        color_of(vt100::Color::Rgb(255, 128, 0)),
        Some(Color::Rgb(255, 128, 0))
    );
    assert_eq!(
        style_at(&mut feed(b"\x1b[38;2;255;128;0mx"), 0, 0).fg,
        Some(Color::Rgb(255, 128, 0))
    );
}

#[test]
fn sgr_attributes_reach_the_style() {
    let mut console = feed(b"\x1b[1;4;7;31;44mx");
    assert_eq!(
        style_at(&mut console, 0, 0),
        Style {
            fg: Some(RED),
            bg: Some(BLUE),
            bold: true,
            underline: true,
            reverse: true,
            terminal_palette: true,
            ..DEFAULT_STYLE
        }
    );
}

#[test]
fn identical_cells_have_identical_styles() {
    let mut console = feed(b"\x1b[91mabc");
    assert_eq!(style_at(&mut console, 0, 0).fg, Some(LIGHT_RED));
    assert_eq!(style_at(&mut console, 0, 0), style_at(&mut console, 2, 0));
}

// -- decoding -----------------------------------------------------------------

#[test]
fn text_and_newlines_land_where_they_should() {
    let mut console = feed(b"first\r\nsecond");
    assert_eq!(text_of(&mut console, 0), "first");
    assert_eq!(text_of(&mut console, 1), "second");
}

#[test]
fn a_sequence_split_across_two_feeds_is_still_decoded() {
    let mut console = ConsoleScreen::new(20, 4);
    console.feed(b"\x1b[3");
    console.feed(b"1mred");
    assert_eq!(text_of(&mut console, 0), "red");
    assert_eq!(style_at(&mut console, 0, 0).fg, Some(RED));
}

#[test]
fn a_utf8_character_split_across_two_feeds_is_still_decoded() {
    let mut console = ConsoleScreen::new(20, 4);
    console.feed(b"caf\xc3");
    console.feed(b"\xa9");
    assert_eq!(text_of(&mut console, 0), "café");
}

#[test]
fn cursor_positioning_and_erase() {
    let mut console = feed(b"aaaa\x1b[1;2Hb\x1b[K");
    assert_eq!(text_of(&mut console, 0), "ab");
}

#[test]
fn a_wide_character_occupies_two_cells() {
    let mut console = feed("日x".as_bytes());
    let surface = console.surface();
    assert_eq!(surface.get(0, 0).text, "日");
    // The same stub navkit's own buffer uses, which is why the blit is a copy.
    assert_eq!(surface.get(1, 0).text, "");
    assert_eq!(surface.get(2, 0).text, "x");
}

#[test]
fn the_cursor_is_reported() {
    let mut console = feed(b"abc");
    assert_eq!(console.cursor(), (3, 0, false));
    console.feed(b"\x1b[?25l");
    assert!(console.cursor().2);
}

// -- the mirror ---------------------------------------------------------------

#[test]
fn sync_reports_whether_anything_moved() {
    let mut console = ConsoleScreen::new(20, 4);
    console.feed(b"hello");
    assert!(console.sync());
    // Nothing arrived in between, so there is nothing to convert.
    assert!(!console.sync());
}

#[test]
fn blit_into_paints_the_console_onto_another_surface() {
    let mut console = feed(b"\x1b[31mhi");
    let mut target = ScreenBuffer::new(10, 3, DEFAULT_STYLE);
    console.blit_into(&mut target, 1, 1);
    assert_eq!(
        (
            target.get(1, 1).text.as_str(),
            target.get(2, 1).text.as_str()
        ),
        ("h", "i")
    );
    assert_eq!(target.get(1, 1).style.fg, Some(RED));
    // Painted where it was told to, and nowhere else.
    assert_eq!(target.get(0, 0).text, " ");
}

#[test]
fn resize_changes_the_screen_and_the_mirror() {
    let mut console = ConsoleScreen::new(20, 4);
    console.resize(10, 2);
    assert_eq!((console.columns(), console.lines()), (10, 2));
    let surface = console.surface();
    assert_eq!((surface.width, surface.height), (10, 2));
}

#[test]
fn resize_refuses_to_vanish() {
    let mut console = ConsoleScreen::new(20, 4);
    console.resize(0, 0);
    assert_eq!((console.columns(), console.lines()), (1, 1));
}

// -- scrollback ---------------------------------------------------------------

fn twelve_lines() -> Vec<u8> {
    (0..12)
        .flat_map(|n| format!("line{n}\r\n").into_bytes())
        .collect()
}

#[test]
fn output_scrolled_off_the_top_can_be_paged_back_to() {
    let mut console = ConsoleScreen::with_history(20, 3, 50);
    console.feed(&twelve_lines());
    assert!(!console.scrolled_back());
    let on_screen = text_of(&mut console, 0);

    console.prev_page();
    assert!(console.scrolled_back());
    assert_ne!(text_of(&mut console, 0), on_screen);
    // Hidden while the live screen is not showing.
    assert!(console.cursor().2);

    console.next_page();
    assert!(!console.scrolled_back());
}

#[test]
fn new_output_snaps_the_view_back_to_the_bottom() {
    let mut console = ConsoleScreen::with_history(20, 3, 50);
    console.feed(&twelve_lines());
    console.prev_page();
    assert!(console.scrolled_back());
    console.feed(b"more\r\n");
    assert!(!console.scrolled_back());
}

// -- seeding ------------------------------------------------------------------

#[test]
fn seeding_gives_up_quietly_when_no_host_offers_the_screen() {
    let mut console = ConsoleScreen::new(20, 4);
    assert_eq!(seed_with(&mut console, &[("nothing", |_| None)]), None);
}

#[test]
fn seeding_feeds_what_a_host_did_offer() {
    let mut console = ConsoleScreen::new(20, 4);
    let captures: [(&str, navkit::console::Capture); 2] = [
        ("empty", |_| Some(Vec::new())),
        ("tmux", |_| Some(b"old output\r\n".to_vec())),
    ];
    assert_eq!(seed_with(&mut console, &captures), Some("tmux"));
    assert_eq!(text_of(&mut console, 0), "old output");
}

#[test]
fn a_virtual_console_snapshot_becomes_coloured_text() {
    // Two rows of two cells: header, then character and attribute pairs.
    let raw = [2, 2, 0, 0, b'h', 0x1F, b'i', 0x1F, b'o', 0x07, 0x01, 0x07];
    let mut console = ConsoleScreen::new(20, 4);
    console.feed(&decode_vcsa(&raw));
    assert_eq!(text_of(&mut console, 0), "hi");
    assert_eq!(text_of(&mut console, 1), "o");
    // 0x1F: foreground 7 and bright, background 1.  The nibbles go into SGR
    // as they are, as Python's decoder sends them: VGA's 1 is blue, but
    // SGR 41 is red.
    let style = style_at(&mut console, 0, 0);
    assert_eq!(
        (style.fg, style.bg, style.bold),
        (Some(Color::Indexed(7)), Some(RED), true)
    );
}

// -- what a full-screen program needs --------------------------------------------

#[test]
fn the_alternate_screen_gives_the_output_back() {
    let mut console = feed(b"before\r\n");
    console.feed(b"\x1b[?1049h\x1b[2J\x1b[HFULLSCREEN");
    assert!(console.alternate());
    assert!(console.display()[0].contains("FULLSCREEN"));
    console.feed(b"\x1b[?1049l");
    assert!(!console.alternate());
    assert_eq!(console.display()[0].trim_end(), "before");
    let (x, y, _) = console.cursor();
    assert_eq!((x, y), (0, 1));
}

#[test]
fn the_alternate_screen_keeps_nothing_in_the_scrollback() {
    let mut console = feed(b"");
    let rows: Vec<String> = (0..30).map(|n| format!("row{n}")).collect();
    console.feed(format!("\x1b[?1049h{}", rows.join("\r\n")).as_bytes());
    // Python asks pyte's history; here, there is nothing to scroll back to.
    console.prev_page();
    assert!(!console.scrolled_back());
}

#[test]
fn a_query_is_answered_down_the_pty() {
    let mut console = feed(b"abc");
    assert!(console.take_answers().is_empty());
    console.feed(b"\x1b[6n");
    assert_eq!(console.take_answers(), b"\x1b[1;4R");
    assert!(console.take_answers().is_empty());
}

#[test]
fn the_modes_a_program_turns_on_are_readable() {
    let mut console = feed(b"\x1b[?1h\x1b[?1002h\x1b[?1006h");
    assert!(console.application_cursor());
    assert_eq!(console.mouse_tracking(), 1002);
    assert!(console.mouse_sgr());
    console.feed(b"\x1b[?1l\x1b[?1002l");
    assert!(!console.application_cursor());
    assert_eq!(console.mouse_tracking(), 0);
}

#[test]
fn a_private_form_the_emulator_does_not_know_is_dropped() {
    for sequence in [
        b"\x1b[?1;1000r".as_slice(), // mc's XTRESTORE, which crashed pyte's set_margins
        b"\x1b[?5A",
        b"\x1b[?2m",
    ] {
        let console = feed(&[b"ab".as_slice(), sequence, b"cd"].concat());
        assert_eq!(console.display()[0].trim_end(), "abcd", "{sequence:?}");
    }
}

#[test]
fn an_xterm_modifier_setting_is_not_a_colour() {
    // vim's `CSI > 4 ; 2 m' arrived in pyte as underline and bold.
    let mut console = feed(b"\x1b[>4;2mx");
    let style = style_at(&mut console, 0, 0);
    assert!(!style.bold && !style.underline);
}
