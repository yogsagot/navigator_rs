//! Commands and key tables: what a key asks for, where it goes, and when not.
//!
//! Python's `tests/test_commands.py`.  Python's refusals of a value that is
//! not a command, and of a table that is not a mapping, are the type's here:
//! `Widget::keys` returns `(&str, Binding)` pairs and a `Binding` is a
//! `dyn Command`, so neither can be written.

use std::any::Any;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use navkit::commands::{
    Binding, Command, KeyTable, KeyTableError, binding, key_table, layer_key, parse_key,
};
use navkit::events::{CustomEvent, EventType};
use navkit::reactive::{Computed, Reactive};
use navkit::testing::{Action, FakeTerminal, awaited, key, run_app};
use navkit::{
    AppContext, Application, Frame, Handled, Hooks, KeyEvent, Tree, Widget, WidgetId, handled,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Save;

impl CustomEvent for Save {}

impl Command for Save {
    fn title(&self) -> &'static str {
        "Save"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Close;

impl CustomEvent for Close {}

impl Command for Close {
    fn title(&self) -> &'static str {
        "Close"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Jump {
    to: i32,
}

impl CustomEvent for Jump {}

impl Command for Jump {
    fn title(&self) -> &'static str {
        "Jump"
    }
}

/// Handles Save and Close, and remembers the keys its `on_key` saw.  With a
/// table it is Python's `Editor`, `{"ctrl+s": Save, "F4": Close}`.
#[derive(Default)]
struct Recorder {
    ran: Vec<String>,
    keys_seen: Vec<String>,
    allow: bool,
    is_editor: bool,
    is_wordstar: bool,
}

impl Recorder {
    fn new() -> Recorder {
        Recorder {
            allow: true,
            ..Recorder::default()
        }
    }

    fn editor() -> Recorder {
        Recorder {
            is_editor: true,
            ..Recorder::new()
        }
    }

    /// Python's `WordStar`: `{"ctrl+k s": Save, "ctrl+k ctrl+s": Save,
    /// "ctrl+k x": Close}`.
    fn wordstar() -> Recorder {
        Recorder {
            is_wordstar: true,
            ..Recorder::new()
        }
    }
}

impl Widget for Recorder {
    fn keys(&self) -> Vec<(&'static str, Binding)> {
        if self.is_wordstar {
            return vec![
                ("ctrl+k s", binding(Save)),
                ("ctrl+k ctrl+s", binding(Save)),
                ("ctrl+k x", binding(Close)),
            ];
        }
        if !self.is_editor {
            return Vec::new();
        }
        vec![("ctrl+s", binding(Save)), ("F4", binding(Close))]
    }

    fn handles(&self) -> Vec<EventType> {
        vec![EventType::of::<Save>(), EventType::of::<Close>()]
    }

    fn enables(&self, _id: WidgetId, _tree: &Tree, _command: &dyn Command) -> bool {
        self.allow
    }

    fn on_custom_event<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        if event.downcast_ref::<Save>().is_some() || event.downcast_ref::<Close>().is_some() {
            self.ran.push(format!("{event:?}"));
            return handled(true);
        }
        handled(false)
    }

    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        self.keys_seen.push(event.name());
        handled(false)
    }
}

