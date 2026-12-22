//! The stylesheet language and its lookup engine.
//!
//! A `.nss` file is CSS in shape -- selectors, a brace-delimited block of
//! declarations, a cascade ordered by specificity -- resolving to the
//! [`Style`] values [`crate::style`] defines.  What it is *not* is CSS in
//! scope: there is no layout here, so every declaration either names a field
//! of `Style` or names a property the widget itself interprets.
//!
//! The parts worth knowing to read this module:
//!
//! - **Declarations cascade per property, not per rule.**  Sorting the
//!   matching rules by `(specificity, order)` and merging them into one map in
//!   that order is the whole of it, because a later merge overwrites only the
//!   keys it carries.
//! - **Variables are substituted, not looked up.**  They merge across sheets
//!   in load order and are resolved into the rule values here, so nothing
//!   downstream ever sees a `$name`.
//! - **A part is not a widget.**  `Panel::row` styles something a widget
//!   paints itself; the widget supplies the part's state when it asks, because
//!   it is the only thing that knows a row is selected.
//! - **The engine knows nothing about widgets.**  It matches anything that
//!   implements [`Stylable`]; [`crate::widget::Geometry`] is the implementation
//!   that matters.
//!
//! The grammar is read by hand rather than with regular expressions, but it is
//! the same grammar, and an error carries the same message and source line.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;
use std::sync::{LazyLock, Mutex};

use crate::style::{Color, Style};

/// Every declaration key that ends up inside a [`Style`].  Anything else a
/// sheet declares is a widget property -- see [`StyleProperty`].  `link` is a
/// `Style` field and not a declaration: where a cell points is content, which
/// a widget knows and a sheet does not, so it is set while painting and never
/// cascades.  `terminal_palette` is the same: it says whose colours a child
/// program's cells are, which only the widget showing them knows.
pub const STYLE_FIELDS: [&str; 7] = ["fg", "bg", "bold", "dim", "italic", "underline", "reverse"];

/// The `Style` fields that hold a colour; the rest are flags.
const COLOR_FIELDS: [&str; 2] = ["fg", "bg"];

/// The sixteen colours [`crate::style`] names, as a sheet spells them.
pub const COLOR_NAMES: [(&str, u8); 16] = [
    ("black", 0),
    ("red", 1),
    ("green", 2),
    ("brown", 3),
    ("blue", 4),
    ("magenta", 5),
    ("cyan", 6),
    ("light_gray", 7),
    ("dark_gray", 8),
    ("light_red", 9),
    ("light_green", 10),
    ("yellow", 11),
    ("light_blue", 12),
    ("light_magenta", 13),
    ("light_cyan", 14),
    ("white", 15),
];

/// The type of a widget property's value, as a sheet spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropertyKind {
    /// `true` or `false`.
    Flag,
    /// A number.
    Number,
    /// A bare word.
    Keyword,
}

impl PropertyKind {
    fn of(value: &Value) -> Option<PropertyKind> {
        match value {
            Value::Flag(_) => Some(PropertyKind::Flag),
            Value::Number(_) => Some(PropertyKind::Number),
            Value::Keyword(_) => Some(PropertyKind::Keyword),
            Value::Color(_) => None,
        }
    }

    fn named(self) -> &'static str {
        match self {
            PropertyKind::Flag => "true or false",
            PropertyKind::Number => "a number",
            PropertyKind::Keyword => "a keyword",
        }
    }
}

/// What a sheet is allowed to *say* about one widget property.
///
/// Not what it means, and not what it falls back to.  A default belongs to the
/// widget that declared it, and two widgets may sensibly disagree about one --
/// a dialog framed `double` where a plain widget is framed `single` -- while
/// both accept exactly the same four words from a sheet.  The registry is
/// global, so it holds only the half every declaration of a key has to agree
/// on.  `kind` of `None` means nothing was said about the type, which is what
/// the bare [`register_property`] leaves behind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PropertySpec {
    pub kind: Option<PropertyKind>,
    pub values: Option<BTreeSet<String>>,
}

impl fmt::Display for PropertySpec {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.values, self.kind) {
            (Some(values), _) => {
                write!(
                    formatter,
                    "{}",
                    values.iter().cloned().collect::<Vec<_>>().join(" | ")
                )
            }
            (None, Some(kind)) => write!(formatter, "{}", kind.named()),
            (None, None) => write!(formatter, "anything"),
        }
    }
}

/// A widget property's default, in a form a `const` can hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropertyDefault {
    Flag(bool),
    Number(u64),
    Keyword(&'static str),
}

impl PropertyDefault {
    fn kind(self) -> PropertyKind {
        match self {
            PropertyDefault::Flag(_) => PropertyKind::Flag,
            PropertyDefault::Number(_) => PropertyKind::Number,
            PropertyDefault::Keyword(_) => PropertyKind::Keyword,
        }
    }

    /// The default as the cascade would have answered it.
    pub fn value(self) -> Value {
        match self {
            PropertyDefault::Flag(flag) => Value::Flag(flag),
            PropertyDefault::Number(number) => Value::Number(number),
            PropertyDefault::Keyword(word) => Value::Keyword(word.to_string()),
        }
    }
}

/// A declaration about a widget that [`Style`] cannot hold.
///
/// A border character set is the first of them: it produces no SGR sequence
/// and is meaningless for the overwhelming majority of cells, so it is an
/// input to a drawing operation rather than an appearance a cell can carry.
/// It is still stylable, and this is how a widget says so, beside the widget
/// that reads it:
///
/// ```
/// use navkit::stylesheet::StyleProperty;
///
/// pub const ICONS: StyleProperty = StyleProperty::keyword("icons", "auto", &["auto", "none"]);
/// ```
///
/// Three facts -- the name, the default, and the vocabulary -- are one line.
/// The type is the default's own: [`StyleProperty::number`] takes a number,
/// [`StyleProperty::flag`] a flag, [`StyleProperty::keyword`] a word, which a
/// list of `values` narrows to a fixed vocabulary.  The parser checks both
/// halves where the declaration is read, with its `.nss` line.
///
/// Python registers one when its class is defined; Rust has no such moment, so
/// [`StyleProperty::register`] is called before a sheet that names it is
/// parsed -- navkit's own [`crate::widget::BORDER`] and
/// [`crate::widget::CARET`] are registered from the start.
/// [`crate::Geometry::property`] reads one: the cascade's answer, or
/// the default.  There is no way to assign one, because a stylable property
/// is authored in a sheet or with `merge_style` and nowhere else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StyleProperty {
    pub name: &'static str,
    pub default: PropertyDefault,
    pub values: Option<&'static [&'static str]>,
}

