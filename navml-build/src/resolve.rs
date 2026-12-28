//! Turning a document's names into what they name.
//!
//! Python's `navml/resolve.py`, which imports what a document names and asks
//! the live classes.  A build script has nothing to import, so this **reads**:
//! a `use` line is followed to the module it names, and the component there is
//! learnt from its own `.nml` (what markup declares), its hand-written `.rs`
//! (read by [`crate::source`]), or both -- and from
//! [`navkit::widget::GEOMETRY_FIELDS`] for what every widget has.  It is still
//! the only module that reads a file the document did not name itself, so the
//! checks and the emitter ask a [`Resolved`] rather than reading anything, and
//! a test can exercise the emitter against a document alone.
//!
//! **Where a path leads** is configured, not guessed: a [`Root`] says which
//! first segments (`crate`, `navml`) mean which source directory, and how
//! generated code spells that crate (`crate` inside it, `::navml` from a
//! test).  A path into any other crate leads to a type known only as a
//! widget -- its geometry, and nothing it emits -- and rustc checks the rest at
//! the generated line.
//!
//! Python refuses two failures here and leaves everything else to
//! [`crate::checks`]: an import that does not import, and a type the document
//! names that its imports do not bind.  Rust can refuse the first only for a
//! path it can read -- a module of a configured root with no file -- and the
//! second exactly as Python does.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use navkit::events::handler_name;
use navkit::stylesheet::Value;
use navkit::widget::GEOMETRY_FIELDS;

use crate::errors::MarkupError;
use crate::lexer::{Kind, lex};
use crate::parser::{Block, Directive, Document, StylePropertyDecl, parse_file};
use crate::source::{FieldKind, Method, SourceFile};

/// The type name every generated component answers to; see
/// `navml::component::TYPE_NAME`.
pub const COMPONENT: &str = "Component";

/// Where a path's first segment leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    /// The first segments meaning this crate: `crate`, and its own name.
    pub names: Vec<String>,
    /// Its `src` directory.
    pub directory: PathBuf,
    /// How generated code names the crate: `crate` from inside it.
    pub spelling: String,
}

impl Root {
    pub fn new(names: &[&str], directory: impl Into<PathBuf>, spelling: &str) -> Root {
        Root {
            names: names.iter().map(|name| name.to_string()).collect(),
            directory: directory.into(),
            spelling: spelling.to_string(),
        }
    }
}

/// What kind of value an attribute is, which decides how it is read and
/// written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttributeKind {
    /// A field of the widget's `Geometry`.
    Geometry,
    /// A `property` or `alias` the widget's markup declares: a `Reactive`
    /// field of its `<Name>Markup`.
    Declared,
    /// A field of the hand-written half.
    Field(FieldKind),
    /// A `StyleProperty`: authored in a sheet, read with `property`.
    StyleProperty,
}

/// One attribute an expression may name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    pub name: String,
    pub kind: AttributeKind,
    /// The value's type as generated code can spell it, when it is known.
    pub type_name: Option<String>,
    pub is_computed: bool,
    /// A style property's constructor, spelled for generated code.
    pub constructor: Option<String>,
}

impl Attribute {
    /// Whether it holds a cell a binding can be installed on.
    pub fn is_reactive(&self) -> bool {
        matches!(
            self.kind,
            AttributeKind::Geometry
                | AttributeKind::Declared
                | AttributeKind::Field(FieldKind::Reactive)
                | AttributeKind::Field(FieldKind::Computed)
        )
    }
}

/// An event a component emits or declares.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Event {
    /// The handler a markup line gives for it: `on_click`.
    pub handler: String,
    /// Its type, spelled for generated code.
    pub path: String,
}

/// A type a document names, as far as reading could learn it.
#[derive(Debug, Clone, Default)]
pub struct Component {
    pub name: String,
    /// Whether any file was found for it.  An unknown type is a widget with
    /// its geometry and nothing else, for rustc to check.
    pub is_known: bool,
    /// Whether it is a widget at all, where that could be read.
    pub is_widget: bool,
    /// Whether it was written in markup.
    pub is_markup: bool,
    /// Its module, spelled for generated code.
    pub module: Option<String>,
    pub attributes: BTreeMap<String, Attribute>,
    pub events: Vec<Event>,
    /// Its own name, then its bases', most specific first.
    pub type_names: Vec<String>,
    /// Methods its hand-written half defines, its bases' included.
    pub methods: BTreeMap<String, Method>,
    /// The parameters of its `insert`, where they could be read.
    pub insert: Option<Vec<String>>,
}

impl Component {
    /// A type nothing could be read about.
    fn unknown(name: &str) -> Component {
        Component {
            name: name.to_string(),
            is_widget: true,
            attributes: geometry(),
            type_names: vec![name.to_string()],
            ..Component::default()
        }
    }

