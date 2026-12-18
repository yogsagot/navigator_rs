//! The widget library: that every widget paints, and what each one does.
//!
//! Python's `tests/test_widgets.py`.  The first test here is the one that
//! matters most and says least.  Two of Python's components shipped unable to
//! paint at all -- `Dialog` and `FramedButton` both unpacked a six-character
//! charset into `draw_box`'s positional arguments and raised the moment
//! anything rendered them -- because nothing ever rendered a widget.  Python
//! parametrizes over `navml.widgets.__all__` so a widget added next year is
//! covered without anybody remembering; Rust cannot list a module, so
//! [`WIDGETS`] is written out and [`the_list_is_every_component_directory`]
//! holds it to the directories, which is the same guarantee.

use navkit::events::{MouseAction, MouseButton, MouseClickEvent};
use navkit::glyphs::GLYPHS_ASCII;
use navkit::style::{DEFAULT_STYLE, YELLOW};
use navkit::stylesheet::parse;
use navkit::testing::awaited;
use navkit::{Container, Frame, ScreenBuffer, Surface, Tree, WidgetId};
use navml::widgets::control::parse_shortcut;
use navml::widgets::static_text::wrapped;
use navml::widgets::{Button, Control, Dialog, Field, FramedButton, Label, Spacer, StaticText};

type Insert = fn(&mut Tree, Frame) -> WidgetId;

/// Every component the library publishes, by the name its directory has.
const WIDGETS: [(&str, Insert); 8] = [
    ("button", Button::insert),
    ("control", Control::insert),
    ("dialog", Dialog::insert),
    ("field", Field::insert),
    ("framed_button", FramedButton::insert),
    ("label", Label::insert),
    ("spacer", Spacer::insert),
    ("static_text", StaticText::insert),
];

/// Sizes every widget has to survive.  The degenerate ones are the point:
/// `draw_box` returns early below 2x2 and a painter's arithmetic goes
/// negative around there, which is exactly where a widget stops clipping and
/// starts panicking.
const SIZES: [(i32, i32); 5] = [(24, 6), (40, 1), (1, 1), (0, 0), (3, 2)];

fn at(x: i32, y: i32, width: i32, height: i32) -> Frame {
    Frame {
        x,
        y,
        width,
        height,
        ..Frame::default()
    }
}

/// [`WIDGETS`] is every directory under `src/widgets`, so a widget added
/// there and not here fails this rather than going untested.
#[test]
fn the_list_is_every_component_directory() {
    let widgets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/widgets");
    let mut directories: Vec<String> = std::fs::read_dir(widgets)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    directories.sort();
    let listed: Vec<&str> = WIDGETS.iter().map(|(name, _)| *name).collect();
    assert_eq!(directories, listed);
}

/// It renders, at every size, without panicking.
#[test]
fn every_widget_paints() {
    for (_, insert) in WIDGETS {
        for (width, height) in SIZES {
            let mut tree = Tree::new();
            let id = insert(&mut tree, at(0, 0, width, height));
            let mut buffer = ScreenBuffer::new(width, height, DEFAULT_STYLE);
            tree.render_tree(id, &mut buffer);
        }
    }
}

/// A widget may not draw outside its own area.
///
/// `render_tree` hands each widget a view of its own rectangle, so this is
/// the buffer's guarantee rather than the widget's -- but a widget that
/// assumes otherwise is one that looks right alone and wrong in a tree.
#[test]
fn every_widget_paints_inside_itself() {
    for (name, insert) in WIDGETS {
        let mut tree = Tree::new();
        let id = insert(&mut tree, at(2, 2, 10, 3));
        let mut buffer = ScreenBuffer::new(30, 8, DEFAULT_STYLE);
        tree.render_tree(id, &mut buffer);
        for y in 0..8 {
            for x in 0..30 {
                if (2..12).contains(&x) && (2..5).contains(&y) {
                    continue;
                }
                assert_eq!(buffer.get(x, y).text, " ", "{name} painted at {x},{y}");
            }
        }
    }
}

