//! Emitting the Rust a document becomes.
//!
//! Python's `navml/generator.py`, the second half of the toolchain.  By the
//! time it runs, [`crate::parser`] has refused what a document could fail on
//! its own and [`crate::checks`] the rest, so this module writes; what it
//! still returns as an error is the same failure a check reports, met again
//! on the way out.
//!
//! **The file is written as lines**, each statement ending in a trailing
//! `// button.nml:12` -- the whole of the source map, since rustc names the
//! generated file and the comment names the markup -- and a `#:` run above a
//! declaration becomes its `///` doc.  Formatting is fixed here: the file lives
//! in `OUT_DIR`, where no formatter runs, so it has to read well as written.
//!
//! **Every widget is constructed before any property is installed**, as in
//! Python: one block of `insert` + `add` lines, then the handles every
//! binding closes over, then one group of installations per widget.  Python's
//! reason holds -- a value may be asked of a sibling named further down -- and
//! Rust adds its own: a binding is a `move` closure over `Copy` handles
//! (`Reactive`, `Geometry`), so every handle has to exist before the first
//! closure is written.  No closure ever holds the tree.
//!
//! What the generated half spells for itself it spells in full --
//! `::navkit::reactive::Reactive`, `::std::option::Option` -- so it binds no
//! name a document's own `use` lines could collide with: Python's
//! underscored `_bind`, `_Component`.  Its locals are the document's ids and
//! property names, and `_`-prefixed handles the checks keep ids out of.

use std::collections::{BTreeMap, BTreeSet};

use crate::errors::MarkupError;
use crate::expression::{
    Compiled, Names, Reference, Statement, Subject, compile_expression, compile_handler,
};
use crate::lexer::lex;
use crate::parser::{Block, Directive, Handler};
use crate::resolve::{Attribute, AttributeKind, COMPONENT, Resolved, split_type};
use crate::source::FieldKind;

/// The first line of every file this module writes.
pub const MARKER: &str = "// navml: generated";

/// The type every generated `<Name>Markup` implements.
const COMPONENT_TRAIT: &str = "::navml::component::Component";

/// One emitted line: its text, its indent level and the markup line it cites.
#[derive(Debug, Clone)]
struct Line {
    indent: usize,
    code: String,
    source: Option<usize>,
}

/// Python's `Coder`: lines, logical indents, and the trailing comment.
#[derive(Debug, Default)]
pub(crate) struct Coder {
    lines: Vec<Line>,
}

impl Coder {
    pub(crate) fn add(&mut self, indent: usize, code: impl Into<String>) {
        self.lines.push(Line {
            indent,
            code: code.into(),
            source: None,
        });
    }

    pub(crate) fn cited(&mut self, indent: usize, code: impl Into<String>, source: usize) {
        self.lines.push(Line {
            indent,
            code: code.into(),
            source: Some(source),
        });
    }

    pub(crate) fn blank(&mut self) {
        if self.lines.last().is_some_and(|line| !line.code.is_empty()) {
            self.add(0, "");
        }
    }

    fn extend(&mut self, indent: usize, lines: Vec<Line>) {
        for line in lines {
            self.lines.push(Line {
                indent: line.indent + indent,
                ..line
            });
        }
    }

    pub(crate) fn render(&self, filename: &str) -> String {
        let mut text = String::new();
        for line in &self.lines {
            if line.code.is_empty() {
                text.push('\n');
                continue;
            }
            text.push_str(&"    ".repeat(line.indent));
            text.push_str(&line.code);
            if let Some(source) = line.source {
                text.push_str(&format!(" // {filename}:{source}"));
            }
            text.push('\n');
        }
        text
    }
}

/// What the walk collects, before anything is written.
struct Build<'a> {
    resolved: &'a Resolved,
    live: &'a BTreeMap<String, BTreeSet<String>>,
    blocks: Vec<&'a Block>,
    /// Each block's local: `id` for the root, its id, or `_w<n>`.
    locals: Vec<String>,
    parents: Vec<usize>,
    /// Handle locals in the order they were first needed, with what each is.
    handles: Vec<(String, String)>,
    handle_names: BTreeSet<String>,
    uses_tree: bool,
}

/// The whole of `<stem>_nml.rs`, as text.
pub fn generate(
    resolved: &Resolved,
    live: &BTreeMap<String, BTreeSet<String>>,
) -> Result<String, MarkupError> {
    let blocks = resolved.blocks();
    let mut locals = Vec::with_capacity(blocks.len());
    let mut counter = 0;
    for (index, block) in blocks.iter().enumerate() {
        locals.push(match (&block.id, index) {
            (_, 0) => "id".to_string(),
            (Some(id), _) => id.clone(),
            (None, _) => {
                counter += 1;
                format!("_w{counter}")
            }
        });
    }
    let mut parents = vec![0; blocks.len()];
    for (index, block) in blocks.iter().enumerate() {
        for child in &block.children {
            if let Some(position) = blocks.iter().position(|b| std::ptr::eq(*b, child)) {
                parents[position] = index;
            }
        }
    }
    let mut build = Build {
        resolved,
        live,
        blocks,
        locals,
        parents,
        handles: Vec::new(),
        handle_names: BTreeSet::new(),
        uses_tree: false,
    };
    build.write()
}

