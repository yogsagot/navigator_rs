//! What the terminal supports, and what the renderer does about it.
//!
//! The colour tests are mostly about one decision: what a colour the terminal
//! cannot name at all becomes, quantised against a fixed reference.  Getting
//! that backwards is what makes a greyscale scheme come back in colour.
//!
//! An *index* is the other half.  Left unpinned it reaches the terminal
//! untouched, so the user's own theme decides what `blue` looks like; with a
//! palette pinned it means the colour that palette holds, which is what a
//! transcribed DOS scheme is actually asking for.  The test that matters most
//! there is the one showing that pinning changes nothing on a terminal that
//! names only sixteen colours.

use std::cell::RefCell;
use std::io::{self, Write};
use std::rc::Rc;

use navkit::capabilities::{
    ANSI, ANSI_BRIGHT, EXTENDED, FULL, GLYPHS_ASCII, GLYPHS_NERD, GLYPHS_UNICODE, MONOCHROME,
    Palette, TRUECOLOR, TerminalInfo, VGA_PALETTE,
};
use navkit::screen::{ScreenBuffer, Surface, render_diff};
use navkit::style::{BLUE, CYAN, Color, LIGHT_CYAN, Style, WHITE};
use navkit::{Terminal, TerminalDevice};

fn detected(environment: &[(&str, &str)], is_tty: bool) -> TerminalInfo {
    detected_with(environment, is_tty, None)
}

fn detected_with(
    environment: &[(&str, &str)],
    is_tty: bool,
    palette: Option<Palette>,
) -> TerminalInfo {
    detected_full(environment, is_tty, palette, None)
}

fn detected_full(
    environment: &[(&str, &str)],
    is_tty: bool,
    palette: Option<Palette>,
    glyphs: Option<u8>,
) -> TerminalInfo {
    TerminalInfo::detect_from(
        |name| {
            environment
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        },
        is_tty,
        palette,
        glyphs,
    )
}

// -- detection ----------------------------------------------------------------

#[test]
fn detection_reads_the_environment() {
    let cases: [(&[(&str, &str)], u32); 14] = [
        (
            &[("TERM", "xterm-256color"), ("COLORTERM", "truecolor")],
            TRUECOLOR,
        ),
        (
            &[("TERM", "xterm-256color"), ("COLORTERM", "24bit")],
            TRUECOLOR,
        ),
        (&[("TERM", "xterm-256color")], EXTENDED),
        (&[("TERM", "screen-256color")], EXTENDED),
        (&[("TERM", "xterm")], ANSI_BRIGHT),
        (&[("TERM", "linux")], ANSI_BRIGHT),
        (&[], MONOCHROME),
        (&[("TERM", "dumb")], MONOCHROME),
        // NO_COLOR outranks any claim of support, per no-color.org.
        (
            &[
                ("TERM", "xterm-256color"),
                ("COLORTERM", "truecolor"),
                ("NO_COLOR", "1"),
            ],
            MONOCHROME,
        ),
        // ...and the explicit override outranks NO_COLOR in turn.
        (
            &[
                ("NO_COLOR", "1"),
                ("TERM", "xterm"),
                ("NAVKIT_COLORS", "truecolor"),
            ],
            TRUECOLOR,
        ),
        (&[("TERM", "xterm"), ("NAVKIT_COLORS", "256")], EXTENDED),
        (
            &[("TERM", "xterm-256color"), ("NAVKIT_COLORS", "16")],
            ANSI_BRIGHT,
        ),
        (
            &[("TERM", "xterm-256color"), ("NAVKIT_COLORS", "mono")],
            MONOCHROME,
        ),
        // An override that means nothing is ignored rather than fatal: it
        // comes from an environment, and a typo there must not stop the
        // program.
        (
            &[("TERM", "xterm-256color"), ("NAVKIT_COLORS", "lots")],
            EXTENDED,
        ),
    ];
    for (environment, expected) in cases {
        assert_eq!(
            detected(environment, true).colors,
            expected,
            "{environment:?}"
        );
    }
}

