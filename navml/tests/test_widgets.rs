//! The widget library: that every widget paints, and what each one does.
//!
//! Python's `tests/test_widgets.py`.  The first test here is the one that
//! matters most and says least.  Two of Python's components shipped unable to
//! paint at all -- `Dialog` and `FramedButton` (since removed) both unpacked a six-character
//! charset into `draw_box`'s positional arguments and raised the moment
//! anything rendered them -- because nothing ever rendered a widget.  Python
//! parametrizes over `navml.widgets.__all__` so a widget added next year is
//! covered without anybody remembering; Rust cannot list a module, so
//! [`WIDGETS`] is written out and [`the_list_is_every_component_directory`]
//! holds it to the directories, which is the same guarantee.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use navkit::events::{KeyReleaseEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::glyphs::{GLYPHS_ASCII, GLYPHS_NERD, GLYPHS_UNICODE};
use navkit::style::{DEFAULT_STYLE, YELLOW};
use navkit::stylesheet::parse;
use navkit::testing::{
    Action, FakeTerminal, NoHooks, awaited, key, run_app, run_app_settling, settle,
};
use navkit::{
    Application, Container, Event, Frame, Handled, Hooks, KeyEvent, ScreenBuffer, Surface, Tree,
    Widget, WidgetId, handled,
};
use navml::widgets::dialog::button::ClickEvent;
use navml::widgets::dialog::control::parse_shortcut;
use navml::widgets::dialog::dialog::Answer;
use navml::widgets::dialog::static_text::wrapped;
use navml::widgets::spinner::Spinner;
use navml::widgets::timer::TimerEvent;
use navml::widgets::{
    Button, Calendar, CheckBoxes, ChoiceField, ChoiceLine, Cluster, Control, DateButton, DateField,
    Dialog, DockLayout, DropDown, Field, FileDialog, FileInfoPane, FileList, GridLayout, History,
    HorizontalLayout, InputLine, Label, Layout, ListViewer, MaskedField, MaskedLine, MenuBar,
    MenuBox, MenuItem, MenuLine, Modal, PopupMenu, ProgressBar, RadioButtons, ScrollBar, Spacer,
    StackLayout, StaticText, SubMenu, TimeButton, TimeField, TimePicker, Timer, TreeView,
    VerticalLayout, Window, WindowList, WindowManagerDialog,
};

type Insert = fn(&mut Tree, Frame) -> WidgetId;

/// Every component the library publishes, by the name its directory has --
/// a group's components by their path inside it.
const WIDGETS: [(&str, Insert); 46] = [
    // Named in full: this file's own test root is a `Desktop` too.
    ("desktop", navml::widgets::desktop::Desktop::insert),
    ("dialog/button", Button::insert),
    ("dialog/check_boxes", CheckBoxes::insert),
    ("dialog/choice_field", ChoiceField::insert),
    ("dialog/choice_line", ChoiceLine::insert),
    ("dialog/cluster", Cluster::insert),
    ("dialog/control", Control::insert),
    ("dialog/date_button", DateButton::insert),
    ("dialog/date_field", DateField::insert),
    ("dialog/dialog", Dialog::insert),
    ("dialog/drop_down", DropDown::insert),
    ("dialog/field", Field::insert),
    ("dialog/file_dialog", FileDialog::insert),
    ("dialog/file_list", FileList::insert),
    ("dialog/history", History::insert),
    ("dialog/input_line", InputLine::insert),
    ("dialog/label", Label::insert),
    ("dialog/list_viewer", ListViewer::insert),
    ("dialog/masked_field", MaskedField::insert),
    ("dialog/masked_line", MaskedLine::insert),
    ("dialog/modal", Modal::insert),
    ("dialog/radio_buttons", RadioButtons::insert),
    ("dialog/scroll_bar", ScrollBar::insert),
    ("dialog/static_text", StaticText::insert),
    ("dialog/time_button", TimeButton::insert),
    ("dialog/time_field", TimeField::insert),
    ("dialog/tree_view", TreeView::insert),
    ("layout/dock_layout", DockLayout::insert),
    ("layout/grid_layout", GridLayout::insert),
    ("layout/horizontal_layout", HorizontalLayout::insert),
    ("layout/layout", Layout::insert),
    ("layout/stack_layout", StackLayout::insert),
    ("layout/vertical_layout", VerticalLayout::insert),
    ("menu/menu_bar", MenuBar::insert),
    ("menu/menu_box", MenuBox::insert),
    ("menu/menu_item", MenuItem::insert),
    ("menu/menu_line", MenuLine::insert),
    ("menu/popup_menu", PopupMenu::insert),
    ("menu/sub_menu", SubMenu::insert),
    ("progress_bar", ProgressBar::insert),
    ("spacer", Spacer::insert),
    ("spinner", Spinner::insert),
    ("timer", Timer::insert),
    ("window", Window::insert),
    ("window_list", WindowList::insert),
    ("window_manager", WindowManagerDialog::insert),
];

