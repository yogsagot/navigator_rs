//! The stylesheet language and its lookup engine.
//!
//! The parsing tests pin the grammar; the resolution tests pin the channels a
//! widget's style can come from and the order they sit in.  Where a test
//! exists because a design decision could plausibly have gone the other way,
//! it says so.
//!
//! Python's `test_a_state_on_a_plain_attribute_matches_but_does_not_restyle`
//! pinned a sharp edge Rust does not have: a state is a registered reactive
//! value, so it is replaced by a test that an unregistered name never
//! matches.

use navkit::glyphs::BOX_CHARSET_NAMES;
use navkit::reactive::Reactive;
use navkit::style::{Color, DEFAULT_STYLE, Style};
use navkit::stylesheet::{
    Declarations, PartRequest, PropertySpec, Source, StyleProperty, Stylesheet, Value,
    check_declarations, declared_property, load, parse, parse_source, parts_of, read,
    register_property,
};
use navkit::testing::{Action, FakeTerminal, NoHooks, RecordingWidget, run_app};
use navkit::widget::BORDER;
use navkit::widget::Geometry;
use navkit::{Application, Frame, Tree, Widget, WidgetId};

/// Matched by name, so the type has to be called this.  [`panel`] registers
/// an `active` state for it, which is what makes `Panel:active` both match
/// and restyle.
struct Panel;

impl Widget for Panel {
    /// Declared because `part_style` refuses a part its widget does not paint.
    fn parts(&self) -> &'static [&'static str] {
        &["row", "title"]
    }
}

/// Stands in for a subclass of `Panel`.
struct Special;

impl Widget for Special {
    fn type_names(&self) -> Vec<&'static str> {
        vec!["Special", "Panel"]
    }
}

struct Label;

impl Widget for Label {}

struct Manager;

impl Widget for Manager {}

/// Parse `text`, which must be valid.  `border`, the widget property these
/// tests use, is navkit's own and needs no registering.
fn sheet(text: &str) -> Stylesheet {
    parse(text).unwrap_or_else(|error| panic!("{error}"))
}

fn color(index: u8) -> Value {
    Value::Color(Some(Color::Indexed(index)))
}

/// A style with only the colours set, by palette index.
fn colors(fg: Option<u8>, bg: Option<u8>) -> Style {
    Style {
        fg: fg.map(Color::Indexed),
        bg: bg.map(Color::Indexed),
        ..DEFAULT_STYLE
    }
}

/// A `Panel` in `tree`, with its `active` state registered.
fn panel(tree: &mut Tree) -> (WidgetId, Reactive<bool>) {
    let active = Reactive::new(false);
    let id = tree.insert_with(Frame::default(), |geometry| {
        geometry.add_state("active", active);
        Panel
    });
    (id, active)
}

fn panel_under(tree: &mut Tree, parent: WidgetId) -> WidgetId {
    let (id, _) = panel(tree);
    tree.add(parent, id);
    id
}

/// An empty tree resolving against `text`.
fn tree_with(text: &str) -> Tree {
    let tree = Tree::new();
    tree.set_stylesheet(sheet(text));
    tree
}

fn declarations_of(sheet: &Stylesheet, geometry: Geometry) -> Declarations {
    sheet.declarations_for(&geometry, &PartRequest::widget())
}

// -- parsing ------------------------------------------------------------------

#[test]
fn a_rule_is_selector_and_declarations() {
    let sheet = sheet("Panel { fg: white; bg: blue }");
    assert_eq!(sheet.rules.len(), 1);
    assert_eq!(
        sheet.rules[0].declarations,
        Declarations::from([("fg", color(15)), ("bg", color(4))])
    );
}

#[test]
fn every_colour_form_lands_on_the_existing_color_type() {
    let sheet = sheet(
        "A { fg: light_cyan } B { fg: 33 } C { fg: #0088ff } \
         D { fg: rgb(0, 136, 255) } E { fg: default } F { bold: true }",
    );
    let found: Vec<Declarations> = sheet
        .rules
        .into_iter()
        .map(|rule| rule.declarations)
        .collect();
    let rgb = Value::Color(Some(Color::Rgb(0, 136, 255)));
    assert_eq!(
        found,
        [
            Declarations::from([("fg", color(14))]),
            Declarations::from([("fg", color(33))]),
            Declarations::from([("fg", rgb.clone())]),
            Declarations::from([("fg", rgb)]),
            Declarations::from([("fg", Value::Color(None))]),
            Declarations::from([("bold", Value::Flag(true))]),
        ]
    );
}

#[test]
fn comments_do_not_disturb_line_numbers() {
    let sheet = sheet("/* a\n   comment */\nPanel { fg: white }");
    assert_eq!(sheet.rules[0].line, 3);
}

#[test]
fn a_comment_may_hold_any_text() {
    let sheet = sheet("/* ünïcödé — ✓ */ Panel { fg: white }");
    assert_eq!(sheet.rules.len(), 1);
}

#[test]
fn a_group_shares_its_declarations() {
    let sheet = sheet("MenuBar, KeyBar { bg: cyan }");
    assert_eq!(sheet.rules.len(), 2);
    assert!(
        sheet
            .rules
            .iter()
            .all(|rule| rule.declarations == Declarations::from([("bg", color(6))]))
    );
}