#[test]
fn a_terminal_that_is_not_a_tty_gets_nothing() {
    // Output going somewhere other than a terminal must stay plain.  Not only
    // colourless: the alternate screen, mouse reporting and bracketed paste
    // all write escapes that are noise in a file or a pipe.
    let info = detected(&[("TERM", "xterm-256color")], false);
    assert_eq!(info.colors, MONOCHROME);
    assert!(
        !(info.alt_screen
            || info.mouse
            || info.bracketed_paste
            || info.title
            || info.kitty_keyboard
            || info.keypad)
    );
}

#[test]
fn a_dumb_terminal_keeps_its_scrollback() {
    let info = detected(&[("TERM", "dumb")], true);
    assert!(!info.alt_screen && !info.mouse);
}

// -- colour -------------------------------------------------------------------

#[test]
fn a_nameable_index_is_never_touched_with_no_palette_pinned() {
    // The whole point of naming a colour rather than pinning it.  With nothing
    // pinned a sheet saying `blue` must reach the terminal as its own blue,
    // whatever the user themed it to -- quantising it against our reference
    // table would replace their theme with ours.
    for depth in [TRUECOLOR, EXTENDED, ANSI_BRIGHT] {
        let info = TerminalInfo::with_colors(depth);
        for index in 0..16 {
            let color = Some(Color::Indexed(index));
            assert_eq!(info.adapt(color), color, "{depth}: {index}");
        }
    }
}

/// `TerminalInfo` at depth `colors` with the VGA palette pinned.
fn pinned(colors: u32) -> TerminalInfo {
    TerminalInfo {
        palette: Some(VGA_PALETTE),
        ..TerminalInfo::with_colors(colors)
    }
}

#[test]
fn a_pinned_index_means_the_colour_the_palette_holds() {
    // What a transcribed DOS palette is actually asking for.  `norton.nss`
    // says `blue` because NORTON.PAL left the VGA registers alone, not
    // because it wanted the terminal's opinion.  Pinned, that reaches a
    // capable terminal as the register value: #0000aa, and not the pale blue
    // an IDE's own scheme might paint.
    let info = pinned(TRUECOLOR);
    assert_eq!(info.adapt(Some(BLUE)), Some(Color::Rgb(0, 0, 170)));
    assert_eq!(
        info.adapt(Some(Color::Indexed(7))),
        Some(Color::Rgb(170, 170, 170))
    );
    assert_eq!(info.adapt(Some(WHITE)), Some(Color::Rgb(255, 255, 255)));
}

/// A program's `ESC [ 34 m` means the user's blue, inside Navigator or not.
///
/// The console's cells say so with `terminal_palette`, and the pinned
/// palette then leaves their indices alone -- so `ls --color` looks the same
/// in the console as in the plain terminal, whatever theme Navigator wears.
#[test]
fn a_child_program_s_colours_are_never_pinned() {
    let info = pinned(TRUECOLOR);
    let child = Style {
        terminal_palette: true,
        ..Style::new(BLUE, Color::Indexed(7))
    };
    assert_eq!(info.adapt_style(child), child);
    assert_eq!(info.adapt_with(Some(BLUE), false), Some(BLUE));
    // A triple is a triple either way.
    let triple = Some(Color::Rgb(1, 2, 3));
    assert_eq!(info.adapt_with(triple, false), triple);
}

#[test]
fn pinning_changes_nothing_a_sixteen_colour_terminal_could_show() {
    // The property that makes pinning safe to do by default.  Resolving an
    // index through the palette and quantising the result searches the very
    // table the palette came from, so it hands back the index it started
    // with.  A terminal that can do no better is therefore asked for exactly
    // what it was asked for before -- only a terminal that *can* do better
    // sees a difference.
    for depth in [ANSI_BRIGHT, ANSI] {
        let plain = TerminalInfo::with_colors(depth);
        for index in 0..16 {
            let color = Some(Color::Indexed(index));
            assert_eq!(
                pinned(depth).adapt(color),
                plain.adapt(color),
                "{depth}: {index}"
            );
        }
    }
}