/// The components a directory publishes beside its namesake: Python's
/// `__all__` lists `Calendar` and `TimePicker` as it does their buttons.
const MEMBERS: [(&str, Insert); 3] = [
    ("dialog/date_button: Calendar", |tree, frame| {
        Calendar::insert(tree, frame, None, None)
    }),
    ("dialog/time_button: TimePicker", |tree, frame| {
        TimePicker::insert(tree, frame, None, None, true)
    }),
    ("dialog/file_list: FileInfoPane", FileInfoPane::insert),
];

/// Every widget a paint test goes through: [`WIDGETS`] and [`MEMBERS`].
fn painted() -> impl Iterator<Item = (&'static str, Insert)> {
    WIDGETS.into_iter().chain(MEMBERS)
}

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
/// there and not here fails this rather than going untested.  A directory
/// holding no file of its own name is a group, and its directories count.
#[test]
fn the_list_is_every_component_directory() {
    fn components(directory: &std::path::Path, prefix: &str, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if !path.is_dir() {
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let is_component = path.join(format!("{name}.rs")).exists()
                || path.join(format!("{name}.nml")).exists();
            if is_component {
                found.push(format!("{prefix}{name}"));
            } else {
                components(&path, &format!("{prefix}{name}/"), found);
            }
        }
    }
    let widgets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/widgets");
    let mut directories = Vec::new();
    components(&widgets, "", &mut directories);
    directories.sort();
    let listed: Vec<&str> = WIDGETS.iter().map(|(name, _)| *name).collect();
    assert_eq!(directories, listed);
}