impl StyleProperty {
    /// A word from `values`.  A default outside its own vocabulary panics --
    /// at compile time when this initialises a `const`:
    ///
    /// ```compile_fail
    /// use navkit::stylesheet::StyleProperty;
    ///
    /// const BORDER: StyleProperty = StyleProperty::keyword("border", "dotted", &["single", "double"]);
    /// ```
    pub const fn keyword(
        name: &'static str,
        default: &'static str,
        values: &'static [&'static str],
    ) -> StyleProperty {
        let mut index = 0;
        let mut found = false;
        while index < values.len() {
            if const_str_equal(values[index], default) {
                found = true;
            }
            index += 1;
        }
        assert!(found, "default is not one of the values declared with it");
        StyleProperty {
            name,
            default: PropertyDefault::Keyword(default),
            values: Some(values),
        }
    }

    /// Any word.
    pub const fn any_keyword(name: &'static str, default: &'static str) -> StyleProperty {
        StyleProperty {
            name,
            default: PropertyDefault::Keyword(default),
            values: None,
        }
    }

    pub const fn number(name: &'static str, default: u64) -> StyleProperty {
        StyleProperty {
            name,
            default: PropertyDefault::Number(default),
            values: None,
        }
    }

    pub const fn flag(name: &'static str, default: bool) -> StyleProperty {
        StyleProperty {
            name,
            default: PropertyDefault::Flag(default),
            values: None,
        }
    }

    /// The same property with another default -- what a widget wanting
    /// another frame than the kit's declares.  The vocabulary stays, so the
    /// two registrations agree.
    pub const fn with_default(self, default: &'static str) -> StyleProperty {
        match self.values {
            Some(values) => StyleProperty::keyword(self.name, default, values),
            None => StyleProperty::any_keyword(self.name, default),
        }
    }

    /// What every declaration of this name has to agree on.
    pub fn spec(&self) -> PropertySpec {
        PropertySpec {
            kind: Some(self.default.kind()),
            values: self
                .values
                .map(|values| values.iter().map(|value| value.to_string()).collect()),
        }
    }

    /// Let sheets name this property.  Panics on a declaration that
    /// contradicts an earlier one; see [`StyleProperty::try_register`].
    pub fn register(&self) {
        if let Err(message) = self.try_register() {
            panic!("{message}");
        }
    }

    /// [`StyleProperty::register`], or say why the name is taken.
    ///
    /// Registering a name twice agreeably is a no-op, and a second
    /// declaration may differ in its *default*, which is not part of the
    /// spec.  A second one with a conflicting vocabulary is refused, because
    /// the two would disagree about what a sheet may say and the loser would
    /// be whichever registered last.
    pub fn try_register(&self) -> Result<(), String> {
        register_spec(self.name, self.spec())
    }
}

const fn const_str_equal(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    let mut index = 0;
    while index < left.len() {
        if left[index] != right[index] {
            return false;
        }
        index += 1;
    }
    true
}

/// Declaration keys that are not `Style` fields but are still legal, because
/// some widget interprets them.  The parser checks against this so a
/// misspelled property fails with a line number instead of being silently
/// dropped the way a CSS typo is, and holds a value against what the widget
/// declared it may be.
static PROPERTIES: LazyLock<Mutex<BTreeMap<String, PropertySpec>>> = LazyLock::new(|| {
    let own = [crate::widget::BORDER, crate::widget::CARET];
    Mutex::new(BTreeMap::from(
        own.map(|property| (property.name.to_string(), property.spec())),
    ))
});

fn register_spec(name: &str, spec: PropertySpec) -> Result<(), String> {
    let mut properties = PROPERTIES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(existing) = properties.get(name)
        && *existing != spec
    {
        return Err(format!(
            "property '{name}' is already declared as {existing}; a second declaration as {spec} would depend \
             on import order"
        ));
    }
    properties.insert(name.to_string(), spec);
    Ok(())
}

/// Declare `names` as stylable widget properties, saying nothing about their
/// values -- the bare form, kept for a property nothing holds a
/// [`StyleProperty`] for.  Panics if a name is already declared otherwise.
pub fn register_property(names: &[&str]) {
    for name in names {
        if let Err(message) = register_spec(name, PropertySpec::default()) {
            panic!("{message}");
        }
    }
}

/// Every part `widget` and the components it is built on declare they paint.
///
/// The counterpart of [`crate::events::emitted`], and it **unions down the
/// bases** for the same reason: a derived component that paints a new part
/// is adding to what its base paints, never replacing it, so a list keeps its
/// base's `row` without restating it.
///
/// This is what makes a part name checkable at all.  A `::part` selector
/// cannot be checked when a sheet is parsed -- selectors match by type
/// *name*, so the parser has no widget to ask, and a sheet may legally name a
/// type it has never heard of.  The check therefore lives where the widget is
/// in hand: [`crate::widget::Geometry::part_style`] refuses a part its widget
/// never declared, which fires at the first paint, in the widget, naming
/// both.
pub fn parts_of(widget: &dyn crate::Widget) -> Vec<&'static str> {
    let mut found: Vec<&'static str> = Vec::new();
    let mut current = Some(widget);
    while let Some(widget) = current {
        for part in widget.parts() {
            if !found.contains(part) {
                found.push(part);
            }
        }
        current = widget.base();
    }
    found
}

/// What a sheet may say about `name`, or `None` if it may not say it.
///
/// The read side of the registry, for anything that has to check a
/// declaration without parsing a sheet -- a code generator validating markup
/// against the same set the parser uses.
pub fn declared_property(name: &str) -> Option<PropertySpec> {
    PROPERTIES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(name)
        .cloned()
}

/// How a value names itself in an error, as Python's `repr` does.
fn value_repr(value: &Value) -> String {
    match value {
        Value::Flag(true) => "True".to_string(),
        Value::Flag(false) => "False".to_string(),
        Value::Number(number) => number.to_string(),
        Value::Keyword(word) => format!("'{word}'"),
        Value::Color(_) => format!("{value:?}"),
    }
}

/// `a`, `a or b`, `a, b or c` -- an error message reads better than a list.
fn listed(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [head @ .., last] => format!("{} or {last}", head.join(", ")),
    }
}