#[test]
fn a_pinned_index_quantises_into_the_cube_on_256_colours() {
    // Still no target below 16: those are the ones the terminal themes.
    let info = pinned(EXTENDED);
    for index in 0..16 {
        let Some(Color::Indexed(adapted)) = info.adapt(Some(Color::Indexed(index))) else {
            panic!("a 256-colour terminal gets an index");
        };
        assert!(adapted >= 16, "{index} -> {adapted}");
    }
    // #0000af, the nearest cube blue.
    assert_eq!(info.adapt(Some(BLUE)), Some(Color::Indexed(19)));
}

#[test]
fn pinning_does_not_revive_colour_a_terminal_cannot_take() {
    let info = pinned(MONOCHROME);
    assert_eq!(info.adapt(Some(BLUE)), None);
    assert_eq!(info.sgr(&Style::new(BLUE, WHITE)), "\x1b[0m");
}

#[test]
fn pinning_is_about_indices_and_leaves_a_triple_alone() {
    // A theme that reprograms the registers already says what it means.
    let grey = Some(Color::Rgb(57, 57, 57));
    assert_eq!(pinned(TRUECOLOR).adapt(grey), grey);
    assert_eq!(pinned(ANSI_BRIGHT).adapt(grey), Some(Color::Indexed(8)));
}

#[test]
fn the_environment_may_pin_the_palette_or_hand_it_back() {
    let vga = Some(VGA_PALETTE);
    // The environment, the caller's own answer, and what detection decides.
    type Case<'a> = (&'a [(&'a str, &'a str)], Option<Palette>, Option<Palette>);
    let cases: [Case; 7] = [
        // Nothing said: the caller's own answer stands, either way round.
        (&[("TERM", "xterm")], None, None),
        (&[("TERM", "xterm")], vga, vga),
        // ...and the variable outranks it, either way round.
        (&[("TERM", "xterm"), ("NAVKIT_PALETTE", "dos")], None, vga),
        (&[("TERM", "xterm"), ("NAVKIT_PALETTE", "vga")], None, vga),
        (
            &[("TERM", "xterm"), ("NAVKIT_PALETTE", "terminal")],
            vga,
            None,
        ),
        (&[("TERM", "xterm"), ("NAVKIT_PALETTE", "off")], vga, None),
        // A typo is ignored rather than fatal, as with NAVKIT_COLORS.
        (&[("TERM", "xterm"), ("NAVKIT_PALETTE", "ega")], vga, vga),
    ];
    for (environment, default, expected) in cases {
        assert_eq!(
            detected_with(environment, true, default).palette,
            expected,
            "{environment:?}"
        );
    }
}

#[test]
fn eight_colour_terminals_fold_the_bright_half() {
    let info = TerminalInfo::with_colors(ANSI);
    assert_eq!(info.adapt(Some(CYAN)), Some(CYAN));
    assert_eq!(info.adapt(Some(LIGHT_CYAN)), Some(CYAN)); // 14 -> 6, the same hue
    assert_eq!(info.adapt(Some(WHITE)), Some(Color::Indexed(7)));
    assert_eq!(info.adapt(Some(BLUE)), Some(BLUE));
}

#[test]
fn monochrome_drops_colour_rather_than_approximating_it() {
    let info = TerminalInfo::with_colors(MONOCHROME);
    assert_eq!(info.adapt(Some(BLUE)), None);
    assert_eq!(info.adapt(Some(Color::Rgb(45, 202, 255))), None);
    assert_eq!(info.sgr(&Style::new(BLUE, WHITE)), "\x1b[0m");
}

#[test]
fn bold_survives_a_downgrade() {
    // Quantising is about colour; the other attributes are not its business.
    let style = Style {
        fg: Some(Color::Rgb(45, 202, 255)),
        bold: true,
        underline: true,
        ..Style::default()
    };
    assert!(
        TerminalInfo::with_colors(MONOCHROME)
            .adapt_style(style)
            .bold
    );
    assert!(
        TerminalInfo::with_colors(ANSI_BRIGHT)
            .adapt_style(style)
            .underline
    );
}

