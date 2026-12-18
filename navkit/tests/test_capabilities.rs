//! What the terminal supports, and what the renderer does about it.
//!
//! The colour tests are mostly about one decision: a palette index is left
//! alone so the user's own terminal theme still decides what `blue` looks
//! like, while a colour the terminal cannot name at all is quantised against
//! a fixed reference.  Getting that backwards is what makes a greyscale scheme
//! come back in colour.

use std::cell::RefCell;
use std::io::{self, Write};
use std::rc::Rc;

use navkit::capabilities::{
    ANSI, ANSI_BRIGHT, EXTENDED, FULL, MONOCHROME, TRUECOLOR, TerminalInfo,
};
use navkit::screen::{ScreenBuffer, Surface, render_diff};
use navkit::style::{BLUE, CYAN, Color, LIGHT_CYAN, Style, WHITE};
use navkit::{Terminal, TerminalDevice};

fn detected(environment: &[(&str, &str)], is_tty: bool) -> TerminalInfo {
    TerminalInfo::detect_from(
        |name| {
            environment
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        },
        is_tty,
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
    assert!(!(info.alt_screen || info.mouse || info.bracketed_paste || info.title));
}

#[test]
fn a_dumb_terminal_keeps_its_scrollback() {
    let info = detected(&[("TERM", "dumb")], true);
    assert!(!info.alt_screen && !info.mouse);
}

// -- colour -------------------------------------------------------------------

#[test]
fn a_nameable_index_is_never_touched() {
    // The whole point of naming a colour rather than pinning it.  A sheet
    // saying `blue` must reach the terminal as its own blue, whatever the
    // user themed it to -- quantising it against our reference table would
    // replace their theme with ours.
    for depth in [TRUECOLOR, EXTENDED, ANSI_BRIGHT] {
        let info = TerminalInfo::with_colors(depth);
        for index in 0..16 {
            let color = Some(Color::Indexed(index));
            assert_eq!(info.adapt(color), color, "{depth}: {index}");
        }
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
fn a_caller_may_decline_a_supported_feature() {
    // `mouse: false` is a preference; the flag is a capability.  Either vetoes.
    let output = Output::default();
    let mut terminal = Terminal::with_output(output.clone(), false, FULL);
    assert!(!terminal.mouse);
    terminal.start();
    assert!(!output.text().contains("?1000h"));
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