/// Hold `value` against what the widget declaring `key` said it may be.
///
/// Deliberately a second pass over [`parse_value`]'s result rather than a
/// branch inside it: that function answers `true`, `false` and a digit string
/// before it ever reaches the widget-property branch, so a check written
/// there would pass `icons: true` through untouched.  Checking the value it
/// produced covers every form it can produce.
pub fn check_value(
    key: &str,
    value: Value,
    line: usize,
    filename: &str,
) -> Result<Value, StylesheetError> {
    let Some(spec) = declared_property(key) else {
        return Ok(value);
    };
    if let Some(kind) = spec.kind
        && PropertyKind::of(&value) != Some(kind)
    {
        return Err(StylesheetError::new(
            format!(
                "{} is not a valid {key}; expected {}",
                value_repr(&value),
                kind.named()
            ),
            line,
            filename,
        ));
    }
    if let Some(values) = &spec.values {
        let word = match &value {
            Value::Keyword(word) => word.clone(),
            Value::Number(number) => number.to_string(),
            Value::Flag(flag) => flag.to_string(),
            Value::Color(_) => String::new(),
        };
        if !values.contains(&word) {
            let allowed: Vec<String> = values.iter().cloned().collect();
            return Err(StylesheetError::new(
                format!(
                    "{} is not a valid {key}; expected {}",
                    value_repr(&value),
                    listed(&allowed)
                ),
                line,
                filename,
            ));
        }
    }
    Ok(value)
}

fn is_style_field(key: &str) -> bool {
    STYLE_FIELDS.contains(&key)
}

/// A stylesheet could not be read.  Carries the source line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StylesheetError {
    pub message: String,
    pub line: usize,
    pub filename: String,
}

impl StylesheetError {
    fn new(message: impl Into<String>, line: usize, filename: &str) -> StylesheetError {
        StylesheetError {
            message: message.into(),
            line,
            filename: filename.to_string(),
        }
    }
}

impl fmt::Display for StylesheetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}:{}: {}",
            self.filename, self.line, self.message
        )
    }
}

impl std::error::Error for StylesheetError {}

// -- values ------------------------------------------------------------------

/// One declaration value, as the literal it denotes.
///
/// Typed by the key it was declared for: `fg` and `bg` always hold a
/// [`Value::Color`], the other `Style` fields a [`Value::Flag`].  A widget
/// property may hold a flag, a number or a bare keyword, whose meaning belongs
/// to the widget that reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// `true` or `false`.
    Flag(bool),
    /// A colour; `None` is `default`, the terminal's own.
    Color(Option<Color>),
    /// A number, on a widget property.
    Number(u64),
    /// A bare word, on a widget property -- `border: double`.
    Keyword(String),
}

/// A set of declarations: property name to value.
///
/// What a rule carries, what the cascade produces, and what a widget's inline
/// style holds.  Partial by nature: a property it does not mention is left to
/// whatever lies underneath.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Declarations(BTreeMap<String, Value>);

impl Declarations {
    pub fn new() -> Declarations {
        Declarations::default()
    }

    /// An inline declaration set -- `"bg: red"` -- as a mapping.
    pub fn parse(text: &str) -> Result<Declarations, StylesheetError> {
        parse_declarations(text, &BTreeMap::new(), 0, "<inline style>")
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    pub fn insert(&mut self, key: impl Into<String>, value: Value) {
        self.0.insert(key.into(), value);
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.0.iter().map(|(key, value)| (key.as_str(), value))
    }

    /// Overlay `other`: what it declares wins, the rest stays.
    pub fn merge(&mut self, other: &Declarations) {
        for (key, value) in &other.0 {
            self.0.insert(key.clone(), value.clone());
        }
    }

    /// `base` with the `Style` fields declared here applied on top.
    pub fn appearance(&self, base: Style) -> Style {
        let mut style = base;
        for (key, value) in &self.0 {
            match (key.as_str(), value) {
                ("fg", Value::Color(color)) => style.fg = *color,
                ("bg", Value::Color(color)) => style.bg = *color,
                ("bold", Value::Flag(on)) => style.bold = *on,
                ("dim", Value::Flag(on)) => style.dim = *on,
                ("italic", Value::Flag(on)) => style.italic = *on,
                ("underline", Value::Flag(on)) => style.underline = *on,
                ("reverse", Value::Flag(on)) => style.reverse = *on,
                _ => {}
            }
        }
        style
    }

    /// The declarations the widget itself has to interpret.
    pub fn properties(&self) -> Declarations {
        Declarations(
            self.0
                .iter()
                .filter(|(key, _)| !is_style_field(key))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        )
    }
}

impl From<Style> for Declarations {
    /// A whole `Style` becomes the seven declarations it actually makes.
    /// That it then overrides all seven is not a special case -- it is what
    /// stating all seven means.
    fn from(style: Style) -> Declarations {
        let mut declarations = Declarations::new();
        declarations.insert("fg", Value::Color(style.fg));
        declarations.insert("bg", Value::Color(style.bg));
        declarations.insert("bold", Value::Flag(style.bold));
        declarations.insert("dim", Value::Flag(style.dim));
        declarations.insert("italic", Value::Flag(style.italic));
        declarations.insert("underline", Value::Flag(style.underline));
        declarations.insert("reverse", Value::Flag(style.reverse));
        declarations
    }
}

impl<const N: usize> From<[(&str, Value); N]> for Declarations {
    fn from(pairs: [(&str, Value); N]) -> Declarations {
        Declarations(
            pairs
                .into_iter()
                .map(|(key, value)| (key.to_string(), value))
                .collect(),
        )
    }
}

// -- selectors ----------------------------------------------------------------

/// What a selector can be matched against.
///
/// The engine asks only these questions, so it needs no knowledge of the
/// widget tree; a state is anything the widget chooses to report as one.
pub trait Stylable: Sized {
    /// True if the widget is of a type called `type_name`.
    fn is_a(&self, type_name: &str) -> bool;
    /// True if the widget's name is `name`.
    fn has_name(&self, name: &str) -> bool;
    /// True if the widget carries the class `class`.
    fn has_class(&self, class: &str) -> bool;
    /// True if the widget's state `state` is on.
    fn state(&self, state: &str) -> bool;
    /// The widget this one sits in.
    fn parent(&self) -> Option<Self>;
}

/// One compound selector -- `Panel#left.wide:active::row:selected`.
///
/// Everything before `::` constrains the widget, everything after it
/// constrains the part, which is why the two sets of classes and states are
/// kept apart rather than merged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Compound {
    pub type_name: Option<String>,
    pub name: Option<String>,
    pub classes: BTreeSet<String>,
    pub states: BTreeSet<String>,
    pub part: Option<String>,
    pub part_classes: BTreeSet<String>,
    pub part_states: BTreeSet<String>,
    /// One compound per `:not(..)` written before the `::part`, each of
    /// which must fail to match the widget.
    pub negated: Vec<Compound>,
    /// One per `:not(..)` written after it.  These hold classes and states
    /// alone (as `part_classes`/`part_states`), which are the only things a
    /// part carries.
    pub part_negated: Vec<Compound>,
}