/// A widget that binds keys and handles nothing: Python's local `Frame`s.
/// A key table spelled as makers, since a `Binding` is made per read.
type Makers = Vec<(&'static str, fn() -> Binding)>;

struct Table(Makers);

impl Widget for Table {
    fn keys(&self) -> Vec<(&'static str, Binding)> {
        self.0.iter().map(|(spec, make)| (*spec, make())).collect()
    }
}

fn recorder(tree: &Tree, id: WidgetId) -> &Recorder {
    tree.get::<Recorder>(id).unwrap()
}

/// A root and one focused child.
fn tree_of(root: impl Widget, child: impl Widget) -> (Tree, WidgetId, WidgetId) {
    let mut tree = Tree::new();
    let root = tree.insert(root, Frame::default());
    let child = tree.insert_child(root, child, Frame::default());
    tree.set_root(Some(root));
    tree.geometry(child).can_focus.set(true);
    tree.focus(child);
    (tree, root, child)
}

fn ctrl(name: &str) -> KeyEvent {
    KeyEvent {
        ctrl: true,
        ..key(name)
    }
}

// -- the table ---------------------------------------------------------------

#[test]
fn a_key_spec_is_read_in_its_canonical_spelling() {
    assert_eq!(parse_key("Shift+Ctrl+F6").unwrap(), "ctrl+shift+f6");
    for bad in ["", "ctrl+", "ctrl", "cmd+s", "ctrl + s", "+s"] {
        assert!(parse_key(bad).is_err(), "{bad:?} was read as a key");
    }
}

struct Base;

impl Widget for Base {
    fn keys(&self) -> Vec<(&'static str, Binding)> {
        vec![("f2", binding(Save)), ("f3", binding(Close))]
    }
}

struct Derived {
    base: Base,
}

impl Widget for Derived {
    fn keys(&self) -> Vec<(&'static str, Binding)> {
        vec![("F3", binding(Save)), ("f4", binding(Close))]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.base)
    }
}

/// Each key's command, by its debug name.
fn names(table: &KeyTable) -> BTreeMap<String, String> {
    table
        .iter()
        .map(|(key, binding)| (key.clone(), format!("{binding:?}")))
        .collect()
}

#[test]
fn tables_merge_down_the_base_and_the_derived_one_wins() {
    let derived = key_table(&Derived { base: Base }).unwrap();
    assert_eq!(
        names(&derived),
        BTreeMap::from([
            ("f2".to_string(), "Save".to_string()),
            ("f3".to_string(), "Save".to_string()),
            ("f4".to_string(), "Close".to_string()),
        ])
    );
    assert_eq!(
        names(&key_table(&Base).unwrap()),
        BTreeMap::from([
            ("f2".to_string(), "Save".to_string()),
            ("f3".to_string(), "Close".to_string()),
        ])
    );
}

#[test]
fn a_table_that_cannot_mean_anything_is_refused() {
    let refused = |table: Makers| -> KeyTableError {
        match key_table(&Table(table)) {
            Err(error) => error,
            Ok(_) => panic!("accepted"),
        }
    };
    assert!(
        refused(vec![("cmd+s", || binding(Save))])
            .0
            .contains("not a key")
    );
    assert!(
        refused(vec![
            ("ctrl+s", || binding(Save)),
            ("Ctrl+S", || binding(Close))
        ])
        .0
        .contains("twice")
    );
}

/// Python refuses it when the class is made; Rust when the widget is.
#[test]
#[should_panic(expected = "not a key")]
fn a_widget_with_a_broken_table_is_refused_when_it_is_inserted() {
    let mut tree = Tree::new();
    tree.insert(Table(vec![("cmd+s", || binding(Save))]), Frame::default());
}

// -- a key reaching a table --------------------------------------------------

#[test]
fn a_bound_key_runs_its_command_before_on_key() {
    let (mut tree, root, editor) = tree_of(Recorder::new(), Recorder::editor());
    assert!(awaited(tree.dispatch_key(root, &ctrl("s"))));
    assert_eq!(recorder(&tree, editor).ran, ["Save"]);
    assert!(recorder(&tree, editor).keys_seen.is_empty());
}

/// The table is the container's; the state the command acts on is the
/// focused widget's, and it is asked first -- Turbo Vision's `evCommand`.
#[test]
fn a_command_starts_at_the_focus_whoever_bound_the_key() {
    let (mut tree, frame, child) =
        tree_of(Table(vec![("ctrl+s", || binding(Save))]), Recorder::new());
    awaited(tree.dispatch_key(frame, &ctrl("s")));
    assert_eq!(recorder(&tree, child).ran, ["Save"]);
}