#[test]
fn a_grey_stays_grey_when_quantised() {
    // The case the whole arrangement exists for.  Eight of DOS Navigator's
    // palettes reprogram the VGA registers, and BW.PAL makes every one of
    // them a grey -- its *blue* register holds a mid grey.  So the theme
    // records the exact `#rrggbb`, and a sixteen-colour terminal has to land
    // on a grey.  Baking the DOS colour *name* into the sheet instead would
    // have put a real blue here.
    let info = TerminalInfo::with_colors(ANSI_BRIGHT);
    for (level, expected) in [(0, 0), (57, 8), (85, 8), (113, 8), (170, 7), (255, 15)] {
        assert_eq!(
            info.adapt(Some(Color::Rgb(level, level, level))),
            Some(Color::Indexed(expected)),
            "{level}"
        );
    }
}

#[test]
fn quantising_to_256_avoids_the_themeable_indices() {
    // Below 16 a terminal paints whatever it likes, so those are no target.
    let info = TerminalInfo::with_colors(EXTENDED);
    for (r, g, b) in [(45, 202, 255), (0, 0, 0), (255, 255, 255), (128, 64, 32)] {
        let Some(Color::Indexed(index)) = info.adapt(Some(Color::Rgb(r, g, b))) else {
            panic!("a 256-colour terminal gets an index");
        };
        assert!(index >= 16, "({r}, {g}, {b}) -> {index}");
    }
}

#[test]
fn an_extended_index_survives_a_drop_to_sixteen() {
    // 45 is a bright cyan in the xterm cube; it has to land on one of ours.
    let extended = Some(Color::Indexed(45));
    assert_eq!(
        TerminalInfo::with_colors(ANSI_BRIGHT).adapt(extended),
        Some(LIGHT_CYAN)
    );
    assert_eq!(
        TerminalInfo::with_colors(EXTENDED).adapt(extended),
        extended
    );
}

// -- and through the renderer -------------------------------------------------

fn painted(info: Option<&TerminalInfo>) -> String {
    let mut buffer = ScreenBuffer::new(1, 1, Style::default());
    buffer.set_cell(
        0,
        0,
        'x',
        Style {
            fg: Some(Color::Rgb(45, 202, 255)),
            bg: Some(Color::Rgb(85, 85, 130)),
            ..Style::default()
        },
    );
    render_diff(None, &buffer, info)
}

#[test]
fn the_renderer_emits_what_the_terminal_can_take() {
    assert!(painted(Some(&TerminalInfo::with_colors(TRUECOLOR))).contains("38;2;45;202;255"));
    assert!(painted(Some(&TerminalInfo::with_colors(EXTENDED))).contains("38;5;"));
    // A plain 9x code.
    assert!(!painted(Some(&TerminalInfo::with_colors(ANSI_BRIGHT))).contains("38;"));
    assert!(painted(Some(&TerminalInfo::with_colors(MONOCHROME))).contains("\x1b[0m"));
}

#[test]
fn no_info_means_emit_what_the_style_says() {
    // A caller rendering to a string has no terminal to ask.
    assert!(painted(None).contains("38;2;45;202;255"));
    assert_eq!(painted(None), painted(Some(&FULL)));
}

// -- and the escapes the terminal sets up -------------------------------------

/// A sink a test keeps a handle on while the terminal writes into it.
#[derive(Clone, Default)]
struct Output(Rc<RefCell<Vec<u8>>>);

impl Output {
    fn text(&self) -> String {
        String::from_utf8(self.0.borrow().clone()).unwrap()
    }
}

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn terminal(info: TerminalInfo) -> (Terminal, Output) {
    let output = Output::default();
    (Terminal::with_output(output.clone(), true, info), output)
}

