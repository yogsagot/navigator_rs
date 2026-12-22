//! Painting into the screen buffer and diffing it against the last frame.

use navkit::glyphs::{ASCII_BOX, DOUBLE_BOX, SINGLE_BOX};
use navkit::screen::{Cell, Region, ScreenBuffer, Surface, char_width, render_diff};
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
    buffer.draw_box(0, 0, 4, 3, DEFAULT_STYLE, SINGLE_BOX, None);
    assert_eq!(text_of(&buffer, 0), "┌──┐");
    assert_eq!(text_of(&buffer, 1), "│  │");
    assert_eq!(text_of(&buffer, 2), "└──┘");

    buffer.draw_box(0, 0, 4, 3, DEFAULT_STYLE, DOUBLE_BOX, None);
    assert_eq!(text_of(&buffer, 0), "╔══╗");

    // The set is the six characters themselves, so a caller may pass one the
    // kit has never heard of -- which is what keeps `screen' free of any
    // vocabulary for naming them.
    buffer.draw_box(0, 0, 4, 3, DEFAULT_STYLE, ASCII_BOX, None);
    assert_eq!(text_of(&buffer, 0), "+--+");
    assert_eq!(text_of(&buffer, 1), "|  |");
}

#[test]
fn draw_box_fills_its_interior() {
    let mut buffer = buffer(4, 3);
    buffer.draw_box(0, 0, 4, 3, DEFAULT_STYLE, SINGLE_BOX, Some('#'));
    assert_eq!(text_of(&buffer, 1), "│##│");
}