    pub fn emitted(&self) -> &[Event] {
        &self.events
    }

    /// Which class owns the handler `name`, where owning it makes a markup
    /// line for it a mistake: a line is installed on the one widget and
    /// replaces the method, silently.
    pub fn implements(&self, name: &str) -> bool {
        self.methods.contains_key(name)
    }
}

/// The style properties navkit gives every widget: what Python's `Widget`
/// declares, and navkit registers from the start.
pub const WIDGET_STYLE_PROPERTIES: [(&str, &str); 2] = [
    ("border", "::navkit::widget::BORDER"),
    ("caret", "::navkit::widget::CARET"),
];

/// The geometry every widget has, Python's `declarations(Widget)`.
fn geometry() -> BTreeMap<String, Attribute> {
    let style = WIDGET_STYLE_PROPERTIES.iter().map(|(name, constant)| {
        (
            name.to_string(),
            Attribute {
                name: name.to_string(),
                kind: AttributeKind::StyleProperty,
                type_name: Some("::navkit::stylesheet::Value".to_string()),
                is_computed: true,
                constructor: Some(constant.to_string()),
            },
        )
    });
    GEOMETRY_FIELDS
        .iter()
        .filter(|field| field.name != "parent")
        .map(|field| {
            (
                field.name.to_string(),
                Attribute {
                    name: field.name.to_string(),
                    kind: AttributeKind::Geometry,
                    type_name: Some(field.type_name.to_string()),
                    is_computed: field.is_computed,
                    constructor: None,
                },
            )
        })
        .chain(style)
        .collect()
}

/// The handlers navkit's input events answer to, by the type of each.
pub const INPUT_EVENTS: [(&str, &str); 3] = [
    ("on_key", "::navkit::events::KeyEvent"),
    ("on_mouse_click", "::navkit::events::MouseClickEvent"),
    ("on_double_click", "::navkit::events::DoubleClickEvent"),
];

/// Reads components, once each, and remembers every event it has seen.
pub struct Resolver {
    roots: Vec<Root>,
    cache: RefCell<BTreeMap<(PathBuf, String), Rc<Component>>>,
    resolving: RefCell<BTreeSet<(PathBuf, String)>>,
    /// Every handler name an event answers to, to the events answering it:
    /// navkit's input events, and every event of every component read.
    live: RefCell<BTreeMap<String, BTreeSet<String>>>,
}

/// The root of a document lying under none of them.
const UNLOCATED: usize = usize::MAX;

/// A module of a root: the files that may hold it, and how it is spelled.
#[derive(Debug, Clone)]
struct Module {
    root: usize,
    segments: Vec<String>,
}

impl Resolver {
    pub fn new(roots: Vec<Root>) -> Resolver {
        // Paths are compared by component, so a `..` in either would hide
        // a document from the root that holds it.
        let roots = roots
            .into_iter()
            .map(|root| Root {
                directory: canonical(&root.directory),
                ..root
            })
            .collect();
        let live = INPUT_EVENTS
            .iter()
            .map(|(handler, path)| (handler.to_string(), BTreeSet::from([path.to_string()])))
            .collect();
        Resolver {
            roots,
            cache: RefCell::default(),
            resolving: RefCell::default(),
            live: RefCell::new(live),
        }
    }

    /// Every handler a known event answers to, with the events answering it.
    pub fn live(&self) -> BTreeMap<String, BTreeSet<String>> {
        self.live.borrow().clone()
    }

    fn learn(&self, events: &[Event]) {
        let mut live = self.live.borrow_mut();
        for event in events {
            live.entry(event.handler.clone())
                .or_default()
                .insert(event.path.clone());
        }
    }

    /// The root and module a source path lies in, if a root holds it.
    fn locate(&self, path: &Path) -> Option<Module> {
        let path = &canonical(path);
        for (index, root) in self.roots.iter().enumerate() {
            let Ok(relative) = path.strip_prefix(&root.directory) else {
                continue;
            };
            let mut segments: Vec<String> = relative
                .with_extension("")
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect();
            if segments
                .last()
                .is_some_and(|last| last == "mod" || last == "lib" || last == "main")
            {
                segments.pop();
            }
            return Some(Module {
                root: index,
                segments,
            });
        }
        None
    }

    fn spell(&self, module: &Module) -> String {
        let mut spelled = self.roots[module.root].spelling.clone();
        for segment in &module.segments {
            spelled.push_str("::");
            spelled.push_str(segment);
        }
        spelled
    }