#[test]
fn a_disabled_command_leaves_its_key_to_on_key_and_further_out() {
    let (mut tree, root, editor) = tree_of(Recorder::new(), Recorder::editor());
    tree.get_mut::<Recorder>(editor).unwrap().allow = false;
    assert!(!tree.command_enabled(&Save));
    // The root handles Save too, and is not asked: the veto is final.
    assert!(!awaited(tree.dispatch_key(root, &ctrl("s"))));
    assert!(recorder(&tree, editor).ran.is_empty());
    assert_eq!(recorder(&tree, editor).keys_seen, ["ctrl+s"]);
}

/// An editor that takes Ctrl+S itself before its table runs Save:
/// Python's overridden `_run_key`.
struct Intercepting {
    taken: Vec<String>,
    inner: Recorder,
}

impl Widget for Intercepting {
    fn keys(&self) -> Vec<(&'static str, Binding)> {
        self.inner.keys()
    }

    fn handles(&self) -> Vec<EventType> {
        self.inner.handles()
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        self.inner.on_custom_event(id, tree, event)
    }

    fn intercept_key<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        if event.name() == "ctrl+s" {
            self.taken.push(event.name());
            return handled(true);
        }
        handled(false)
    }
}

#[test]
fn an_intercepted_key_never_reaches_the_table() {
    let editor = Intercepting {
        taken: Vec::new(),
        inner: Recorder::editor(),
    };
    let (mut tree, root, editor) = tree_of(Recorder::new(), editor);
    assert!(awaited(tree.dispatch_key(root, &ctrl("s"))));
    let intercepting = tree.get::<Intercepting>(editor).unwrap();
    assert_eq!(intercepting.taken, ["ctrl+s"]);
    assert!(intercepting.inner.ran.is_empty());
    // A key it declines goes on to the table.
    assert!(awaited(tree.dispatch_key(root, &key("f4"))));
    assert_eq!(
        tree.get::<Intercepting>(editor).unwrap().inner.ran,
        ["Close"]
    );
}

#[test]
fn a_command_nobody_handles_is_disabled() {
    let (mut tree, frame, _child) = tree_of(
        Table(vec![("f5", || binding(Jump::default()))]),
        Recorder::new(),
    );
    assert!(!tree.command_enabled(&Jump::default()));
    assert!(!awaited(tree.dispatch_key(frame, &key("f5"))));
}

/// A no from the widget nearest the focus is not overruled by a handler
/// further out that would have said yes.
#[test]
fn the_nearest_handler_decides_and_its_veto_is_final() {
    let (mut tree, outer, inner) = tree_of(Recorder::editor(), Recorder::new());
    tree.get_mut::<Recorder>(inner).unwrap().allow = false;
    assert!(!tree.command_enabled(&Save));
    awaited(tree.dispatch_key(outer, &ctrl("s")));
    assert!(recorder(&tree, inner).ran.is_empty());
    assert!(recorder(&tree, outer).ran.is_empty());
}

/// Python's `Frame` with `on_jump`.
struct Jumper {
    seen: Vec<i32>,
}

impl Widget for Jumper {
    fn keys(&self) -> Vec<(&'static str, Binding)> {
        vec![
            ("f5", binding(Jump { to: 5 })),
            ("f6", binding(Jump::default())),
        ]
    }

    fn handles(&self) -> Vec<EventType> {
        vec![EventType::of::<Jump>()]
    }

    fn on_custom_event<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        match event.downcast_ref::<Jump>() {
            Some(jump) => {
                self.seen.push(jump.to);
                handled(true)
            }
            None => handled(false),
        }
    }
}

#[test]
fn a_binding_carries_its_field() {
    let (mut tree, frame, _child) = tree_of(Jumper { seen: Vec::new() }, Recorder::new());
    awaited(tree.dispatch_key(frame, &key("f5")));
    awaited(tree.dispatch_key(frame, &key("f6")));
    assert_eq!(tree.get::<Jumper>(frame).unwrap().seen, [5, 0]);
}