#[test]
fn start_asks_only_for_what_is_supported() {
    let (mut terminal, output) = terminal(TerminalInfo {
        alt_screen: false,
        mouse: false,
        bracketed_paste: false,
        ..TerminalInfo::default()
    });
    terminal.start();
    let written = output.text();
    assert!(!written.contains("?1049h")); // alternate screen
    assert!(!written.contains("?1000h")); // mouse
    assert!(!written.contains("?2004h")); // bracketed paste
    assert!(written.contains("?7l")); // autowrap off is unconditional

    terminal.stop();
    let restored = output.text()[written.len()..].to_string();
    // Nothing that was never turned on may be turned off either.
    assert!(!restored.contains("?1049l") && !restored.contains("?2004l"));
    assert!(restored.contains("?7h") && restored.contains("?25h"));
}

#[test]
fn start_asks_for_everything_when_it_can() {
    let (mut terminal, output) = terminal(TerminalInfo::default());
    terminal.start();
    let written = output.text();
    for code in ["?1049h", "?1000h", "?2004h"] {
        assert!(written.contains(code), "{code}");
    }
}

#[test]
fn the_kitty_keyboard_protocol_is_pushed_and_popped() {
    let (mut kitty, output) = terminal(TerminalInfo::default());
    kitty.start();
    let written = output.text();
    assert!(written.contains("\x1b[>31u") && written.contains("\x1b[?1004h"));
    kitty.stop();
    let restored = output.text()[written.len()..].to_string();
    assert!(restored.contains("\x1b[<u") && restored.contains("\x1b[?1004l"));

    let (mut legacy, output) = terminal(TerminalInfo {
        kitty_keyboard: false,
        ..TerminalInfo::default()
    });
    legacy.start();
    legacy.stop();
    assert!(!output.text().contains(">31u") && !output.text().contains("<u"));
}

/// DECKPAM is what makes a legacy terminal's Gray + a key of its own.
#[test]
fn the_keypad_goes_into_application_mode_and_back() {
    let (mut keypad, output) = terminal(TerminalInfo {
        keypad: true,
        ..TerminalInfo::default()
    });
    keypad.start();
    let written = output.text();
    assert!(written.contains("\x1b="));
    keypad.stop();
    assert!(output.text()[written.len()..].contains("\x1b>"));

    let (mut plain, output) = terminal(TerminalInfo {
        keypad: false,
        ..TerminalInfo::default()
    });
    plain.start();
    plain.stop();
    assert!(!output.text().contains("\x1b=") && !output.text().contains("\x1b>"));
}

/// Rust only: detection never asks for application keypad mode, since
/// crossterm drops the `SS3` keys it brings (see `TerminalInfo::keypad`).
#[test]
fn the_keypad_mode_is_never_detected() {
    for environment in [
        &[("TERM", "xterm-256color")][..],
        &[("TERM", "xterm-kitty"), ("COLORTERM", "truecolor")][..],
    ] {
        assert!(!detected(environment, true).keypad);
    }
}

#[test]
fn navkit_keyboard_overrides_the_protocol() {
    for (environment, expected) in [
        (&[("TERM", "xterm")][..], true),
        (
            &[("TERM", "xterm"), ("NAVKIT_KEYBOARD", "legacy")][..],
            false,
        ),
        (&[("TERM", "dumb")][..], false),
        (&[("TERM", "dumb"), ("NAVKIT_KEYBOARD", "kitty")][..], true),
    ] {
        assert_eq!(
            detected(environment, true).kitty_keyboard,
            expected,
            "{environment:?}"
        );
    }
}

#[test]
fn a_caller_may_decline_a_supported_feature() {
    // `mouse: false` is a preference; the flag is a capability.  Either vetoes.
    let output = Output::default();
    let mut terminal = Terminal::with_output(output.clone(), false, FULL);
    assert!(!terminal.mouse);
    terminal.start();
    assert!(!output.text().contains("?1000h"));
}

