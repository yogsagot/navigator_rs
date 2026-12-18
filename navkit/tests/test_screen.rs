//! Painting into the screen buffer and diffing it against the last frame.

use navkit::screen::{Cell, ScreenBuffer, Surface, char_width, render_diff};
use navkit::style::{Color, DEFAULT_STYLE, RESET_SGR, Style};

const RED: Style = Style {
    fg: Some(Color::Indexed(1)),
    ..DEFAULT_STYLE
};
const GREEN: Style = Style {
    fg: Some(Color::Indexed(2)),
    ..DEFAULT_STYLE
};

fn buffer(width: i32, height: i32) -> ScreenBuffer {
    ScreenBuffer::new(width, height, DEFAULT_STYLE)
}

/// Row `y` as a string, with wide-character continuations dropped.
fn text_of(buffer: &ScreenBuffer, y: i32) -> String {
    (0..buffer.width)
        .map(|x| buffer.get(x, y).text.to_string())
        .collect()
}

fn cells_of(buffer: &ScreenBuffer, y: i32, count: i32) -> Vec<String> {
    (0..count)
        .map(|x| buffer.get(x, y).text.to_string())
        .collect()
}

#[test]
fn new_buffer_is_blank() {
    let buffer = buffer(4, 2);
    assert_eq!(text_of(&buffer, 0), "    ");
    assert_eq!(text_of(&buffer, 1), "    ");
}

#[test]
fn draw_text_and_styles() {
    let mut buffer = buffer(10, 1);
    assert_eq!(buffer.draw_text(2, 0, "hi", RED, None), 2);
    assert_eq!(text_of(&buffer, 0), "  hi      ");
    assert_eq!(buffer.get(2, 0).style, RED);
    assert_ne!(buffer.get(1, 0).style, RED);
}

#[test]
fn draw_text_clips_at_the_right_edge() {
    let mut buffer = buffer(3, 1);
    assert_eq!(buffer.draw_text(0, 0, "abcdef", DEFAULT_STYLE, None), 3);
    assert_eq!(text_of(&buffer, 0), "abc");
}

#[test]
fn draw_text_respects_max_width() {
    let mut buffer = buffer(10, 1);
    assert_eq!(buffer.draw_text(0, 0, "abcdef", DEFAULT_STYLE, Some(3)), 3);
    assert_eq!(text_of(&buffer, 0), "abc       ");
}

#[test]
fn drawing_out_of_bounds_is_silently_clipped() {
    let mut buffer = buffer(3, 1);
    buffer.draw_text(-5, 0, "abc", DEFAULT_STYLE, None);
    buffer.draw_text(0, 99, "abc", DEFAULT_STYLE, None);
    buffer.set_cell(99, 99, 'x', DEFAULT_STYLE);
    buffer.fill(-10, -10, 100, 100, '#', DEFAULT_STYLE);
    assert_eq!(text_of(&buffer, 0), "###");
}

#[test]
fn get_out_of_bounds_returns_a_blank() {
    assert_eq!(buffer(2, 2).get(50, 50).text, " ");
}

#[test]
fn char_widths() {
    // Python's empty-string case has no counterpart: a char is never empty.
    for (char, expected) in [('a', 1), ('日', 2), ('\x00', 0), ('\u{301}', 0)] {
        assert_eq!(char_width(char), expected, "{char:?}");
    }
}

#[test]
fn wide_characters_occupy_two_cells() {
    let mut buffer = buffer(6, 1);
    buffer.draw_text(0, 0, "日本", DEFAULT_STYLE, None);
    assert_eq!(cells_of(&buffer, 0, 5), ["日", "", "本", "", " "]);
}

#[test]
fn wide_character_is_dropped_when_only_one_cell_is_left() {
    let mut buffer = buffer(2, 1);
    buffer.draw_text(0, 0, "a日", DEFAULT_STYLE, None);
    // The trailing half would wrap onto the next line, so a blank is drawn.
    assert_eq!(text_of(&buffer, 0), "a ");
}

#[test]
fn wide_character_fits_when_the_row_ends_exactly() {
    let mut buffer = buffer(3, 1);
    buffer.draw_text(0, 0, "a日", DEFAULT_STYLE, None);
    assert_eq!(cells_of(&buffer, 0, 3), ["a", "日", ""]);
}

#[test]
fn fill_rectangle() {
    let mut buffer = buffer(5, 3);
    buffer.fill(1, 1, 3, 1, '#', RED);
    assert_eq!(text_of(&buffer, 0), "     ");
    assert_eq!(text_of(&buffer, 1), " ### ");
    assert_eq!(buffer.get(1, 1).style, RED);
}