/// It renders, at every size, without panicking.
#[test]
fn every_widget_paints() {
    for (_, insert) in painted() {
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
/// assumes otherwise is one that looks right alone and wrong in a tree.  The
/// area is the one the widget ended up with, which for a dialog is not the
/// one it was given: it binds its own size and centres itself.
#[test]
fn every_widget_paints_inside_itself() {
    for (name, insert) in painted() {
        let mut tree = Tree::new();
        let id = insert(&mut tree, at(2, 2, 10, 3));
        let frame = tree.frame(id);
        let mut buffer = ScreenBuffer::new(80, 24, DEFAULT_STYLE);
        tree.render_tree(id, &mut buffer);
        for y in 0..24 {
            for x in 0..80 {
                if frame.contains(x, y) {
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
    for (name, insert) in painted() {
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
    for (_, insert) in painted() {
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
    geometry.disabled.set(true);
    assert!(!geometry.can_focus.get());
    let label = Label::insert(&mut tree, Frame::default());
    assert!(!tree.geometry(label).can_focus.get()); // never, whatever `disabled` says
}

#[test]
fn a_control_answers_to_its_shortcut_while_it_can() {
    let mut tree = Tree::new();
    let id = Control::insert(&mut tree, Frame::default());
    let control = tree.get::<Control>(id).unwrap();
    control.shortcut_text.set("~S~ave".to_string());
    assert!(control.shortcut_match("S"));
    assert!(!control.shortcut_match("a"));
    control.geometry.disabled.set(true);
    assert!(!control.shortcut_match("s"));
}

/// Disabling what holds a control is disabling the control: it leaves the
/// tab order, refuses the focus and its shortcut, and does not press -- and
/// re-enabling the container gives all of it back.
#[test]
fn a_control_in_a_disabled_container_is_out_of_reach() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, at(0, 0, 20, 4));
    tree.set_root(Some(root));
    let button = Button::insert(&mut tree, at(0, 0, 10, 2));
    tree.add(root, button);
    tree.get::<Button>(button)
        .unwrap()
        .text
        .set("~O~K".to_string());
    let geometry = tree.geometry(button);
    assert!(geometry.can_focus.get());
    tree.geometry(root).disabled.set(true);
    assert!(!geometry.can_focus.get());
    assert!(!tree.focus(button));
    assert!(!tree.get::<Button>(button).unwrap().shortcut_match("o"));
    // Pressed by its key, which calls the same `press`.
    let enter = navkit::events::KeyEvent::new("enter");
    assert!(!awaited(tree.dispatch_key(button, &enter)));
    tree.geometry(root).disabled.set(false);
    assert!(geometry.can_focus.get());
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

// -- the dialog, and the rule it rests on ------------------------------------

/// A root that paints dots, so a frame shows where the dialog is.
struct Desktop;

impl Widget for Desktop {
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.fill(0, 0, frame.width, frame.height, '.', frame.style);
    }
}

/// An application that adds nothing to its tree.
struct Plain;

impl Hooks for Plain {}

/// Run a dialog to its answer, posting `keys` once it is up; the answer and
/// the frame on the terminal while the dialog was showing.
///
/// `setup` configures the dialog before it is shown -- Python's keyword
/// arguments to `Dialog(..)`.
fn shown(keys: &[KeyEvent], setup: fn(&Dialog)) -> (Answer, String) {
    let terminal = FakeTerminal::new(60, 16);
    let mut app = Application::new(Plain).with_terminal(terminal.clone());
    let root = app.context.tree.insert(Desktop, Frame::default());
    app.set_root(Some(root));
    let answer: Arc<Mutex<Option<Answer>>> = Arc::new(Mutex::new(None));
    let slot = answer.clone();
    let mut actions = vec![Action::call(move |context| {
        let waker = context.tree.waker().expect("a running application");
        let job = async move {
            let made = Dialog::execute(&waker, move |tree| {
                let id = Dialog::insert(tree, Frame::default());
                setup(tree.get::<Dialog>(id).expect("a Dialog"));
                id
            });
            *slot.lock().unwrap() = Some(made.await.expect("shown"));
        };
        context.tree.spawn(job).expect("spawned");
    })];
    let frame = Arc::new(Mutex::new(String::new()));
    let (probe, seen) = (terminal.clone(), frame.clone());
    actions.push(Action::call(move |_| {
        *seen.lock().unwrap() = probe.state().frames.last().cloned().unwrap_or_default();
    }));
    actions.extend(keys.iter().cloned().map(Action::from));
    actions.push(Action::call(|_| {}));
    run_app(&mut app, actions).unwrap();
    let answer = answer.lock().unwrap().take().expect("the dialog answered");
    let frame = frame.lock().unwrap().clone();
    (answer, frame)
}

fn alt(letter: &str) -> KeyEvent {
    KeyEvent {
        alt: true,
        ..key(letter)
    }
}

/// Whether an answer is the `true` OK gives.
fn accepted(answer: &Answer) -> bool {
    answer.get::<bool>() == Some(&true)
}

/// The regression for the deadlock, and the reason `spawn` exists.
///
/// A handler that *awaits* a dialog holds the event queue's only consumer,
/// so the dialog is mounted and never drawn and the key that would dismiss
/// it is never dispatched.  Asserting that the frame carries the dialog
/// *before* anything resolves it is what pins the rule.
#[test]
fn a_dialog_is_painted_before_it_is_answered() {
    let (_, frame) = shown(&[key("escape")], |dialog| {
        dialog.modal().title.set("Confirm".to_string());
        dialog.prompt.set("Really?".to_string());
    });
    assert!(frame.contains("Confirm"), "{frame:?}");
    assert!(frame.contains("Really?"), "{frame:?}");
}

#[test]
fn escape_cancels_and_enter_accepts() {
    assert!(shown(&[key("escape")], |_| {}).0.is_cancel());
    assert!(accepted(&shown(&[key("enter")], |_| {}).0));
}

/// `dispatch_key` walks the focus path, so the window goes looking.
#[test]
fn a_shortcut_reaches_a_button_that_does_not_hold_the_focus() {
    assert!(shown(&[alt("c")], |_| {}).0.is_cancel()); // ~C~ancel
    assert!(accepted(&shown(&[alt("k")], |_| {}).0)); // O~K~
}

/// Turbo Vision's rule: the default button is what Enter means *elsewhere*.
#[test]
fn a_focused_button_takes_enter_before_the_default_does() {
    assert!(shown(&[key("tab"), key("enter")], |_| {}).0.is_cancel());
}

/// `Tree::add` lays a child out into its parent, and a literal loses.
///
/// `Component::layout` steps around a side that carries a *binding* and
/// overwrites one that does not -- so a dialog sized with a literal becomes
/// full-screen the moment it is overlaid.  Routing the size through a
/// declared property is what makes it survive, and what lets a derived
/// document change it.
#[test]
fn a_dialog_binds_its_geometry_so_that_overlay_cannot_resize_it() {
    let mut tree = Tree::new();
    let id = Dialog::insert(&mut tree, Frame::default());
    let dialog = tree.get::<Dialog>(id).unwrap();
    dialog.modal_width.set(34);
    dialog.modal_height.set(9);
    tree.layout(id, 200, 60);
    let geometry = tree.geometry(id);
    assert_eq!((geometry.width.get(), geometry.height.get()), (34, 9));
}

/// A root that tries to await a dialog from its own key handler.
struct Opener {
    caught: Arc<Mutex<Vec<String>>>,
}

impl Widget for Opener {
    fn render(&self, _frame: &Frame, _surface: &mut dyn Surface) {}

    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        _event: &'a KeyEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            let waker = tree.waker().expect("a running application");
            if let Err(error) =
                Dialog::execute(&waker, |tree| Dialog::insert(tree, Frame::default())).await
            {
                self.caught.lock().unwrap().push(error.to_string());
            }
            true
        })
    }
}

/// The freeze, turned into a message at the call site.
#[test]
fn a_dialog_refuses_to_be_awaited_from_a_handler() {
    let caught = Arc::new(Mutex::new(Vec::new()));
    let mut app = Application::new(Plain).with_terminal(FakeTerminal::new(40, 10));
    let root = app.context.tree.insert(
        Opener {
            caught: caught.clone(),
        },
        Frame::default(),
    );
    app.set_root(Some(root));
    // Nothing is focused, so the key goes to the widget dispatched on: the root.
    run_app(&mut app, vec![key("f1").into()]).unwrap();
    let caught = caught.lock().unwrap();
    assert_eq!(caught.len(), 1);
    assert!(
        caught[0].contains("cannot be awaited from an event handler"),
        "{}",
        caught[0]
    );
    assert!(caught[0].contains("spawn"), "{}", caught[0]);
}

/// A derived dialog's controls are built *after* its base's buttons.
///
/// The base's `build` runs first, so the base's tree lands first -- which
/// would open every derived dialog with the focus on OK.  `focus_order`
/// reorders, and the focus a dialog claims on mounting reads the same list.
#[test]
fn a_dialog_puts_its_own_buttons_last_in_the_tab_order() {
    let mut tree = Tree::new();
    let id = Dialog::insert(&mut tree, Frame::default());
    let dialog = tree.get::<Dialog>(id).unwrap();
    dialog.buttons.set("ok-cancel-help".to_string());
    let (ok, cancel, info) = (dialog.ok, dialog.cancel, dialog.info);
    let order = tree.focusable(id);
    assert_eq!(order[order.len() - 3..], [ok, cancel, info]);
}

/// Which is the whole of what markup's missing conditional costs.
#[test]
fn a_hidden_button_is_out_of_the_tab_order_and_the_shortcut_walk() {
    let mut tree = Tree::new();
    let id = Dialog::insert(&mut tree, Frame::default());
    let dialog = tree.get::<Dialog>(id).unwrap();
    dialog.buttons.set("ok".to_string());
    let cancel = dialog.cancel;
    assert!(!tree.focusable(id).contains(&cancel));
    assert!(!Modal::controls(&tree, id).contains(&cancel));
}

// -- arrows between buttons ---------------------------------------------------

/// Focus `start` under `root`, press `keys`; who holds the keyboard after each.
fn arrows(mut app: Application<NoHooks>, start: WidgetId, keys: &[&str]) -> Vec<Option<WidgetId>> {
    settle();
    assert!(app.context.tree.focus(start));
    let mut seen = Vec::new();
    for name in keys {
        awaited(app.handle_now(Event::Key(key(name))));
        settle();
        seen.push(app.context.tree.focused());
    }
    seen
}

/// An application whose root holds a dialog of `buttons`, and the dialog.
fn dialog_app(buttons: &str) -> (Application<NoHooks>, WidgetId) {
    let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::new(60, 16));
    let tree = &mut app.context.tree;
    let root = tree.insert(Placed, at(0, 0, 60, 16));
    let dialog = Dialog::insert(tree, Frame::default());
    tree.get::<Dialog>(dialog)
        .unwrap()
        .buttons
        .set(buttons.to_string());
    tree.add(root, dialog);
    app.set_root(Some(root));
    settle();
    (app, dialog)
}

#[test]
fn the_arrows_walk_a_dialog_s_buttons_and_stop_at_the_ends() {
    let (app, id) = dialog_app("yes-no-cancel");
    let dialog = app.context.tree.get::<Dialog>(id).unwrap();
    let (ok, no, cancel) = (dialog.ok, dialog.no, dialog.cancel);
    assert_eq!(
        arrows(
            app,
            ok,
            &["right", "right", "right", "left", "up", "up", "down"]
        ),
        [no, cancel, cancel, no, ok, ok, no].map(Some)
    );
}

#[test]
fn the_arrows_pass_over_a_hidden_button() {
    let (app, id) = dialog_app("ok-cancel");
    let dialog = app.context.tree.get::<Dialog>(id).unwrap();
    let (ok, no, cancel) = (dialog.ok, dialog.no, dialog.cancel);
    assert!(!app.context.tree.geometry(no).visible.get());
    assert_eq!(arrows(app, ok, &["right", "left"]), [cancel, ok].map(Some));
}

/// A root holding an input line over a column of three buttons.
fn column_app() -> (Application<NoHooks>, WidgetId, [WidgetId; 3]) {
    let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::new(60, 16));
    let tree = &mut app.context.tree;
    let root = tree.insert(Placed, at(0, 0, 60, 16));
    let line = InputLine::insert(tree, at(0, 0, 20, 1));
    tree.add(root, line);
    let buttons = [("One", 2), ("Two", 4), ("Three", 6)].map(|(text, y)| {
        let button = Button::with_text(tree, text, at(0, y, 11, 2));
        tree.add(root, button);
        button
    });
    app.set_root(Some(root));
    (app, line, buttons)
}

#[test]
fn the_arrows_stay_among_buttons_and_leave_an_input_line_its_own() {
    // A column placed by hand, with no layout: Down and Up walk it.
    let (app, _, [first, second, third]) = column_app();
    assert_eq!(
        arrows(app, first, &["down", "down", "down", "up", "up", "up"]),
        [second, third, third, second, first, first].map(Some)
    );
    // The input line keeps Left and Right for its cursor.
    let (app, line, _) = column_app();
    assert_eq!(
        arrows(app, line, &["right", "left"]),
        [line, line].map(Some)
    );
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn an_arrow_leaves_a_button_a_space_holds_down() {
    let (mut app, _, [first, ..]) = column_app();
    settle();
    assert!(app.context.tree.focus(first));
    let held = KeyEvent {
        char: Some(' '),
        releases: true,
        ..key(" ")
    };
    awaited(app.handle_now(Event::Key(held)));
    awaited(app.handle_now(Event::Key(key("down"))));
    settle();
    assert_eq!(app.context.tree.focused(), Some(first));
}

#[test]
fn the_arrows_stop_at_a_control_after_the_buttons() {
    let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::new(60, 16));
    let tree = &mut app.context.tree;
    let root = tree.insert(Placed, at(0, 0, 60, 16));
    let first = Button::with_text(tree, "One", at(0, 0, 11, 2));
    let second = Button::with_text(tree, "Two", at(0, 2, 11, 2));
    let line = InputLine::insert(tree, at(0, 4, 20, 1));
    for widget in [first, second, line] {
        tree.add(root, widget);
    }
    app.set_root(Some(root));
    assert_eq!(
        arrows(app, first, &["down", "down"]),
        [second, second].map(Some)
    );
}

/// `mfYesButton + mfNoButton`: a question with two answers.
#[test]
fn yes_no_is_yes_and_no_with_no_cancel() {
    let mut tree = Tree::new();
    let id = Dialog::insert(&mut tree, Frame::default());
    let dialog = tree.get::<Dialog>(id).unwrap();
    dialog.buttons.set("yes-no".to_string());
    let (ok, no) = (dialog.ok, dialog.no);
    navkit::testing::settle();
    let dialog = tree.get::<Dialog>(id).unwrap();
    let shown: Vec<WidgetId> = dialog
        .buttons_row()
        .into_iter()
        .filter(|&button| tree.geometry(button).visible.get())
        .collect();
    assert_eq!(shown, [ok, no]);
    let text = |button| tree.find::<Button>(button).unwrap().text.get();
    assert_eq!(
        (text(ok), text(no)),
        ("~Y~es".to_string(), "~N~o".to_string())
    );
    let order = tree.focusable(id);
    assert_eq!(order[order.len() - 2..], [ok, no]);
}

// -- Timer --------------------------------------------------------------------

/// Counts the `TimerEvent`s its children raise.
#[derive(Default)]
struct Listener {
    ticks: u32,
}

impl Widget for Listener {
    fn on_custom_event<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a dyn navkit::events::CustomEvent,
    ) -> Handled<'a> {
        let is_tick = event.downcast_ref::<TimerEvent>().is_some();
        if is_tick {
            self.ticks += 1;
        }
        navkit::handled(is_tick)
    }
}