#[test]
fn bad_input_fails_with_a_line() {
    let cases = [
        ("P { bordr: red }", "unknown property"),
        // The value half of a declaration, checked against what the widget
        // declaring the key said it accepts -- see `BORDER`.
        ("P { border: dubble }", "not a valid border"),
        ("P { border: true }", "expected a keyword"),
        ("P { border: 2 }", "expected a keyword"),
        ("P { fg: mauve }", "cannot read value"),
        ("P { fg red }", "not a declaration"),
        ("P { fg: 300 }", "above 255"),
        ("P { fg: $nope }", "undefined variable"),
        (
            "$a: $b; $b: $a; P { fg: red }",
            "defined in terms of itself",
        ),
        ("P > { fg: red }", "ends with '>'"),
        ("A::row B { fg: red }", "only appear on the last compound"),
        // Braces are found before selectors are, so a stray one lands in the
        // selector rather than in a check of its own -- it still has to fail.
        ("} P { fg: red }", "cannot read selector"),
        ("P { { }", "cannot read selector"),
        ("P { fg: red", "stray text"),
        ("P { fg: red } stray", "stray text"),
        ("P { fg: rgb(0, 0, 300) }", "channel above 255"),
        (", P { fg: red }", "empty selector in a group"),
        ("P::a::b { fg: red }", "more than one part"),
        ("P-x { fg: red }", "cannot read selector"),
    ];
    for (source, expected) in cases {
        let error = parse_source(source, "scheme.nss", 0).expect_err(source);
        let text = error.to_string();
        assert!(text.contains(expected), "{source}: {text}");
        assert!(text.starts_with("scheme.nss:"), "{source}: {text}");
    }
}

#[test]
fn a_big_sheet_parses_in_linear_time() {
    // A sheet that is mostly declarations must not cost quadratic time.  The
    // palette themes are exactly that shape -- hundreds of variables and no
    // rules at all.  Timed rather than counted because there is nothing to
    // count, and with a wide margin: this takes about 50ms unoptimised, and
    // counting every definition's line from the top made it 400ms and
    // growing with the square of the size.
    let mut sheet: String = (0..4000).map(|i| format!("$name-{i}: red;\n")).collect();
    sheet.push_str("P { fg: $name-0 }");
    assert!(sheet.len() > 50_000);
    let start = std::time::Instant::now();
    let parsed = parse(&sheet).unwrap();
    let elapsed = start.elapsed();

    assert_eq!(parsed.rules.len(), 1);
    assert_eq!(parsed.variables.len(), 4000);
    assert!(
        elapsed.as_secs_f64() < 1.0,
        "parsing {} bytes took {elapsed:?}",
        sheet.len()
    );
}

#[test]
fn default_is_only_meaningful_on_a_colour() {
    // A flag turns off with `false`; allowing `default` would put nothing
    // into a field that has to be on or off.
    let error = parse("P { dim: default }").expect_err("refused");
    assert!(
        error.to_string().contains("only meaningful on fg and bg"),
        "{error}"
    );
}

#[test]
fn a_value_has_to_suit_its_field() {
    // Stricter than Python, which stored `True` as a colour or `1` as a flag
    // and left sgr() to make what it could of them: a Style field here is
    // typed, so a mismatch is refused with the line it is on.
    for source in ["P { fg: true }", "P { bold: red }", "P { bold: 1 }"] {
        let error = parse(source).expect_err(source);
        assert!(
            error.to_string().contains("cannot read value"),
            "{source}: {error}"
        );
    }
}

#[test]
fn a_widget_property_takes_a_keyword_a_number_or_a_flag() {
    // Registered bare, so nothing narrows what the parser produced -- the
    // three forms a widget property's value can take.
    register_property(&["any-form"]);
    let sheet = sheet("P { any-form: double } Q { any-form: 2 } R { any-form: false }");
    let found: Vec<Option<Value>> = sheet
        .rules
        .iter()
        .map(|rule| rule.declarations.get("any-form").cloned())
        .collect();
    assert_eq!(
        found,
        [
            Some(Value::Keyword("double".to_string())),
            Some(Value::Number(2)),
            Some(Value::Flag(false)),
        ]
    );
}

// -- specificity --------------------------------------------------------------

#[test]
fn specificity_columns_do_not_add() {
    let sheet = sheet("#a { fg: red } .b.c.d.e.f { fg: blue }");
    let (by_name, by_classes) = (&sheet.rules[0], &sheet.rules[1]);
    assert!(by_name.selector.specificity() > by_classes.selector.specificity());
}

#[test]
fn a_part_counts_as_a_type() {
    let sheet = sheet("Panel:active::row.selected { fg: red }");
    assert_eq!(sheet.rules[0].selector.specificity(), (0, 2, 2));
}

#[test]
fn the_cascade_is_per_property_not_per_rule() {
    // The name rule wins overall, yet fg still comes from the state rule
    // because the winner never mentioned fg.  A per-rule cascade would drop
    // it.
    let sheet = sheet("Panel { fg: cyan; bg: blue } Panel:active { fg: white } #p { bg: red }");
    let mut tree = Tree::new();
    let (id, active) = panel(&mut tree);
    tree.geometry(id).name.set("p".to_string());
    active.set(true);
    assert_eq!(
        declarations_of(&sheet, tree.geometry(id)),
        Declarations::from([("fg", color(15)), ("bg", color(1))])
    );
}