#[test]
fn the_colour_registers_are_rewritten_only_when_asked() {
    // Opt-in, because it repaints colours outside this application's cells.
    // It is the one thing that helps a terminal naming nothing but the
    // sixteen, which is exactly the terminal a pinned palette cannot reach.
    let output = Output::default();
    let info = TerminalInfo {
        palette: Some(VGA_PALETTE),
        ..TerminalInfo::default()
    };
    let mut terminal =
        Terminal::with_output(output.clone(), true, info).reprogramming_palette(true);
    terminal.start();
    let written = output.text();
    assert_eq!(written.matches("\x1b]4;").count(), 16);
    assert!(written.contains("\x1b]4;4;rgb:00/00/aa\x1b\\"));

    terminal.stop();
    assert!(output.text()[written.len()..].contains("\x1b]104"));
}

#[test]
fn the_registers_are_left_alone_by_default() {
    let (mut terminal, output) = terminal(TerminalInfo {
        palette: Some(VGA_PALETTE),
        ..TerminalInfo::default()
    });
    terminal.start();
    terminal.stop();
    let text = output.text();
    assert!(!text.contains("\x1b]4;") && !text.contains("\x1b]104"));
}

#[test]
fn reprogramming_needs_a_palette_to_program_with() {
    // Nothing to say, so nothing is said -- and nothing is reset either.
    let output = Output::default();
    let mut terminal = Terminal::with_output(output.clone(), true, TerminalInfo::default())
        .reprogramming_palette(true);
    assert!(!terminal.reprogram_palette);
    terminal.start();
    terminal.stop();
    let text = output.text();
    assert!(!text.contains("\x1b]4;") && !text.contains("\x1b]104"));
}

#[test]
fn the_title_is_left_alone_when_it_would_go_nowhere() {
    let (mut terminal, output) = terminal(TerminalInfo {
        title: false,
        ..TerminalInfo::default()
    });
    terminal.set_title("Navigator");
    terminal.flush();
    assert_eq!(output.text(), "");
}

#[test]
fn a_terminal_writing_elsewhere_is_not_a_tty() {
    // So it never puts the real tty into raw mode on a test's behalf.
    let (terminal, _output) = terminal(FULL);
    assert!(!terminal.is_tty());
}

// -- the glyph tier -----------------------------------------------------------
//
// The character half of the same question the colour depth asks, and detected
// the same way: from the environment, conservatively, with one variable that
// overrides the guess.  What cannot be detected is the *font*, so the Nerd tier
// is granted only to terminals that ship the fallback themselves.

#[test]
fn the_glyph_tier_is_read_from_the_environment() {
    let utf8 = ("LANG", "en_US.UTF-8");
    let cases: [(&[(&str, &str)], u8); 14] = [
        // A terminal that bundles a Nerd Font symbol fallback, by each of the
        // three routes it can be recognised through.
        (&[("TERM", "xterm-kitty"), utf8], GLYPHS_NERD),
        (&[("TERM", "xterm-ghostty"), utf8], GLYPHS_NERD),
        (
            &[
                ("TERM", "xterm-256color"),
                ("TERM_PROGRAM", "WezTerm"),
                utf8,
            ],
            GLYPHS_NERD,
        ),
        (
            &[("TERM", "screen-256color"), ("KITTY_WINDOW_ID", "1"), utf8],
            GLYPHS_NERD,
        ),
        // ...and the variable a user sets to say so outright.
        (
            &[("TERM", "xterm-256color"), ("NERD_FONT", "1"), utf8],
            GLYPHS_NERD,
        ),
        // An ordinary terminal on a UTF-8 locale gets box drawing and no more.
        (&[("TERM", "xterm-256color"), utf8], GLYPHS_UNICODE),
        // A locale that is not UTF-8 cannot be sent box drawing at all.
        (
            &[("TERM", "xterm-256color"), ("LANG", "en_US.ISO-8859-1")],
            GLYPHS_ASCII,
        ),
        (&[("TERM", "xterm-256color")], GLYPHS_ASCII),
        // LC_ALL outranks LANG, as POSIX orders them.
        (
            &[("TERM", "xterm-256color"), ("LC_ALL", "C"), utf8],
            GLYPHS_ASCII,
        ),
        // A terminal that cannot be assumed to do anything gets nothing.
        (&[("TERM", "dumb"), utf8], GLYPHS_ASCII),
        // The override outranks every one of those, in both directions.
        (&[("TERM", "dumb"), ("NAVKIT_GLYPHS", "nerd")], GLYPHS_NERD),
        (
            &[("TERM", "xterm-kitty"), utf8, ("NAVKIT_GLYPHS", "ascii")],
            GLYPHS_ASCII,
        ),
        (
            &[("TERM", "xterm-kitty"), utf8, ("NAVKIT_GLYPHS", "unicode")],
            GLYPHS_UNICODE,
        ),
        // A typo is ignored rather than fatal, as with NAVKIT_COLORS.
        (
            &[("TERM", "xterm-kitty"), utf8, ("NAVKIT_GLYPHS", "lots")],
            GLYPHS_NERD,
        ),
    ];
    for (environment, expected) in cases {
        assert_eq!(
            detected(environment, true).glyphs,
            expected,
            "{environment:?}"
        );
    }
}

