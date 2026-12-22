//! Everything a document can only get wrong against the components it names.
//!
//! Python's `navml/checks.py`.  The parser refused everything a document can
//! fail on its own; what is left needs to know what an imported component
//! declares and emits, or what the hand-written half beside the document
//! says, and it is all here, raised as a [`MarkupError`] naming the `.nml`
//! line.  Nothing in this module emits anything, and nothing in the emitter is
//! a check that belongs here.
//!
//! Rust changes three answers.  A child block compiles to `insert(tree,
//! frame)`, so that is the constructor a widget must have.  A literal cannot
//! be stored on an attribute a type does not have, as Python's `setattr` can,
//! so a line naming nothing is refused whatever it holds.  And the generated
//! code names its locals after ids, so an id may be neither one of the names
//! it takes for itself nor begin with `_`, which its handles do.

use std::collections::{BTreeMap, BTreeSet};

use navkit::stylesheet::{
    PropertyDefault, PropertySpec, StyleProperty, StylesheetError, Value, check_declarations,
    declared_property, register_property,
};

use crate::errors::MarkupError;
use crate::expression::{
    Names, Reference, Statement, Subject, compile_expression, compile_handler,
};
use crate::parser::{Directive, StylePropertyDecl};
use crate::resolve::{AttributeKind, Component, Resolved, value_word};
use crate::source::FieldKind;

/// Names the generated `build` takes for itself.
pub const MACHINERY: [&str; 5] = ["tree", "id", "geometry", "base", "markup"];

/// Refuse `resolved`'s document, or return having found nothing.  `live` is
/// every handler some known event answers to.
pub fn check(
    resolved: &Resolved,
    live: &BTreeMap<String, BTreeSet<String>>,
) -> Result<(), MarkupError> {
    let checker = Checker { resolved, live };
    checker.declarations()?;
    checker.ids()?;
    checker.aliases()?;
    checker.children()?;
    checker.properties()?;
    checker.styles()?;
    checker.handlers()?;
    checker.keys()?;
    checker.sibling()?;
    Ok(())
}

struct Checker<'a> {
    resolved: &'a Resolved,
    live: &'a BTreeMap<String, BTreeSet<String>>,
}