    /// The `.nml` and `.rs` that may hold `module`.
    fn files(&self, module: &Module) -> (PathBuf, Vec<PathBuf>) {
        let mut base = self.roots[module.root].directory.clone();
        if module.segments.is_empty() {
            return (
                base.join("lib.nml"),
                vec![base.join("lib.rs"), base.join("main.rs")],
            );
        }
        for segment in &module.segments {
            base.push(segment);
        }
        // **A component is a module, never a directory.**  Rust reads a
        // module from `button.rs` or from `button/mod.rs`, and the second is
        // the component directory whose `mod.rs` only re-exports -- so a flat
        // `button.nml` beside `button/` is stale (an untracked copy, or one a
        // move left behind), and reading it would resolve every
        // `use crate::widgets::dialog::button::Button` against markup from before the
        // move, with no error.  Such a module's markup is looked for inside
        // the directory, as `mod.nml`, which no document is named; the
        // re-export is then followed to the real one.
        let markup = if base.join("mod.rs").exists() {
            base.join("mod.nml")
        } else {
            base.with_extension("nml")
        };
        (markup, vec![base.with_extension("rs"), base.join("mod.rs")])
    }

    /// Whether `module` has any file.
    fn exists(&self, module: &Module) -> bool {
        let (markup, sources) = self.files(module);
        markup.exists() || sources.iter().any(|path| path.exists())
    }

    /// `path`, written in the module `context`, as a module and a final name;
    /// `None` when it leads out of every root.
    fn split(&self, path: &str, context: &Module) -> Option<(Module, String)> {
        let segments: Vec<&str> = path.split("::").filter(|s| !s.is_empty()).collect();
        let (name, head) = segments.split_last()?;
        let located = context.root != UNLOCATED;
        if !located
            && matches!(
                head.first().copied(),
                Some("crate" | "self" | "super") | None
            )
        {
            // A document under no root has no crate to be relative to.
            return None;
        }
        let mut module = match head.first().copied() {
            Some("crate") => Module {
                root: context.root,
                segments: Vec::new(),
            },
            Some("self") => context.clone(),
            Some("super") => {
                let mut parent = context.clone();
                parent.segments.pop();
                parent
            }
            Some(first) => {
                // A child module of the context first, as Rust 2018 reads a
                // relative path; then a configured crate.
                let mut child = context.clone();
                child.segments.push(first.to_string());
                if located && self.exists(&child) {
                    context.clone()
                } else {
                    let root = self
                        .roots
                        .iter()
                        .position(|root| root.names.iter().any(|n| n == first))?;
                    let mut module = Module {
                        root,
                        segments: Vec::new(),
                    };
                    module.segments.extend(
                        head.iter()
                            .skip(1)
                            .filter(|s| !matches!(**s, "self"))
                            .map(|s| s.to_string()),
                    );
                    return Some((module, name.to_string()));
                }
            }
            None => context.clone(),
        };
        let skip = usize::from(matches!(
            head.first().copied(),
            Some("crate" | "self" | "super")
        ));
        for segment in head.iter().skip(skip) {
            if *segment == "super" {
                module.segments.pop();
            } else if *segment != "self" {
                module.segments.push(segment.to_string());
            }
        }
        Some((module, name.to_string()))
    }

    /// `path`, written in `context`, spelled for generated code.
    fn spell_path(&self, path: &str, context: &Module) -> String {
        match self.split(path, context) {
            Some((module, name)) => format!("{}::{name}", self.spell(&module)),
            None if path.starts_with("::") => path.to_string(),
            None => format!("::{path}"),
        }
    }

    /// The `.nml` an import of `path`, written in the document at
    /// `document`, leads to -- whether or not it exists.  Used to order a
    /// build; `None` for a path out of every root.
    pub fn document_for(&self, path: &str, document: &Path) -> Option<PathBuf> {
        let module = self.locate(document)?;
        let has_sibling = document.with_extension("rs").exists();
        let context = self.generated_module(&module, has_sibling);
        let (target, name) = self.split(path, &context)?;
        let (markup, sources) = self.files(&target);
        if markup.exists() {
            return Some(markup);
        }
        // A re-export, `pub use button::Button;` in `widgets/dialog/button/mod.rs`
        // or `widgets/mod.rs`: one
        // step, which is what a build needs to order the documents.
        let source = sources.iter().find(|path| path.exists())?;
        let source = SourceFile::read(source).ok().flatten()?;
        let (reexported, _) = source.imports.get(&name)?;
        let (target, _) = self.split(reexported, &target)?;
        Some(self.files(&target).0)
    }

    /// The type `path` names, written in the module `context`.
    pub fn component_at(&self, path: &str, context: &Path) -> Result<Rc<Component>, String> {
        let Some(context) = self.locate(context) else {
            let name = path.rsplit("::").next().unwrap_or(path);
            return Ok(Rc::new(Component::unknown(name)));
        };
        self.component(path, &context, 0)
    }