#[test]
fn a_caller_may_state_the_glyph_tier_outright() {
    let plain = [("TERM", "xterm"), ("LANG", "en_US.UTF-8")];
    type Case<'a> = (&'a [(&'a str, &'a str)], u8, u8);
    let cases: [Case; 3] = [
        // Nothing said: the caller's own answer stands.
        (&plain, GLYPHS_NERD, GLYPHS_NERD),
        (&plain, GLYPHS_ASCII, GLYPHS_ASCII),
        // ...and the variable outranks it, as it does for the palette.
        (
            &[("TERM", "xterm"), ("NAVKIT_GLYPHS", "unicode")],
            GLYPHS_NERD,
            GLYPHS_UNICODE,
        ),
    ];
    for (environment, stated, expected) in cases {
        let info = detected_full(environment, true, None, Some(stated));
        assert_eq!(info.glyphs, expected, "{environment:?}");
    }
}

/// A documented limit rather than a defect.
///
/// Inside tmux `TERM` becomes `screen-256color` and the marker variables are
/// not forwarded, so there is nothing left to recognise -- which is what
/// `NAVKIT_GLYPHS` is for.
#[test]
fn a_multiplexer_hides_the_terminal_underneath() {
    let mut environment = vec![
        ("TERM", "screen-256color"),
        ("LANG", "en_US.UTF-8"),
        ("TMUX", "/tmp/sock"),
    ];
    assert_eq!(detected(&environment, true).glyphs, GLYPHS_UNICODE);
    environment.push(("NAVKIT_GLYPHS", "nerd"));
    assert_eq!(detected(&environment, true).glyphs, GLYPHS_NERD);
}

#[test]
fn the_convenience_methods_follow_the_tier() {
    let at = |glyphs| TerminalInfo {
        glyphs,
        ..TerminalInfo::default()
    };
    assert!(at(GLYPHS_NERD).is_nerd_font());
    assert!(at(GLYPHS_NERD).is_unicode());
    assert!(!at(GLYPHS_UNICODE).is_nerd_font());
    assert!(at(GLYPHS_UNICODE).is_unicode());
    assert!(!at(GLYPHS_ASCII).is_unicode());
}

#[test]
fn everything_on_includes_the_top_glyph_tier() {
    assert_eq!(FULL.glyphs, GLYPHS_NERD);
}

// -- hyperlinks ---------------------------------------------------------------

#[test]
fn hyperlinks_are_written_to_any_terminal_but_the_linux_console() {
    for (environment, is_tty, expected) in [
        (&[("TERM", "xterm-256color")][..], true, true),
        (&[("TERM", "linux")][..], true, false),
        (&[("TERM", "dumb")][..], true, false),
        (&[("TERM", "xterm")][..], false, false),
        (
            &[("TERM", "linux"), ("NAVKIT_HYPERLINKS", "on")][..],
            true,
            true,
        ),
        (
            &[("TERM", "xterm"), ("NAVKIT_HYPERLINKS", "off")][..],
            true,
            false,
        ),
    ] {
        assert_eq!(
            detected(environment, is_tty).hyperlinks,
            expected,
            "{environment:?} {is_tty}"
        );
    }
}