#[test]
fn a_later_rule_wins_an_equal_specificity_tie() {
    let sheet = sheet("Panel { fg: red } Panel { fg: blue }");
    let mut tree = Tree::new();
    let (id, _) = panel(&mut tree);
    assert_eq!(
        declarations_of(&sheet, tree.geometry(id)),
        Declarations::from([("fg", color(4))])
    );
}

// -- selectors ----------------------------------------------------------------

#[test]
fn a_type_selector_matches_subclasses() {
    let mut tree = Tree::new();
    let special = tree.insert(Special, Frame::default());
    assert_eq!(
        declarations_of(&sheet("Panel { fg: red }"), tree.geometry(special)),
        Declarations::from([("fg", color(1))])
    );
}

#[test]
fn every_widget_is_a_widget() {
    let mut tree = Tree::new();
    let label = tree.insert(Label, Frame::default());
    assert_eq!(
        declarations_of(&sheet("Widget { fg: red }"), tree.geometry(label)),
        Declarations::from([("fg", color(1))])
    );
}

#[test]
fn a_child_combinator_does_not_match_a_grandchild() {
    let sheet = sheet("Manager > Panel { fg: red }");
    let mut tree = Tree::new();
    let root = tree.insert(Manager, Frame::default());
    let child = panel_under(&mut tree, root);
    let middle = panel_under(&mut tree, root);
    let grandchild = panel_under(&mut tree, middle);
    assert_eq!(
        declarations_of(&sheet, tree.geometry(child)),
        Declarations::from([("fg", color(1))])
    );
    assert_eq!(
        declarations_of(&sheet, tree.geometry(grandchild)),
        Declarations::new()
    );
}

#[test]
fn a_descendant_combinator_does_match_a_grandchild() {
    let sheet = sheet("Manager Panel { fg: red }");
    let mut tree = Tree::new();
    let root = tree.insert(Manager, Frame::default());
    let middle = panel_under(&mut tree, root);
    let grandchild = panel_under(&mut tree, middle);
    assert_eq!(
        declarations_of(&sheet, tree.geometry(grandchild)),
        Declarations::from([("fg", color(1))])
    );
}

#[test]
fn a_state_matches_while_it_is_on() {
    let sheet = sheet("Panel:active { fg: red }");
    let mut tree = Tree::new();
    let (id, active) = panel(&mut tree);
    assert_eq!(
        declarations_of(&sheet, tree.geometry(id)),
        Declarations::new()
    );
    active.set(true);
    assert_eq!(
        declarations_of(&sheet, tree.geometry(id)),
        Declarations::from([("fg", color(1))])
    );
}

#[test]
fn a_state_that_is_not_registered_never_matches() {
    let mut tree = tree_with("Label:busy { fg: red }");
    let label = tree.insert(Label, Frame::default());
    assert_eq!(tree.frame(label).style.fg, None);
}

#[test]
fn a_part_is_only_matched_when_it_is_asked_for() {
    let sheet = sheet("Panel { fg: cyan } Panel::row { fg: white }");
    let mut tree = Tree::new();
    let (id, _) = panel(&mut tree);
    let geometry = tree.geometry(id);
    assert_eq!(
        declarations_of(&sheet, geometry),
        Declarations::from([("fg", color(6))])
    );
    assert_eq!(
        sheet.declarations_for(&geometry, &PartRequest::part("row")),
        Declarations::from([("fg", color(15))])
    );
}

// -- variables ----------------------------------------------------------------

#[test]
fn a_variable_is_substituted() {
    let mut tree = Tree::new();
    let (id, _) = panel(&mut tree);
    let geometry = tree.geometry(id);
    assert_eq!(
        declarations_of(&sheet("$a: cyan; P { fg: $a }"), geometry),
        Declarations::new()
    );
    assert_eq!(
        declarations_of(&sheet("$a: cyan; Panel { fg: $a }"), geometry),
        Declarations::from([("fg", color(6))])
    );
}

#[test]
fn a_variable_may_name_another() {
    let mut tree = Tree::new();
    let (id, _) = panel(&mut tree);
    let sheet = sheet("$blue: blue; $surface: $blue; Panel { bg: $surface }");
    assert_eq!(
        declarations_of(&sheet, tree.geometry(id)),
        Declarations::from([("bg", color(4))])
    );
}

#[test]
fn a_later_sheet_redefines_a_variable_the_first_ones_rules_use() {
    // This is the whole theming mechanism: a theme redefines names rather
    // than forking every rule, and load order alone decides.
    let default = "$accent: cyan; Panel { fg: $accent }";
    let sheet = load(&[
        ("default.nss", default),
        ("dark.nss", "$accent: light_cyan;"),
    ])
    .unwrap();
    let mut tree = Tree::new();
    let (id, _) = panel(&mut tree);
    assert_eq!(
        declarations_of(&sheet, tree.geometry(id)),
        Declarations::from([("fg", color(14))])
    );
}