impl Checker<'_> {
    fn refuse(&self, message: impl Into<String>, line: usize) -> MarkupError {
        MarkupError::new(message, line, self.resolved.filename())
    }

    fn base_name(&self) -> String {
        match &self.resolved.base {
            Some(base) => base.name.clone(),
            None => "Component".to_string(),
        }
    }

    /// Everything a declaration or an id may not be called.
    fn banned(&self) -> BTreeSet<String> {
        let mut banned: BTreeSet<String> = navkit::widget::GEOMETRY_FIELDS
            .iter()
            .map(|field| field.name.to_string())
            .collect();
        if let Some(base) = &self.resolved.base {
            banned.extend(base.attributes.keys().cloned());
        }
        banned
    }

    // -- what the root block declares -----------------------------------------

    /// No declaration may shadow something the base already has, with
    /// navkit's one exception: a `style_property` may re-declare one the base
    /// has, agreeing on the vocabulary but not the default.
    fn declarations(&self) -> Result<(), MarkupError> {
        let banned = self.banned();
        for directive in &self.resolved.document.root.declarations {
            if let Directive::Event(_) = directive {
                continue;
            }
            let name = directive.name();
            if MACHINERY.contains(&name) {
                return Err(self.refuse(
                    format!("{name} is a name the generated code takes for itself"),
                    directive.line(),
                ));
            }
            let redeclared = matches!(directive, Directive::StyleProperty(_))
                && self.resolved.base.as_ref().is_some_and(|base| {
                    base.attributes
                        .get(name)
                        .is_some_and(|a| a.kind == AttributeKind::StyleProperty)
                });
            if banned.contains(name) && !redeclared {
                return Err(self.refuse(
                    format!("{name} is already an attribute of {}", self.base_name()),
                    directive.line(),
                ));
            }
            match directive {
                Directive::StyleProperty(declaration) => self.style_property(declaration)?,
                Directive::Property(declaration) => {
                    self.resolved
                        .declared_type(&declaration.expression)
                        .map_err(|message| self.refuse(message, declaration.line))?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Two declarations of one key must agree on the vocabulary.
    fn style_property(&self, declaration: &StylePropertyDecl) -> Result<(), MarkupError> {
        let proposed = PropertySpec {
            kind: kind_of(&declaration.default),
            values: declaration
                .values
                .as_ref()
                .map(|values| values.iter().map(value_word).collect()),
        };
        if let Some(existing) = declared_property(&declaration.name) {
            if existing != proposed {
                return Err(self.refuse(
                    format!(
                        "{} is already declared, and differently: {existing} against {proposed}",
                        declaration.name
                    ),
                    declaration.line,
                ));
            }
            return Ok(());
        }
        // Declared for the rest of this build, so a style: block may use it.
        let _ = leaked(declaration).try_register();
        Ok(())
    }

    fn ids(&self) -> Result<(), MarkupError> {
        let banned = self.banned();
        for block in self.resolved.blocks() {
            let Some(id) = &block.id else {
                continue;
            };
            let line = block.id_line.unwrap_or(block.line);
            if MACHINERY.contains(&id.as_str()) {
                return Err(self.refuse(
                    format!("{id} is a name the generated code takes for itself"),
                    line,
                ));
            }
            if id.starts_with('_') {
                return Err(self.refuse(
                    format!(
                        "{id} begins with '_', which the generated code keeps for its own names"
                    ),
                    line,
                ));
            }
            if banned.contains(id) {
                return Err(self.refuse(
                    format!("{id} is already an attribute of {}", self.base_name()),
                    line,
                ));
            }
        }
        Ok(())
    }

    /// An alias forwards to a reactive attribute, and to nothing else.
    fn aliases(&self) -> Result<(), MarkupError> {
        for directive in &self.resolved.document.root.declarations {
            let Directive::Alias(declaration) = directive else {
                continue;
            };
            let index = self.resolved.ids[&declaration.target];
            let target = self.resolved.class_of(index);
            let found = target.attributes.get(&declaration.attribute);
            let Some(found) = found.filter(|found| found.is_reactive()) else {
                if !target.is_known {
                    continue;
                }
                return Err(self.refuse(
                    format!(
                        "{} is not a reactive attribute of {}; an alias forwards to a cell, and a \
                         plain attribute has none",
                        declaration.attribute, target.name
                    ),
                    declaration.line,
                ));
            };
            if found.is_computed {
                return Err(self.refuse(
                    format!(
                        "{}.{} is computed, so an alias to it could never be written",
                        target.name, declaration.attribute
                    ),
                    declaration.line,
                ));
            }
        }
        Ok(())
    }

    // -- what a child block constructs -----------------------------------------

    /// A child block compiles to `insert(tree, frame)` and nothing else.
    fn children(&self) -> Result<(), MarkupError> {
        for (index, block) in self.resolved.blocks().into_iter().enumerate().skip(1) {
            let class = self.resolved.class_of(index);
            if !class.is_known {
                continue;
            }
            match &class.insert {
                None => {
                    return Err(self.refuse(
                        format!(
                            "{} has no insert(tree, frame), which is how markup constructs a child",
                            class.name
                        ),
                        block.line,
                    ));
                }
                Some(parameters) => {
                    let required: Vec<&str> = parameters
                        .iter()
                        .map(String::as_str)
                        .filter(|name| !matches!(*name, "tree" | "frame"))
                        .collect();
                    if !required.is_empty() || parameters.len() != 2 {
                        return Err(self.refuse(
                            format!(
                                "{} requires {} at construction; markup constructs a child \
                                 with insert(tree, frame) alone",
                                class.name,
                                required.join(", ")
                            ),
                            block.line,
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    // -- what a property line lands on ------------------------------------------

    fn properties(&self) -> Result<(), MarkupError> {
        for (index, block) in self.resolved.blocks().into_iter().enumerate() {
            for line in &block.properties {
                self.property(index, &line.name, &line.expression, line.line)?;
            }
        }
        Ok(())
    }

    fn property(
        &self,
        index: usize,
        name: &str,
        expression: &str,
        line: usize,
    ) -> Result<(), MarkupError> {
        let class: &Component = self.resolved.class_of(index);
        let found = self.resolved.attribute(index, name);
        let class_name = &class.name;
        if let Some(found) = &found {
            if found.kind == AttributeKind::StyleProperty {
                return Err(self.refuse(
                    format!(
                        "{name} is a style property of {class_name}; it is authored in a sheet, in \
                         a style: block here, and never assigned"
                    ),
                    line,
                ));
            }
            if found.is_computed {
                return Err(self.refuse(
                    format!("{class_name}.{name} is computed; assign what it derives from"),
                    line,
                ));
            }
        }
        let is_plain = found
            .as_ref()
            .is_some_and(|found| found.kind == AttributeKind::Field(FieldKind::Plain));
        let known = class.is_known || index == 0;
        if (found.is_none() && known || is_plain) && self.is_binding(index, expression, line)? {
            return Err(self.refuse(
                format!(
                    "{class_name} does not declare {name} reactive, so the expression would be \
                     stored rather than followed"
                ),
                line,
            ));
        }
        if found.is_none() && known {
            return Err(self.refuse(
                format!("{class_name} has no attribute {name} to assign"),
                line,
            ));
        }
        Ok(())
    }

    fn is_binding(&self, index: usize, expression: &str, line: usize) -> Result<bool, MarkupError> {
        let own = self.resolved.own(index);
        let ids: BTreeSet<String> = self.resolved.ids.keys().cloned().collect();
        let mut resolve = |_: &Reference| Ok(String::new());
        let compiled = compile_expression(
            expression,
            Names {
                own: &own,
                ids: &ids,
            },
            &mut resolve,
            line,
            self.resolved.filename(),
        )?;
        Ok(compiled.rewritten)
    }

    // -- what a key table names ---------------------------------------------------

    /// A key table belongs to the type and is made before any instance, so
    /// its commands can name only what the import block brings in: never
    /// `self`, `root`, `parent`, an id or one of the component's own
    /// attributes.  Whether the value is a command at all is rustc's
    /// question, asked at the cited line.
    fn keys(&self) -> Result<(), MarkupError> {
        let Some(table) = &self.resolved.document.root.keys else {
            return Ok(());
        };
        let own = self.resolved.own(0);
        let ids: BTreeSet<String> = self.resolved.ids.keys().cloned().collect();
        for binding in &table.bindings {
            let mut resolve = |reference: &Reference| {
                let name = match (&reference.subject, &reference.attribute) {
                    (Subject::Owner, Some(attribute)) => attribute.clone(),
                    (Subject::Owner, None) => "self".to_string(),
                    (Subject::Root, _) => "root".to_string(),
                    (Subject::Parent, _) => "parent".to_string(),
                    (Subject::Id(id), _) => id.clone(),
                };
                Err(format!(
                    "'{name}' is not imported; a key table belongs to the class and is made \
                     before any instance, so it can name only what the import block brings in"
                ))
            };
            compile_expression(
                &binding.command,
                Names {
                    own: &own,
                    ids: &ids,
                },
                &mut resolve,
                binding.line,
                self.resolved.filename(),
            )?;
        }
        Ok(())
    }

    // -- what a style block says -------------------------------------------------

    /// A `style:` block is a stylesheet fragment, checked as one: names
    /// against the union a `.nss` sheet is checked against, values against
    /// the same grammar, and a `$variable` passed over.
    fn styles(&self) -> Result<(), MarkupError> {
        // What the components here declare joins that union for the build.
        for class in &self.resolved.classes {
            for attribute in class.attributes.values() {
                if attribute.kind == AttributeKind::StyleProperty
                    && declared_property(&attribute.name).is_none()
                {
                    register_property(&[attribute.name.as_str()]);
                }
            }
        }
        for block in self.resolved.blocks() {
            let Some(style) = &block.style else {
                continue;
            };
            for declaration in &style.declarations {
                check_declarations(
                    &format!("{}: {}", declaration.name, declaration.value),
                    declaration.line,
                    self.resolved.filename(),
                )
                .map_err(|error: StylesheetError| self.refuse(error.message, declaration.line))?;
            }
        }
        Ok(())
    }

    // -- what a handler line lands on -------------------------------------------

    fn handlers(&self) -> Result<(), MarkupError> {
        for (index, block) in self.resolved.blocks().into_iter().enumerate() {
            let class = self.resolved.class_of(index);
            for handler in &block.handlers {
                let emits: BTreeSet<&str> =
                    class.events.iter().map(|e| e.handler.as_str()).collect();
                let is_emitted = index > 0 && emits.contains(handler.name.as_str());
                if !is_emitted && !self.live.contains_key(&handler.name) {
                    let emits = if emits.is_empty() {
                        "nothing".to_string()
                    } else {
                        emits.into_iter().collect::<Vec<_>>().join(", ")
                    };
                    return Err(self.refuse(
                        format!(
                            "nothing raises {}; {} emits {emits}",
                            handler.name, class.name
                        ),
                        handler.line,
                    ));
                }
                if let Some(owner) = self.implements(index, &handler.name) {
                    return Err(self.refuse(
                        format!(
                            "{owner} already implements {}, and an assignment beats a method; \
                             call it from this line instead of replacing it",
                            handler.name
                        ),
                        handler.line,
                    ));
                }
                self.handler_body(index, &handler.body, handler.line)?;
            }
        }
        Ok(())
    }

    /// Which type owns the handler `name`, where owning it makes the line a
    /// mistake: a markup handler is installed on the one widget and is found
    /// before the type's method.  On the root block the type in question is
    /// the hand-written half, read rather than compiled.
    fn implements(&self, index: usize, name: &str) -> Option<String> {
        if index == 0 {
            let sibling = self.resolved.sibling.as_ref()?;
            let component = sibling.component(&self.resolved.document.root.type_name)?;
            return component
                .methods
                .contains_key(name)
                .then(|| format!("{}'s {}", sibling.filename(), component.name));
        }
        let class = self.resolved.class_of(index);
        class.implements(name).then(|| class.name.clone())
    }

    /// A body awaits what the hand-written half spells `async fn`, and
    /// nothing else.
    fn handler_body(&self, index: usize, body: &str, line: usize) -> Result<(), MarkupError> {
        let Some(sibling) = &self.resolved.sibling else {
            return Ok(());
        };
        let Some(component) = sibling.component(&self.resolved.document.root.type_name) else {
            return Ok(());
        };
        let own = self.resolved.own(index);
        let ids: BTreeSet<String> = self.resolved.ids.keys().cloned().collect();
        let mut resolve = |_: &Reference| Ok(String::new());
        let compiled = compile_handler(
            body,
            Names {
                own: &own,
                ids: &ids,
            },
            &mut resolve,
            line,
            self.resolved.filename(),
        )?;
        let _: &Statement = &compiled.statement;
        for (subject, name, awaited) in compiled.calls {
            let reaches_root = subject == Subject::Root || subject == Subject::Owner && index == 0;
            if !reaches_root {
                continue;
            }
            let Some(method) = component.methods.get(&name) else {
                continue;
            };
            if awaited && !method.is_async {
                return Err(self.refuse(
                    format!(
                        "{}'s {name} is not async, so it cannot be awaited",
                        sibling.filename()
                    ),
                    line,
                ));
            }
            if !awaited && method.is_async {
                return Err(self.refuse(
                    format!(
                        "{}'s {name} is async, so without .await this line builds a future and \
                         drops it",
                        sibling.filename()
                    ),
                    line,
                ));
            }
        }
        Ok(())
    }

    // -- what the hand-written half says about the document ----------------------

    fn sibling(&self) -> Result<(), MarkupError> {
        let Some(sibling) = &self.resolved.sibling else {
            return Ok(());
        };
        let root = &self.resolved.document.root;
        // Which half declares an event follows which half emits it.
        for directive in &root.declarations {
            if let Directive::Event(declaration) = directive
                && (sibling.declared.contains(&declaration.name)
                    || sibling.types.contains_key(&declaration.name))
            {
                return Err(self.refuse(
                    format!(
                        "{} is declared in {} too; a component declares an event in the half \
                         that emits it, and never in both",
                        declaration.name,
                        sibling.filename()
                    ),
                    declaration.line,
                ));
            }
        }
        let Some(component) = sibling.component(&root.type_name) else {
            return Ok(());
        };
        let ids: BTreeSet<&str> = self.resolved.ids.keys().map(String::as_str).collect();
        let declared: BTreeSet<&str> = root.declarations.iter().map(Directive::name).collect();

        // A composed name in the `.rs` must name an id the markup still has.
        for (name, method) in &component.methods {
            if self.live.contains_key(name) || !name.starts_with("on_") {
                continue;
            }
            for handler in self.live.keys() {
                let stem = handler.trim_start_matches("on_");
                let Some(target) = name
                    .strip_prefix("on_")
                    .and_then(|rest| rest.strip_suffix(&format!("_{stem}")))
                else {
                    continue;
                };
                if !target.is_empty() && !ids.contains(target) {
                    return Err(self.refuse(
                        format!(
                            "{}:{} defines {name}, but {target} is not an id in this document",
                            sibling.filename(),
                            method.line
                        ),
                        root.line,
                    ));
                }
            }
        }

        // A stub's name may not already mean something else.
        for (index, block) in self.resolved.blocks().into_iter().enumerate().skip(1) {
            let Some(id) = &block.id else {
                continue;
            };
            for event in &self.resolved.class_of(index).events {
                let composed = format!("on_{id}_{}", event.handler.trim_start_matches("on_"));
                let line = block.id_line.unwrap_or(block.line);
                if self.live.contains_key(&composed) {
                    return Err(self.refuse(
                        format!(
                            "the stub for this child would be called {composed}, which is already \
                             the handler of an event type"
                        ),
                        line,
                    ));
                }
                if ids.contains(composed.as_str()) || declared.contains(composed.as_str()) {
                    return Err(self.refuse(
                        format!(
                            "the stub for this child would be called {composed}, which this \
                             document already declares"
                        ),
                        line,
                    ));
                }
            }
        }

        // A field of the hand-written half the markup declares too: the
        // hand-written one would shadow the markup's through the `Deref`.
        for (name, field) in &component.fields {
            if declared.contains(name.as_str()) || ids.contains(name.as_str()) {
                return Err(self.refuse(
                    format!(
                        "{}:{} declares {name}, which this document declares too",
                        sibling.filename(),
                        field.line
                    ),
                    root.line,
                ));
            }
        }
        Ok(())
    }
}

fn kind_of(value: &Value) -> Option<navkit::stylesheet::PropertyKind> {
    use navkit::stylesheet::PropertyKind;
    match value {
        Value::Flag(_) => Some(PropertyKind::Flag),
        Value::Number(_) => Some(PropertyKind::Number),
        Value::Keyword(_) => Some(PropertyKind::Keyword),
        Value::Color(_) => None,
    }
}

/// A markup `style_property` as navkit's `StyleProperty`, for registering in
/// the build: its strings live as long as the build script, which is what
/// `'static` asks of them.
fn leaked(declaration: &StylePropertyDecl) -> StyleProperty {
    let leak = |text: String| -> &'static str { Box::leak(text.into_boxed_str()) };
    let default = match &declaration.default {
        Value::Flag(flag) => PropertyDefault::Flag(*flag),
        Value::Number(number) => PropertyDefault::Number(*number),
        other => PropertyDefault::Keyword(leak(value_word(other))),
    };
    let values = declaration.values.as_ref().map(|values| {
        let words: Vec<&'static str> = values.iter().map(|value| leak(value_word(value))).collect();
        let words: &'static [&'static str] = Box::leak(words.into_boxed_slice());
        words
    });
    StyleProperty {
        name: leak(declaration.name.clone()),
        default,
        values,
    }
}