impl Compound {
    /// This compound's share of [`Selector::specificity`].
    ///
    /// A `:not(x)` adds what `x` would, as CSS counts it: the negation itself
    /// is free, and `:not(#left)` still outranks any number of classes.
    pub fn specificity(&self) -> Specificity {
        let mut names = self.name.is_some() as u32;
        let mut classes = (self.classes.len() + self.states.len()) as u32;
        classes += (self.part_classes.len() + self.part_states.len()) as u32;
        // A part counts as a type, the way CSS counts a pseudo-element.
        let mut types = self.type_name.is_some() as u32 + self.part.is_some() as u32;
        for negation in self.negated.iter().chain(&self.part_negated) {
            let (n, c, t) = negation.specificity();
            (names, classes, types) = (names + n, classes + c, types + t);
        }
        (names, classes, types)
    }

    /// The widget states this compound reads, negated ones included.
    pub fn state_names(&self) -> impl Iterator<Item = &String> {
        self.states
            .iter()
            .chain(self.negated.iter().flat_map(|negation| &negation.states))
    }

    pub fn matches<S: Stylable>(&self, widget: &S, request: &PartRequest) -> bool {
        if self.part != request.part {
            return false;
        }
        if let Some(type_name) = &self.type_name
            && !widget.is_a(type_name)
        {
            return false;
        }
        if let Some(name) = &self.name
            && !widget.has_name(name)
        {
            return false;
        }
        if !self.classes.iter().all(|class| widget.has_class(class)) {
            return false;
        }
        if !self.states.iter().all(|state| widget.state(state)) {
            return false;
        }
        if !self.part_classes.is_subset(&request.classes) {
            return false;
        }
        if !self.part_states.is_subset(&request.states) {
            return false;
        }
        let whole = PartRequest::widget();
        if self
            .negated
            .iter()
            .any(|negation| negation.matches(widget, &whole))
        {
            return false;
        }
        !self.part_negated.iter().any(|negation| {
            negation.part_classes.is_subset(&request.classes)
                && negation.part_states.is_subset(&request.states)
        })
    }
}

/// How an ancestor compound relates to what follows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Combinator {
    /// `A B`: anywhere above.
    Descendant,
    /// `A > B`: directly above.
    Child,
}

/// A compound, optionally qualified by ancestors.
///
/// `ancestors` runs outermost-first and pairs each compound with the
/// combinator joining it to what follows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selector {
    pub subject: Compound,
    pub ancestors: Vec<(Compound, Combinator)>,
}

/// `(names, classes + states, types)`, compared left to right.
pub type Specificity = (u32, u32, u32);

impl Selector {
    fn compounds(&self) -> impl Iterator<Item = &Compound> {
        std::iter::once(&self.subject).chain(self.ancestors.iter().map(|(compound, _)| compound))
    }

    /// The columns do not add: one `#name` beats any number of classes,
    /// which is what makes this a tuple rather than a weighted sum.
    pub fn specificity(&self) -> Specificity {
        let (mut names, mut classes, mut types) = (0, 0, 0);
        for compound in self.compounds() {
            let (n, c, t) = compound.specificity();
            (names, classes, types) = (names + n, classes + c, types + t);
        }
        (names, classes, types)
    }

    pub fn matches<S: Stylable>(&self, widget: &S, request: &PartRequest) -> bool {
        if !self.subject.matches(widget, request) {
            return false;
        }
        // Ancestors are matched innermost-first against the parent chain; a
        // part constrains only the subject, so they are asked about the
        // widget.
        let whole = PartRequest::widget();
        let mut current = widget.parent();
        for (compound, combinator) in self.ancestors.iter().rev() {
            match combinator {
                Combinator::Child => match current {
                    Some(ancestor) if compound.matches(&ancestor, &whole) => {
                        current = ancestor.parent();
                    }
                    _ => return false,
                },
                Combinator::Descendant => loop {
                    match current {
                        None => return false,
                        Some(ancestor) => {
                            let found = compound.matches(&ancestor, &whole);
                            current = ancestor.parent();
                            if found {
                                break;
                            }
                        }
                    }
                },
            }
        }
        true
    }
}

/// What is being styled: the widget itself, or one part of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PartRequest {
    pub part: Option<String>,
    pub classes: BTreeSet<String>,
    pub states: BTreeSet<String>,
}

impl PartRequest {
    /// The widget itself rather than any part of it.
    pub fn widget() -> PartRequest {
        PartRequest::default()
    }

    /// The part `name`, with no classes and no state.
    pub fn part(name: &str) -> PartRequest {
        PartRequest {
            part: Some(name.to_string()),
            ..PartRequest::default()
        }
    }
}

/// One selector and the declarations it carries, with its source position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub selector: Selector,
    pub declarations: Declarations,
    pub order: usize,
    pub line: usize,
}

impl Rule {
    pub fn sort_key(&self) -> (Specificity, usize) {
        (self.selector.specificity(), self.order)
    }
}

// -- the sheet ----------------------------------------------------------------

/// Parsed rules and the variable table they were resolved against.  The
/// default is a sheet that says nothing, so a widget with no stylesheet still
/// resolves.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stylesheet {
    pub rules: Vec<Rule>,
    pub variables: BTreeMap<String, String>,
}

impl Stylesheet {
    /// Every widget state any selector in this sheet names.
    ///
    /// Small and bounded by the sheet, which is what lets a caller ask "which
    /// of these is true right now" cheaply -- see
    /// [`crate::widget::Geometry::part_style`], where the answer has to go
    /// into a cache key because a state appearing only in a part rule never
    /// changes the widget's own style and so invalidates nothing.
    pub fn state_names(&self) -> BTreeSet<String> {
        self.rules
            .iter()
            .flat_map(|rule| rule.selector.compounds())
            .flat_map(|compound| compound.state_names().cloned())
            .collect()
    }