/// A [`Listener`] root with one timer under it, set to `interval`.
fn listening(interval: i32) -> (Application<NoHooks>, WidgetId, WidgetId) {
    let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::default());
    let tree = &mut app.context.tree;
    let root = tree.insert(Listener::default(), Frame::default());
    let timer = Timer::insert(tree, Frame::default());
    tree.add(root, timer);
    tree.get::<Timer>(timer).unwrap().interval.set(interval);
    app.set_root(Some(root));
    (app, root, timer)
}

fn ticks(tree: &Tree, root: WidgetId) -> u32 {
    tree.get::<Listener>(root).unwrap().ticks
}

#[test]
fn a_timer_emits_every_interval_to_whoever_handles_it() {
    let (mut app, root, _) = listening(10);
    run_app_settling(&mut app, Vec::new(), Duration::from_millis(100)).unwrap();
    assert!(ticks(&app.context.tree, root) >= 3);
}

#[test]
fn a_removed_timer_stops_and_a_zero_interval_never_starts() {
    let (mut app, root, timer) = listening(10);
    let idle = Timer::insert(&mut app.context.tree, Frame::default());
    app.context.tree.get::<Timer>(idle).unwrap().interval.set(0);
    app.context.tree.add(root, idle);
    assert!(!app.context.tree.get::<Timer>(idle).unwrap().is_ticking());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let into = seen.clone();
    let remove = Action::call(move |context| {
        context.tree.remove(root, timer);
        into.lock().unwrap().push(ticks(&context.tree, root));
    });
    run_app_settling(&mut app, vec![remove], Duration::from_millis(80)).unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen[0] >= 1);
    assert_eq!(ticks(&app.context.tree, root), seen[0]);
    assert!(!app.context.tree.get::<Timer>(timer).unwrap().is_ticking());
}