    fn component(
        &self,
        path: &str,
        context: &Module,
        depth: usize,
    ) -> Result<Rc<Component>, String> {
        let Some((module, name)) = self.split(path, context) else {
            let name = path.rsplit("::").next().unwrap_or(path);
            return Ok(Rc::new(Component::unknown(name)));
        };
        if !self.exists(&module) {
            return Err(format!("{path} names no module navml can read"));
        }
        let (markup, sources) = self.files(&module);
        let key = (markup.clone(), name.clone());
        if let Some(found) = self.cache.borrow().get(&key) {
            return Ok(found.clone());
        }
        if !self.resolving.borrow_mut().insert(key.clone()) {
            return Err(format!(
                "{name} is reached again while it is being read: documents import each other"
            ));
        }
        let result = self.read_component(&module, &name, &markup, &sources, depth);
        self.resolving.borrow_mut().remove(&key);
        let component = Rc::new(result?);
        self.learn(&component.events);
        self.cache.borrow_mut().insert(key, component.clone());
        Ok(component)
    }

    fn read_component(
        &self,
        module: &Module,
        name: &str,
        markup: &Path,
        sources: &[PathBuf],
        depth: usize,
    ) -> Result<Component, String> {
        let source = sources
            .iter()
            .find(|path| path.exists())
            .map(|path| SourceFile::read(path))
            .transpose()
            .map_err(|error| error.to_string())?
            .flatten();
        if markup.exists() {
            let document = parse_file(markup).map_err(|error| error.to_string())?;
            if document.root.type_name == name {
                let resolved = self
                    .document(&document, markup, source.as_ref(), depth + 1)
                    .map_err(|error| error.to_string())?;
                return Ok(resolved.component);
            }
        }
        let Some(source) = source else {
            return Err(format!("{name} is not declared in {}", self.spell(module)));
        };
        if let Some(found) = source.component(name) {
            return Ok(self.rust_only(name, found, &source, module, depth));
        }
        // A re-export -- `pub use button::Button;` in a component
        // directory's `mod.rs`, or in `widgets/mod.rs` -- is
        // followed to where the type really is.
        if let Some((path, _)) = source.imports.get(name)
            && depth < 16
        {
            return self
                .component(path, module, depth + 1)
                .map(|found| (*found).clone());
        }
        Err(format!("{name} is not declared in {}", self.spell(module)))
    }

    /// A Rust-only type, from what its `.rs` spells.
    fn rust_only(
        &self,
        name: &str,
        found: &crate::source::SourceType,
        source: &SourceFile,
        module: &Module,
        depth: usize,
    ) -> Component {
        let mut component = Component {
            name: name.to_string(),
            is_known: true,
            is_widget: found.is_widget,
            module: Some(self.spell(module)),
            attributes: geometry(),
            type_names: if found.type_names.is_empty() {
                vec![name.to_string()]
            } else {
                found.type_names.clone()
            },
            methods: found.methods.clone(),
            insert: found.insert.clone(),
            ..Component::default()
        };
        self.add_source(&mut component, found, source, module);
        self.add_deref_target(&mut component, found, source, module, depth);
        component
    }

    /// What a Rust-only widget reads through its `Deref` target, as Python's
    /// subclass inherits its base's attributes: `TreeView`'s `framed` is its
    /// `ListViewer`'s.  Its own win, and a target navml cannot read (another
    /// crate, a type of the same file) adds nothing.
    fn add_deref_target(
        &self,
        component: &mut Component,
        found: &crate::source::SourceType,
        source: &SourceFile,
        module: &Module,
        depth: usize,
    ) {
        let Some(written) = &found.deref_target else {
            return;
        };
        let head = written.split("::").next().unwrap_or(written);
        let Some((path, _)) = source.imports.get(head) else {
            return;
        };
        let full = format!("{path}{}", &written[head.len()..]);
        if depth >= 16 {
            return;
        }
        let Ok(target) = self.component(&full, module, depth + 1) else {
            return;
        };
        if !target.is_widget {
            return;
        }
        for (name, attribute) in &target.attributes {
            component
                .attributes
                .entry(name.clone())
                .or_insert_with(|| attribute.clone());
        }
        component.events.extend(target.events.iter().cloned());
        component.events.sort();
        component.events.dedup();
    }