/// An instance handler counts as handling, as an assigned `on_*` does in
/// Python.
#[test]
fn an_instance_handler_handles_its_command() {
    let (mut tree, frame, child) = tree_of(
        Table(vec![("f5", || binding(Jump::default()))]),
        Table(Vec::new()),
    );
    let seen = Rc::new(RefCell::new(0));
    let count = seen.clone();
    tree.set_handler::<Jump, _>(child, move |_, _| {
        *count.borrow_mut() += 1;
        handled(true)
    });
    assert!(tree.command_enabled(&Jump::default()));
    assert!(awaited(tree.dispatch_key(frame, &key("f5"))));
    assert_eq!(*seen.borrow(), 1);
}

// -- the application's table -------------------------------------------------

/// Python's `App`: `{"ctrl+q": Close, "f9": Save}`, and an `on_close`.
#[derive(Default)]
struct App {
    closed: usize,
}

impl Hooks for App {
    fn keys() -> Vec<(&'static str, Binding)> {
        vec![("ctrl+q", binding(Close)), ("f9", binding(Save))]
    }

    fn handles() -> Vec<EventType> {
        vec![EventType::of::<Close>()]
    }

    async fn on_custom_event(
        &mut self,
        _context: &mut AppContext,
        event: &dyn CustomEvent,
    ) -> bool {
        if event.downcast_ref::<Close>().is_some() {
            self.closed += 1;
            return true;
        }
        false
    }
}

fn app_on(root: impl Widget) -> (Application<App>, WidgetId) {
    let mut app = Application::new(App::default()).with_terminal(FakeTerminal::new(80, 24));
    let root = app.context.tree.insert(root, Frame::default());
    app.set_root(Some(root));
    (app, root)
}

/// Bound by the application, asked of the focus first: the editor handles
/// Close, so it is the editor's, and the application never sees it.  Its
/// `on_key` did not see the key either, because the table ran first.
#[test]
fn the_application_table_runs_before_the_tree() {
    let (mut app, root) = app_on(Recorder::editor());
    app.context.tree.geometry(root).can_focus.set(true);
    run_app(
        &mut app,
        vec![
            Action::call(move |context| {
                context.tree.focus(root);
            }),
            ctrl("q").into(),
        ],
    )
    .unwrap();
    assert_eq!(recorder(&app.context.tree, root).ran, ["Close"]);
    assert_eq!(app.hooks.closed, 0);
    assert!(recorder(&app.context.tree, root).keys_seen.is_empty());
}

#[test]
fn a_command_only_the_application_handles_reaches_it() {
    let (mut app, _root) = app_on(Table(Vec::new()));
    run_app(&mut app, vec![ctrl("q").into()]).unwrap();
    assert_eq!(app.hooks.closed, 1);
}

#[test]
fn the_application_table_stands_aside_for_a_modal() {
    let (mut app, _root) = app_on(Table(Vec::new()));
    let dialog = app.context.tree.insert(Recorder::new(), Frame::default());
    let geometry = app.context.tree.geometry(dialog);
    geometry.modal.set(true);
    geometry.can_focus.set(true);
    run_app(
        &mut app,
        vec![
            Action::call(move |context| {
                context.tree.overlay(dialog);
            }),
            ctrl("q").into(),
        ],
    )
    .unwrap();
    assert_eq!(app.hooks.closed, 0);
    assert_eq!(recorder(&app.context.tree, dialog).keys_seen, ["ctrl+q"]);
}

#[test]
fn run_command_is_what_a_key_bar_button_calls() {
    let (mut tree, _root, editor) = tree_of(Recorder::new(), Recorder::editor());
    assert!(awaited(tree.run_command(&binding(Close))));
    assert_eq!(recorder(&tree, editor).ran, ["Close"]);
}

// -- what a key bar reads ----------------------------------------------------

#[test]
fn a_layer_key_is_spelled_the_way_a_table_is_keyed() {
    assert_eq!(layer_key(Vec::<&str>::new(), "f6"), "f6");
    assert_eq!(layer_key(["shift", "ctrl"], "f6"), "ctrl+shift+f6");
    assert_eq!(layer_key(["alt"], "B"), "alt+b");
}

