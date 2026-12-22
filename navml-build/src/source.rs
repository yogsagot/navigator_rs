//! Reading a hand-written `.rs` without compiling it.
//!
//! Python's `navml/sibling.py`, which reads the `.py` beside a document with
//! `ast.parse` rather than importing it.  The Rust generator has a stronger
//! reason to do the same: it runs in a `build.rs`, before the crate it reads
//! exists as anything but text, so **reading is the only way it learns what a
//! hand-written type declares** -- the hand-written half beside a document,
//! and the Rust-only components a document places as children.
//!
//! What is read is deliberately shallow, and all of it is *spelling*: the
//! module's `use` items, each `struct`'s fields (and whether a field is a
//! `Reactive` or a `Computed`), the methods each type's `impl` blocks define
//! and whether each is `async`, which of them sit in an `impl Widget`, the
//! event types `fn emits` names, the `StyleProperty` constants, the
//! parameters of `fn insert`, and which types implement `CustomEvent`.  A name
//! is a name here, never a resolved type; [`crate::resolve`] follows the
//! `use` items when it needs a path.
//!
//! A shallow reader can be fooled by a macro that writes a struct, or by a
//! method defined in another file; what it misses, rustc reports, at the
//! generated line that cites the markup.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::errors::MarkupError;
use crate::lexer::{Kind, Token, closing, lex_lines, span};
use crate::parser::use_paths;

/// What a field holds, as far as generated code is concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldKind {
    /// `Reactive<T>`: read with `.get()`, written with `.set()` and `.bind()`.
    Reactive,
    /// `Computed<T>`: read only.
    Computed,
    /// Anything else: a literal may be assigned to it, a binding may not.
    Plain,
}

/// One field of a struct.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub line: usize,
    pub kind: FieldKind,
    /// The value's type as written: `T` of a `Reactive<T>` or `Computed<T>`,
    /// otherwise the whole type.
    pub type_text: String,
}

/// One `fn` in an `impl` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Method {
    pub name: String,
    pub line: usize,
    pub is_async: bool,
    /// The trait the `impl` block implements, by its last segment, or `None`
    /// for an inherent method.
    pub of_trait: Option<String>,
}

/// One `const NAME: StyleProperty = ...;` in an `impl` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StylePropertySource {
    /// The `.nss` key: the constructor's first string literal.
    pub key: String,
    pub constant: String,
    /// The constructor as written, whitespace collapsed.
    pub constructor: String,
    pub line: usize,
}

/// One module-level type, as far as spelling goes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceType {
    pub name: String,
    pub line: usize,
    pub fields: BTreeMap<String, Field>,
    pub methods: BTreeMap<String, Method>,
    /// Whether an `impl Widget for` this type was found.
    pub is_widget: bool,
    /// The types `fn emits` names in `EventType::of::<..>()`, as written.
    pub emits: Vec<String>,
    pub style_properties: Vec<StylePropertySource>,
    /// The string literals `fn type_names` returns, if it spells them out
    /// (`vec!["DockLayout", "Layout"]`) -- a Rust-only type's names, its
    /// bases' included, for a document deriving from it.
    pub type_names: Vec<String>,
    /// The parameter names of `fn insert`, if the type defines one.
    pub insert: Option<Vec<String>>,
    /// The `Target` of an `impl Deref for` this type, as written: what a
    /// Rust-only widget embeds and reads through, Rust's stand-in for
    /// Python's base class (`TreeView` derefs to `ListViewer`).
    pub deref_target: Option<String>,
}

/// A hand-written `.rs`, read rather than compiled.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceFile {
    pub path: PathBuf,
    /// Every name the module's `use` items bind, mapped to its full path and
    /// the line of the item.
    pub imports: BTreeMap<String, (String, usize)>,
    /// Module-level structs, and types with an `impl` block here.
    pub types: BTreeMap<String, SourceType>,
    /// Every type the module declares by name -- struct, enum, trait, type
    /// alias -- whatever it is.
    pub declared: BTreeSet<String>,
    /// Types with an `impl CustomEvent for` here, mapped to its line.
    pub events: BTreeMap<String, usize>,
}