#[test]
fn draw_box_ignores_degenerate_sizes() {
    let mut buffer = buffer(4, 3);
    buffer.draw_box(0, 0, 1, 3, DEFAULT_STYLE, SINGLE_BOX, None);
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
        .draw_box(0, 0, 4, 3, DEFAULT_STYLE, SINGLE_BOX, None);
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

// -- blit ---------------------------------------------------------------------

/// Row `y` of `surface`, one entry per cell.
fn row_cells(surface: &dyn Surface, y: i32) -> Vec<String> {
    (0..surface.width())
        .map(|x| surface.get(x, y).text.to_string())
        .collect()
}

/// Row `y` of `surface` as text, a wide character's trailing half as nothing.
fn row_text(surface: &dyn Surface, y: i32) -> String {
    row_cells(surface, y).concat()
}

#[test]
fn blit_copies_a_whole_surface() {
    let mut source = ScreenBuffer::new(4, 2, DEFAULT_STYLE);
    source.draw_text(0, 0, "abcd", RED, None);
    source.draw_text(0, 1, "efgh", DEFAULT_STYLE, None);
    let mut target = ScreenBuffer::new(4, 2, DEFAULT_STYLE);
    target.blit(&source, 0, 0, Region::default());
    assert_eq!(target.get(0, 0), Cell::new('a', RED));
    assert_eq!(target.get(3, 1), Cell::new('h', DEFAULT_STYLE));
}

#[test]
fn blit_lands_where_it_is_told_and_leaves_the_rest_alone() {
    let mut source = ScreenBuffer::new(2, 1, DEFAULT_STYLE);
    source.draw_text(0, 0, "xy", DEFAULT_STYLE, None);
    let mut target = ScreenBuffer::new(5, 3, DEFAULT_STYLE);
    target.fill(0, 0, 5, 3, '.', DEFAULT_STYLE);
    target.blit(&source, 2, 1, Region::default());
    assert_eq!(row_text(&target, 1), "..xy.");
    assert_eq!(row_text(&target, 0), ".....");
}

#[test]
fn blit_clips_at_the_target_edge() {
    let mut source = ScreenBuffer::new(4, 1, DEFAULT_STYLE);
    source.draw_text(0, 0, "abcd", DEFAULT_STYLE, None);
    let mut target = ScreenBuffer::new(3, 1, DEFAULT_STYLE);
    target.blit(&source, 1, 0, Region::default());
    assert_eq!(row_text(&target, 0), " ab");
}

#[test]
fn blit_clips_at_negative_coordinates() {
    let mut source = ScreenBuffer::new(4, 1, DEFAULT_STYLE);
    source.draw_text(0, 0, "abcd", DEFAULT_STYLE, None);
    let mut target = ScreenBuffer::new(4, 1, DEFAULT_STYLE);
    target.blit(&source, -2, 0, Region::default());
    assert_eq!(row_text(&target, 0), "cd  ");
}

#[test]
fn blit_takes_a_sub_rectangle_of_the_source() {
    let mut source = ScreenBuffer::new(4, 2, DEFAULT_STYLE);
    source.draw_text(0, 0, "abcd", DEFAULT_STYLE, None);
    source.draw_text(0, 1, "efgh", DEFAULT_STYLE, None);
    let mut target = ScreenBuffer::new(2, 1, DEFAULT_STYLE);
    let region = Region {
        x: 1,
        y: 1,
        width: Some(2),
        height: Some(1),
    };
    target.blit(&source, 0, 0, region);
    assert_eq!(row_text(&target, 0), "fg");
}

#[test]
fn a_wide_character_survives_a_blit_whole() {
    let mut source = ScreenBuffer::new(4, 1, DEFAULT_STYLE);
    source.draw_text(0, 0, "a\u{65e5}b", DEFAULT_STYLE, None);
    let mut target = ScreenBuffer::new(4, 1, DEFAULT_STYLE);
    target.blit(&source, 0, 0, Region::default());
    assert_eq!(target.get(1, 0).text, "\u{65e5}");
    assert_eq!(target.get(2, 0).text, "");
}

#[test]
fn a_wide_character_cut_in_half_becomes_a_blank() {
    let mut source = ScreenBuffer::new(4, 1, DEFAULT_STYLE);
    source.draw_text(0, 0, "a\u{65e5}b", DEFAULT_STYLE, None);
    // Its owner is off the left edge of the copy: nothing to show but a blank.
    let mut left = ScreenBuffer::new(4, 1, DEFAULT_STYLE);
    let from_two = Region {
        x: 2,
        ..Region::default()
    };
    left.blit(&source, 0, 0, from_two);
    assert_eq!(row_cells(&left, 0), [" ", "b", " ", " "]);
    // Its trailing half is off the right edge of the copy: the same bargain.
    let mut right = ScreenBuffer::new(2, 1, DEFAULT_STYLE);
    right.blit(&source, 0, 0, Region::default());
    assert_eq!(row_cells(&right, 0), ["a", " "]);
}

#[test]
fn a_wide_character_cut_in_half_becomes_a_blank_cell_by_cell_too() {
    // The same through the generic copy, which a source that is not a grid
    // takes.
    let mut grid = ScreenBuffer::new(4, 1, DEFAULT_STYLE);
    grid.draw_text(0, 0, "a\u{65e5}b", DEFAULT_STYLE, None);
    let mut left = ScreenBuffer::new(4, 1, DEFAULT_STYLE);
    let from_two = Region {
        x: 2,
        ..Region::default()
    };
    left.blit(&grid.view(0, 0, 4, 1), 0, 0, from_two);
    assert_eq!(row_cells(&left, 0), [" ", "b", " ", " "]);
    let mut right = ScreenBuffer::new(2, 1, DEFAULT_STYLE);
    right.blit(&grid.view(0, 0, 4, 1), 0, 0, Region::default());
    assert_eq!(row_cells(&right, 0), ["a", " "]);
}

#[test]
fn blit_through_a_view_is_offset_and_clipped() {
    let mut source = ScreenBuffer::new(4, 1, DEFAULT_STYLE);
    source.draw_text(0, 0, "abcd", DEFAULT_STYLE, None);
    let mut target = ScreenBuffer::new(6, 3, DEFAULT_STYLE);
    target.fill(0, 0, 6, 3, '.', DEFAULT_STYLE);
    target
        .view(1, 1, 3, 1)
        .blit(&source, 0, 0, Region::default());
    assert_eq!(row_text(&target, 1), ".abc..");
    assert_eq!(row_text(&target, 0), "......");
}

#[test]
fn blit_from_a_view_reads_the_right_cells() {
    let mut source = ScreenBuffer::new(6, 2, DEFAULT_STYLE);
    source.draw_text(0, 1, "abcdef", DEFAULT_STYLE, None);
    let mut target = ScreenBuffer::new(3, 1, DEFAULT_STYLE);
    target.blit(&source.view(2, 1, 3, 1), 0, 0, Region::default());
    assert_eq!(row_text(&target, 0), "cde");
}

// -- hyperlinks ---------------------------------------------------------------

#[test]
fn a_link_is_opened_before_its_cells_and_closed_after() {
    use navkit::screen::hyperlink;

    let mut screen = buffer(6, 1);
    let linked = Style {
        link: Some("https://example.org"),
        ..DEFAULT_STYLE
    };
    screen.draw_text(0, 0, "ab", DEFAULT_STYLE, None);
    screen.draw_text(2, 0, "cd", linked, None);
    screen.draw_text(4, 0, "ef", DEFAULT_STYLE, None);
    let out = render_diff(None, &screen, None);
    let opened = out.find(&hyperlink(Some("https://example.org"))).unwrap();
    let closed = out.find(&hyperlink(None)).unwrap();
    assert!(out.find("ab").unwrap() < opened);
    assert!(opened < out.find("cd").unwrap());
    assert!(out.find("cd").unwrap() < closed);
    assert!(closed < out.find("ef").unwrap());
    assert_eq!(out.matches("\x1b]8;").count(), 2);
}

#[test]
fn a_link_still_open_at_the_end_of_a_frame_is_closed() {
    use navkit::screen::hyperlink;

    let mut screen = buffer(4, 1);
    let linked = Style {
        link: Some("https://example.org"),
        ..DEFAULT_STYLE
    };
    screen.draw_text(0, 0, "link", linked, None);
    assert!(render_diff(None, &screen, None).ends_with(&(hyperlink(None) + RESET_SGR)));
}

#[test]
fn a_link_sheds_the_control_characters_that_would_end_it() {
    use navkit::screen::hyperlink;

    assert_eq!(
        hyperlink(Some("https://x\x1b\\y\x07")),
        "\x1b]8;;https://x\\y\x1b\\"
    );
}

#[test]
fn the_link_is_no_part_of_the_sgr() {
    let bold = Style {
        bold: true,
        ..DEFAULT_STYLE
    };
    let linked = Style {
        link: Some("https://x"),
        ..bold
    };
    assert_eq!(linked.sgr(), bold.sgr());
}

#[test]
fn a_link_is_interned_once() {
    use navkit::style::link_to;

    let first = link_to(&String::from("https://example.org/once"));
    let second = link_to(&String::from("https://example.org/once"));
    assert!(std::ptr::eq(first, second));
}