    /// What the hand-written half adds: its fields, its style properties and
    /// the events `fn emits` names.
    fn add_source(
        &self,
        component: &mut Component,
        found: &crate::source::SourceType,
        source: &SourceFile,
        module: &Module,
    ) {
        for field in found.fields.values() {
            component.attributes.insert(
                field.name.clone(),
                Attribute {
                    name: field.name.clone(),
                    kind: AttributeKind::Field(field.kind.clone()),
                    type_name: Some(self.qualify(&field.type_text, source, module)),
                    is_computed: field.kind == FieldKind::Computed,
                    constructor: None,
                },
            );
        }
        for property in &found.style_properties {
            component.attributes.insert(
                property.key.clone(),
                Attribute {
                    name: property.key.clone(),
                    kind: AttributeKind::StyleProperty,
                    type_name: Some("::navkit::stylesheet::Value".to_string()),
                    is_computed: true,
                    constructor: Some(self.qualify(&property.constructor, source, module)),
                },
            );
        }
        for written in &found.emits {
            let path = self.event_path(written, source, module);
            let short = written.rsplit("::").next().unwrap_or(written);
            component.events.push(Event {
                handler: handler_name(short),
                path,
            });
        }
        component.events.sort();
        component.events.dedup();
    }

    /// An event type as `fn emits` wrote it, spelled for generated code.
    fn event_path(&self, written: &str, source: &SourceFile, module: &Module) -> String {
        let head = written.split("::").next().unwrap_or(written);
        if let Some((path, _)) = source.imports.get(head) {
            let rest = &written[head.len()..];
            return self.spell_path(&format!("{path}{rest}"), module);
        }
        if written.contains("::") {
            return self.spell_path(written, module);
        }
        format!("{}::{written}", self.spell(module))
    }

    /// A type written in `source`, every name it imports or declares spelled
    /// for generated code, which has none of its `use` items.
    fn qualify(&self, written: &str, source: &SourceFile, module: &Module) -> String {
        let imports: BTreeMap<String, String> = source
            .imports
            .iter()
            .map(|(name, (path, _))| (name.clone(), path.clone()))
            .collect();
        let declared: BTreeSet<String> = source
            .declared
            .iter()
            .chain(source.types.keys())
            .cloned()
            .collect();
        qualify_with(written, &imports, &declared, &self.spell(module), |path| {
            self.spell_path(path, module)
        })
    }

    /// Resolve the document at `path`, with its hand-written half read.
    pub fn resolve(&self, document: &Document, path: &Path) -> Result<Resolved, MarkupError> {
        let sibling = SourceFile::read(&path.with_extension("rs"))?;
        self.document(document, path, sibling.as_ref(), 0)
    }

    fn document(
        &self,
        document: &Document,
        path: &Path,
        sibling: Option<&SourceFile>,
        depth: usize,
    ) -> Result<Resolved, MarkupError> {
        let refuse =
            |message: String, line: usize| MarkupError::new(message, line, &document.filename);
        let module = self.locate(path).unwrap_or(Module {
            root: UNLOCATED,
            segments: Vec::new(),
        });
        let located = module.root != UNLOCATED;
        let imports: BTreeMap<String, (String, usize)> = document
            .imports
            .iter()
            .flat_map(|line| {
                line.paths
                    .iter()
                    .map(|(name, full)| (name.clone(), (full.clone(), line.line)))
            })
            .collect();
        // A `use` line into a configured crate must lead somewhere.
        let context = self.generated_module(&module, sibling.is_some());
        for line in &document.imports {
            for (_, full) in &line.paths {
                if let Some((target, _)) = self.split(full, &context)
                    && !self.exists(&target)
                {
                    return Err(refuse(
                        format!("{}: {full} names no module navml can read", line.source),
                        line.line,
                    ));
                }
            }
        }
        let lookup = |name: &str, line: usize| -> Result<Rc<Component>, MarkupError> {
            let Some((full, _)) = imports.get(name) else {
                let known: Vec<&str> = imports.keys().map(String::as_str).collect();
                let known = if known.is_empty() {
                    "nothing".to_string()
                } else {
                    known.join(", ")
                };
                return Err(refuse(
                    format!("{name} is not imported; this document imports {known}"),
                    line,
                ));
            };
            let found = self
                .component(full, &context, depth)
                .map_err(|message| refuse(message, line))?;
            if found.is_known && !found.is_widget {
                return Err(refuse(format!("{name} is not a widget type"), line));
            }
            Ok(found)
        };

        // Python's import block runs, so every event an imported class
        // declares is live before any line asks for one.  Reading each import
        // learns the same; what is not a component -- an event, a function
        // -- is passed over here and refused only where a block names it.
        for (full, _) in imports.values() {
            let _ = self.component(full, &context, depth);
        }

        let root = &document.root;
        let base = match &root.base {
            None => None,
            Some(name) if name == COMPONENT => {
                return Err(refuse(
                    format!(
                        "{name} is the base every generated component already has; write a bare \
                         {}: instead",
                        root.type_name
                    ),
                    root.line,
                ));
            }
            Some(name) => Some(lookup(name, root.line)?),
        };

        let blocks = root.walk();
        let mut classes: Vec<Rc<Component>> = Vec::with_capacity(blocks.len());
        classes.push(Rc::new(Component::default()));
        for block in blocks.iter().skip(1) {
            classes.push(lookup(&block.type_name, block.line)?);
        }
        let ids: BTreeMap<String, usize> = blocks
            .iter()
            .enumerate()
            .filter_map(|(index, block)| block.id.clone().map(|id| (id, index)))
            .collect();

        let spelled_module = located.then(|| self.spell(&module));
        let mut resolved = Resolved {
            document: document.clone(),
            sibling: sibling.cloned(),
            base,
            classes,
            ids,
            module: spelled_module,
            component: Component::default(),
            imports,
        };
        let component = self.own_component(&resolved, sibling, &module, located);
        resolved.classes[0] = Rc::new(component.clone());
        resolved.component = component;
        Ok(resolved)
    }