    /// Cascade every rule matching `widget` into one set of declarations.
    ///
    /// Per property rather than per rule: a lower-specificity rule still
    /// supplies whatever the winner did not mention, which falls out of
    /// merging in ascending order.
    pub fn declarations_for<S: Stylable>(&self, widget: &S, request: &PartRequest) -> Declarations {
        let mut matched: Vec<&Rule> = self
            .rules
            .iter()
            .filter(|rule| rule.selector.matches(widget, request))
            .collect();
        matched.sort_by_key(|rule| rule.sort_key());
        let mut declarations = Declarations::new();
        for rule in matched {
            declarations.merge(&rule.declarations);
        }
        declarations
    }
}

// -- parsing ------------------------------------------------------------------

const DEFAULT_FILENAME: &str = "<stylesheet>";

/// A letter, digit or underscore: what `\w` matches.
fn is_word(char: char) -> bool {
    char.is_alphanumeric() || char == '_'
}

/// `[A-Za-z_]`: what may start a type name, a variable or a keyword.
fn is_name_start(char: char) -> bool {
    char.is_ascii_alphabetic() || char == '_'
}

/// `[A-Za-z_][\w-]*`, the whole of `text`.
fn is_keyword(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(is_name_start) && chars.all(|char| is_word(char) || char == '-')
}

/// Replace every character of `text[start..end]` but newlines with a space;
/// return where the blanked stretch now ends.
fn blank(text: &mut String, start: usize, end: usize) -> usize {
    let blanked: String = text[start..end]
        .chars()
        .map(|char| if char == '\n' { '\n' } else { ' ' })
        .collect();
    text.replace_range(start..end, &blanked);
    start + blanked.len()
}

/// Replace comments with whitespace, keeping every newline in place.
///
/// Line numbers in errors are worth more than the few bytes this wastes.  An
/// unterminated comment is left as it is, and then fails as stray text.
fn blank_comments(text: &str) -> String {
    let mut source = text.to_string();
    let mut from = 0;
    while let Some(start) = source[from..].find("/*").map(|offset| from + offset) {
        let Some(end) = source[start + 2..]
            .find("*/")
            .map(|offset| start + 2 + offset + 2)
        else {
            break;
        };
        from = blank(&mut source, start, end);
    }
    source
}

fn line_of(text: &str, position: usize) -> usize {
    text[..position].matches('\n').count() + 1
}

/// One `$name: value;` found in a source.
struct VariableDefinition {
    start: usize,
    end: usize,
    name: String,
    value: String,
}

/// Try to read `\$([A-Za-z_][\w-]*)\s*:\s*([^;{}]*);` at `start`.
fn variable_at(source: &str, start: usize) -> Option<VariableDefinition> {
    let rest = source[start..].strip_prefix('$')?;
    let mut chars = rest.char_indices().peekable();
    let (_, first) = chars.next()?;
    if !is_name_start(first) {
        return None;
    }
    let mut name_end = first.len_utf8();
    while let Some(&(index, char)) = chars.peek() {
        if !(is_word(char) || char == '-') {
            break;
        }
        name_end = index + char.len_utf8();
        chars.next();
    }
    let after_name = rest[name_end..].trim_start();
    let after_colon = after_name.strip_prefix(':')?;
    let value_end = after_colon.find([';', '{', '}'])?;
    if !after_colon[value_end..].starts_with(';') {
        return None;
    }
    let consumed = rest.len() - after_colon.len() + value_end + 1;
    Some(VariableDefinition {
        start,
        end: start + 1 + consumed,
        name: rest[..name_end].to_string(),
        value: after_colon[..value_end].trim().to_string(),
    })
}

/// Every `$name: value;` in `source`, leftmost first, never overlapping.
fn find_variables(source: &str) -> Vec<VariableDefinition> {
    let mut found = Vec::new();
    let mut position = 0;
    while let Some(offset) = source[position..].find('$') {
        let start = position + offset;
        match variable_at(source, start) {
            Some(definition) => {
                position = definition.end;
                found.push(definition);
            }
            None => position = start + 1,
        }
    }
    found
}

/// Variables in definition order, a redefinition keeping the first place --
/// a dictionary's semantics, which decide which of several errors is found
/// first.
#[derive(Default)]
struct RawVariables {
    entries: Vec<(String, String)>,
    /// Where each name sits in `entries`, so a theme's hundreds of
    /// definitions cost no more than a linear scan of its text.
    positions: BTreeMap<String, usize>,
    lines: BTreeMap<String, usize>,
}

impl RawVariables {
    fn define(&mut self, name: String, value: String, line: usize) {
        self.lines.insert(name.clone(), line);
        match self.positions.get(&name) {
            Some(&position) => self.entries[position].1 = value,
            None => {
                self.positions.insert(name.clone(), self.entries.len());
                self.entries.push((name, value));
            }
        }
    }

    fn get(&self, name: &str) -> Option<&str> {
        let &position = self.positions.get(name)?;
        Some(self.entries[position].1.as_str())
    }

    /// Every `$name: value;` in `text`, with the line each was defined on.
    fn collect(&mut self, text: &str) {
        let source = blank_comments(text);
        // Lines counted on from the previous definition, not from the top:
        // counting from the top for each is quadratic in a palette sheet.
        let (mut line, mut counted) = (1, 0);
        for definition in find_variables(&source) {
            line += source[counted..definition.start].matches('\n').count();
            counted = definition.start;
            self.define(definition.name, definition.value, line);
        }
    }

    /// Chase `$a: $b` chains, refusing cycles and undefined names.
    fn resolve(&self, filename: &str) -> Result<BTreeMap<String, String>, StylesheetError> {
        let mut resolved = BTreeMap::new();
        for (key, value) in &self.entries {
            let line = self.lines.get(key).copied().unwrap_or(0);
            let mut value = value.as_str();
            let mut seen = BTreeSet::from([key.as_str()]);
            while let Some(reference) = value.strip_prefix('$') {
                if seen.contains(reference) {
                    return Err(StylesheetError::new(
                        format!("variable ${key} is defined in terms of itself"),
                        line,
                        filename,
                    ));
                }
                let Some(next) = self.get(reference) else {
                    return Err(StylesheetError::new(
                        format!("undefined variable ${reference}"),
                        line,
                        filename,
                    ));
                };
                seen.insert(reference);
                value = next;
            }
            resolved.insert(key.clone(), value.to_string());
        }
        Ok(resolved)
    }
}