/// Nearest first, each table in its own order, the application's last: the
/// order a key bar shows a row of letters in.
#[test]
fn bindings_are_ordered_nearest_first_in_declaration_order() {
    let mut app = Application::new(App::default()).with_terminal(FakeTerminal::new(80, 24));
    let tree = &mut app.context.tree;
    let root = tree.insert(
        Table(vec![
            ("f4", || binding(Save)),
            ("alt+b", || binding(Close)),
            ("f2", || binding(Close)),
        ]),
        Frame::default(),
    );
    let editor = tree.insert_child(root, Recorder::editor(), Frame::default());
    tree.set_root(Some(root));
    tree.geometry(editor).can_focus.set(true);
    tree.focus(editor);
    // The editor's ctrl+s and f4, the frame's alt+b and f2 (its f4 is the
    // editor's), then the application's ctrl+q and f9.
    let keys: Vec<String> = tree.bindings().into_keys().collect();
    assert_eq!(keys, ["ctrl+s", "f4", "alt+b", "f2", "ctrl+q", "f9"]);
}

/// f4 is the editor's Close, not the frame's Save: the nearer table wins.
#[test]
fn bindings_are_the_nearest_tables_with_the_applications_on_top() {
    let mut app = Application::new(App::default()).with_terminal(FakeTerminal::new(80, 24));
    let tree = &mut app.context.tree;
    let root = tree.insert(
        Table(vec![("f2", || binding(Close)), ("f4", || binding(Save))]),
        Frame::default(),
    );
    let editor = tree.insert_child(root, Recorder::editor(), Frame::default());
    tree.set_root(Some(root));
    tree.geometry(editor).can_focus.set(true);
    tree.focus(editor);
    assert_eq!(
        names(&tree.bindings()),
        BTreeMap::from([
            ("f2".to_string(), "Close".to_string()),
            ("f4".to_string(), "Close".to_string()),
            ("ctrl+s".to_string(), "Save".to_string()),
            ("ctrl+q".to_string(), "Close".to_string()),
            ("f9".to_string(), "Save".to_string()),
        ])
    );
}

#[test]
fn bindings_leave_out_the_application_table_under_a_modal() {
    let (mut app, _root) = app_on(Table(Vec::new()));
    let tree = &mut app.context.tree;
    let dialog = tree.insert(Recorder::editor(), Frame::default());
    tree.geometry(dialog).modal.set(true);
    tree.overlay(dialog);
    let keys: Vec<String> = tree.bindings().into_keys().collect();
    assert_eq!(keys, ["ctrl+s", "f4"]);
}

/// Python's `Toggle`: its veto reads a reactive.
struct Toggle {
    allowed: Reactive<bool>,
}

impl Widget for Toggle {
    fn handles(&self) -> Vec<EventType> {
        vec![EventType::of::<Save>()]
    }

    fn enables(&self, _id: WidgetId, _tree: &Tree, _command: &dyn Command) -> bool {
        self.allowed.get()
    }
}

/// Python's probe is a `@computed` on a widget, reaching the application
/// through `self.application`.  A Rust widget's computed cannot hold the
/// tree, so the probe here holds it shared -- the dependency it learns is
/// the same one.
#[test]
fn enablement_is_reactive_through_what_enables_reads() {
    let allowed = Reactive::new(true);
    let (tree, _root, _toggle) = tree_of(Table(Vec::new()), Toggle { allowed });
    let tree = Rc::new(RefCell::new(tree));
    let shared = tree.clone();
    let can_save = Computed::new(move || shared.borrow().command_enabled(&Save));
    assert!(can_save.get());
    allowed.set(false);
    assert!(!can_save.get());
}

/// The command a binding holds is a value of its own type.
#[test]
fn a_binding_is_its_command() {
    let bound = binding(Jump { to: 3 });
    assert_eq!(
        (&*bound as &dyn Any).downcast_ref::<Jump>(),
        Some(&Jump { to: 3 })
    );
    assert_eq!(bound.title(), "Jump");
}