// -- resolution on a widget ---------------------------------------------------

#[test]
fn appearance_inherits_from_the_parent() {
    let mut tree = tree_with("Manager { fg: white; bg: blue }");
    let root = tree.insert(Manager, Frame::default());
    let label = tree.insert_child(root, Label, Frame::default());
    assert_eq!(tree.frame(label).style, colors(Some(15), Some(4)));
}

#[test]
fn a_widget_property_does_not_inherit() {
    // An inherited border would hand a frame to every child of a framed
    // widget, which is why the split sits at the Style boundary.
    let mut tree = tree_with("Panel { border: double }");
    let (root, _) = panel(&mut tree);
    let label = tree.insert_child(root, Label, Frame::default());
    assert_eq!(
        tree.geometry(root).style_property("border"),
        Some(Value::Keyword("double".to_string()))
    );
    // The declaration's default, not the parent's ...
    assert_eq!(tree.geometry(label).property(&BORDER), keyword("single"));
    // ... because nothing cascaded onto it at all.
    assert_eq!(tree.geometry(label).style_property("border"), None);
}

fn keyword(word: &str) -> Value {
    Value::Keyword(word.to_string())
}

#[test]
fn a_declared_property_reads_the_cascade_through_its_declaration() {
    let mut tree = tree_with("Panel { border: round }");
    let (root, _) = panel(&mut tree);
    assert_eq!(tree.geometry(root).property(&BORDER), keyword("round"));
    // No sheet: the declaration answers.
    let geometry = Geometry::new(Frame::default());
    assert_eq!(geometry.property(&BORDER), keyword("single"));
}

/// Python refuses `panel.border = "double"` at run time; a Rust property has
/// no setter at all, so what is left to pin is the route that remains.
#[test]
fn a_declared_property_is_authored_in_a_sheet_or_merged_style() {
    let geometry = Geometry::new(Frame::default());
    geometry.merge_style(&Declarations::parse("border: double").unwrap());
    assert_eq!(geometry.property(&BORDER), keyword("double"));
    // The same check a sheet gets.
    let error = Declarations::parse("border: dubble")
        .unwrap_err()
        .to_string();
    assert!(error.contains("not a valid border"), "{error}");
}

/// The default's own form is the type, which is what lets numbers and flags in.
#[test]
fn a_property_takes_the_type_of_its_default() {
    const MARGIN: StyleProperty = StyleProperty::number("margin", 0);
    const WRAP: StyleProperty = StyleProperty::flag("wrap", true);
    MARGIN.register();
    WRAP.register();

    let mut tree = tree_with("Panel { margin: 3; wrap: false }");
    let id = tree.insert(Panel, Frame::default());
    let geometry = tree.geometry(id);
    assert_eq!(
        (geometry.property(&MARGIN), geometry.property(&WRAP)),
        (Value::Number(3), Value::Flag(false))
    );
    for source in ["Gauge { margin: wide }", "Gauge { margin: true }"] {
        let error = parse(source).unwrap_err().to_string();
        assert!(error.contains("expected a number"), "{source}: {error}");
    }
}

/// A widget may want another default frame; it may not want another word.
#[test]
fn a_property_is_redeclared_by_default_but_not_by_vocabulary() {
    const FRAMED: StyleProperty = BORDER.with_default("double");
    FRAMED.register();
    let geometry = Geometry::new(Frame::default());
    assert_eq!(geometry.property(&FRAMED), keyword("double"));
    assert_eq!(geometry.property(&BORDER), keyword("single"));

    let odd = StyleProperty::keyword("border", "fancy", &["fancy", "plain"]);
    let error = odd.try_register().unwrap_err();
    assert!(error.contains("import order"), "{error}");
    // Refused, not half-applied: the kit's vocabulary still stands.
    assert_eq!(declared_property("border"), Some(BORDER.spec()));
    assert_eq!(BORDER.values, Some(&BOX_CHARSET_NAMES[..]));
}

/// The route for a property no declaration is held for -- a name, checked.
#[test]
fn the_bare_registration_declares_a_name_and_nothing_about_its_value() {
    register_property(&["gutter-hint"]);
    let four = sheet("P { gutter-hint: 4 }");
    assert_eq!(
        four.rules[0].declarations.get("gutter-hint"),
        Some(&Value::Number(4))
    );
    let wide = sheet("P { gutter-hint: wide }");
    assert_eq!(
        wide.rules[0].declarations.get("gutter-hint"),
        Some(&keyword("wide"))
    );
    assert_eq!(
        declared_property("gutter-hint"),
        Some(PropertySpec::default())
    );
    assert_eq!(declared_property("nothing-declares-this"), None);
}

#[test]
fn a_default_outside_its_own_vocabulary_is_refused() {
    // In a `const` this does not compile; called at run time it panics.
    let refused = std::panic::catch_unwind(|| {
        StyleProperty::keyword("border", "dotted", &["single", "double"])
    });
    let message = *refused.unwrap_err().downcast::<&str>().unwrap();
    assert!(message.contains("not one of the values"), "{message}");
}