/// `#rrggbb`, as a colour.
fn hex_color(text: &str) -> Option<Color> {
    let digits = text.strip_prefix('#')?;
    if digits.len() != 6 || !digits.chars().all(|char| char.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |index: usize| u8::from_str_radix(&digits[index..index + 2], 16).ok();
    Some(Color::Rgb(channel(0)?, channel(2)?, channel(4)?))
}

/// `rgb(r, g, b)` as three numbers, each possibly out of range.
fn rgb_channels(text: &str) -> Option<[u64; 3]> {
    let inner = text.strip_prefix("rgb(")?.strip_suffix(')')?;
    let mut channels = [0; 3];
    let mut pieces = inner.split(',');
    for channel in &mut channels {
        let piece = pieces.next()?.trim();
        if piece.is_empty() || !piece.chars().all(|char| char.is_ascii_digit()) {
            return None;
        }
        *channel = piece.parse().unwrap_or(u64::MAX);
    }
    pieces.next().is_none().then_some(channels)
}

/// One declaration value, as the literal it denotes.
///
/// Substitution happens first, so a variable may hold any of the forms below
/// -- and by the time this returns, nothing downstream ever sees a `$name`.
pub fn parse_value(
    key: &str,
    text: &str,
    variables: &BTreeMap<String, String>,
    line: usize,
    filename: &str,
) -> Result<Value, StylesheetError> {
    let mut text = text.trim();
    if let Some(name) = text.strip_prefix('$') {
        let Some(value) = variables.get(name) else {
            return Err(StylesheetError::new(
                format!("undefined variable ${name}"),
                line,
                filename,
            ));
        };
        text = value.trim();
    }
    let unreadable = || {
        StylesheetError::new(
            format!("cannot read value '{text}' for {key}"),
            line,
            filename,
        )
    };
    let is_style = is_style_field(key);
    let is_color = COLOR_FIELDS.contains(&key);

    if text == "true" || text == "false" {
        // A flag in a colour field would mean nothing to the terminal.
        if is_color {
            return Err(unreadable());
        }
        return Ok(Value::Flag(text == "true"));
    }
    if !text.is_empty() && text.chars().all(|char| char.is_ascii_digit()) {
        let number = text.parse::<u64>().ok();
        if is_style {
            if number.is_none_or(|number| number > 255) {
                return Err(StylesheetError::new(
                    format!("palette index {text} is above 255"),
                    line,
                    filename,
                ));
            }
            if !is_color {
                return Err(unreadable());
            }
            return Ok(Value::Color(
                number.map(|number| Color::Indexed(number as u8)),
            ));
        }
        return number.map(Value::Number).ok_or_else(unreadable);
    }

    if !is_style {
        // A widget property.  A bare keyword is its own value here -- what
        // `single` *means* belongs to the widget that reads it -- but whether
        // this widget accepts that keyword at all is answered by
        // `check_value` against what the widget declared.
        if is_keyword(text) {
            return Ok(Value::Keyword(text.to_string()));
        }
        return Err(unreadable());
    }

    if text == "default" {
        if !is_color {
            return Err(StylesheetError::new(
                format!(
                    "'default' is only meaningful on fg and bg, not {key}; a flag turns off with 'false'"
                ),
                line,
                filename,
            ));
        }
        return Ok(Value::Color(None));
    }
    if !is_color {
        return Err(unreadable());
    }
    if let Some((_, index)) = COLOR_NAMES.iter().find(|(name, _)| *name == text) {
        return Ok(Value::Color(Some(Color::Indexed(*index))));
    }
    if let Some(color) = hex_color(text) {
        return Ok(Value::Color(Some(color)));
    }
    if let Some(channels) = rgb_channels(text) {
        if channels.iter().any(|channel| *channel > 255) {
            return Err(StylesheetError::new(
                format!("'{text}' has a channel above 255"),
                line,
                filename,
            ));
        }
        let [red, green, blue] = channels.map(|channel| channel as u8);
        return Ok(Value::Color(Some(Color::Rgb(red, green, blue))));
    }
    Err(unreadable())
}

fn parse_declarations(
    body: &str,
    variables: &BTreeMap<String, String>,
    line: usize,
    filename: &str,
) -> Result<Declarations, StylesheetError> {
    read_declarations(body, variables, line, filename, false)
}

/// What [`parse_declarations`] does, or with `defer` set, the same reading
/// with every `$name` the variables do not hold passed over rather than
/// refused -- see [`check_declarations`].
fn read_declarations(
    body: &str,
    variables: &BTreeMap<String, String>,
    line: usize,
    filename: &str,
    defer: bool,
) -> Result<Declarations, StylesheetError> {
    let mut declarations = Declarations::new();
    for part in body.split(';') {
        if part.trim().is_empty() {
            continue;
        }
        let Some((key, value)) = part.split_once(':') else {
            return Err(StylesheetError::new(
                format!(
                    "'{}' is not a declaration; expected 'property: value'",
                    part.trim()
                ),
                line,
                filename,
            ));
        };
        let key = key.trim();
        if !is_style_field(key) && declared_property(key).is_none() {
            return Err(StylesheetError::new(
                format!("unknown property '{key}'"),
                line,
                filename,
            ));
        }
        if defer
            && let Some(name) = value.trim().strip_prefix('$')
            && !variables.contains_key(name)
        {
            // An unresolved reference: what it will hold is not knowable
            // yet, so there is nothing to hold against the vocabulary.  The
            // key was checked above, which is the half that needs no sheet.
            continue;
        }
        let value = parse_value(key, value, variables, line, filename)?;
        declarations.insert(key, check_value(key, value, line, filename)?);
    }
    Ok(declarations)
}

/// Read a declaration set for its grammar alone, resolving no variable.
///
/// What a code generator asks of a markup `style:` block before any sheet
/// has been loaded: every property name is held against the same union
/// [`parse`] checks -- the `Style` fields and whatever widgets have declared
/// -- and every literal value against the same grammar and vocabulary, while
/// a `$name` is passed over because what it will hold is not knowable yet.
/// The error names `filename` and `line`, which is the half
/// [`Declarations::parse`] cannot do: it is for an inline string arriving at
/// run time and has no position to give.
///
/// Returns nothing.  The declarations it read would be half-resolved, and a
/// caller that wanted them would have to know which half.
pub fn check_declarations(text: &str, line: usize, filename: &str) -> Result<(), StylesheetError> {
    read_declarations(text, &BTreeMap::new(), line, filename, true).map(|_| ())
}

/// The argument of one `:not(..)`: a single compound, and a plain one.
///
/// One compound because a combinator inside would have to be matched against
/// a chain the negation cannot see, and CSS 3 drew the line in the same
/// place.  Several things to exclude are written `:not(.a):not(.b)`.
fn parse_negation(text: &str, line: usize, filename: &str) -> Result<Compound, StylesheetError> {
    if text.is_empty() {
        return Err(StylesheetError::new(
            "':not()' needs a selector",
            line,
            filename,
        ));
    }
    let compound = parse_compound(text, line, filename)?;
    if compound.part.is_some() {
        return Err(StylesheetError::new(
            format!(
                "':not({text})' names a part; write the part outside it, as '::part:not(:state)'"
            ),
            line,
            filename,
        ));
    }
    Ok(compound)
}

/// Every `:not(..)` argument in `text` that holds no parenthesis -- Python's
/// `:not\(([^()]*)\)`, found anywhere.
fn negation_arguments(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(":not(") {
        let after = &rest[at + 5..];
        match after.find([')', '(']) {
            Some(end) if after[end..].starts_with(')') => {
                found.push(&after[..end]);
                rest = &after[end + 1..];
            }
            Some(end) => rest = &after[end..],
            None => break,
        }
    }
    found
}

fn parse_compound(text: &str, line: usize, filename: &str) -> Result<Compound, StylesheetError> {
    let unreadable =
        || StylesheetError::new(format!("cannot read selector '{text}'"), line, filename);
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;

    // `Panel`, or `*` for anything.
    let mut type_name = None;
    if chars.first() == Some(&'*') {
        index = 1;
    } else if chars.first().is_some_and(|&char| is_name_start(char)) {
        while index < chars.len() && is_word(chars[index]) {
            index += 1;
        }
        type_name = Some(chars[..index].iter().collect::<String>());
    }
    let mut compound = Compound {
        type_name,
        ..Compound::default()
    };

    let mut has_pieces = false;
    while index < chars.len() {
        if chars[index] == ':' && chars[index + 1..].starts_with(&['n', 'o', 't', '(']) {
            // `:not(..)`, whose argument holds no parenthesis: a nested
            // `:not` cannot be read at all, as in Python's pattern.
            let open = index + 5;
            let close = chars[open..]
                .iter()
                .position(|&char| char == ')')
                .map(|at| open + at)
                .ok_or_else(unreadable)?;
            let argument: String = chars[open..close].iter().collect();
            if argument.contains('(') {
                return Err(unreadable());
            }
            index = close + 1;
            has_pieces = true;
            let inner = parse_negation(&argument, line, filename)?;
            let Some(part) = &compound.part else {
                compound.negated.push(inner);
                continue;
            };
            // After a `::part` the negation is about the part, which carries
            // classes and states and nothing else.
            if inner.type_name.is_some() || inner.name.is_some() {
                return Err(StylesheetError::new(
                    format!("':not({argument})' after '::{part}' may only name classes and states"),
                    line,
                    filename,
                ));
            }
            compound.part_negated.push(Compound {
                part_classes: inner.classes,
                part_states: inner.states,
                ..Compound::default()
            });
            continue;
        }
        let sigil = if chars[index] == ':' && chars.get(index + 1) == Some(&':') {
            index += 2;
            "::"
        } else if matches!(chars[index], '#' | '.' | ':') {
            index += 1;
            match chars[index - 1] {
                '#' => "#",
                '.' => ".",
                _ => ":",
            }
        } else {
            return Err(unreadable());
        };
        let start = index;
        while index < chars.len() && (is_word(chars[index]) || chars[index] == '-') {
            index += 1;
        }
        if index == start {
            return Err(unreadable());
        }
        has_pieces = true;
        let word: String = chars[start..index].iter().collect();
        let in_part = compound.part.is_some();
        match sigil {
            "::" => {
                if in_part {
                    return Err(StylesheetError::new(
                        format!("'{text}' names more than one part"),
                        line,
                        filename,
                    ));
                }
                compound.part = Some(word);
            }
            "#" => compound.name = Some(word),
            "." if in_part => _ = compound.part_classes.insert(word),
            "." => _ = compound.classes.insert(word),
            // After a `::part` a state belongs to the part, which is what
            // lets `Panel:active::row:selected` say two different things.
            _ if in_part => _ = compound.part_states.insert(word),
            _ => _ = compound.states.insert(word),
        }
    }
    if compound.type_name.is_none() && chars.first() != Some(&'*') && !has_pieces {
        return Err(unreadable());
    }
    Ok(compound)
}

fn parse_selector(text: &str, line: usize, filename: &str) -> Result<Selector, StylesheetError> {
    for argument in negation_arguments(text) {
        // Refused here, before the split below would turn `:not(A > B)` into
        // three compounds and a confusing complaint about the first.
        if argument.contains('>') || argument.contains(char::is_whitespace) {
            return Err(StylesheetError::new(
                format!(
                    "':not({argument})' takes one compound, with no combinator; write ':not(.a):not(.b)' to exclude several"
                ),
                line,
                filename,
            ));
        }
    }
    let spaced = text.replace('>', " > ");
    let tokens: Vec<&str> = spaced.split_whitespace().collect();
    if tokens.is_empty() {
        return Err(StylesheetError::new("empty selector", line, filename));
    }

    let mut compounds: Vec<Compound> = Vec::new();
    // `joins[i]` relates `compounds[i]` to `compounds[i + 1]`.  Keeping it
    // that way round is the whole subtlety: a combinator read from the source
    // sits *before* the compound that follows it, but matching walks outwards
    // from the subject and needs to know how each ancestor relates to what
    // came after it.  Attaching it to the following compound instead silently
    // turns every `>` into a descendant match.
    let mut joins: Vec<Combinator> = Vec::new();
    let mut pending: Option<Combinator> = None;
    for token in tokens {
        if token == ">" {
            if pending.is_some() || compounds.is_empty() {
                return Err(StylesheetError::new(
                    format!("misplaced '>' in selector '{text}'"),
                    line,
                    filename,
                ));
            }
            pending = Some(Combinator::Child);
            continue;
        }
        if !compounds.is_empty() {
            joins.push(pending.unwrap_or(Combinator::Descendant));
        }
        compounds.push(parse_compound(token, line, filename)?);
        pending = None;
    }
    if pending.is_some() {
        return Err(StylesheetError::new(
            format!("selector '{text}' ends with '>'"),
            line,
            filename,
        ));
    }

    let subject = compounds.pop().expect("at least one compound");
    if compounds.iter().any(|compound| compound.part.is_some()) {
        return Err(StylesheetError::new(
            "a part may only appear on the last compound of a selector",
            line,
            filename,
        ));
    }
    Ok(Selector {
        subject,
        ancestors: compounds.into_iter().zip(joins).collect(),
    })
}

/// Find a declaration block, `\{([^{}]*)\}`, at or after `from`: its
/// opening and closing brace.
///
/// Only the block is sought, not the selector in front of it: the selector is
/// simply the text since the previous block closed.  So a stray brace lands in
/// a selector, which [`parse_selector`] refuses with its line, rather than
/// needing a check of its own.
fn next_block(source: &str, from: usize) -> Option<(usize, usize)> {
    let bytes = source.as_bytes();
    let mut open = from + source[from..].find('{')?;
    loop {
        let close = open + 1 + source[open + 1..].find(['{', '}'])?;
        if bytes[close] == b'}' {
            return Some((open, close));
        }
        // A second `{` before any `}`: the block, if any, starts there.
        open = close;
    }
}

/// One sheet for [`read`]: a file, or text that is not on disk.
#[derive(Debug, Clone, Copy)]
pub enum Source<'a> {
    File(&'a Path),
    Text { name: &'a str, text: &'a str },
}

impl<'a> From<&'a Path> for Source<'a> {
    fn from(path: &'a Path) -> Source<'a> {
        Source::File(path)
    }
}

impl<'a> From<(&'a str, &'a str)> for Source<'a> {
    fn from((name, text): (&'a str, &'a str)) -> Source<'a> {
        Source::Text { name, text }
    }
}