/// A toggle: on or off as its cell says, while its `allow` lets it run.
struct Checker {
    on: Reactive<bool>,
    allow: Reactive<bool>,
}

impl Widget for Checker {
    fn handles(&self) -> Vec<EventType> {
        vec![EventType::of::<Save>(), EventType::of::<Close>()]
    }

    fn enables(&self, _id: WidgetId, _tree: &Tree, _command: &dyn Command) -> bool {
        self.allow.get()
    }

    fn checks(&self, _id: WidgetId, _tree: &Tree, command: &dyn Command) -> Option<bool> {
        (command as &dyn Any).is::<Save>().then(|| self.on.get())
    }
}

#[test]
fn whether_a_command_is_on_is_asked_of_the_widget_that_would_run_it() {
    let (on, allow) = (Reactive::new(true), Reactive::new(true));
    let (tree, _root, _toggle) = tree_of(Table(Vec::new()), Checker { on, allow });
    assert_eq!(tree.command_checked(&Save), Some(true));
    on.set(false);
    assert_eq!(tree.command_checked(&Save), Some(false));
    // Handled, but toggles nothing.
    assert_eq!(tree.command_checked(&Close), None);
    // Handled by nobody: disabled.
    assert_eq!(tree.command_checked(&Jump { to: 1 }), None);
    // Disabled is neither on nor off.
    allow.set(false);
    assert_eq!(tree.command_checked(&Save), None);
}

// -- chords ------------------------------------------------------------------

#[test]
fn a_chord_is_spelled_and_labelled_key_by_key() {
    assert_eq!(parse_key("Ctrl+K  B").unwrap(), "ctrl+k b");
    assert_eq!(navkit::commands::key_label("ctrl+k b"), "Ctrl-K B");
    let table = key_table(&Recorder::wordstar()).unwrap();
    assert!(navkit::commands::same_command(
        &*table["ctrl+k ctrl+s"],
        &Save
    ));
}

#[test]
fn a_key_bound_alone_and_as_a_chord_start_is_refused() {
    let refused = |table: Makers| match key_table(&Table(table)) {
        Err(error) => error.0,
        Ok(_) => panic!("accepted"),
    };
    assert!(
        refused(vec![
            ("ctrl+k", || binding(Save)),
            ("ctrl+k b", || binding(Close))
        ])
        .contains("both alone")
    );
    // Whichever comes first.
    assert!(
        refused(vec![
            ("ctrl+k b", || binding(Close)),
            ("ctrl+k", || binding(Save))
        ])
        .contains("both alone")
    );
}

/// The focused root, and what its tree's chord was after each probe.
fn chorded(root: Recorder, keys: Vec<KeyEvent>) -> (Application<App>, WidgetId, Vec<String>) {
    let (mut app, root) = app_on(root);
    app.context.tree.geometry(root).can_focus.set(true);
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut actions = vec![Action::call(move |context| {
        context.tree.focus(root);
    })];
    for key in keys {
        actions.push(key.into());
        let seen = seen.clone();
        actions.push(Action::call(move |context| {
            seen.lock().unwrap().push(context.tree.chord());
        }));
    }
    run_app(&mut app, actions).unwrap();
    let seen = seen.lock().unwrap().clone();
    (app, root, seen)
}

#[test]
fn a_chord_runs_its_command_and_neither_key_reaches_on_key() {
    let (app, root, seen) = chorded(
        Recorder::wordstar(),
        vec![ctrl("k"), key("s"), ctrl("k"), ctrl("s")],
    );
    assert_eq!(seen, ["ctrl+k", "", "ctrl+k", ""]);
    assert_eq!(recorder(&app.context.tree, root).ran, ["Save", "Save"]);
    assert!(recorder(&app.context.tree, root).keys_seen.is_empty());
}