#[test]
fn a_terminal_without_hyperlinks_is_sent_none() {
    let mut buffer = ScreenBuffer::new(4, 1, Style::default());
    let linked = Style {
        link: Some("https://example.org"),
        ..Style::default()
    };
    buffer.draw_text(0, 0, "link", linked, None);
    assert!(render_diff(None, &buffer, Some(&TerminalInfo::default())).contains("\x1b]8;"));
    let without = TerminalInfo {
        hyperlinks: false,
        ..TerminalInfo::default()
    };
    assert!(!render_diff(None, &buffer, Some(&without)).contains("\x1b]8;"));
    assert_eq!(without.adapt_style(linked).link, None);
}

// -- faint --------------------------------------------------------------------

/// VTE ignores SGR 2 on a direct-RGB foreground, and a pinned palette on a
/// truecolor terminal sends nothing else -- so a dialog's backdrop came out at
/// full strength in xfce4-terminal.  The dimming is computed instead, and the
/// background dims too, which SGR 2 never does anywhere.
#[test]
fn faint_is_a_colour_where_the_colour_is_known() {
    let info = TerminalInfo {
        colors: TRUECOLOR,
        palette: Some(VGA_PALETTE),
        ..TerminalInfo::default()
    };
    let style = Style {
        dim: true,
        ..Style::new(WHITE, BLUE)
    };
    let dimmed = info.adapt_style(style);
    assert!(!dimmed.dim);
    assert_eq!(dimmed.bg, Some(Color::Rgb(0, 0, 128)));
    assert_eq!(dimmed.fg, Some(Color::Rgb(166, 166, 211)));
    assert!(!info.sgr(&style).contains("\x1b[0;2;"));
}

/// An unpinned index or the default foreground has a value only the terminal
/// knows, and faint on an index is the case every terminal honours.
#[test]
fn faint_on_the_terminals_own_colour_is_left_to_the_terminal() {
    let info = TerminalInfo {
        colors: TRUECOLOR,
        ..TerminalInfo::default()
    };
    let dimmed = info.adapt_style(Style {
        fg: Some(WHITE),
        bg: Some(Color::Rgb(0, 0, 170)),
        dim: true,
        ..Style::default()
    });
    assert!(dimmed.dim);
    assert_eq!(dimmed.fg, Some(WHITE));
    assert_eq!(dimmed.bg, Some(Color::Rgb(0, 0, 128)));
    let default = info.adapt_style(Style {
        dim: true,
        ..Style::default()
    });
    assert!(default.dim && default.fg.is_none() && default.bg.is_none());
}

/// A computed colour would be quantised coarser than the dimming itself.
#[test]
fn faint_stays_sgr_2_below_truecolor() {
    for colors in [ANSI_BRIGHT, EXTENDED] {
        let info = TerminalInfo {
            colors,
            palette: Some(VGA_PALETTE),
            ..TerminalInfo::default()
        };
        let style = Style {
            dim: true,
            ..Style::new(WHITE, BLUE)
        };
        assert!(info.adapt_style(style).dim);
    }
}

#[test]
fn suspend_gives_the_screen_back_once_and_resume_takes_it_again() {
    let (mut terminal, output) = terminal(FULL);
    terminal.start();
    let started = output.text().len();
    terminal.suspend();
    terminal.suspend();
    let suspended = output.text()[started..].to_string();
    assert_eq!(suspended.matches("\x1b[?1049l").count(), 1, "{suspended:?}");
    // Stopped while suspended: the screen was given back already.
    let before_stop = output.text().len();
    terminal.resume();
    let resumed = output.text()[before_stop..].to_string();
    assert!(resumed.contains("\x1b[?1049h"), "{resumed:?}");
    terminal.suspend();
    let before_stop = output.text().len();
    terminal.stop();
    assert!(!output.text()[before_stop..].contains("\x1b[?1049l"));
}