/// Load sheets from disk, in order, and merge them.
///
/// A source is a `.nss` file, or a named text for one that is not on disk.
/// Order is load order, so the theming story is just `read(&[default_path,
/// user_theme_path])`: the later file redefines the variables the earlier
/// one's rules use, and wins any tie without having to out-specify anything.
pub fn read(sources: &[Source<'_>]) -> Result<Stylesheet, StylesheetError> {
    let mut sheets: Vec<(String, String)> = Vec::new();
    for source in sources {
        match source {
            Source::Text { name, text } => sheets.push((name.to_string(), text.to_string())),
            Source::File(path) => {
                let name = path.display().to_string();
                match std::fs::read_to_string(path) {
                    Ok(text) => sheets.push((name, text)),
                    Err(problem) => {
                        return Err(StylesheetError::new(
                            format!("cannot read {name}: {}", io_error_text(&problem)),
                            0,
                            &name,
                        ));
                    }
                }
            }
        }
    }
    let borrowed: Vec<(&str, &str)> = sheets
        .iter()
        .map(|(name, text)| (name.as_str(), text.as_str()))
        .collect();
    load(&borrowed)
}

/// The text of an I/O error without Rust's " (os error N)" suffix, as
/// Python's `strerror` gives it.
fn io_error_text(error: &std::io::Error) -> String {
    let text = error.to_string();
    match text.find(" (os error") {
        Some(end) => text[..end].to_string(),
        None => text,
    }
}

/// [`parse_source`], but against an already-merged variable table.
/// A selector list, split on the commas that are not inside `:not(..)`.
///
/// A comma inside is refused rather than supported: `:not(.a, .b)` is CSS 4,
/// and `:not(.a):not(.b)` already says it.
fn split_group<'a>(
    selectors: &'a str,
    line: usize,
    filename: &str,
) -> Result<Vec<&'a str>, StylesheetError> {
    let (mut pieces, mut depth, mut start) = (Vec::new(), 0i32, 0);
    for (index, char) in selectors.char_indices() {
        match char {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth != 0 => {
                return Err(StylesheetError::new(
                    "':not()' takes one compound; write ':not(.a):not(.b)' to exclude several",
                    line,
                    filename,
                ));
            }
            ',' => {
                pieces.push(&selectors[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    pieces.push(&selectors[start..]);
    Ok(pieces)
}

fn parse_with(
    text: &str,
    filename: &str,
    variables: &BTreeMap<String, String>,
    order: usize,
) -> Result<Stylesheet, StylesheetError> {
    let mut source = blank_comments(text);
    for definition in find_variables(&source.clone()).into_iter().rev() {
        blank(&mut source, definition.start, definition.end);
    }

    let mut rules = Vec::new();
    let mut consumed = 0;
    while let Some((open, close)) = next_block(&source, consumed) {
        // Everything since the previous block closed is this block's
        // selector list.
        let selectors = &source[consumed..open];
        consumed = close + 1;
        let line = line_of(&source, open + 1);
        let declarations = parse_declarations(&source[open + 1..close], variables, line, filename)?;
        for piece in split_group(selectors, line, filename)? {
            if piece.trim().is_empty() {
                return Err(StylesheetError::new(
                    "empty selector in a group",
                    line,
                    filename,
                ));
            }
            rules.push(Rule {
                selector: parse_selector(piece.trim(), line, filename)?,
                declarations: declarations.clone(),
                order: order + rules.len(),
                line,
            });
        }
    }
    let rest = source[consumed..].trim();
    if !rest.is_empty() {
        return Err(StylesheetError::new(
            format!("stray text '{rest}' outside a rule"),
            line_of(&source, consumed),
            filename,
        ));
    }
    Ok(Stylesheet {
        rules,
        variables: variables.clone(),
    })
}

/// Read one sheet.
pub fn parse(text: &str) -> Result<Stylesheet, StylesheetError> {
    parse_source(text, DEFAULT_FILENAME, 0)
}

/// Read one sheet, naming it `filename` in errors.
///
/// `order` offsets the rule numbering so several sheets keep their load order
/// when merged -- which is what makes a theme sheet loaded last win a tie
/// without needing to out-specify anything.
pub fn parse_source(
    text: &str,
    filename: &str,
    order: usize,
) -> Result<Stylesheet, StylesheetError> {
    let mut raw = RawVariables::default();
    raw.collect(text);
    parse_with(text, filename, &raw.resolve(filename)?, order)
}

/// Merge several sheets, given as `(filename, text)` pairs, in load order.
///
/// Variables merge with later definitions winning, and are then resolved for
/// every sheet at once -- so a theme may redefine a name the default sheet's
/// rules use.  Rule order continues across sheets, which is what the
/// tie-break rests on.
pub fn load(sheets: &[(&str, &str)]) -> Result<Stylesheet, StylesheetError> {
    let mut raw = RawVariables::default();
    for (_, text) in sheets {
        raw.collect(text); // later sheets win, which is the theme
    }
    let last = sheets
        .last()
        .map_or(DEFAULT_FILENAME, |(filename, _)| filename);
    let merged = raw.resolve(last)?;

    let mut rules = Vec::new();
    for (filename, text) in sheets {
        let sheet = parse_with(text, filename, &merged, rules.len())?;
        rules.extend(sheet.rules);
    }
    Ok(Stylesheet {
        rules,
        variables: merged,
    })
}