#[test]
fn changing_the_interval_rearms_the_timer() {
    let (mut app, root, timer) = listening(0);
    let counts = Arc::new(Mutex::new(Vec::new()));
    let into = counts.clone();
    let start = Action::call(move |context| {
        into.lock().unwrap().push(ticks(&context.tree, root));
        context.tree.get::<Timer>(timer).unwrap().interval.set(10);
    });
    run_app_settling(&mut app, vec![start], Duration::from_millis(100)).unwrap();
    assert_eq!(*counts.lock().unwrap(), [0]);
    assert!(ticks(&app.context.tree, root) >= 3);
}

/// `StaticText`'s `links`: Python's `https?://\S+`, matched left to right.
#[test]
fn an_address_runs_from_its_scheme_to_the_next_space() {
    use navml::widgets::dialog::static_text::static_text::urls;

    assert_eq!(
        urls("see https://a.org/x and http://b.org."),
        vec![
            (4, "https://a.org/x".to_string()),
            (24, "http://b.org.".to_string())
        ]
    );
    assert_eq!(urls("https:// ftp://x httpx://y"), vec![]);
    assert_eq!(urls("é https://ü"), vec![(2, "https://ü".to_string())]);
}

// -- the button: DOS Navigator's face, markers, shadow and press -------------