#[test]
fn draw_box_single_and_double() {
    let mut buffer = buffer(4, 3);
    buffer.draw_box(0, 0, 4, 3, DEFAULT_STYLE, false, None);
    assert_eq!(text_of(&buffer, 0), "┌──┐");
    assert_eq!(text_of(&buffer, 1), "│  │");
    assert_eq!(text_of(&buffer, 2), "└──┘");

    buffer.draw_box(0, 0, 4, 3, DEFAULT_STYLE, true, None);
    assert_eq!(text_of(&buffer, 0), "╔══╗");
}

#[test]
fn draw_box_fills_its_interior() {
    let mut buffer = buffer(4, 3);
    buffer.draw_box(0, 0, 4, 3, DEFAULT_STYLE, false, Some('#'));
    assert_eq!(text_of(&buffer, 1), "│##│");
}

#[test]
fn draw_box_ignores_degenerate_sizes() {
    let mut buffer = buffer(4, 3);
    buffer.draw_box(0, 0, 1, 3, DEFAULT_STYLE, false, None);
    assert_eq!(text_of(&buffer, 0), "    ");
}

#[test]
fn resize_clears() {
    let mut buffer = buffer(4, 1);
    buffer.draw_text(0, 0, "abcd", DEFAULT_STYLE, None);
    buffer.resize(2, 2, DEFAULT_STYLE);
    assert_eq!((buffer.width, buffer.height), (2, 2));
    assert_eq!(text_of(&buffer, 0), "  ");
}

#[test]
fn copy_from_is_independent() {
    let mut source = buffer(3, 1);
    source.draw_text(0, 0, "abc", DEFAULT_STYLE, None);
    let mut copy = buffer(1, 1);
    copy.copy_from(&source);
    source.draw_text(0, 0, "xyz", DEFAULT_STYLE, None);
    assert_eq!(text_of(&copy, 0), "abc");
}

#[test]
fn first_frame_is_a_full_repaint() {
    let mut buffer = buffer(4, 1);
    buffer.draw_text(0, 0, "hi", DEFAULT_STYLE, None);
    let output = render_diff(None, &buffer, None);
    assert!(output.starts_with(&format!("{RESET_SGR}\x1b[H\x1b[2J")));
    assert!(output.contains('h') && output.contains('i'));
}

#[test]
fn identical_frames_produce_no_output() {
    let mut current = buffer(4, 2);
    current.draw_text(0, 0, "hi", DEFAULT_STYLE, None);
    let mut previous = buffer(1, 1);
    previous.copy_from(&current);
    assert_eq!(render_diff(Some(&previous), &current, None), "");
}

#[test]
fn only_changed_cells_are_emitted() {
    let previous = buffer(6, 2);
    let mut current = buffer(6, 2);
    current.copy_from(&previous);
    current.set_cell(3, 1, 'x', GREEN);
    assert_eq!(
        render_diff(Some(&previous), &current, None),
        format!("\x1b[2;4H{}x{RESET_SGR}", GREEN.sgr())
    );
}

#[test]
fn adjacent_changes_do_not_repeat_the_cursor_move() {
    let previous = buffer(6, 1);
    let mut current = buffer(6, 1);
    current.copy_from(&previous);
    current.draw_text(1, 0, "ab", RED, None);
    let output = render_diff(Some(&previous), &current, None);
    assert_eq!(output.matches('H').count(), 1); // one cursor move for both cells
    assert_eq!(output.matches(&RED.sgr()).count(), 1); // style selected once
}

#[test]
fn a_size_change_forces_a_full_repaint() {
    let previous = buffer(4, 1);
    let current = buffer(8, 1);
    assert!(
        render_diff(Some(&previous), &current, None)
            .starts_with(&format!("{RESET_SGR}\x1b[H\x1b[2J"))
    );
}

#[test]
fn style_change_alone_is_repainted() {
    let mut previous = buffer(3, 1);
    previous.draw_text(0, 0, "a", RED, None);
    let mut current = buffer(3, 1);
    current.copy_from(&previous);
    current.draw_text(0, 0, "a", GREEN, None);
    assert!(render_diff(Some(&previous), &current, None).contains(&GREEN.sgr()));
}

#[test]
fn wide_characters_are_emitted_once() {
    let mut buffer = buffer(4, 1);
    buffer.draw_text(0, 0, "日本", DEFAULT_STYLE, None);
    let output = render_diff(None, &buffer, None);
    assert_eq!(output.matches('日').count(), 1);
    // The cursor already sits after the wide character: no move between.
    assert!(output.contains("日本"));
}

// -- views --------------------------------------------------------------------

#[test]
fn a_view_shifts_what_is_painted_through_it() {
    let mut buffer = buffer(10, 3);
    buffer.view(3, 1, 4, 2).draw_text(0, 0, "ab", RED, None);
    assert_eq!(text_of(&buffer, 0), "          ");
    assert_eq!(text_of(&buffer, 1), "   ab     ");
}