    /// Where a document's generated code lives: inside `<stem>_nml` when it
    /// has a hand-written half, which is the module its `self::` and
    /// `super::` are read against.
    fn generated_module(&self, module: &Module, has_sibling: bool) -> Module {
        let mut generated = module.clone();
        if has_sibling && let Some(last) = module.segments.last() {
            generated.segments.push(format!("{last}_nml"));
        }
        generated
    }

    /// The component a document declares, as another document sees it.
    fn own_component(
        &self,
        resolved: &Resolved,
        sibling: Option<&SourceFile>,
        module: &Module,
        located: bool,
    ) -> Component {
        let root = &resolved.document.root;
        let mut component = Component {
            name: root.type_name.clone(),
            is_known: true,
            is_widget: true,
            is_markup: true,
            module: resolved.module.clone(),
            attributes: geometry(),
            type_names: vec![root.type_name.clone()],
            insert: Some(vec!["tree".to_string(), "frame".to_string()]),
            ..Component::default()
        };
        if let Some(base) = &resolved.base {
            for (name, attribute) in &base.attributes {
                component.attributes.insert(name.clone(), attribute.clone());
            }
            component.events.extend(base.events.iter().cloned());
            component.type_names.extend(
                base.type_names
                    .iter()
                    .filter(|name| name.as_str() != COMPONENT)
                    .cloned(),
            );
            component.methods.extend(base.methods.clone());
        }
        for directive in &root.declarations {
            match directive {
                Directive::Property(declaration) => {
                    let type_name = resolved.declared_type(&declaration.expression).ok();
                    component.attributes.insert(
                        declaration.name.clone(),
                        Attribute {
                            name: declaration.name.clone(),
                            kind: AttributeKind::Declared,
                            type_name,
                            is_computed: false,
                            constructor: None,
                        },
                    );
                }
                Directive::Alias(declaration) => {
                    let target = resolved
                        .ids
                        .get(&declaration.target)
                        .map(|index| resolved.classes[*index].clone())
                        .and_then(|class| class.attributes.get(&declaration.attribute).cloned());
                    component.attributes.insert(
                        declaration.name.clone(),
                        Attribute {
                            name: declaration.name.clone(),
                            kind: AttributeKind::Declared,
                            type_name: target.and_then(|target| target.type_name),
                            is_computed: false,
                            constructor: None,
                        },
                    );
                }
                Directive::StyleProperty(declaration) => {
                    component.attributes.insert(
                        declaration.name.clone(),
                        Attribute {
                            name: declaration.name.clone(),
                            kind: AttributeKind::StyleProperty,
                            type_name: Some("::navkit::stylesheet::Value".to_string()),
                            is_computed: true,
                            constructor: Some(style_constructor(declaration)),
                        },
                    );
                }
                Directive::Event(declaration) => {
                    let path = match &resolved.module {
                        Some(module) => format!("{module}::{}", declaration.name),
                        None => declaration.name.clone(),
                    };
                    component.events.push(Event {
                        handler: handler_name(&declaration.name),
                        path,
                    });
                }
                // A model's lines: a document holding one is a model, which
                // `build::compile_document` hands to `model` instead.
                Directive::Field(_) | Directive::Index(_) => {}
            }
        }
        if let Some(sibling) = sibling
            && let Some(found) = sibling.component(&root.type_name)
        {
            component.methods.extend(found.methods.clone());
            if let Some(insert) = &found.insert {
                component.insert = Some(insert.clone());
            }
            if located {
                self.add_source(&mut component, found, sibling, module);
            }
        }
        component.events.sort();
        component.events.dedup();
        self.learn(&component.events);
        component
    }
}