/// Nothing above ASCII reaches the buffer at `GLYPHS_ASCII`.
///
/// A widget owes both halves of the glyph question: a sheet says which set is
/// *wanted* and the tier says which can be *shown*.  A widget that reads the
/// first and not the second paints replacement boxes on a terminal that told
/// us so.
#[test]
fn every_widget_degrades_to_ascii() {
    for (name, insert) in WIDGETS {
        let mut tree = Tree::new();
        tree.set_glyphs(GLYPHS_ASCII);
        let id = insert(&mut tree, at(0, 0, 24, 6));
        let mut buffer = ScreenBuffer::new(24, 6, DEFAULT_STYLE);
        tree.render_tree(id, &mut buffer);
        for y in 0..6 {
            for x in 0..24 {
                let text = buffer.get(x, y).text;
                assert!(
                    text.is_ascii(),
                    "{name} drew {text:?} at {x},{y} on an ASCII terminal"
                );
            }
        }
    }
}

/// A part name is only checkable where the widget is, so check it here.
///
/// Painting at a size big enough to reach every branch, with `part_style`
/// refusing anything undeclared -- so a widget that paints `::titel` fails
/// here rather than silently taking its owner's colours for ever.  A caption
/// carries a `~A~` run so the shortcut branch is reached too.
#[test]
fn every_widget_declares_the_parts_it_paints() {
    for (_, insert) in WIDGETS {
        let mut tree = Tree::new();
        let id = insert(&mut tree, at(0, 0, 24, 6));
        if let Some(text) = tree.get::<StaticText>(id) {
            text.text.set("~O~pen".to_string());
        } else if let Some(label) = tree.get::<Label>(id) {
            label.text.set("~O~pen".to_string());
        } else if let Some(button) = tree.get::<Button>(id) {
            button.text.set("~O~pen".to_string());
        }
        tree.render_tree(id, &mut ScreenBuffer::new(24, 6, DEFAULT_STYLE));
    }
}

// -- what each one does -------------------------------------------------------

#[test]
fn a_shortcut_is_split_out_of_its_caption() {
    assert_eq!(parse_shortcut("~O~K"), ("OK".into(), Some(0), "o".into()));
    assert_eq!(
        parse_shortcut("Can~c~el"),
        ("Cancel".into(), Some(3), "c".into())
    );
    assert_eq!(
        parse_shortcut("plain"),
        ("plain".into(), None, String::new())
    );
    // `~~` is a literal tilde, and an unpaired one is drawn as one.
    assert_eq!(parse_shortcut("a~~b"), ("a~b".into(), None, String::new()));
    assert_eq!(parse_shortcut("50~"), ("50~".into(), None, String::new()));
    // Only the first run marks; a second is drawn as plain text.
    assert_eq!(
        parse_shortcut("~A~b~C~"),
        ("AbC".into(), Some(0), "a".into())
    );
}

#[test]
fn text_wraps_on_words_and_breaks_a_word_too_long_for_the_line() {
    assert_eq!(
        wrapped("the quick brown fox", 10),
        ["the quick", "brown fox"]
    );
    assert_eq!(wrapped("one\ntwo", 10), ["one", "two"]);
    assert_eq!(
        wrapped("/a/very/long/path", 6),
        ["/a/ver", "y/long", "/path"]
    );
    assert!(wrapped("anything", 0).is_empty());
}

#[test]
fn static_text_paints_its_shortcut_in_the_part_style() {
    let mut tree = Tree::new();
    tree.set_stylesheet(parse("StaticText::shortcut { fg: yellow }").unwrap());
    let id = StaticText::insert(&mut tree, at(0, 0, 10, 1));
    tree.get::<StaticText>(id)
        .unwrap()
        .text
        .set("~O~pen".to_string());
    let mut buffer = ScreenBuffer::new(10, 1, DEFAULT_STYLE);
    tree.render_tree(id, &mut buffer);
    let row: String = (0..4).map(|x| buffer.get(x, 0).text.to_string()).collect();
    assert_eq!(row, "Open");
    assert_eq!(buffer.get(0, 0).style.fg, Some(YELLOW));
    assert_eq!(buffer.get(1, 0).style.fg, DEFAULT_STYLE.fg);
}