#[test]
fn inline_declarations_are_partial_and_beat_every_rule() {
    let mut tree = tree_with("Panel { fg: cyan; bg: blue }");
    let (root, _) = panel(&mut tree);
    let geometry = tree.geometry(root);
    geometry
        .inline_style
        .set(Declarations::parse("bg: red").unwrap());
    assert_eq!(geometry.style.get(), colors(Some(6), Some(1))); // fg survives from the rule
}

#[test]
fn an_inline_declaration_does_not_block_inheritance() {
    let mut tree = tree_with("Manager { fg: white; bg: blue }");
    let root = tree.insert(Manager, Frame::default());
    let label = tree.insert_child(root, Label, Frame::default());
    tree.geometry(label)
        .inline_style
        .set(Declarations::parse("bg: red").unwrap());
    // Only bg stops descending; a whole-Style inline would have cut the chain.
    assert_eq!(tree.frame(label).style, colors(Some(15), Some(1)));
}

#[test]
fn merge_style_keeps_what_was_already_authored() {
    let geometry = Geometry::new(Frame::default());
    geometry
        .inline_style
        .set(Declarations::parse("bg: blue").unwrap());
    geometry.merge_style(&Declarations::parse("fg: white").unwrap());
    assert_eq!(geometry.style.get(), colors(Some(15), Some(4)));
}

#[test]
fn a_widget_outside_a_tree_still_resolves() {
    let geometry = Geometry::new(Frame::default());
    assert!(geometry.effective_stylesheet.get().rules.is_empty());
    geometry
        .inline_style
        .set(Declarations::parse("fg: red").unwrap());
    assert_eq!(geometry.style.get(), colors(Some(1), None));
}

// -- parts --------------------------------------------------------------------

#[test]
fn a_part_inherits_from_its_owner() {
    let mut tree = tree_with("Panel { fg: cyan; bg: blue } Panel::row { fg: white }");
    let (root, _) = panel(&mut tree);
    assert_eq!(
        tree.geometry(root).part_style("row", &[], &[]),
        colors(Some(15), Some(4))
    );
}

#[test]
fn a_part_takes_its_state_from_the_widget() {
    let mut tree =
        tree_with("Panel::row { fg: white } Panel::row:selected { fg: black; bg: cyan }");
    let (root, _) = panel(&mut tree);
    let geometry = tree.geometry(root);
    assert_eq!(
        geometry.part_style("row", &[], &[("selected", false)]),
        colors(Some(15), None)
    );
    assert_eq!(
        geometry.part_style("row", &[], &[("selected", true)]),
        colors(Some(0), Some(6))
    );
}

#[test]
fn a_part_takes_its_classes_from_the_widget() {
    let mut tree = tree_with("Panel::row.directory { bold: true }");
    let (root, _) = panel(&mut tree);
    let geometry = tree.geometry(root);
    assert!(!geometry.part_style("row", &[], &[]).bold);
    assert!(geometry.part_style("row", &["directory"], &[]).bold);
}

#[test]
fn a_part_state_composes_with_the_owners_state() {
    let mut tree = tree_with("Panel:active::row:selected { fg: red }");
    let (root, active) = panel(&mut tree);
    let geometry = tree.geometry(root);
    geometry.part_style("row", &[], &[("selected", true)]);
    active.set(true);
    assert_eq!(
        geometry.part_style("row", &[], &[("selected", true)]),
        colors(Some(1), None)
    );
}

// -- reactivity ---------------------------------------------------------------

#[test]
fn changing_a_class_restyles_the_widget() {
    let mut tree = tree_with("Panel.wide { fg: red }");
    let (root, _) = panel(&mut tree);
    let geometry = tree.geometry(root);
    assert_eq!(geometry.style.get().fg, None);
    geometry.add_class(&["wide"]);
    assert_eq!(geometry.style.get().fg, Some(Color::Indexed(1)));
    geometry.remove_class(&["wide"]);
    assert_eq!(geometry.style.get().fg, None);
}

#[test]
fn replacing_the_sheet_restyles_the_whole_tree() {
    let default = "$accent: cyan; Manager { fg: $accent }";
    let mut tree = tree_with(default);
    let root = tree.insert(Manager, Frame::default());
    let label = tree.insert_child(root, Label, Frame::default());
    assert_eq!(tree.frame(label).style.fg, Some(Color::Indexed(6)));
    tree.set_stylesheet(load(&[("d.nss", default), ("t.nss", "$accent: light_cyan;")]).unwrap());
    assert_eq!(tree.frame(label).style.fg, Some(Color::Indexed(14)));
}

#[test]
fn a_style_read_before_the_sheet_arrives_still_picks_it_up() {
    // The sheet is observable precisely so this recovers; held in a plain
    // field, the widget would have memoised "no stylesheet".
    let mut tree = Tree::new();
    let (root, _) = panel(&mut tree);
    assert_eq!(tree.frame(root).style.fg, None);
    tree.set_stylesheet(sheet("Panel { fg: red }"));
    assert_eq!(tree.frame(root).style.fg, Some(Color::Indexed(1)));
}