/// `path` made absolute and free of `..`, where it exists.
fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// `written`, each name `imports` binds replaced by its path and each name
/// `declared` holds put in `module`.
pub(crate) fn qualify_with(
    written: &str,
    imports: &BTreeMap<String, String>,
    declared: &BTreeSet<String>,
    module: &str,
    spell: impl Fn(&str) -> String,
) -> String {
    let Ok(tokens) = lex(written) else {
        return written.to_string();
    };
    let chars: Vec<char> = written.chars().collect();
    let mut output = String::new();
    let mut cursor = 0;
    for (index, token) in tokens.iter().enumerate() {
        let previous = index.checked_sub(1).map(|at| &tokens[at]);
        let next = tokens.get(index + 1);
        if token.kind != Kind::Word || previous.is_some_and(|p| p.is("::") || p.is(".")) {
            continue;
        }
        let is_path_head = next.is_some_and(|n| n.is("::"));
        let replacement = if let Some(path) = imports.get(&token.text) {
            Some(spell(path))
        } else if !is_path_head && declared.contains(&token.text) {
            Some(format!("{module}::{}", token.text))
        } else if is_path_head && matches!(token.text.as_str(), "crate" | "self" | "super") {
            None
        } else if is_path_head && token.text.starts_with(|c: char| c.is_lowercase()) {
            Some(format!("::{}", token.text))
        } else {
            None
        };
        if let Some(replacement) = replacement {
            output.extend(&chars[cursor..token.start]);
            output.push_str(&replacement);
            cursor = token.end;
        }
    }
    output.extend(&chars[cursor..]);
    output
}

/// A `style_property` line as the `StyleProperty` it declares.
pub fn style_constructor(declaration: &StylePropertyDecl) -> String {
    let default = match &declaration.default {
        Value::Keyword(word) => format!("::navkit::stylesheet::PropertyDefault::Keyword({word:?})"),
        Value::Number(number) => format!("::navkit::stylesheet::PropertyDefault::Number({number})"),
        Value::Flag(flag) => format!("::navkit::stylesheet::PropertyDefault::Flag({flag})"),
        Value::Color(_) => {
            "::navkit::stylesheet::PropertyDefault::Keyword(\"default\")".to_string()
        }
    };
    let values = match &declaration.values {
        None => "::std::option::Option::None".to_string(),
        Some(values) => {
            let words: Vec<String> = values
                .iter()
                .map(|value| format!("{:?}", value_word(value)))
                .collect();
            format!("::std::option::Option::Some(&[{}])", words.join(", "))
        }
    };
    format!(
        "::navkit::stylesheet::StyleProperty {{ name: {:?}, default: {default}, values: {values} }}",
        declaration.name
    )
}

/// A value as the word a vocabulary holds.
pub fn value_word(value: &Value) -> String {
    match value {
        Value::Keyword(word) => word.clone(),
        Value::Number(number) => number.to_string(),
        Value::Flag(flag) => flag.to_string(),
        Value::Color(_) => "default".to_string(),
    }
}

/// A document, and everything about it that needed another file.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub document: Document,
    /// The hand-written half, read but never compiled.
    pub sibling: Option<SourceFile>,
    /// What the root block extends, when it names something.
    pub base: Option<Rc<Component>>,
    /// The component each block constructs, in [`Block::walk`] order; the
    /// root's is the one the document declares.
    pub classes: Vec<Rc<Component>>,
    /// Each id, to its block's index in walk order.
    pub ids: BTreeMap<String, usize>,
    /// The module the component lives in, spelled for generated code, when
    /// the document lies under a configured root.
    pub module: Option<String>,
    /// The component the document declares.
    pub component: Component,
    /// Every name the import block binds, to its full path and line.
    pub imports: BTreeMap<String, (String, usize)>,
}

impl Resolved {
    pub fn filename(&self) -> &str {
        &self.document.filename
    }

    pub fn blocks(&self) -> Vec<&Block> {
        self.document.root.walk()
    }

    /// The component the block at walk index `index` constructs.
    pub fn class_of(&self, index: usize) -> &Component {
        &self.classes[index]
    }

    /// Every attribute an expression inside the block at `index` may name
    /// bare.  For a child, what its type declares; for the root, what the base
    /// declares plus what the document itself does -- not the hand-written
    /// half's fields, which the markup half is built before.
    pub fn own(&self, index: usize) -> BTreeSet<String> {
        if index == 0 {
            let mut own: BTreeSet<String> = geometry().into_keys().collect();
            if let Some(base) = &self.base {
                own.extend(base.attributes.keys().cloned());
            }
            own.extend(
                self.document
                    .root
                    .declarations
                    .iter()
                    .filter(|d| !matches!(d, Directive::Event(_)))
                    .map(|d| d.name().to_string()),
            );
            return own;
        }
        self.classes[index].attributes.keys().cloned().collect()
    }