/// One row of a painted buffer.
fn row_of(buffer: &ScreenBuffer, y: i32) -> String {
    (0..buffer.width())
        .map(|x| {
            let text = buffer.get(x, y).text.to_string();
            if text.is_empty() {
                " ".to_string()
            } else {
                text
            }
        })
        .collect()
}

/// `id`'s own paint, not its children's, into a buffer its size.
fn button_paint(tree: &Tree, id: WidgetId) -> ScreenBuffer {
    let frame = tree.frame(id);
    let mut buffer = ScreenBuffer::new(frame.width, frame.height, DEFAULT_STYLE);
    tree.get::<Button>(id).unwrap().render(&frame, &mut buffer);
    buffer
}

#[test]
fn a_button_is_a_plain_face_with_a_half_block_shadow() {
    let mut tree = Tree::new();
    let button = Button::with_text(&mut tree, "OK", at(0, 0, 8, 2));
    let buffer = button_paint(&tree, button);
    assert_eq!(row_of(&buffer, 0), "       ▄");
    assert_eq!(row_of(&buffer, 1), " ▀▀▀▀▀▀▀");
}

#[test]
fn the_button_enter_would_press_is_marked_and_a_pressed_one_moves_right() {
    let mut tree = Tree::new();
    let button = Button::with_text(&mut tree, "OK", at(0, 0, 8, 2));
    tree.get::<Button>(button).unwrap().default.set(true);
    settle();
    assert_eq!(row_of(&button_paint(&tree, button), 0), "▶     ◀▄");
    tree.get::<Button>(button).unwrap().down.set(true);
    let buffer = button_paint(&tree, button);
    assert_eq!(row_of(&buffer, 0), " ▶     ◀");
    assert_eq!(row_of(&buffer, 1), "        ");
}

#[test]
fn a_taller_button_runs_its_shadow_down_in_full_blocks() {
    let mut tree = Tree::new();
    let button = Button::insert(&mut tree, at(0, 0, 6, 3));
    let buffer = button_paint(&tree, button);
    let column: Vec<String> = (0..3).map(|y| buffer.get(5, y).text.to_string()).collect();
    assert_eq!(column, ["▄", "█", "▀"]);
}

/// Where only ASCII can be shown, the markers are `>` and `<` and the shadow
/// is whole cells in its own colour -- not in Python's tests, which paint
/// only the Unicode face.
#[test]
fn an_ascii_button_marks_with_angles_and_shades_with_whole_cells() {
    let mut tree = Tree::new();
    tree.set_glyphs(GLYPHS_ASCII);
    let button = Button::with_text(&mut tree, "OK", at(0, 0, 8, 2));
    tree.get::<Button>(button).unwrap().default.set(true);
    settle();
    let buffer = button_paint(&tree, button);
    assert_eq!(row_of(&buffer, 0), ">     < ");
    assert_eq!(row_of(&buffer, 1), "        ");
}

/// A root that keeps its children where the test put them.
struct Placed;

impl Widget for Placed {
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        let geometry = tree.geometry(id);
        geometry.width.set(width);
        geometry.height.set(height);
    }
}