#[test]
fn a_wrapping_static_text_takes_one_row_per_line() {
    let mut tree = Tree::new();
    let id = StaticText::insert(&mut tree, at(0, 0, 9, 3));
    let text = tree.get::<StaticText>(id).unwrap();
    text.text.set("the quick brown fox".to_string());
    text.wrap.set(true);
    let mut buffer = ScreenBuffer::new(9, 3, DEFAULT_STYLE);
    tree.render_tree(id, &mut buffer);
    let rows: Vec<String> = (0..3)
        .map(|y| (0..9).map(|x| buffer.get(x, y).text.to_string()).collect())
        .collect();
    assert_eq!(rows, ["the quick", "brown fox", "         "]);
}

/// `disabled` is the only thing anybody sets; the tab order follows it.
#[test]
fn a_disabled_control_leaves_the_tab_order() {
    let mut tree = Tree::new();
    let id = Control::insert(&mut tree, Frame::default());
    let geometry = tree.geometry(id);
    assert!(geometry.can_focus.get());
    tree.get::<Control>(id).unwrap().disabled.set(true);
    assert!(!geometry.can_focus.get());
    let label = Label::insert(&mut tree, Frame::default());
    assert!(!tree.geometry(label).can_focus.get()); // never, whatever `disabled` says
}

#[test]
fn a_control_answers_to_its_shortcut_while_it_can() {
    let mut tree = Tree::new();
    let id = Control::insert(&mut tree, Frame::default());
    let control = tree.get::<Control>(id).unwrap();
    control.caption.set("~S~ave".to_string());
    assert!(control.shortcut_match("S"));
    assert!(!control.shortcut_match("a"));
    control.disabled.set(true);
    assert!(!control.shortcut_match("s"));
}

/// A tree with a focusable control and a label naming it, both mounted.
fn labelled() -> (Tree, WidgetId, WidgetId) {
    let mut tree = Tree::new();
    let root = tree.insert(Container, at(0, 0, 20, 2));
    tree.set_root(Some(root));
    let control = Control::insert(&mut tree, at(0, 1, 20, 1));
    let label = Label::insert(&mut tree, at(0, 0, 20, 1));
    tree.add(root, control);
    tree.add(root, label);
    let caption = tree.get::<Label>(label).unwrap();
    caption.text.set("~N~ame".to_string());
    caption.link.set(Some(control));
    (tree, control, label)
}

/// `Label:selected` lights the caption while its control holds the keyboard.
#[test]
fn a_label_is_selected_while_its_control_has_the_focus() {
    let (tree, control, label) = labelled();
    let selected = tree.get::<Label>(label).unwrap().selected;
    assert!(!selected.get());
    assert!(tree.focus(control));
    assert!(selected.get());
    tree.set_focused(None);
    assert!(!selected.get());
    let sheet = parse("Label:selected { fg: yellow }").unwrap();
    tree.set_stylesheet(sheet);
    tree.focus(control);
    assert_eq!(tree.geometry(label).style.get().fg, Some(YELLOW));
}

/// A click on a caption means its control, which is what a user means.
#[test]
fn clicking_a_label_focuses_its_control() {
    let (mut tree, control, label) = labelled();
    let press = MouseClickEvent {
        x: 1,
        y: 0,
        button: MouseButton::Left,
        action: MouseAction::Press,
        ctrl: false,
        alt: false,
        shift: false,
    };
    assert!(awaited(tree.dispatch_mouse(label, &press)));
    assert_eq!(tree.focused(), Some(control));
}