    /// The attribute `name` of the block at `index`, as it can be reached
    /// while the markup half is built.
    pub fn attribute(&self, index: usize, name: &str) -> Option<Attribute> {
        if index == 0 {
            if let Some(found) = self.component.attributes.get(name)
                && (found.kind != AttributeKind::Field(FieldKind::Reactive)
                    && found.kind != AttributeKind::Field(FieldKind::Computed)
                    && found.kind != AttributeKind::Field(FieldKind::Plain)
                    || self
                        .base
                        .as_ref()
                        .is_some_and(|base| base.attributes.contains_key(name)))
            {
                return Some(found.clone());
            }
            return None;
        }
        self.classes[index].attributes.get(name).cloned()
    }

    /// The type of a declaration's value, written in the generated module.
    ///
    /// Python annotates a literal's type and leaves the rest unchecked; Rust
    /// must name a type for every field, so a declaration states one in
    /// Rust's own words (`property entries: Vec<String> = Vec::new()`) or
    /// gets it from its literal, or from the one attribute it reads.
    pub fn declared_type(&self, expression: &str) -> Result<String, String> {
        let tokens = lex(expression)?;
        if let Some(at) = split_type(&tokens) {
            let chars: Vec<char> = expression.chars().collect();
            let written: String = chars[..tokens[at].start].iter().collect();
            return Ok(written.trim().to_string());
        }
        if let Some(found) = literal_type(&tokens) {
            return Ok(found);
        }
        // One attribute read and nothing else: `property title: header.text`.
        let read = match tokens.as_slice() {
            [head, dot, name]
                if dot.is(".") && head.kind == Kind::Word && name.kind == Kind::Word =>
            {
                Some((head.text.as_str(), name.text.as_str()))
            }
            [name] if name.kind == Kind::Word => Some(("self", name.text.as_str())),
            _ => None,
        };
        if let Some((head, name)) = read {
            let index = match head {
                "self" | "root" => Some(0),
                id => self.ids.get(id).copied(),
            };
            let found = index.and_then(|index| {
                if index == 0 {
                    self.base
                        .as_ref()
                        .and_then(|base| base.attributes.get(name).cloned())
                        .or_else(|| geometry().get(name).cloned())
                } else {
                    self.classes[index].attributes.get(name).cloned()
                }
            });
            if let Some(type_name) = found.and_then(|found| found.type_name) {
                return Ok(type_name);
            }
        }
        Err(format!(
            "the type of '{expression}' cannot be inferred: give a literal, or write the type \
             first -- 'Vec<String> = Vec::new()'"
        ))
    }
}

/// Where `Type = value` splits: the index of its top-level `=`.
pub(crate) fn split_type(tokens: &[crate::lexer::Token]) -> Option<usize> {
    let mut depth = 0i32;
    for (index, token) in tokens.iter().enumerate() {
        match token.kind {
            Kind::Open => depth += 1,
            Kind::Close => depth -= 1,
            _ => {}
        }
        match token.text.as_str() {
            "<" => depth += 1,
            ">" => depth -= 1,
            ">>" => depth -= 2,
            "=" if depth == 0 && index > 0 => return Some(index),
            _ => {}
        }
    }
    None
}

const SUFFIXES: [&str; 14] = [
    "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32",
    "f64",
];

/// The type a literal already is: `""` a `String`, `12` an `i32`.
pub(crate) fn literal_type(tokens: &[crate::lexer::Token]) -> Option<String> {
    let literal = match tokens {
        [only] => only,
        [minus, only] if minus.is("-") => only,
        _ => return None,
    };
    let text = literal.text.as_str();
    if literal.kind == Kind::Word {
        return matches!(text, "true" | "false").then(|| "bool".to_string());
    }
    if literal.kind != Kind::Literal {
        return None;
    }
    if text.starts_with('"') || text.starts_with('r') {
        return Some("::std::string::String".to_string());
    }
    if text.starts_with('\'') {
        return Some("char".to_string());
    }
    if text.starts_with(|c: char| c.is_ascii_digit()) {
        if let Some(suffix) = SUFFIXES.iter().find(|suffix| text.ends_with(*suffix)) {
            return Some(suffix.to_string());
        }
        let is_hex = text.starts_with("0x") || text.starts_with("0o") || text.starts_with("0b");
        let is_float = !is_hex && (text.contains('.') || text.contains('e') || text.contains('E'));
        return Some(if is_float { "f64" } else { "i32" }.to_string());
    }
    None
}