type Clicks = Arc<Mutex<Vec<&'static str>>>;

/// What [`note`] records: whether the button was down, and the clicks so far.
type Seen = Arc<Mutex<Vec<(bool, Vec<&'static str>)>>>;

/// A root holding a default OK and a Cancel, and the clicks each gives.
fn two_buttons() -> (Application<NoHooks>, WidgetId, WidgetId, Clicks) {
    let clicks: Clicks = Arc::new(Mutex::new(Vec::new()));
    let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::new(40, 10));
    let tree = &mut app.context.tree;
    let root = tree.insert(Placed, at(0, 0, 40, 10));
    let ok = Button::with_text(tree, "O~K~", at(2, 2, 10, 2));
    tree.get::<Button>(ok).unwrap().default.set(true);
    let cancel = Button::with_text(tree, "~C~ancel", at(14, 2, 10, 2));
    for (name, button) in [("ok", ok), ("cancel", cancel)] {
        tree.add(root, button);
        let record = clicks.clone();
        tree.set_handler::<ClickEvent, _>(button, move |_tree, _event| {
            record.lock().unwrap().push(name);
            handled(true)
        });
    }
    app.set_root(Some(root));
    (app, ok, cancel, clicks)
}

#[test]
fn the_default_gives_its_look_to_a_focused_button_and_takes_it_back() {
    let (mut app, ok, cancel, _) = two_buttons();
    let tree = &mut app.context.tree;
    let state = |tree: &Tree, id| {
        settle();
        let button = tree.get::<Button>(id).unwrap();
        (button.marked.get(), button.am_default.get())
    };
    assert!(tree.focus(ok));
    assert_eq!(state(tree, ok), (true, true));
    assert!(tree.focus(cancel));
    assert_eq!(state(tree, cancel), (true, false));
    assert_eq!(state(tree, ok), (false, false));
    tree.set_focused(None);
    assert_eq!(state(tree, ok), (true, true));
    assert!(!state(tree, cancel).0);
}

fn left(x: i32, y: i32, action: MouseAction) -> Action {
    Action::from(Event::MouseClick(MouseClickEvent {
        x,
        y,
        button: MouseButton::Left,
        action,
        ctrl: false,
        alt: false,
        shift: false,
    }))
}

/// Whether `ok` is down, and the clicks so far, recorded from the loop.
fn note(seen: &Seen, ok: WidgetId, clicks: &Clicks) -> Action {
    let (seen, clicks) = (seen.clone(), clicks.clone());
    Action::call(move |context| {
        let down = context.tree.get::<Button>(ok).unwrap().is_down();
        seen.lock()
            .unwrap()
            .push((down, clicks.lock().unwrap().clone()));
    })
}

fn focus(id: WidgetId) -> Action {
    Action::call(move |context| {
        context.tree.focus(id);
    })
}

fn space(releases: bool) -> Action {
    Action::from(Event::Key(KeyEvent {
        char: Some(' '),
        releases,
        ..key(" ")
    }))
}

fn space_release() -> Action {
    Action::from(Event::KeyRelease(KeyReleaseEvent {
        key: " ".into(),
        char: Some(' '),
        ..KeyReleaseEvent::default()
    }))
}

fn is_down(app: &Application<NoHooks>, id: WidgetId) -> bool {
    app.context.tree.get::<Button>(id).unwrap().is_down()
}

#[test]
fn a_mouse_click_fires_on_the_release_not_the_press() {
    let (mut app, ok, _, clicks) = two_buttons();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        left(3, 2, MouseAction::Press),
        note(&seen, ok, &clicks),
        left(3, 2, MouseAction::Release),
        note(&seen, ok, &clicks),
    ];
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [(true, vec![]), (false, vec!["ok"])]);
}

#[test]
fn dragging_off_a_held_button_pops_it_up_and_releasing_there_cancels() {
    let (mut app, ok, _, clicks) = two_buttons();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        left(3, 2, MouseAction::Press),
        left(30, 8, MouseAction::Move),
        note(&seen, ok, &clicks),
        left(30, 8, MouseAction::Release),
    ];
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [(false, vec![])]);
    assert!(clicks.lock().unwrap().is_empty());
}

#[test]
fn coming_back_onto_a_held_button_presses_it_again() {
    let (mut app, _, _, clicks) = two_buttons();
    let actions = vec![
        left(3, 2, MouseAction::Press),
        left(30, 8, MouseAction::Move),
        // The shadow's column counts: the face moves there.
        left(11, 2, MouseAction::Move),
        left(11, 2, MouseAction::Release),
    ];
    run_app(&mut app, actions).unwrap();
    assert_eq!(*clicks.lock().unwrap(), ["ok"]);
}