/// An application on a fake terminal resolving against `text`, whose root is
/// a `RecordingWidget`.
fn recording_application(terminal: &FakeTerminal, text: &str) -> (Application<NoHooks>, WidgetId) {
    let mut app = Application::new(NoHooks)
        .with_terminal(terminal.clone())
        .with_stylesheet(sheet(text));
    let root = app.context.tree.insert(
        RecordingWidget {
            fill: Some(' '),
            ..RecordingWidget::default()
        },
        Frame::default(),
    );
    app.set_root(Some(root));
    (app, root)
}

#[test]
fn restyling_costs_one_frame() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = recording_application(&terminal, "Widget { fg: red } .wide { bg: blue }");
    let geometry = app.context.tree.geometry(root);
    run_app(
        &mut app,
        vec![Action::call(move |_| geometry.add_class(&["wide"]))],
    )
    .unwrap();
    // The initial paint, then one more for the class change -- not one per
    // widget and not one per reactive hop.
    let widget = app.context.tree.get::<RecordingWidget>(root).unwrap();
    assert_eq!(widget.renders.get(), 2);
    assert_eq!(terminal.state().frames.len(), 2);
}

#[test]
fn an_unchanged_resolution_paints_nothing() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = recording_application(&terminal, "Widget { fg: red }");
    let geometry = app.context.tree.geometry(root);
    run_app(
        &mut app,
        vec![Action::call(move |_| geometry.add_class(&["irrelevant"]))],
    )
    .unwrap();
    // The class changed, so a frame is composed -- but the resolved style did
    // not, so the diff has nothing to send.
    assert_eq!(terminal.state().frames.len(), 1);
}

#[test]
fn the_part_resolver_is_rebuilt_when_the_sheet_changes() {
    let mut tree = tree_with("Panel::row { fg: cyan }");
    let (root, _) = panel(&mut tree);
    let geometry = tree.geometry(root);
    assert_eq!(
        geometry.part_style("row", &[], &[]).fg,
        Some(Color::Indexed(6))
    );
    tree.set_stylesheet(sheet("Panel::row { fg: white }"));
    assert_eq!(
        geometry.part_style("row", &[], &[]).fg,
        Some(Color::Indexed(15))
    );
}

#[test]
fn a_widget_carrying_a_sheet_governs_its_subtree() {
    let mut tree = tree_with("Label { fg: red }");
    let root = tree.insert(Manager, Frame::default());
    let inside = tree.insert_child(root, Label, Frame::default());
    let outside = tree.insert(Label, Frame::default());
    tree.geometry(root)
        .set_stylesheet(sheet("Label { fg: blue }"));
    assert_eq!(tree.frame(inside).style.fg, Some(Color::Indexed(4)));
    assert_eq!(tree.frame(outside).style.fg, Some(Color::Indexed(1)));
}

#[test]
fn the_nearest_sheet_wins() {
    let mut tree = Tree::new();
    let root = tree.insert(Manager, Frame::default());
    let middle = tree.insert_child(root, Manager, Frame::default());
    let label = tree.insert_child(middle, Label, Frame::default());
    tree.geometry(root)
        .set_stylesheet(sheet("Label { fg: red }"));
    assert_eq!(tree.frame(label).style.fg, Some(Color::Indexed(1)));
    tree.geometry(middle)
        .set_stylesheet(sheet("Label { fg: blue }"));
    assert_eq!(tree.frame(label).style.fg, Some(Color::Indexed(4)));
}

// -- reading sheets from disk -------------------------------------------------

/// What `sheet` declares for a lone `Panel`.
fn on_a_panel(sheet: &Stylesheet) -> Declarations {
    let mut tree = Tree::new();
    let (id, _) = panel(&mut tree);
    declarations_of(sheet, tree.geometry(id))
}

#[test]
fn read_loads_a_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("scheme.nss");
    std::fs::write(&path, "Panel { fg: white }").unwrap();
    let sheet = read(&[path.as_path().into()]).unwrap();
    assert_eq!(on_a_panel(&sheet), Declarations::from([("fg", color(15))]));
}

#[test]
fn read_reports_a_missing_file_by_name() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("absent.nss");
    let error = read(&[path.as_path().into()]).expect_err("missing");
    assert!(error.to_string().contains("cannot read"), "{error}");
    assert!(error.to_string().contains("absent.nss"), "{error}");
}

#[test]
fn read_names_the_file_in_a_parse_error() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("scheme.nss");
    std::fs::write(&path, "Panel { fg: white }\nPanel { fg: mauve }").unwrap();
    let error = read(&[path.as_path().into()]).expect_err("mauve");
    assert!(error.to_string().contains("scheme.nss:2"), "{error}");
}

#[test]
fn a_theme_file_redefines_variables_without_repeating_rules() {
    let directory = tempfile::tempdir().unwrap();
    let default = directory.path().join("default.nss");
    std::fs::write(&default, "$accent: cyan;\nPanel { fg: $accent; bg: blue }").unwrap();
    let theme = directory.path().join("amber.nss");
    std::fs::write(&theme, "$accent: yellow;").unwrap();
    assert_eq!(
        on_a_panel(&read(&[default.as_path().into()]).unwrap()),
        Declarations::from([("fg", color(6)), ("bg", color(4))])
    );
    // The theme carries no rule at all -- only the variable moves.
    assert_eq!(
        on_a_panel(&read(&[default.as_path().into(), theme.as_path().into()]).unwrap()),
        Declarations::from([("fg", color(11)), ("bg", color(4))])
    );
}