/// How generated code reaches one attribute.
enum Access {
    /// A `Reactive` or `Computed`: read with `.get()`, written with `.set()`.
    Cell(String),
    /// A plain field of a child, assigned through the tree.
    Plain {
        local: String,
        type_name: String,
        field: String,
    },
    /// A style property, read through the geometry.
    Style {
        geometry: String,
        constructor: String,
    },
    /// The hand-written half of the component, reachable from a handler that
    /// takes it out of the tree.
    Taken(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Context {
    /// A binding, a value computed while building: handles only.
    Binding,
    /// A handler body, which may take the component out of the tree.
    Handler,
}

impl<'a> Build<'a> {
    fn filename(&self) -> &str {
        self.resolved.filename()
    }

    fn refuse(&self, message: impl Into<String>, line: usize) -> MarkupError {
        MarkupError::new(message, line, self.filename())
    }

    fn name(&self) -> &str {
        &self.resolved.document.root.type_name
    }

    fn markup(&self) -> String {
        format!("{}Markup", self.name())
    }

    fn has_sibling(&self) -> bool {
        self.resolved.sibling.is_some()
    }

    /// What generated code names the component by, from inside its module.
    fn component_type(&self) -> String {
        if self.has_sibling() {
            format!("super::{}", self.name())
        } else {
            self.name().to_string()
        }
    }

    fn handle(&mut self, name: String, value: String) -> String {
        if self.handle_names.insert(name.clone()) {
            self.uses_tree |= value.contains("tree.");
            self.handles.push((name.clone(), value));
        }
        name
    }

    /// The geometry of the block at `index`.
    fn geometry(&mut self, index: usize) -> String {
        if index == 0 {
            return "geometry".to_string();
        }
        let local = self.locals[index].clone();
        self.handle(
            format!("_{local}_geometry"),
            format!("tree.geometry({local})"),
        )
    }

    /// How the attribute `name` of the block at `index` is reached.
    fn access(&mut self, index: usize, name: &str, context: Context) -> Result<Access, String> {
        if index == 0 {
            return self.root_access(name, context);
        }
        let class = self.resolved.class_of(index);
        let type_name = self.blocks[index].type_name.clone();
        let local = self.locals[index].clone();
        let attribute = class.attributes.get(name).cloned();
        let kind = match &attribute {
            Some(attribute) => attribute.kind.clone(),
            None if class.is_known => {
                return Err(format!("{type_name} has no attribute {name}"));
            }
            // A type nothing could be read about: assume the common case, a
            // reactive field, and let rustc say otherwise.
            None => AttributeKind::Field(FieldKind::Reactive),
        };
        Ok(match kind {
            AttributeKind::Geometry => {
                let geometry = self.geometry(index);
                Access::Cell(format!("{geometry}.{name}"))
            }
            AttributeKind::StyleProperty => Access::Style {
                geometry: self.geometry(index),
                constructor: attribute.and_then(|a| a.constructor).unwrap_or_default(),
            },
            AttributeKind::Field(FieldKind::Plain) => Access::Plain {
                local,
                type_name,
                field: name.to_string(),
            },
            _ => {
                let value = format!(
                    "tree.get::<{type_name}>({local}).expect(\"{}\").{name}",
                    article(&type_name)
                );
                Access::Cell(self.handle(format!("_{local}_{name}"), value))
            }
        })
    }

    fn root_access(&mut self, name: &str, context: Context) -> Result<Access, String> {
        let declared = self
            .resolved
            .document
            .root
            .declarations
            .iter()
            .find(|d| d.name() == name)
            .cloned();
        match declared {
            Some(Directive::Property(_)) | Some(Directive::Alias(_)) => {
                return Ok(Access::Cell(name.to_string()));
            }
            Some(Directive::StyleProperty(declaration)) => {
                return Ok(Access::Style {
                    geometry: "geometry".to_string(),
                    constructor: crate::resolve::style_constructor(&declaration),
                });
            }
            _ => {}
        }
        let geometry_field = navkit::widget::GEOMETRY_FIELDS
            .iter()
            .any(|field| field.name == name && name != "parent");
        if geometry_field {
            return Ok(Access::Cell(format!("geometry.{name}")));
        }
        if let Some((_, constant)) = crate::resolve::WIDGET_STYLE_PROPERTIES
            .iter()
            .find(|(property, _)| *property == name)
        {
            return Ok(Access::Style {
                geometry: "geometry".to_string(),
                constructor: constant.to_string(),
            });
        }
        if let Some(base) = &self.resolved.base
            && let Some(attribute) = base.attributes.get(name)
        {
            return Ok(match &attribute.kind {
                AttributeKind::StyleProperty => Access::Style {
                    geometry: "geometry".to_string(),
                    constructor: attribute.constructor.clone().unwrap_or_default(),
                },
                AttributeKind::Field(FieldKind::Plain) => {
                    return Err(format!(
                        "{name} of the base is not reactive, so markup cannot follow it"
                    ));
                }
                _ => Access::Cell(self.handle(format!("_root_{name}"), format!("base.{name}"))),
            });
        }
        if context == Context::Handler {
            return Ok(Access::Taken(format!("root.{name}")));
        }
        Err(format!(
            "{name} is not declared in this document; the markup half is built before the \
             hand-written one, so declare it here with `property` for markup to read it"
        ))
    }

    /// The code a reference stands for.
    fn reference(
        &mut self,
        owner: usize,
        reference: &Reference,
        context: Context,
        takes_root: &mut bool,
    ) -> Result<String, String> {
        let index = match &reference.subject {
            Subject::Owner => owner,
            Subject::Root => 0,
            Subject::Parent if owner == 0 => {
                return Err(
                    "the root's parent is outside this document, and nothing outside it can be \
                     read while the component is built"
                        .to_string(),
                );
            }
            Subject::Parent => self.parents[owner],
            Subject::Id(id) => self.resolved.ids[id],
        };
        let Some(attribute) = &reference.attribute else {
            return Ok(self.locals[index].clone());
        };
        if reference.is_call {
            if index == 0 && context == Context::Handler {
                *takes_root = true;
                return Ok(format!("root.{attribute}"));
            }
            return Err(format!(
                "{attribute}() is a method: a binding reads properties, and a handler calls \
                 methods only on root"
            ));
        }
        Ok(match self.access(index, attribute, context)? {
            Access::Cell(cell) => format!("{cell}.get()"),
            Access::Style {
                geometry,
                constructor,
            } => format!("{geometry}.property(&{constructor})"),
            Access::Plain { field, .. } => {
                return Err(format!("{field} is not reactive, so markup cannot read it"));
            }
            Access::Taken(path) => {
                *takes_root = true;
                format!("{path}.get()")
            }
        })
    }

    fn compile(
        &mut self,
        owner: usize,
        source: &str,
        line: usize,
    ) -> Result<Compiled, MarkupError> {
        let own = self.resolved.own(owner);
        let ids: BTreeSet<String> = self.resolved.ids.keys().cloned().collect();
        let names = Names {
            own: &own,
            ids: &ids,
        };
        let filename = self.filename().to_string();
        let mut ignored = false;
        let mut resolve = |reference: &Reference| {
            self.reference(owner, reference, Context::Binding, &mut ignored)
        };
        compile_expression(source, names, &mut resolve, line, &filename)
    }

    // -- the walk -------------------------------------------------------------

    fn write(&mut self) -> Result<String, MarkupError> {
        let root = &self.resolved.document.root;
        let filename = self.filename().to_string();
        let mut coder = Coder::default();
        coder.add(0, MARKER);
        coder.add(0, "//");
        coder.add(
            0,
            format!("// Generated from `{filename}` by navml-build, at every build.  Do not"),
        );
        coder.add(0, "// edit: edit the markup.");
        if !self.resolved.document.imports.is_empty() {
            coder.blank();
            for import in &self.resolved.document.imports {
                coder.cited(0, import.source.clone(), import.line);
            }
        }

        // The declarations, which are cells made before anything else.
        let mut fields: Vec<Line> = Vec::new();
        let mut cells: Vec<Line> = Vec::new();
        let mut bound: Vec<Line> = Vec::new();
        let mut aliases: Vec<(String, usize, String, String)> = Vec::new();
        let mut constants: Vec<Line> = Vec::new();
        let mut events: Vec<(String, usize, Vec<String>)> = Vec::new();
        for directive in &root.declarations {
            // A `#:` run is re-emitted as the `///` of the item the line
            // becomes -- a field, a const, or an event's own struct -- with a
            // blank line above it, so it reads as that item's and not as a
            // trailer on the one before.  (Every field follows the geometry,
            // so a field's doc never opens the struct.)
            let doc: Vec<Line> = directive.doc().iter().map(|text| doc_line(text)).collect();
            match directive {
                Directive::Property(_) | Directive::Alias(_) if !doc.is_empty() => {
                    fields.push(plain(String::new()));
                    fields.extend(doc);
                }
                Directive::StyleProperty(_) if !doc.is_empty() => {
                    if !constants.is_empty() {
                        constants.push(plain(String::new()));
                    }
                    constants.extend(doc);
                }
                // An event's doc is written above its struct, below.
                _ => {}
            }
            match directive {
                Directive::Property(declaration) => {
                    let type_name = self
                        .resolved
                        .declared_type(&declaration.expression)
                        .map_err(|message| self.refuse(message, declaration.line))?;
                    let value_source = value_part(&declaration.expression);
                    let compiled = self.compile(0, &value_source, declaration.line)?;
                    fields.push(cited(
                        format!(
                            "pub {}: ::navkit::reactive::Reactive<{type_name}>,",
                            declaration.name
                        ),
                        declaration.line,
                    ));
                    let initial = if compiled.rewritten {
                        bound.push(cited(
                            format!(
                                "{}.bind(move || {});",
                                declaration.name,
                                convert(&type_name, &compiled, true)
                            ),
                            declaration.line,
                        ));
                        "::std::default::Default::default()".to_string()
                    } else {
                        convert(&type_name, &compiled, false)
                    };
                    cells.push(cited(
                        format!(
                            "let {} = ::navkit::reactive::Reactive::<{type_name}>::new({initial}).named(\"{}.{}\");",
                            declaration.name,
                            self.name(),
                            declaration.name
                        ),
                        declaration.line,
                    ));
                }
                Directive::Alias(declaration) => {
                    let index = self.resolved.ids[&declaration.target];
                    let attribute = self
                        .resolved
                        .class_of(index)
                        .attributes
                        .get(&declaration.attribute)
                        .cloned();
                    let type_name = attribute
                        .as_ref()
                        .and_then(|attribute| attribute.type_name.clone())
                        .ok_or_else(|| {
                            self.refuse(
                                format!(
                                    "the type of {}.{} cannot be read, so the alias has no type",
                                    declaration.target, declaration.attribute
                                ),
                                declaration.line,
                            )
                        })?;
                    fields.push(cited(
                        format!(
                            "pub {}: ::navkit::reactive::Reactive<{type_name}>,",
                            declaration.name
                        ),
                        declaration.line,
                    ));
                    let access = self
                        .access(index, &declaration.attribute, Context::Binding)
                        .map_err(|message| self.refuse(message, declaration.line))?;
                    let Access::Cell(cell) = access else {
                        return Err(self.refuse(
                            "an alias forwards to a cell, and this attribute has none",
                            declaration.line,
                        ));
                    };
                    aliases.push((declaration.name.clone(), declaration.line, cell, type_name));
                }
                Directive::StyleProperty(declaration) => {
                    constants.push(cited(
                        format!(
                            "pub const {}: ::navkit::stylesheet::StyleProperty = {};",
                            declaration.name.to_uppercase().replace('-', "_"),
                            crate::resolve::style_constructor(declaration)
                        ),
                        declaration.line,
                    ));
                }
                Directive::Event(declaration) => {
                    events.push((
                        declaration.name.clone(),
                        declaration.line,
                        declaration.doc.clone(),
                    ));
                }
                // A model's lines: a document holding one is a model, which
                // `build::compile_document` hands to `model` instead.
                Directive::Field(_) | Directive::Index(_) => {}
            }
        }

        // Construction: every widget, before anything is installed.
        let mut construct: Vec<Line> = Vec::new();
        for index in 1..self.blocks.len() {
            let block = self.blocks[index];
            let local = &self.locals[index];
            let parent = &self.locals[self.parents[index]];
            construct.push(cited(
                format!(
                    "let {local} = {}::insert(tree, ::navkit::Frame::default());",
                    block.type_name
                ),
                block.line,
            ));
            construct.push(plain(format!("tree.add({parent}, {local});")));
        }
        if self.blocks.len() > 1 {
            self.uses_tree = true;
        }

        // Installation, one group per widget, the root's first.
        let mut groups: Vec<Vec<Line>> = Vec::new();
        let mut root_group = bound;
        self.install(0, &mut root_group)?;
        groups.push(root_group);
        let mut stubs: Vec<(String, String, String, String, usize)> = Vec::new();
        for index in 1..self.blocks.len() {
            let mut group = Vec::new();
            self.install(index, &mut group)?;
            self.wire_stubs(index, &mut group, &mut stubs)?;
            groups.push(group);
        }
        let alias_lines: Vec<Line> = aliases
            .iter()
            .map(|(name, line, cell, _)| cited(format!("let {name} = {cell};"), *line))
            .collect();

        // -- writing it out ---------------------------------------------------
        let name = self.name().to_string();
        let markup = self.markup();
        let base = self.resolved.base.clone();
        let base_type = root.base.clone();

        for (event, line, doc) in &events {
            coder.blank();
            if doc.is_empty() {
                coder.add(0, format!("/// {event}, raised by this component."));
            } else {
                for text in doc {
                    coder.extend(0, vec![doc_line(text)]);
                }
            }
            coder.add(0, "#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]");
            coder.cited(0, format!("pub struct {event};"), *line);
            coder.blank();
            coder.add(
                0,
                format!("impl ::navkit::events::CustomEvent for {event} {{}}"),
            );
        }

        coder.blank();
        if root.doc.is_empty() {
            coder.add(0, format!("/// What `{}` declares.", self.filename()));
        } else {
            for text in &root.doc {
                coder.extend(0, vec![doc_line(text)]);
            }
        }
        coder.cited(0, format!("pub struct {markup} {{"), root.line);
        if let Some(base_name) = &base_type {
            coder.add(1, "/// The component this one derives from, built first.");
            coder.add(1, format!("pub base: {base_name},"));
        }
        coder.add(1, "/// The component's own geometry.");
        coder.add(1, "pub geometry: ::navkit::widget::Geometry,");
        coder.extend(1, fields);
        let ids: Vec<(String, usize)> = self
            .blocks
            .iter()
            .filter_map(|block| {
                block
                    .id
                    .clone()
                    .map(|id| (id, block.id_line.unwrap_or(block.line)))
            })
            .collect();
        if !ids.is_empty() {
            coder.add(1, "/// Ids, so the hand-written half reaches the children.");
            for (id, line) in &ids {
                coder.cited(1, format!("pub {id}: ::navkit::WidgetId,"), *line);
            }
        }
        coder.add(0, "}");

        if let Some(base_name) = &base_type {
            coder.blank();
            coder.add(0, format!("impl ::std::ops::Deref for {markup} {{"));
            coder.add(1, format!("type Target = {base_name};"));
            coder.blank();
            coder.add(1, format!("fn deref(&self) -> &{base_name} {{"));
            coder.add(2, "&self.base");
            coder.add(1, "}");
            coder.add(0, "}");
        }

        if !stubs.is_empty() {
            coder.blank();
            coder.add(
                0,
                format!("/// One stub per (id, emitted event), each wired in [`{markup}::build`]."),
            );
            coder.add(0, "///");
            coder.add(
                0,
                "/// They decline, so a component that overrides none of them is exactly a",
            );
            coder.add(
                0,
                "/// component that never mentioned them: the event carries on up.  The",
            );
            coder.add(
                0,
                "/// hand-written half implements this trait, overriding what it handles.",
            );
            coder.add(0, "#[allow(async_fn_in_trait, unused_variables)]");
            coder.add(0, format!("pub trait {name}Events {{"));
            for (position, (composed, target, handler, event, line)) in stubs.iter().enumerate() {
                if position > 0 {
                    coder.blank();
                }
                coder.add(
                    1,
                    format!("/// `{target}` raised an event whose handler is `{handler}`."),
                );
                coder.add(1, format!("async fn {composed}("));
                coder.add(2, "&mut self,");
                coder.add(2, "id: ::navkit::WidgetId,");
                coder.add(2, "tree: &mut ::navkit::Tree,");
                coder.add(2, format!("event: &{event},"));
                coder.add(1, ") -> bool {");
                coder.cited(2, "false", *line);
                coder.add(1, "}");
            }
            coder.add(0, "}");
        }

        coder.blank();
        coder.add(0, format!("impl {markup} {{"));
        let mut type_names = vec![format!("\"{name}\"")];
        if let Some(base) = &base {
            type_names.extend(
                base.type_names
                    .iter()
                    .filter(|n| n.as_str() != COMPONENT)
                    .map(|n| format!("\"{n}\"")),
            );
        }
        type_names.push("::navml::component::TYPE_NAME".to_string());
        coder.add(
            1,
            "/// What a type selector matches the component by, most specific first.",
        );
        coder.add(
            1,
            format!(
                "pub const TYPE_NAMES: &[&str] = &[{}];",
                type_names.join(", ")
            ),
        );
        if !constants.is_empty() {
            coder.blank();
            coder.add(
                1,
                "/// What a sheet may say about this component.  Registered by `build`;",
            );
            coder.add(
                1,
                "/// a sheet parsed before any is built registers them itself.",
            );
            coder.extend(1, constants.clone());
        }
        if !events.is_empty() {
            coder.blank();
            coder.add(
                1,
                "/// What this component's markup declares it emits; a hand-written",
            );
            coder.add(1, "/// half adds it to its own `Widget::emits`.");
            coder.add(
                1,
                "pub fn emits() -> ::std::vec::Vec<::navkit::events::EventType> {",
            );
            let listed: Vec<String> = events
                .iter()
                .map(|(event, _, _)| format!("::navkit::events::EventType::of::<{event}>()"))
                .collect();
            coder.add(2, format!("::std::vec![{}]", listed.join(", ")));
            coder.add(1, "}");
        }
        if let Some(table) = &self.resolved.document.root.keys {
            coder.blank();
            if table.doc.is_empty() {
                coder.add(
                    1,
                    "/// The keys this component binds, read through `navkit::commands::key_table`.",
                );
            } else {
                coder.extend(1, table.doc.iter().map(|text| doc_line(text)).collect());
            }
            coder.cited(
                1,
                "pub fn keys() -> ::std::vec::Vec<(&'static str, ::navkit::commands::Binding)> {",
                table.line,
            );
            coder.add(2, "::std::vec![");
            for binding in &table.bindings {
                coder.cited(
                    3,
                    format!(
                        "({:?}, ::std::rc::Rc::new({}) as ::navkit::commands::Binding),",
                        binding.key, binding.command
                    ),
                    binding.line,
                );
            }
            coder.add(2, "]");
            coder.add(1, "}");
        }
        coder.blank();
        coder.add(
            1,
            "/// Declare the properties and build the tree, under `id`.",
        );
        if !stubs.is_empty() || self.takes_root_anywhere() {
            coder.add(1, "///");
            coder.add(
                1,
                format!(
                    "/// The handlers reach the component through `Tree::lift_widget`: the `{}` it is, or a derived component embeds.",
                    self.component_type()
                ),
            );
        }
        // An unused parameter is named so: a document with no children
        // reaches neither the tree nor its own id.
        let is_derived = base_type.is_some();
        let uses_id = self.blocks.len() > 1 || self.has_root_handlers() || is_derived;
        let uses_tree = self.uses_tree || self.has_root_handlers() || is_derived;
        let tree_param = if uses_tree { "tree" } else { "_tree" };
        let id_param = if uses_id { "id" } else { "_id" };
        coder.add(1, "pub fn build(");
        coder.add(2, format!("{tree_param}: &mut ::navkit::Tree,"));
        coder.add(2, format!("{id_param}: ::navkit::WidgetId,"));
        match &base_type {
            Some(base_name) => coder.add(2, format!("base: {base_name},")),
            None => coder.add(2, "geometry: ::navkit::widget::Geometry,"),
        }
        coder.add(1, format!(") -> {markup} {{"));
        if base_type.is_some() {
            coder.add(
                2,
                format!("let geometry = {tree_param}.geometry({id_param});"),
            );
        }
        for constant in constants
            .iter()
            .filter(|line| line.code.starts_with("pub const "))
        {
            let name = constant
                .code
                .split_whitespace()
                .nth(2)
                .unwrap_or_default()
                .trim_end_matches(':');
            coder.add(2, format!("{markup}::{name}.register();"));
        }
        if !cells.is_empty() {
            coder.extend(2, cells);
        }
        if !construct.is_empty() {
            coder.blank();
            coder.extend(2, construct);
        }
        if !self.handles.is_empty() {
            coder.blank();
            for (handle, value) in self.handles.clone() {
                coder.add(2, format!("let {handle} = {value};"));
            }
        }
        if !alias_lines.is_empty() {
            coder.extend(2, alias_lines);
        }
        for group in groups {
            if !group.is_empty() {
                coder.blank();
                coder.extend(2, group);
            }
        }
        coder.blank();
        coder.add(2, format!("{markup} {{"));
        if base_type.is_some() {
            coder.add(3, "base,");
        }
        coder.add(3, "geometry,");
        for directive in &root.declarations {
            if matches!(directive, Directive::Property(_) | Directive::Alias(_)) {
                coder.add(3, format!("{},", directive.name()));
            }
        }
        for (id, _) in &ids {
            coder.add(3, format!("{id},"));
        }
        coder.add(2, "}");
        coder.add(1, "}");
        coder.add(0, "}");

        coder.blank();
        coder.add(0, format!("impl {COMPONENT_TRAIT} for {markup} {{"));
        coder.add(
            1,
            format!("const SOURCE: &'static str = \"{}\";", self.filename()),
        );
        coder.blank();
        coder.add(1, "fn geometry(&self) -> ::navkit::widget::Geometry {");
        coder.add(2, "self.geometry");
        coder.add(1, "}");
        coder.add(0, "}");

        if !self.has_sibling() {
            self.write_component(
                &mut coder,
                base_type.as_deref(),
                !events.is_empty(),
                !stubs.is_empty(),
            );
        }
        Ok(coder.render(self.filename()))
    }

    fn takes_root_anywhere(&self) -> bool {
        self.blocks.iter().any(|block| {
            block
                .handlers
                .iter()
                .any(|handler| handler.body.contains("root"))
        })
    }

    fn has_root_handlers(&self) -> bool {
        !self.blocks[0].handlers.is_empty()
    }

    /// A markup-only component: the generated half is the whole of it.
    fn write_component(
        &self,
        coder: &mut Coder,
        base: Option<&str>,
        has_events: bool,
        has_stubs: bool,
    ) {
        let name = self.name();
        let markup = self.markup();
        let root = &self.resolved.document.root;
        coder.blank();
        if root.doc.is_empty() {
            coder.add(
                0,
                format!("/// The component `{}` declares.", self.filename()),
            );
        } else {
            for text in &root.doc {
                coder.extend(0, vec![doc_line(text)]);
            }
        }
        if root.doc.is_empty() {
            coder.add(0, "///");
            coder.add(
                0,
                "/// No hand-written half, so the component itself is generated too.",
            );
        }
        coder.add(0, format!("pub struct {name} {{"));
        coder.add(1, format!("pub markup: {markup},"));
        coder.add(0, "}");
        coder.blank();
        coder.add(0, format!("impl ::std::ops::Deref for {name} {{"));
        coder.add(1, format!("type Target = {markup};"));
        coder.blank();
        coder.add(1, format!("fn deref(&self) -> &{markup} {{"));
        coder.add(2, "&self.markup");
        coder.add(1, "}");
        coder.add(0, "}");
        coder.blank();
        coder.add(0, format!("impl {name} {{"));
        coder.add(1, "pub fn insert(tree: &mut ::navkit::Tree, frame: ::navkit::Frame) -> ::navkit::WidgetId {");
        coder.add(2, format!("tree.insert_building(frame, {name}::build)"));
        coder.add(1, "}");
        coder.blank();
        coder.add(1, "pub fn build(");
        coder.add(2, "tree: &mut ::navkit::Tree,");
        coder.add(2, "id: ::navkit::WidgetId,");
        coder.add(2, "geometry: ::navkit::widget::Geometry,");
        coder.add(1, format!(") -> {name} {{"));
        match base {
            Some(base) => {
                coder.add(2, format!("let base = {base}::build(tree, id, geometry);"));
                coder.add(2, format!("{name} {{"));
                coder.add(3, format!("markup: {markup}::build(tree, id, base),"));
            }
            None => {
                coder.add(2, format!("{name} {{"));
                coder.add(3, format!("markup: {markup}::build(tree, id, geometry),"));
            }
        }
        coder.add(2, "}");
        coder.add(1, "}");
        coder.add(0, "}");
        if has_stubs {
            coder.blank();
            coder.add(0, format!("impl {name}Events for {name} {{}}"));
        }
        coder.blank();
        coder.add(0, format!("impl ::navkit::Widget for {name} {{"));
        if base.is_some() {
            // Python's generated class lists the base first, so the base's
            // `layout` wins over the component's size-only one -- a
            // `Field(HorizontalLayout)` arranges its children.
            coder.add(1, "fn layout(&mut self, id: ::navkit::WidgetId, tree: &mut ::navkit::Tree, width: i32, height: i32) {");
            coder.add(
                2,
                "::navkit::Widget::layout(&mut self.markup.base, id, tree, width, height);",
            );
        } else {
            coder.add(1, "fn layout(&mut self, _id: ::navkit::WidgetId, _tree: &mut ::navkit::Tree, width: i32, height: i32) {");
            coder.add(
                2,
                format!("{COMPONENT_TRAIT}::layout(&self.markup, width, height);"),
            );
        }
        coder.add(1, "}");
        coder.blank();
        coder.add(1, "fn type_names(&self) -> ::std::vec::Vec<&'static str> {");
        coder.add(2, format!("{markup}::TYPE_NAMES.to_vec()"));
        coder.add(1, "}");
        if has_events {
            coder.blank();
            coder.add(
                1,
                "fn emits(&self) -> ::std::vec::Vec<::navkit::events::EventType> {",
            );
            coder.add(2, format!("{markup}::emits()"));
            coder.add(1, "}");
        }
        if self.resolved.document.root.keys.is_some() {
            coder.blank();
            coder.add(
                1,
                "fn keys(&self) -> ::std::vec::Vec<(&'static str, ::navkit::commands::Binding)> {",
            );
            coder.add(2, format!("{markup}::keys()"));
            coder.add(1, "}");
        }
        if base.is_some() {
            // Python's derived class inherits everything it does not
            // override; a markup-only one overrides nothing, so every method
            // is the base's.
            coder.blank();
            coder.add(
                1,
                "fn base(&self) -> ::std::option::Option<&dyn ::navkit::Widget> {",
            );
            coder.add(2, "::std::option::Option::Some(&self.markup.base)");
            coder.add(1, "}");
            coder.blank();
            coder.add(
                1,
                "fn base_mut(&mut self) -> ::std::option::Option<&mut dyn ::navkit::Widget> {",
            );
            coder.add(2, "::std::option::Option::Some(&mut self.markup.base)");
            coder.add(1, "}");
            coder.blank();
            coder.add(
                1,
                "fn focus_order(&self, order: ::std::vec::Vec<::navkit::WidgetId>) -> ::std::vec::Vec<::navkit::WidgetId> {",
            );
            coder.add(2, "::navkit::Widget::focus_order(&self.markup.base, order)");
            coder.add(1, "}");
            coder.blank();
            coder.add(
                1,
                "fn render(&self, frame: &::navkit::Frame, surface: &mut dyn ::navkit::Surface) {",
            );
            coder.add(
                2,
                "::navkit::Widget::render(&self.markup.base, frame, surface)",
            );
            coder.add(1, "}");
            coder.blank();
            coder.add(
                1,
                "fn render_in_tree(&self, id: ::navkit::WidgetId, tree: &::navkit::Tree, frame: &::navkit::Frame, surface: &mut dyn ::navkit::Surface) {",
            );
            coder.add(
                2,
                "::navkit::Widget::render_in_tree(&self.markup.base, id, tree, frame, surface)",
            );
            coder.add(1, "}");
            coder.blank();
            coder.add(
                1,
                "fn render_before_child(&self, id: ::navkit::WidgetId, tree: &::navkit::Tree, child: ::navkit::WidgetId, surface: &mut dyn ::navkit::Surface) {",
            );
            coder.add(
                2,
                "::navkit::Widget::render_before_child(&self.markup.base, id, tree, child, surface)",
            );
            coder.add(1, "}");
            coder.blank();
            coder.add(
                1,
                "fn render_after(&self, frame: &::navkit::Frame, surface: &mut dyn ::navkit::Surface) {",
            );
            coder.add(
                2,
                "::navkit::Widget::render_after(&self.markup.base, frame, surface)",
            );
            coder.add(1, "}");
            for (method, event) in [
                ("on_key", "::navkit::events::KeyEvent"),
                ("on_mouse_click", "::navkit::events::MouseClickEvent"),
                ("on_double_click", "::navkit::events::DoubleClickEvent"),
                ("on_custom_event", "dyn ::navkit::events::CustomEvent"),
            ] {
                coder.blank();
                coder.add(1, format!("fn {method}<'a>("));
                coder.add(2, "&'a mut self,");
                coder.add(2, "id: ::navkit::WidgetId,");
                coder.add(2, "tree: &'a mut ::navkit::Tree,");
                coder.add(2, format!("event: &'a {event},"));
                coder.add(1, ") -> ::navkit::Handled<'a> {");
                coder.add(
                    2,
                    format!("::navkit::Widget::{method}(&mut self.markup.base, id, tree, event)"),
                );
                coder.add(1, "}");
            }
            coder.blank();
            coder.add(
                1,
                "fn cursor_position(&self) -> ::std::option::Option<(i32, i32)> {",
            );
            coder.add(2, "::navkit::Widget::cursor_position(&self.markup.base)");
            coder.add(1, "}");
            for method in ["mounted", "unmounting", "children_changed"] {
                coder.blank();
                coder.add(1, format!("fn {method}(&mut self, id: ::navkit::WidgetId, tree: &mut ::navkit::Tree) {{"));
                coder.add(
                    2,
                    format!("::navkit::Widget::{method}(&mut self.markup.base, id, tree)"),
                );
                coder.add(1, "}");
            }
        }
        coder.add(0, "}");
    }

    /// The property, style and handler lines of the block at `index`.
    fn install(&mut self, index: usize, lines: &mut Vec<Line>) -> Result<(), MarkupError> {
        let block = self.blocks[index];
        for property in &block.properties {
            let compiled = self.compile(index, &property.expression, property.line)?;
            let access = self
                .access(index, &property.name, Context::Binding)
                .map_err(|message| self.refuse(message, property.line))?;
            let type_name = self.type_of(index, &property.name);
            let code = match access {
                Access::Cell(cell) if compiled.rewritten => format!(
                    "{cell}.bind(move || {});",
                    convert(type_name.as_deref().unwrap_or(""), &compiled, true)
                ),
                Access::Cell(cell) => format!(
                    "{cell}.set({});",
                    convert(type_name.as_deref().unwrap_or(""), &compiled, false)
                ),
                Access::Plain {
                    local,
                    type_name,
                    field,
                } => {
                    self.uses_tree = true;
                    // `Into`, so that a field whose type wraps what markup
                    // can write -- a menu item's command -- takes it as
                    // written; the identity for every other value.
                    format!(
                        "tree.get_mut::<{type_name}>({local}).expect(\"{}\").{field} = ::std::convert::Into::into({});",
                        article(&type_name),
                        compiled.expression
                    )
                }
                Access::Style { .. } => {
                    return Err(self.refuse(
                        format!(
                            "{} is a style property; it is authored in a sheet, in a style: block \
                             here, and never assigned",
                            property.name
                        ),
                        property.line,
                    ));
                }
                Access::Taken(_) => {
                    return Err(self.refuse(
                        format!("{} is not declared in this document", property.name),
                        property.line,
                    ));
                }
            };
            lines.push(cited(code, property.line));
        }
        if let Some(style) = &block.style {
            let geometry = self.geometry(index);
            lines.push(cited(
                format!(
                    "{geometry}.inline_style.set(::navkit::stylesheet::Declarations::parse({:?}).expect(\"{}:{}\"));",
                    style.text(),
                    self.filename(),
                    style.line
                ),
                style.line,
            ));
        }
        for handler in &block.handlers {
            self.handler(index, handler, lines)?;
        }
        Ok(())
    }

    /// The value type of the attribute `name` of the block at `index`, when
    /// it is known.
    fn type_of(&self, index: usize, name: &str) -> Option<String> {
        if index == 0
            && let Some(directive) = self
                .resolved
                .document
                .root
                .declarations
                .iter()
                .find(|d| d.name() == name)
        {
            return match directive {
                Directive::Property(declaration) => {
                    self.resolved.declared_type(&declaration.expression).ok()
                }
                _ => None,
            };
        }
        let attribute: Option<&Attribute> = if index == 0 {
            self.resolved.component.attributes.get(name)
        } else {
            self.resolved.class_of(index).attributes.get(name)
        };
        attribute.and_then(|attribute| attribute.type_name.clone())
    }

    /// The event type a handler line on the block at `index` is for.
    fn event_of(&self, index: usize, handler: &str) -> Result<String, String> {
        if index == 0
            && let Some(Directive::Event(declaration)) = self
                .resolved
                .document
                .root
                .declarations
                .iter()
                .find(|d| matches!(d, Directive::Event(e) if navkit::events::handler_name(&e.name) == handler))
        {
            return Ok(declaration.name.clone());
        }
        if index > 0 {
            let emitted: BTreeSet<&str> = self
                .resolved
                .class_of(index)
                .events
                .iter()
                .filter(|event| event.handler == handler)
                .map(|event| event.path.as_str())
                .collect();
            if emitted.len() == 1 {
                return Ok(emitted.into_iter().next().unwrap_or_default().to_string());
            }
        }
        match self.live.get(handler) {
            Some(paths) if paths.len() == 1 => Ok(paths.iter().next().cloned().unwrap_or_default()),
            Some(paths) if paths.len() > 1 => Err(format!(
                "{handler} is the handler of more than one event -- {} -- so the line cannot say \
                 which it means",
                paths.iter().cloned().collect::<Vec<_>>().join(", ")
            )),
            _ => Err(format!("nothing raises {handler}")),
        }
    }

    /// One markup handler line: an `async` closure installed on the widget.
    fn handler(
        &mut self,
        index: usize,
        handler: &Handler,
        lines: &mut Vec<Line>,
    ) -> Result<(), MarkupError> {
        let event = self
            .event_of(index, &handler.name)
            .map_err(|message| self.refuse(message, handler.line))?;
        let own = self.resolved.own(index);
        let ids: BTreeSet<String> = self.resolved.ids.keys().cloned().collect();
        let names = Names {
            own: &own,
            ids: &ids,
        };
        let filename = self.filename().to_string();
        let mut takes_root = false;
        let compiled = {
            let mut resolve = |reference: &Reference| {
                self.reference(index, reference, Context::Handler, &mut takes_root)
            };
            compile_handler(&handler.body, names, &mut resolve, handler.line, &filename)?
        };
        let statement = match &compiled.statement {
            Statement::Expression(expression) => format!("{};", expression.expression),
            Statement::Assign {
                target,
                operator,
                value,
            } => {
                let owner = match &target.subject {
                    Subject::Owner => index,
                    Subject::Root => 0,
                    Subject::Parent => self.parents[index],
                    Subject::Id(id) => self.resolved.ids[id],
                };
                let attribute = target.attribute.clone().unwrap_or_default();
                let access = self
                    .access(owner, &attribute, Context::Handler)
                    .map_err(|message| self.refuse(message, handler.line))?;
                let cell = match access {
                    Access::Cell(cell) => cell,
                    Access::Taken(path) => {
                        takes_root = true;
                        path
                    }
                    _ => {
                        return Err(self.refuse(
                            format!("{attribute} is not reactive, so a handler cannot assign it"),
                            handler.line,
                        ));
                    }
                };
                let type_name = self.type_of(owner, &attribute).unwrap_or_default();
                let value = convert(&type_name, value, false);
                match operator.as_str() {
                    "=" => format!("{cell}.set({value});"),
                    compound => {
                        let operator = compound.trim_end_matches('=');
                        format!("{cell}.set({cell}.get() {operator} ({value}));")
                    }
                }
            }
        };
        let widget = self.locals[index].clone();
        let uses_event = lex(&handler.body)
            .map(|tokens| tokens.iter().any(|token| token.is_word("event")))
            .unwrap_or(true);
        let (tree, event_name) = (
            if takes_root { "tree" } else { "_tree" },
            if uses_event { "event" } else { "_event" },
        );
        if !lines.is_empty() {
            lines.push(plain(String::new()));
        }
        lines.push(cited(
            format!("tree.set_handler::<{event}, _>({widget}, move |{tree}, {event_name}| {{"),
            handler.line,
        ));
        self.uses_tree = true;
        lines.push(indented(
            1,
            "::std::boxed::Box::pin(async move {".to_string(),
        ));
        if takes_root {
            let component = self.component_type();
            lines.push(indented(
                2,
                "if let ::std::option::Option::Some(mut taken) = tree.lift_widget(id) {"
                    .to_string(),
            ));
            lines.push(indented(
                3,
                format!(
                    "if let ::std::option::Option::Some(root) = ::navkit::widget::find_mut::<{component}>(&mut *taken) {{"
                ),
            ));
            lines.push(indented(4, statement));
            lines.push(indented(3, "}".to_string()));
            lines.push(indented(3, "tree.restore_widget(id, taken);".to_string()));
            lines.push(indented(2, "}".to_string()));
        } else {
            lines.push(indented(2, statement));
        }
        lines.push(indented(2, "true".to_string()));
        lines.push(indented(1, "})".to_string()));
        lines.push(plain("});".to_string()));
        Ok(())
    }

    /// One stub per event the child at `index` emits that no line handles.
    fn wire_stubs(
        &mut self,
        index: usize,
        lines: &mut Vec<Line>,
        stubs: &mut Vec<(String, String, String, String, usize)>,
    ) -> Result<(), MarkupError> {
        let block = self.blocks[index];
        let Some(id) = &block.id else {
            return Ok(());
        };
        let explicit: BTreeSet<&str> = block.handlers.iter().map(|h| h.name.as_str()).collect();
        let mut events = self.resolved.class_of(index).events.clone();
        events.sort_by(|a, b| a.handler.cmp(&b.handler));
        events.dedup_by(|a, b| a.handler == b.handler);
        let line = block.id_line.unwrap_or(block.line);
        let component = self.component_type();
        let trait_name = format!("{}Events", self.name());
        for event in events {
            if explicit.contains(event.handler.as_str()) {
                continue;
            }
            let composed = format!("on_{id}_{}", event.handler.trim_start_matches("on_"));
            stubs.push((
                composed.clone(),
                id.clone(),
                event.handler.clone(),
                event.path.clone(),
                line,
            ));
            if !lines.is_empty() {
                lines.push(plain(String::new()));
            }
            self.uses_tree = true;
            let local = &self.locals[index];
            lines.push(cited(
                format!(
                    "tree.set_handler::<{}, _>({local}, move |tree, event| {{",
                    event.path
                ),
                line,
            ));
            lines.push(indented(
                1,
                "::std::boxed::Box::pin(async move {".to_string(),
            ));
            lines.push(indented(
                2,
                "let ::std::option::Option::Some(mut taken) = tree.lift_widget(id) else {"
                    .to_string(),
            ));
            lines.push(indented(3, "return false;".to_string()));
            lines.push(indented(2, "};".to_string()));
            lines.push(indented(
                2,
                format!(
                    "let claimed = match ::navkit::widget::find_mut::<{component}>(&mut *taken) {{"
                ),
            ));
            lines.push(indented(
                3,
                format!(
                    "::std::option::Option::Some(root) => <{component} as {trait_name}>::{composed}(root, id, tree, event).await,"
                ),
            ));
            lines.push(indented(
                3,
                "::std::option::Option::None => false,".to_string(),
            ));
            lines.push(indented(2, "};".to_string()));
            lines.push(indented(2, "tree.restore_widget(id, taken);".to_string()));
            lines.push(indented(2, "claimed".to_string()));
            lines.push(indented(1, "})".to_string()));
            lines.push(plain("});".to_string()));
        }
        Ok(())
    }
}

/// `a Label`, `an Inner`: what an `expect` says it expected.
fn article(type_name: &str) -> String {
    let is_vowel = type_name.starts_with(['A', 'E', 'I', 'O', 'U']);
    format!("{} {type_name}", if is_vowel { "an" } else { "a" })
}

fn cited(code: String, source: usize) -> Line {
    Line {
        indent: 0,
        code,
        source: Some(source),
    }
}

fn plain(code: String) -> Line {
    Line {
        indent: 0,
        code,
        source: None,
    }
}

fn indented(indent: usize, code: String) -> Line {
    Line {
        indent,
        code,
        source: None,
    }
}

fn doc_line(text: &str) -> Line {
    plain(if text.is_empty() {
        "///".to_string()
    } else {
        format!("/// {text}")
    })
}

/// The value part of `Type = value`, or the whole expression.
fn value_part(expression: &str) -> String {
    let Ok(tokens) = lex(expression) else {
        return expression.to_string();
    };
    match split_type(&tokens) {
        Some(at) => {
            let chars: Vec<char> = expression.chars().collect();
            chars[tokens[at].end..]
                .iter()
                .collect::<String>()
                .trim()
                .to_string()
        }
        None => expression.to_string(),
    }
}

/// A value as a cell of `type_name` takes it: a string literal becomes the
/// `String` it stands for, which Python's `str` never needed.
fn convert(type_name: &str, compiled: &Compiled, is_binding: bool) -> String {
    let expression = &compiled.expression;
    let is_string_literal = compiled.constant && expression.starts_with(['"', 'r']);
    let is_string = matches!(type_name, "::std::string::String" | "String");
    match (is_string_literal, is_string) {
        (true, true) => format!("::std::string::String::from({expression})"),
        // A type that could not be read: `Into` converts to a `String` and
        // is the identity for anything else.
        (true, false) if !is_binding => format!("::std::convert::Into::into({expression})"),
        _ => expression.clone(),
    }
}