#[test]
fn a_key_completing_nothing_is_swallowed_with_the_chord() {
    let (app, root, seen) = chorded(Recorder::wordstar(), vec![ctrl("k"), key("q"), key("a")]);
    assert!(recorder(&app.context.tree, root).ran.is_empty());
    assert_eq!(recorder(&app.context.tree, root).keys_seen, ["a"]);
    assert_eq!(seen.last().unwrap(), "");
}

#[test]
fn a_chord_prefix_off_the_focus_path_is_an_ordinary_key() {
    let (mut app, root) = app_on(Recorder::new());
    // Bound, but not where the keyboard is.
    app.context
        .tree
        .insert_child(root, Recorder::wordstar(), Frame::default());
    app.context.tree.geometry(root).can_focus.set(true);
    run_app(
        &mut app,
        vec![
            Action::call(move |context| {
                context.tree.focus(root);
            }),
            ctrl("k").into(),
        ],
    )
    .unwrap();
    assert_eq!(recorder(&app.context.tree, root).keys_seen, ["ctrl+k"]);
    assert_eq!(app.context.tree.chord(), "");
}

// Beyond Python's: mutations showed these uncaught.

/// An application binding a chord of its own: `{"ctrl+k x": Close}`.
#[derive(Default)]
struct ChordApp {
    closed: usize,
}

impl Hooks for ChordApp {
    fn keys() -> Vec<(&'static str, Binding)> {
        vec![("ctrl+k x", binding(Close))]
    }

    fn handles() -> Vec<EventType> {
        vec![EventType::of::<Close>()]
    }

    async fn on_custom_event(
        &mut self,
        _context: &mut AppContext,
        event: &dyn CustomEvent,
    ) -> bool {
        if event.downcast_ref::<Close>().is_some() {
            self.closed += 1;
            return true;
        }
        false
    }
}

/// The application's chord, with a modal `Recorder` open or not.
fn application_chord(under_modal: bool) -> (Application<ChordApp>, WidgetId) {
    let mut app = Application::new(ChordApp::default()).with_terminal(FakeTerminal::new(80, 24));
    let root = app.context.tree.insert(Table(Vec::new()), Frame::default());
    app.set_root(Some(root));
    let dialog = app.context.tree.insert(Recorder::new(), Frame::default());
    let geometry = app.context.tree.geometry(dialog);
    geometry.modal.set(true);
    geometry.can_focus.set(true);
    let mut actions = Vec::new();
    if under_modal {
        actions.push(Action::call(move |context| {
            context.tree.overlay(dialog);
        }));
    }
    actions.extend([ctrl("k").into(), key("x").into()]);
    run_app(&mut app, actions).unwrap();
    (app, dialog)
}

#[test]
fn the_applications_chords_stand_aside_for_a_modal() {
    let (app, _) = application_chord(false);
    assert_eq!(app.hooks.closed, 1);
    let (app, dialog) = application_chord(true);
    assert_eq!(app.hooks.closed, 0);
    assert_eq!(
        recorder(&app.context.tree, dialog).keys_seen,
        ["ctrl+k", "x"]
    );
}

#[test]
fn with_nothing_focused_the_roots_chords_still_count() {
    let (mut app, root) = app_on(Recorder::wordstar());
    run_app(&mut app, vec![ctrl("k").into(), key("s").into()]).unwrap();
    assert_eq!(recorder(&app.context.tree, root).ran, ["Save"]);
}

#[test]
fn a_key_with_no_name_leaves_a_chord_waiting() {
    let (app, root, seen) = chorded(
        Recorder::wordstar(),
        vec![ctrl("k"), KeyEvent::new(""), key("s")],
    );
    assert_eq!(seen, ["ctrl+k", "ctrl+k", ""]);
    assert_eq!(recorder(&app.context.tree, root).ran, ["Save"]);
}

#[test]
fn a_chords_label_is_each_keys_label() {
    assert_eq!(
        navkit::commands::key_label("ctrl+k ctrl+pageup"),
        "Ctrl-K Ctrl-PgUp"
    );
}