#[test]
fn read_mixes_paths_with_inline_sheets() {
    let directory = tempfile::tempdir().unwrap();
    let default = directory.path().join("default.nss");
    std::fs::write(&default, "$accent: cyan;\nPanel { fg: $accent }").unwrap();
    let sheet = read(&[
        default.as_path().into(),
        Source::Text {
            name: "override.nss",
            text: "$accent: white;",
        },
    ])
    .unwrap();
    assert_eq!(on_a_panel(&sheet), Declarations::from([("fg", color(15))]));
}

// -- checking declarations before any sheet exists ----------------------------
//
// What a code generator asks of a markup `style:` block.  The property names
// and the value grammar can be checked the moment the widgets are known, but a
// `$variable` cannot: the sheets do not exist yet, and the reference has to
// survive to run time or a theme swap would never reach these widgets.

#[test]
fn check_declarations_passes_over_a_variable_it_cannot_resolve() {
    StyleProperty::number("gutter", 2).register();
    check_declarations("bg: $surface; fg: white; gutter: $wide", 0, "t.nml").unwrap();
}

#[test]
fn check_declarations_still_refuses_an_unknown_property() {
    let error = check_declarations("bakground: red", 12, "panel.nml").unwrap_err();
    assert_eq!(error.line, 12);
    assert_eq!(error.filename, "panel.nml");
    assert!(
        error.message.contains("unknown property 'bakground'"),
        "{error}"
    );
}

#[test]
fn check_declarations_still_refuses_a_value_it_cannot_read() {
    let error = check_declarations("bg: sideways", 4, "panel.nml").unwrap_err();
    assert!(
        error.message.contains("cannot read value 'sideways'"),
        "{error}"
    );
    assert_eq!(error.line, 4);
}

/// The half a variable takes away, kept for the values that stayed.
#[test]
fn check_declarations_holds_a_literal_against_the_declared_vocabulary() {
    StyleProperty::keyword("frame", "single", &["single", "double"]).register();
    check_declarations("frame: double", 0, "t.nml").unwrap();
    let error = check_declarations("frame: triple", 7, "panel.nml").unwrap_err();
    assert!(error.message.contains("not a valid frame"), "{error}");
}

/// Which is what `Declarations::parse` cannot do: it is for an inline string
/// arriving at run time and has no position to name.
#[test]
fn check_declarations_names_the_position_it_was_given() {
    let error = check_declarations("bold", 31, "dialog.nml").unwrap_err();
    assert!(error.to_string().starts_with("dialog.nml:31: "), "{error}");
}

/// Deferring is something a caller asks for, not a relaxation.
#[test]
fn resolving_a_variable_is_still_an_error_on_the_ordinary_path() {
    let error = parse("Panel { bg: $nothing }").unwrap_err();
    assert!(
        error.message.contains("undefined variable $nothing"),
        "{error}"
    );
}

// -- a part has to be declared ------------------------------------------------

/// The message a panic carried, whichever string type it was raised with.
fn panic_message(panic: Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|text| text.to_string()))
        .unwrap_or_default()
}

/// A `::part` selector cannot be checked when a sheet is parsed -- it
/// matches by type *name*, so the parser has no widget to ask and a sheet
/// may legally name a type it has never heard of.  So the check lives where
/// the widget is in hand, and fires at the first paint.
#[test]
fn a_part_a_widget_does_not_paint_is_refused() {
    let mut tree = Tree::new();
    let (root, _) = panel(&mut tree);
    let geometry = tree.geometry(root);
    let panic = std::panic::catch_unwind(|| geometry.part_style("rwo", &[], &[])).unwrap_err();
    let message = panic_message(panic);
    assert!(message.contains("Panel paints no part 'rwo'"), "{message}");
    assert!(message.contains("row, title"), "{message}");
}

#[test]
fn a_widget_that_paints_nothing_says_so() {
    let mut tree = Tree::new();
    let id = tree.insert(Label, Frame::default());
    let geometry = tree.geometry(id);
    let panic = std::panic::catch_unwind(|| geometry.part_style("anything", &[], &[])).unwrap_err();
    assert!(panic_message(panic).contains("it declares none"));
}

/// A derived component *adds* to what its base paints: [`parts_of`] unions
/// down [`Widget::base`], as `emitted` does.
#[test]
fn parts_union_down_the_bases() {
    struct Listing {
        base: Panel,
    }

    impl Widget for Listing {
        fn parts(&self) -> &'static [&'static str] {
            &["divider"]
        }

        fn base(&self) -> Option<&dyn Widget> {
            Some(&self.base)
        }
    }

    let listing = Listing { base: Panel };
    let mut found = parts_of(&listing);
    found.sort_unstable();
    assert_eq!(found, ["divider", "row", "title"]);
    let mut tree = Tree::new();
    let id = tree.insert(listing, Frame::default());
    let geometry = tree.geometry(id);
    geometry.part_style("divider", &[], &[]); // the base's parts do not refuse it
    geometry.part_style("row", &[], &[]);
}

// -- :not() -------------------------------------------------------------------