#[test]
fn a_view_reports_its_own_size() {
    let mut buffer = buffer(10, 3);
    let view = buffer.view(3, 1, 4, 2);
    assert_eq!((view.width(), view.height()), (4, 2));
}

#[test]
fn a_view_clips_what_would_land_outside_it() {
    let mut buffer = buffer(10, 1);
    buffer.draw_text(0, 0, "..........", DEFAULT_STYLE, None);
    // Twice as much text as there is room for.
    buffer
        .view(3, 0, 4, 1)
        .draw_text(0, 0, "abcdefgh", DEFAULT_STYLE, None);
    assert_eq!(text_of(&buffer, 0), "...abcd...");
}

#[test]
fn a_view_ignores_paint_at_negative_coordinates() {
    let mut buffer = buffer(6, 1);
    buffer.draw_text(0, 0, "......", DEFAULT_STYLE, None);
    buffer
        .view(2, 0, 2, 1)
        .draw_text(-2, 0, "xy", DEFAULT_STYLE, None);
    assert_eq!(text_of(&buffer, 0), "......");
}

#[test]
fn a_view_of_a_view_intersects_both_clips() {
    let mut buffer = buffer(12, 1);
    buffer.draw_text(0, 0, "............", DEFAULT_STYLE, None);
    buffer
        .view(2, 0, 6, 1)
        .view(1, 0, 3, 1)
        .draw_text(0, 0, "abcdef", DEFAULT_STYLE, None);
    assert_eq!(text_of(&buffer, 0), "...abc......");
}

#[test]
fn a_view_clips_a_fill() {
    let mut buffer = buffer(8, 3);
    buffer
        .view(2, 1, 3, 1)
        .fill(0, 0, 99, 99, '#', DEFAULT_STYLE);
    assert_eq!(text_of(&buffer, 0), "        ");
    assert_eq!(text_of(&buffer, 1), "  ###   ");
    assert_eq!(text_of(&buffer, 2), "        ");
}

#[test]
fn a_view_reads_through_to_the_buffer() {
    let mut buffer = buffer(6, 1);
    buffer.draw_text(4, 0, "z", RED, None);
    let view = buffer.view(3, 0, 3, 1);
    assert_eq!(view.get(1, 0), Cell::new('z', RED));
    assert_eq!(view.get(9, 0), Cell::new(' ', DEFAULT_STYLE)); // outside the view
}

#[test]
fn a_wide_character_cannot_spill_out_of_a_view() {
    let mut buffer = buffer(6, 1);
    buffer.draw_text(0, 0, "......", DEFAULT_STYLE, None);
    // The last cell of the view has no room for the trailing half, so the
    // neighbour keeps its own content rather than being half overwritten.
    assert_eq!(
        buffer.view(1, 0, 3, 1).set_cell(2, 0, '漢', DEFAULT_STYLE),
        2
    );
    assert_eq!(text_of(&buffer, 0), "... .."); // the view's last cell went blank
    assert_eq!(buffer.get(4, 0).text, "."); // and the neighbour is untouched
}

#[test]
fn a_wide_character_fits_inside_a_view_with_room() {
    let mut buffer = buffer(6, 1);
    assert_eq!(
        buffer.view(1, 0, 4, 1).set_cell(1, 0, '漢', DEFAULT_STYLE),
        2
    );
    assert_eq!(buffer.get(2, 0).text, "漢");
    assert_eq!(buffer.get(3, 0).text, ""); // the continuation cell
}

#[test]
fn a_view_draws_a_box_in_its_own_coordinates() {
    let mut buffer = buffer(8, 4);
    buffer
        .view(2, 1, 4, 3)
        .draw_box(0, 0, 4, 3, DEFAULT_STYLE, false, None);
    assert_eq!(text_of(&buffer, 0), "        ");
    assert_eq!(text_of(&buffer, 1), "  ┌──┐  ");
    assert_eq!(text_of(&buffer, 3), "  └──┘  ");
}

// -- the row prefilter --------------------------------------------------------

#[test]
fn an_untouched_row_is_not_re_emitted() {
    let previous = buffer(6, 3);
    let mut current = buffer(6, 3);
    current.draw_text(0, 1, "x", DEFAULT_STYLE, None);
    let output = render_diff(Some(&previous), &current, None);
    // Only row 2 is addressed, and only its one changed cell is sent.
    assert_eq!(output.matches("\x1b[").count(), 3); // position, style, final reset
    assert!(output.contains("\x1b[2;1H"));
    assert!(!output.contains("\x1b[1;1H") && !output.contains("\x1b[3;1H"));
}