impl SourceFile {
    pub fn filename(&self) -> String {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The type the generated half belongs to, or describes.
    pub fn component(&self, name: &str) -> Option<&SourceType> {
        self.types.get(name)
    }

    /// Read `path`, or `None` where there is no such file.
    ///
    /// A component is markup alone, Rust alone, or both, so the absence of a
    /// `.rs` is one of the three shapes rather than a failure.  A file that
    /// does not tokenise is refused naming the `.rs`, not a document: it is
    /// Rust's complaint about a Rust file.
    pub fn read(path: &Path) -> Result<Option<SourceFile>, MarkupError> {
        if !path.exists() {
            return Ok(None);
        }
        let filename = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let text = std::fs::read_to_string(path)
            .map_err(|error| MarkupError::new(error.to_string(), 0, &filename))?;
        let mut file = SourceFile::parse(&text)
            .map_err(|(message, line)| MarkupError::new(message, line, &filename))?;
        file.path = path.to_path_buf();
        Ok(Some(file))
    }

    /// Read `text`, as [`SourceFile::read`] reads a file.
    pub fn parse(text: &str) -> Result<SourceFile, (String, usize)> {
        let tokens = lex_lines(text)?;
        let chars: Vec<char> = text.chars().collect();
        let mut file = SourceFile::default();
        Reader {
            tokens: &tokens,
            chars: &chars,
        }
        .items(0, tokens.len(), &mut file)?;
        Ok(file)
    }
}

struct Reader<'a> {
    tokens: &'a [Token],
    chars: &'a [char],
}