#[test]
fn not_excludes_a_state() {
    let sheet = sheet("Panel:not(:active) { fg: red }");
    let mut tree = Tree::new();
    let (id, active) = panel(&mut tree);
    let geometry = tree.geometry(id);
    assert_eq!(
        declarations_of(&sheet, geometry),
        Declarations::from([("fg", color(1))])
    );
    active.set(true);
    assert_eq!(declarations_of(&sheet, geometry), Declarations::new());
}

#[test]
fn not_excludes_a_class_a_type_and_a_name() {
    let sheet =
        sheet("*:not(.wide) { fg: red } *:not(Label) { bg: blue } *:not(#left) { bold: true }");
    let mut tree = Tree::new();
    let (id, _) = panel(&mut tree);
    let geometry = tree.geometry(id);
    assert_eq!(
        declarations_of(&sheet, geometry),
        Declarations::from([
            ("fg", color(1)),
            ("bg", color(4)),
            ("bold", Value::Flag(true))
        ])
    );
    geometry.add_class(&["wide"]);
    geometry.name.set("left".to_string());
    assert_eq!(
        declarations_of(&sheet, geometry),
        Declarations::from([("bg", color(4))])
    );
    let label = tree.insert(Label, Frame::default());
    assert_eq!(
        declarations_of(&sheet, tree.geometry(label)),
        Declarations::from([("fg", color(1)), ("bold", Value::Flag(true))])
    );
}

#[test]
fn chained_negations_must_all_hold() {
    let sheet = sheet("Panel:not(.a):not(.b) { fg: red }");
    let mut tree = Tree::new();
    let (id, _) = panel(&mut tree);
    let geometry = tree.geometry(id);
    assert_eq!(
        declarations_of(&sheet, geometry),
        Declarations::from([("fg", color(1))])
    );
    geometry.add_class(&["b"]);
    assert_eq!(declarations_of(&sheet, geometry), Declarations::new());
}

#[test]
fn not_after_a_part_is_about_the_part() {
    let sheet = sheet("Panel::row:not(:selected) { fg: red } Panel::row:not(.dir) { bg: blue }");
    let mut tree = Tree::new();
    let (id, _) = panel(&mut tree);
    let geometry = tree.geometry(id);
    assert_eq!(
        sheet.declarations_for(&geometry, &PartRequest::part("row")),
        Declarations::from([("fg", color(1)), ("bg", color(4))])
    );
    let request = PartRequest {
        part: Some("row".to_string()),
        classes: ["dir".to_string()].into(),
        states: ["selected".to_string()].into(),
    };
    assert_eq!(
        sheet.declarations_for(&geometry, &request),
        Declarations::new()
    );
    // And it says nothing about the widget itself.
    assert_eq!(declarations_of(&sheet, geometry), Declarations::new());
}

#[test]
fn not_adds_the_specificity_of_its_argument() {
    // CSS counts the argument, not the negation: `:not(#x)` outranks classes.
    let rules = sheet("Panel:not(#x):not(.a) { fg: red }").rules;
    assert_eq!(rules[0].selector.specificity(), (1, 1, 1));
    let sheet = sheet("Panel:not(#x) { fg: red } Panel.a.b.c { fg: blue }");
    let mut tree = Tree::new();
    let (id, _) = panel(&mut tree);
    tree.geometry(id).add_class(&["a", "b", "c"]);
    assert_eq!(
        declarations_of(&sheet, tree.geometry(id)),
        Declarations::from([("fg", color(1))])
    );
}

/// `part_style` keys its cache on these, so a negated state has to count.
#[test]
fn a_negated_state_is_one_the_sheet_names() {
    assert_eq!(
        sheet("Panel:not(:active)::row { fg: red }").state_names(),
        ["active".to_string()].into()
    );
}

#[test]
fn a_negated_reactive_state_restyles() {
    let mut tree = tree_with("Panel:not(:active) { fg: red }");
    let (id, active) = panel(&mut tree);
    assert_eq!(tree.frame(id).style.fg, Some(Color::Indexed(1)));
    active.set(true);
    assert_eq!(tree.frame(id).style.fg, None);
}

#[test]
fn a_malformed_negation_is_refused() {
    let cases = [
        ("Panel:not(.a, .b) { }", "one compound"),
        ("Panel:not(A > B) { }", "one compound"),
        ("Panel:not(A B) { }", "one compound"),
        ("Panel:not(Panel::row) { }", "names a part"),
        ("Panel::row:not(Label) { }", "classes and states"),
        ("Panel:not() { }", "needs a selector"),
        ("Panel:not(:not(.a)) { }", "cannot read"),
    ];
    for (source, expected) in cases {
        let text = parse(source).expect_err(source).to_string();
        assert!(text.contains(expected), "{source}: {text}");
    }
}

#[test]
fn a_comma_outside_not_still_separates_selectors() {
    assert_eq!(sheet("Panel:not(.a), Label { fg: red }").rules.len(), 2);
}

/// Where a cell points is content: a widget sets it while painting.
#[test]
fn a_sheet_cannot_declare_a_link() {
    assert!(!navkit::stylesheet::STYLE_FIELDS.contains(&"link"));
    assert!(navkit::stylesheet::parse("Panel { link: x }").is_err());
}