#[test]
fn a_press_on_the_shadow_is_not_a_press() {
    let (mut app, ok, _, clicks) = two_buttons();
    let actions = vec![
        left(11, 2, MouseAction::Press),
        left(11, 2, MouseAction::Release),
        left(5, 3, MouseAction::Press),
        left(5, 3, MouseAction::Release),
    ];
    run_app(&mut app, actions).unwrap();
    assert!(clicks.lock().unwrap().is_empty());
    assert!(!is_down(&app, ok));
}

#[test]
fn space_holds_the_button_down_until_it_is_released() {
    let (mut app, ok, _, clicks) = two_buttons();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        focus(ok),
        space(true),
        space(true), // the key repeating
        note(&seen, ok, &clicks),
        space_release(),
    ];
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [(true, vec![])]);
    assert_eq!(*clicks.lock().unwrap(), ["ok"]);
    assert!(!is_down(&app, ok));
}

#[test]
fn space_flashes_where_no_release_will_come() {
    let (mut app, ok, _, clicks) = two_buttons();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![focus(ok), space(false), note(&seen, ok, &clicks)];
    // Time for the flash to end.
    actions.extend((0..6).map(|_| Action::call(|_| {})));
    run_app_settling(&mut app, actions, Duration::from_millis(30)).unwrap();
    assert_eq!(*seen.lock().unwrap(), [(true, vec![])]);
    assert_eq!(*clicks.lock().unwrap(), ["ok"]);
    assert!(!is_down(&app, ok));
}

#[test]
fn enter_presses_at_once() {
    let (mut app, ok, _, clicks) = two_buttons();
    let enter = KeyEvent {
        char: Some('\n'),
        ..key("enter")
    };
    run_app(&mut app, vec![focus(ok), Action::from(Event::Key(enter))]).unwrap();
    assert_eq!(*clicks.lock().unwrap(), ["ok"]);
}

#[test]
fn a_space_held_while_the_focus_leaves_pops_up_without_a_click() {
    let (mut app, ok, cancel, clicks) = two_buttons();
    let actions = vec![focus(ok), space(true), focus(cancel), space_release()];
    run_app(&mut app, actions).unwrap();
    assert!(clicks.lock().unwrap().is_empty());
    assert!(!is_down(&app, ok));
}

/// With no `frames` declared a spinner is `auto`: braille with a Nerd Font,
/// the half blocks without one.
#[test]
fn a_spinner_with_no_frames_declared_is_braille_only_with_a_nerd_font() {
    for (tier, first) in [(GLYPHS_NERD, "⠋"), (GLYPHS_UNICODE, "▌")] {
        let mut tree = Tree::new();
        tree.set_glyphs(tier);
        let id = Spinner::insert(&mut tree, at(0, 0, 1, 1));
        let mut buffer = ScreenBuffer::new(1, 1, DEFAULT_STYLE);
        tree.render_tree(id, &mut buffer);
        assert_eq!(buffer.get(0, 0).text, first, "tier {tier}");
    }
}

#[test]
fn a_spinner_turns_only_while_mounted() {
    let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::new(4, 1));
    let tree = &mut app.context.tree;
    let root = Spinner::insert(tree, Frame::default());
    tree.get::<Spinner>(root).unwrap().interval.set(10);
    // Not mounted yet: nothing turns it.
    let unmounted = Spinner::insert(tree, Frame::default());
    tree.get::<Spinner>(unmounted).unwrap().interval.set(10);
    app.set_root(Some(root));
    run_app_settling(
        &mut app,
        vec![Action::call(|_| {})],
        Duration::from_millis(50),
    )
    .unwrap();
    let tree = &app.context.tree;
    assert!(tree.get::<Spinner>(root).unwrap().frame.get_untracked() >= 3);
    assert_eq!(
        tree.get::<Spinner>(unmounted)
            .unwrap()
            .frame
            .get_untracked(),
        0
    );
}

#[test]
fn a_removed_spinner_stops_turning() {
    let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::new(4, 1));
    let tree = &mut app.context.tree;
    let root = tree.insert(Listener::default(), Frame::default());
    let spinner = Spinner::insert(tree, Frame::default());
    tree.add(root, spinner);
    tree.get::<Spinner>(spinner).unwrap().interval.set(10);
    app.set_root(Some(root));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let into = seen.clone();
    let remove = Action::call(move |context| {
        context.tree.remove(root, spinner);
        into.lock().unwrap().push(
            context
                .tree
                .get::<Spinner>(spinner)
                .unwrap()
                .frame
                .get_untracked(),
        );
    });
    run_app_settling(&mut app, vec![remove], Duration::from_millis(80)).unwrap();
    let frame = app
        .context
        .tree
        .get::<Spinner>(spinner)
        .unwrap()
        .frame
        .get_untracked();
    assert_eq!(frame, seen.lock().unwrap()[0]);
}