impl Reader<'_> {
    fn token(&self, index: usize) -> Option<&Token> {
        self.tokens.get(index)
    }

    fn word_at(&self, index: usize, word: &str) -> bool {
        self.token(index).is_some_and(|token| token.is_word(word))
    }

    /// Past the bracket opened at `index`, or past the end on a bad file.
    fn skip_group(&self, index: usize) -> usize {
        closing(self.tokens, index).map_or(self.tokens.len(), |close| close + 1)
    }

    /// Past the `;` ending an item, or past the group a `{` opens first.
    fn skip_item(&self, mut index: usize, end: usize) -> usize {
        while index < end {
            let token = &self.tokens[index];
            if token.is(";") {
                return index + 1;
            }
            if token.kind == Kind::Open {
                let after = self.skip_group(index);
                if token.is("{") {
                    return after;
                }
                index = after;
                continue;
            }
            index += 1;
        }
        end
    }

    /// The module-level items between `start` and `end`.
    fn items(
        &self,
        start: usize,
        end: usize,
        file: &mut SourceFile,
    ) -> Result<(), (String, usize)> {
        let mut index = start;
        while index < end {
            let token = &self.tokens[index];
            // Attributes and visibility say nothing the reader asks about.
            if token.is("#") {
                index += 1;
                if self.token(index).is_some_and(|t| t.is("!")) {
                    index += 1;
                }
                if self.token(index).is_some_and(|t| t.is("[")) {
                    index = self.skip_group(index);
                }
                continue;
            }
            if token.is_word("pub") {
                index += 1;
                if self.token(index).is_some_and(|t| t.is("(")) {
                    index = self.skip_group(index);
                }
                continue;
            }
            if token.is_word("use") {
                index = self.read_use(index, end, file)?;
                continue;
            }
            if token.is_word("struct") {
                index = self.read_struct(index, end, file);
                continue;
            }
            if token.is_word("impl") {
                index = self.read_impl(index, end, file);
                continue;
            }
            if ["enum", "trait", "type", "union"]
                .iter()
                .any(|word| token.is_word(word))
                && let Some(name) = self.token(index + 1).filter(|t| t.kind == Kind::Word)
            {
                file.declared.insert(name.text.clone());
            }
            index = self.skip_item(index, end);
        }
        Ok(())
    }

    fn read_use(
        &self,
        index: usize,
        end: usize,
        file: &mut SourceFile,
    ) -> Result<usize, (String, usize)> {
        let line = self.tokens[index].line;
        let mut last = index + 1;
        while last < end && !self.tokens[last].is(";") {
            last += 1;
        }
        if last == index + 1 || last >= end {
            return Ok(last + 1);
        }
        let body = span(self.chars, &self.tokens[index + 1], &self.tokens[last - 1]);
        let body = body.replace(":: ", "::").replace(" ::", "::");
        let paths = use_paths(&body).unwrap_or_default();
        for (name, path) in paths {
            file.imports.insert(name, (path, line));
        }
        Ok(last + 1)
    }

    fn read_struct(&self, index: usize, end: usize, file: &mut SourceFile) -> usize {
        let Some(name) = self.token(index + 1).filter(|t| t.kind == Kind::Word) else {
            return self.skip_item(index, end);
        };
        file.declared.insert(name.text.clone());
        let entry = file
            .types
            .entry(name.text.clone())
            .or_insert_with(|| SourceType {
                name: name.text.clone(),
                ..SourceType::default()
            });
        entry.line = name.line;
        // Past any generics, to the body: `{` for named fields, anything else
        // for a tuple or unit struct, whose fields are not names.
        let mut at = index + 2;
        let mut angle = 0;
        while at < end {
            let token = &self.tokens[at];
            match token.text.as_str() {
                "<" => angle += 1,
                ">" => angle -= 1,
                "{" if angle == 0 => break,
                ";" if angle == 0 => return at + 1,
                "(" if angle == 0 => return self.skip_item(at, end),
                _ => {}
            }
            at += 1;
        }
        if at >= end {
            return end;
        }
        let close = closing(self.tokens, at).unwrap_or(end);
        let fields = self.fields(at + 1, close);
        entry
            .fields
            .extend(fields.into_iter().map(|field| (field.name.clone(), field)));
        close + 1
    }

    /// `[attributes] [pub] name: Type,` runs between `start` and `end`.
    fn fields(&self, start: usize, end: usize) -> Vec<Field> {
        let mut found = Vec::new();
        let mut index = start;
        while index < end {
            let token = &self.tokens[index];
            if token.is("#") {
                index += 1;
                if self.token(index).is_some_and(|t| t.is("[")) {
                    index = self.skip_group(index);
                }
                continue;
            }
            if token.is_word("pub") {
                index += 1;
                if self.token(index).is_some_and(|t| t.is("(")) {
                    index = self.skip_group(index);
                }
                continue;
            }
            let is_field =
                token.kind == Kind::Word && self.token(index + 1).is_some_and(|t| t.is(":"));
            if !is_field {
                index += 1;
                continue;
            }
            // The type runs to the `,` outside every bracket and `<..>`.
            let first = index + 2;
            let mut at = first;
            let mut depth = 0i32;
            while at < end {
                let next = &self.tokens[at];
                match (next.kind, next.text.as_str()) {
                    (Kind::Open, _) | (_, "<") => depth += 1,
                    (Kind::Close, _) | (_, ">") => depth -= 1,
                    (_, ">>") => depth -= 2,
                    (_, ",") if depth == 0 => break,
                    _ => {}
                }
                at += 1;
            }
            if at > first {
                let written = span(self.chars, &self.tokens[first], &self.tokens[at - 1]);
                let (kind, type_text) = classify(&written);
                found.push(Field {
                    name: token.text.clone(),
                    line: token.line,
                    kind,
                    type_text,
                });
            }
            index = at + 1;
        }
        found
    }

    fn read_impl(&self, index: usize, end: usize, file: &mut SourceFile) -> usize {
        // The header runs to the `{` outside `<..>`: `impl<T> Trait for Type<T>`.
        let mut at = index + 1;
        let mut angle = 0;
        let mut words: Vec<(usize, &Token)> = Vec::new();
        while at < end {
            let token = &self.tokens[at];
            match token.text.as_str() {
                "<" => angle += 1,
                ">" => angle -= 1,
                ">>" => angle -= 2,
                "{" if angle == 0 => break,
                _ => {}
            }
            if angle == 0 && token.kind == Kind::Word {
                words.push((at, token));
            }
            at += 1;
        }
        if at >= end {
            return end;
        }
        let close = closing(self.tokens, at).unwrap_or(end);
        let words: Vec<&str> = words
            .iter()
            .map(|(_, token)| token.text.as_str())
            .filter(|word| !matches!(*word, "dyn" | "where" | "unsafe"))
            .collect();
        let (of_trait, type_name) = match words.iter().position(|word| *word == "for") {
            Some(position) => (
                words[..position].last().map(|word| word.to_string()),
                words[position + 1..].last().copied(),
            ),
            None => (None, words.last().copied()),
        };
        let Some(type_name) = type_name else {
            return close + 1;
        };
        if of_trait.as_deref() == Some("CustomEvent") {
            file.events
                .insert(type_name.to_string(), self.tokens[index].line);
        }
        let entry = file
            .types
            .entry(type_name.to_string())
            .or_insert_with(|| SourceType {
                name: type_name.to_string(),
                line: self.tokens[index].line,
                ..SourceType::default()
            });
        if of_trait.as_deref() == Some("Widget") {
            entry.is_widget = true;
        }
        self.impl_body(at + 1, close, of_trait, entry);
        close + 1
    }

    fn impl_body(
        &self,
        start: usize,
        end: usize,
        of_trait: Option<String>,
        entry: &mut SourceType,
    ) {
        let mut index = start;
        let mut is_async = false;
        while index < end {
            let token = &self.tokens[index];
            if token.is("#") {
                index += 1;
                if self.token(index).is_some_and(|t| t.is("[")) {
                    index = self.skip_group(index);
                }
                continue;
            }
            if token.is_word("async") {
                is_async = true;
                index += 1;
                continue;
            }
            if token.is_word("fn")
                && let Some(name) = self.token(index + 1).filter(|t| t.kind == Kind::Word)
            {
                entry.methods.insert(
                    name.text.clone(),
                    Method {
                        name: name.text.clone(),
                        line: name.line,
                        is_async,
                        of_trait: of_trait.clone(),
                    },
                );
                let after = self.skip_item(index, end);
                if name.is_word("emits") {
                    entry.emits.extend(self.emitted(index, after));
                }
                if name.is_word("insert") {
                    entry.insert = Some(self.parameters(index, after));
                }
                if name.is_word("type_names") {
                    entry.type_names = (index..after)
                        .map(|at| &self.tokens[at])
                        .filter(|t| t.kind == Kind::Literal && t.text.starts_with('"'))
                        .map(|t| t.text.trim_matches('"').to_string())
                        .collect();
                }
                is_async = false;
                index = after;
                continue;
            }
            if token.is_word("type")
                && of_trait.as_deref() == Some("Deref")
                && self.token(index + 1).is_some_and(|t| t.is_word("Target"))
                && self.token(index + 2).is_some_and(|t| t.is("="))
            {
                let after = self.skip_item(index, end);
                let written: String = (index + 3..after)
                    .map(|at| self.tokens[at].text.as_str())
                    .take_while(|text| *text != ";")
                    .collect();
                entry.deref_target = Some(written);
                index = after;
                continue;
            }
            if token.is_word("const")
                && let Some(name) = self.token(index + 1).filter(|t| t.kind == Kind::Word)
            {
                let after = self.skip_item(index, end);
                self.style_property(index, after, &name.text, entry);
                index = after;
                continue;
            }
            if !token.is_word("pub") && !token.is_word("unsafe") {
                is_async = false;
            }
            index += 1;
        }
    }

    /// Every `T` in `EventType::of::<T>()` between `start` and `end`.
    fn emitted(&self, start: usize, end: usize) -> Vec<String> {
        let mut found = Vec::new();
        for index in start..end.saturating_sub(3) {
            let is_call = self.word_at(index, "of")
                && self.token(index + 1).is_some_and(|t| t.is("::"))
                && self.token(index + 2).is_some_and(|t| t.is("<"));
            if !is_call {
                continue;
            }
            let mut at = index + 3;
            let mut depth = 1;
            while at < end {
                match self.tokens[at].text.as_str() {
                    "<" => depth += 1,
                    ">" => depth -= 1,
                    ">>" => depth -= 2,
                    _ => {}
                }
                if depth <= 0 {
                    break;
                }
                at += 1;
            }
            if at > index + 3 {
                found.push(
                    span(self.chars, &self.tokens[index + 3], &self.tokens[at - 1])
                        .replace(' ', ""),
                );
            }
        }
        found
    }

    /// The parameter names of the `fn` at `start`.
    fn parameters(&self, start: usize, end: usize) -> Vec<String> {
        let Some(open) = (start..end).find(|at| self.tokens[*at].is("(")) else {
            return Vec::new();
        };
        let close = closing(self.tokens, open).unwrap_or(end);
        let mut names = Vec::new();
        let mut depth = 0;
        for at in open + 1..close {
            let token = &self.tokens[at];
            match token.kind {
                Kind::Open => depth += 1,
                Kind::Close => depth -= 1,
                _ => {}
            }
            let next_is_colon = self.token(at + 1).is_some_and(|t| t.is(":"));
            if depth == 0 && token.kind == Kind::Word && next_is_colon && token.text != "mut" {
                names.push(token.text.clone());
            }
        }
        names
    }

    /// `const NAME: StyleProperty = StyleProperty::keyword("icons", ..);`
    fn style_property(&self, start: usize, end: usize, constant: &str, entry: &mut SourceType) {
        let Some(equals) = (start..end).find(|at| self.tokens[*at].is("=")) else {
            return;
        };
        let typed = (start..equals).any(|at| self.word_at(at, "StyleProperty"));
        let last = if self.tokens.get(end - 1).is_some_and(|t| t.is(";")) {
            end - 2
        } else {
            end - 1
        };
        if !typed || last <= equals {
            return;
        }
        let key = (equals + 1..=last)
            .map(|at| &self.tokens[at])
            .find(|token| token.kind == Kind::Literal && token.text.starts_with('"'));
        let Some(key) = key else {
            return;
        };
        entry.style_properties.push(StylePropertySource {
            key: key.text.trim_matches('"').to_string(),
            constant: constant.to_string(),
            constructor: span(self.chars, &self.tokens[equals + 1], &self.tokens[last]),
            line: self.tokens[start].line,
        });
    }
}

/// `Reactive<T>` -> `(Reactive, T)`, also through a path such as
/// `navkit::reactive::Reactive<T>`; anything else is plain.
fn classify(written: &str) -> (FieldKind, String) {
    let compact = written.trim();
    for (wrapper, kind) in [
        ("Reactive", FieldKind::Reactive),
        ("Computed", FieldKind::Computed),
    ] {
        let Some(open) = compact.find('<') else {
            continue;
        };
        let head = compact[..open].trim();
        let is_wrapper = head == wrapper || head.ends_with(&format!("::{wrapper}"));
        if is_wrapper && compact.ends_with('>') {
            return (
                kind,
                compact[open + 1..compact.len() - 1].trim().to_string(),
            );
        }
    }
    (FieldKind::Plain, compact.to_string())
}
