//! Reading a `.nml` document into a node graph.
//!
//! The first half of the markup toolchain.  This module answers *what does
//! this document say*; the code generator answers *what Rust does it become*,
//! and the two are kept apart by one rule: **the parser resolves nothing the
//! document names**.  It never looks a type up and never touches a widget.  So
//! every check here is one a document can fail on its own -- a malformed line,
//! a reserved word, two ids of one name -- and every check needing to know
//! what an imported component is belongs to the generator.
//!
//! That split is what makes this module testable with no widget tree, and it
//! is also what makes [`imports_of`] cheap enough to order a whole directory of
//! documents by their import graph without compiling any of them.  It uses
//! std and navkit's `.nss` value reader only, so the generator can run it from
//! a `build.rs`.
//!
//! The shape of the language, and the three lexical rules it rests on:
//!
//! * **Blocks are made by indentation**, with spaces -- a tab is an error
//!   rather than a width nobody can agree on.  A line ending in `:` with
//!   nothing after it opens a block; everything else is a line of the block it
//!   sits in.
//! * **A logical line continues while a bracket is open**, and nothing else
//!   continues one -- a string has to close on the line it opened.  An
//!   indented line under a property or a handler is an error, so an indent
//!   keeps meaning exactly one thing.
//! * **`#` starts a comment when followed by a space, an end of line, or the
//!   `:` of a `#:`.**  Not otherwise, because `bg: #1e1e2e` is a colour: a
//!   `style:` block is written in the `.nss` value grammar, where `#rrggbb` is
//!   a literal.  A `#:` run directly above a declaration is captured and
//!   handed to the generator, which re-emits it as the field's doc comment.
//!
//! Everything to the right of a `:` is kept as source text with the line it
//! came from.  Python checks it with its own `ast`; a Rust `.nml` holds Rust
//! expressions, which no allowed crate parses, so they are checked by a small
//! tokenizer here ([`check_expression`]) for what a document can get wrong on
//! its own -- a bracket closed by the wrong kind, a string left open, a
//! dangling operator, a `//` comment that would swallow the rest of the
//! generated line -- and anything subtler is rustc's, at the line the
//! generated code cites.

use std::collections::{BTreeMap, BTreeSet};
use std::mem::discriminant;
use std::path::Path;

use navkit::stylesheet::{Value, parse_value};

use crate::errors::MarkupError;

/// Names a document may not declare.  Each already means something in every
/// expression the generator compiles -- `event` is every handler's one
/// argument -- so a document allowed to declare one would have it mean two
/// things a few lines apart.  `self` is a Rust keyword besides.
pub const RESERVED: [&str; 4] = ["self", "root", "parent", "event"];

/// Directive keywords with a two-word head: `property text: ""`.  `event` is
/// the fourth directive and is not here, because it is the one line in the
/// language that carries no colon at all.
pub const DIRECTIVES: [&str; 3] = ["property", "style_property", "alias"];

/// The directives of a *model* document, whose root extends
/// `navkit::database::Model` and declares a table rather than a widget:
/// `field text: String = ""`, `index by_list: list_id, seq` and `unique
/// entry: list_id, text`.  Which kind of document it is, is the build's to
/// decide; the parser only reads the lines.
pub const MODEL_DIRECTIVES: [&str; 3] = ["field", "index", "unique"];

/// The one block in a document that is not a widget.  Its body is a
/// stylesheet fragment rather than Rust, so it is read by different rules.
pub const STYLE: &str = "style";

/// The other one: a key table, `key: Command` a line.  Root block only,
/// because it becomes the key table of the component this document declares,
/// and a child is an instance of a type that already exists.
pub const KEYS: &str = "keys";

/// Rust's strict and reserved keywords, and `_`: none can be a field name.
pub(crate) const KEYWORDS: [&str; 54] = [
    "_", "Self", "abstract", "as", "async", "await", "become", "box", "break", "const", "continue",
    "crate", "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if",
    "impl", "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub",
    "ref", "return", "self", "static", "struct", "super", "trait", "true", "try", "type", "typeof",
    "union", "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

// -- the node graph -----------------------------------------------------------

/// One `use` line of the import block, and what it binds.
///
/// `source` is the line exactly as written, because the generator copies it
/// into the generated module verbatim -- navml invents no grammar here, it
/// reuses Rust's.  `module` is the path the line imports from (the part before
/// a `{..}` group, or before the last segment); `modules` is every path a name
/// is taken from, which is what a build orders documents by.  `crate::`,
/// `super::` and `self::` are kept as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Import {
    pub source: String,
    pub line: usize,
    pub module: String,
    pub names: Vec<String>,
    pub modules: Vec<String>,
    /// Each name the line binds, with the full path it is taken from:
    /// `use crate::widgets::dialog::label::Label as Caption;` binds `Caption` to
    /// `crate::widgets::dialog::label::Label`.  What the generator follows to the
    /// component's own files.
    pub paths: Vec<(String, String)>,
}

/// An ordinary `name: expression` line.  The expression is source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Property {
    pub name: String,
    pub expression: String,
    pub line: usize,
    pub doc: Vec<String>,
}

/// An `on_*:` line.  One statement, whose one argument is `event`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handler {
    pub name: String,
    pub body: String,
    pub line: usize,
    pub doc: Vec<String>,
}

/// `property console_visible: false` -- a reactive field of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropertyDecl {
    pub name: String,
    pub expression: String,
    pub line: usize,
    pub doc: Vec<String>,
}

/// `style_property icons: auto | none` -- what a *sheet* may say.
///
/// The right-hand side is a `.nss` value rather than a Rust expression, so it
/// is kept decoded: `default` is the first alternative and `values` the whole
/// vocabulary, or `None` where only a default was given and its kind alone
/// narrows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StylePropertyDecl {
    pub name: String,
    pub default: Value,
    pub values: Option<Vec<Value>>,
    pub line: usize,
    pub doc: Vec<String>,
}

/// `alias title: header.text` -- exactly one property deep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasDecl {
    pub name: String,
    pub target: String,
    pub attribute: String,
    pub line: usize,
    pub doc: Vec<String>,
}

/// `event ClickEvent` -- the type, not the handler name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventDecl {
    pub name: String,
    pub line: usize,
    pub doc: Vec<String>,
}

/// `field pinned: bool = false` -- one column of a model's table.
///
/// `type_name` is the type the line gives, inside its `Option<..>` if it has
/// one, `null` whether it had one, and `default` the literal after `=` as
/// source, or `None` when there was none and the type's own empty value is
/// meant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldDecl {
    pub name: String,
    pub type_name: String,
    pub null: bool,
    pub default: Option<String>,
    pub line: usize,
    pub doc: Vec<String>,
}

/// `index by_list: list_id, seq` or `unique entry: list_id, text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexDecl {
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
    pub line: usize,
    pub doc: Vec<String>,
}

/// A literal as a model's `field` line may give one for its default, since
/// it becomes the column's SQL `DEFAULT` as well as the struct's: Python's
/// `ast.literal_eval`, for the Rust literals a column can hold.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldLiteral {
    None,
    Bool(bool),
    Integer(i64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
    /// `Some(..)` around one of the others.
    Some(Box<FieldLiteral>),
}

/// Everything a root block may declare about the component itself.  Named
/// for what the language calls these lines -- and apart from navkit's
/// `Declarations`, which the code generator holds in the same breath and
/// which is a different thing entirely: a stylesheet's property values,
/// rather than a line in a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Directive {
    Property(PropertyDecl),
    StyleProperty(StylePropertyDecl),
    Alias(AliasDecl),
    Event(EventDecl),
    Field(FieldDecl),
    Index(IndexDecl),
}

impl Directive {
    pub fn name(&self) -> &str {
        match self {
            Directive::Property(declaration) => &declaration.name,
            Directive::StyleProperty(declaration) => &declaration.name,
            Directive::Alias(declaration) => &declaration.name,
            Directive::Event(declaration) => &declaration.name,
            Directive::Field(declaration) => &declaration.name,
            Directive::Index(declaration) => &declaration.name,
        }
    }

    pub fn line(&self) -> usize {
        match self {
            Directive::Property(declaration) => declaration.line,
            Directive::StyleProperty(declaration) => declaration.line,
            Directive::Alias(declaration) => declaration.line,
            Directive::Event(declaration) => declaration.line,
            Directive::Field(declaration) => declaration.line,
            Directive::Index(declaration) => declaration.line,
        }
    }

    pub fn doc(&self) -> &[String] {
        match self {
            Directive::Property(declaration) => &declaration.doc,
            Directive::StyleProperty(declaration) => &declaration.doc,
            Directive::Alias(declaration) => &declaration.doc,
            Directive::Event(declaration) => &declaration.doc,
            Directive::Field(declaration) => &declaration.doc,
            Directive::Index(declaration) => &declaration.doc,
        }
    }
}

/// One line of a `style:` block, in the `.nss` value grammar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleDeclaration {
    pub name: String,
    pub value: String,
    pub line: usize,
}

/// A `style:` block, which becomes one inline style string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleBlock {
    pub declarations: Vec<StyleDeclaration>,
    pub line: usize,
}

impl StyleBlock {
    /// The declarations as the one string an inline style takes.
    pub fn text(&self) -> String {
        self.declarations
            .iter()
            .map(|declaration| format!("{}: {}", declaration.name, declaration.value))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// One line of a `keys:` block: a key, and the command it asks for.
///
/// `key` is already canonical -- `"ctrl+shift+f6"` however it was written
/// -- and `command` is Rust source, an expression whose value is a command:
/// `Cancel`, or `Quit { desktop: true }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyBinding {
    pub key: String,
    pub command: String,
    pub line: usize,
}

/// A `keys:` block, which becomes the component's key table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyTable {
    pub bindings: Vec<KeyBinding>,
    pub line: usize,
    pub doc: Vec<String>,
}

/// A widget: the root block declares one, every other constructs one.
///
/// `base` and `declarations` are only ever filled on the root -- a child block
/// is an instance of a type that already exists, so it has nothing to extend
/// and nowhere to put a field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub type_name: String,
    pub line: usize,
    pub base: Option<String>,
    pub id: Option<String>,
    pub id_line: Option<usize>,
    pub declarations: Vec<Directive>,
    pub properties: Vec<Property>,
    pub handlers: Vec<Handler>,
    pub style: Option<StyleBlock>,
    pub keys: Option<KeyTable>,
    pub children: Vec<Block>,
    pub doc: Vec<String>,
}

impl Block {
    /// This block and every block under it, in document order.
    pub fn walk(&self) -> Vec<&Block> {
        let mut blocks = vec![self];
        for child in &self.children {
            blocks.extend(child.walk());
        }
        blocks
    }
}

/// One `.nml` file: an import block and the component it declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    pub filename: String,
    pub imports: Vec<Import>,
    pub root: Block,
}

impl Document {
    /// Every name the import block binds, mapped to where it came from.
    pub fn bound(&self) -> BTreeMap<String, String> {
        self.imports
            .iter()
            .flat_map(|line| {
                line.names
                    .iter()
                    .map(|name| (name.clone(), line.module.clone()))
            })
            .collect()
    }

    /// Every id the document declares, with the block carrying it, in
    /// document order.
    pub fn ids(&self) -> Vec<(&str, &Block)> {
        self.root
            .walk()
            .into_iter()
            .filter_map(|block| block.id.as_deref().map(|id| (id, block)))
            .collect()
    }
}

// -- the scanner --------------------------------------------------------------

/// One logical line: its text, its indent, and where it started.
#[derive(Debug, Clone)]
struct Line {
    text: String,
    indent: usize,
    line: usize,
    doc: Vec<String>,
}

pub(crate) fn is_ident_char(char: char) -> bool {
    char.is_alphanumeric() || char == '_'
}

/// Where the string literal opening at `index` ends -- the index just past
/// its closing quote -- or `None` if it does not close on this line.
///
/// `"..."` with escapes, `r"..."` and `r#"..."#` raw strings, and a byte
/// string's `b` prefix (which is an identifier character until its quote).
pub(crate) fn string_end(chars: &[char], index: usize) -> Option<usize> {
    let mut at = index;
    let mut hashes = None;
    if chars[at] == 'b' {
        at += 1;
    }
    if chars.get(at) == Some(&'r') {
        at += 1;
        let mut count = 0;
        while chars.get(at) == Some(&'#') {
            count += 1;
            at += 1;
        }
        hashes = Some(count);
    }
    // chars[at] is the opening quote.
    at += 1;
    while at < chars.len() {
        match (chars[at], hashes) {
            ('\\', None) => at += 2,
            ('"', None) => return Some(at + 1),
            ('"', Some(count)) => {
                let closing = (1..=count).all(|offset| chars.get(at + offset) == Some(&'#'));
                if closing {
                    return Some(at + 1 + count);
                }
                at += 1;
            }
            _ => at += 1,
        }
    }
    None
}

/// Does a string literal open at `index`: a quote, or one of the prefixes
/// `b"`, `r"`, `r#"`, `br"` standing at the start of a token?
pub(crate) fn opens_string(chars: &[char], index: usize) -> bool {
    if chars[index] == '"' {
        return true;
    }
    if index > 0 && is_ident_char(chars[index - 1]) {
        return false;
    }
    let mut at = index;
    if chars[at] == 'b' {
        at += 1;
        if chars.get(at) == Some(&'"') {
            return true;
        }
    }
    if chars.get(at) != Some(&'r') {
        return false;
    }
    at += 1;
    while chars.get(at) == Some(&'#') {
        at += 1;
    }
    chars.get(at) == Some(&'"')
}

/// Where a character literal opening at `index` ends, or `None` if the quote
/// is a lifetime's or a label's, which has no closing one.
pub(crate) fn char_end(chars: &[char], index: usize) -> Option<usize> {
    if chars.get(index + 1) == Some(&'\\') {
        let mut at = index + 2;
        while at < chars.len() {
            if chars[at] == '\'' && at > index + 2 {
                return Some(at + 1);
            }
            at += 1;
        }
        return None;
    }
    if chars.get(index + 2) == Some(&'\'') {
        return Some(index + 3);
    }
    None
}

/// `text` with its comment removed, the bracket depth after it, and whether a
/// string was left open.
///
/// Walks the line rather than matching it, because the right-hand side of a
/// `:` is Rust and a `#` inside a string or a character is not a comment --
/// neither in `text: "# 1"` nor in `'#'`.
fn code(text: &str, mut depth: i32) -> (String, i32, bool) {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < chars.len() {
        let char = chars[index];
        if char == '#' {
            let next = chars.get(index + 1);
            if next.is_none_or(|next| *next == ' ' || *next == '\t' || *next == ':') {
                break;
            }
        }
        if opens_string(&chars, index) {
            let Some(end) = string_end(&chars, index) else {
                out.extend(&chars[index..]);
                return (out, depth, true);
            };
            out.extend(&chars[index..end]);
            index = end;
            continue;
        }
        if char == '\''
            && let Some(end) = char_end(&chars, index)
        {
            out.extend(&chars[index..end]);
            index = end;
            continue;
        }
        match char {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
        out.push(char);
        index += 1;
    }
    (out, depth, false)
}

/// Every line worth reading: comments gone, continuations joined.
fn logical_lines(text: &str, filename: &str) -> Result<Vec<Line>, MarkupError> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let physical: Vec<&str> = text.split('\n').collect();
    let mut lines = Vec::new();
    let mut doc: Vec<String> = Vec::new();
    let mut index = 0;
    while index < physical.len() {
        let raw = physical[index];
        let start = index + 1;
        let stripped = raw.trim();
        if stripped.is_empty() {
            doc.clear();
            index += 1;
            continue;
        }
        if let Some(comment) = stripped.strip_prefix("#:") {
            doc.push(comment.trim().to_string());
            index += 1;
            continue;
        }
        let margin = &raw[..raw.len() - raw.trim_start_matches([' ', '\t']).len()];
        if margin.contains('\t') {
            return Err(MarkupError::new(
                "a tab in the indentation; blocks are made of spaces, because a tab is a width \
                 nobody agrees on",
                start,
                filename,
            ));
        }
        let (mut joined, mut depth, mut is_open) = code(raw, 0);
        while depth > 0 && !is_open {
            index += 1;
            if index >= physical.len() {
                return Err(MarkupError::new(
                    "the line never ends: a bracket is still open at the end of the file",
                    start,
                    filename,
                ));
            }
            let (more, after, open) = code(physical[index], depth);
            joined.push(' ');
            joined.push_str(more.trim());
            depth = after;
            is_open = open;
        }
        if is_open {
            return Err(MarkupError::new(
                "a string that never closes: a string ends on the line it opened",
                start,
                filename,
            ));
        }
        if depth < 0 {
            return Err(MarkupError::new(
                "a closing bracket with nothing open",
                start,
                filename,
            ));
        }
        let body = joined.trim();
        if !body.is_empty() {
            lines.push(Line {
                text: body.to_string(),
                indent: margin.len(),
                line: start,
                doc: std::mem::take(&mut doc),
            });
        }
        index += 1;
    }
    Ok(lines)
}

// -- Rust's tokens, as far as a document can be wrong about them --------------

/// One token of a Rust expression.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Word(String),
    Literal,
    Open(char),
    Close(char),
    Punctuation(String),
    Comment,
}

/// Punctuation, longest first so `<<=` is one token rather than three.
pub(crate) const PUNCTUATION: [&str; 48] = [
    "<<=", ">>=", "...", "..=", "::", "->", "=>", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=",
    "*=", "/=", "%=", "^=", "&=", "|=", "<<", ">>", "..", "+", "-", "*", "/", "%", "^", "!", "&",
    "|", "=", "<", ">", "@", ".", ",", ";", ":", "#", "$", "?", "~", "'", "\\", "`",
];

/// Tokens no expression may end with: each needs an operand after it.
const NEEDS_OPERAND_AFTER: [&str; 33] = [
    "+", "-", "*", "/", "%", "^", "!", "&", "|", "&&", "||", "=", "==", "!=", "<", "<=", ">=",
    "<<", ">>", "+=", "-=", "*=", "/=", "%=", "^=", "&=", "|=", "<<=", ">>=", ".", "::", ",", "@",
];

/// Tokens no expression may start with: each needs an operand before it.
const NEEDS_OPERAND_BEFORE: [&str; 22] = [
    "+", "/", "%", "^", "=", "==", "!=", "<=", ">=", ">>", "&&", "+=", "-=", "*=", "/=", "%=",
    "^=", "&=", "|=", ".", ",", "?",
];

fn tokens(source: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = source.chars().collect();
    let mut found = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let char = chars[index];
        if char.is_whitespace() {
            index += 1;
            continue;
        }
        if char == '/' && matches!(chars.get(index + 1), Some('/') | Some('*')) {
            found.push(Token::Comment);
            index += 2;
            continue;
        }
        if opens_string(&chars, index) {
            index = string_end(&chars, index).ok_or("a string that never closes")?;
            found.push(Token::Literal);
            continue;
        }
        if char == '\'' {
            if let Some(end) = char_end(&chars, index) {
                index = end;
                found.push(Token::Literal);
            } else {
                // A lifetime or a label: the quote and the name after it.
                index += 1;
                while index < chars.len() && is_ident_char(chars[index]) {
                    index += 1;
                }
                found.push(Token::Literal);
            }
            continue;
        }
        if char.is_ascii_digit() {
            index += 1;
            while index < chars.len() {
                let next = chars[index];
                let is_fraction =
                    next == '.' && chars.get(index + 1).is_some_and(char::is_ascii_digit);
                if is_ident_char(next) || is_fraction {
                    index += 1;
                } else {
                    break;
                }
            }
            found.push(Token::Literal);
            continue;
        }
        if is_ident_char(char) {
            let start = index;
            while index < chars.len() && is_ident_char(chars[index]) {
                index += 1;
            }
            found.push(Token::Word(chars[start..index].iter().collect()));
            continue;
        }
        if matches!(char, '(' | '[' | '{') {
            found.push(Token::Open(char));
            index += 1;
            continue;
        }
        if matches!(char, ')' | ']' | '}') {
            found.push(Token::Close(char));
            index += 1;
            continue;
        }
        let rest: String = chars[index..chars.len().min(index + 3)].iter().collect();
        let Some(punctuation) = PUNCTUATION.iter().find(|p| rest.starts_with(**p)) else {
            return Err(format!("'{char}' is not Rust"));
        };
        found.push(Token::Punctuation(punctuation.to_string()));
        index += punctuation.chars().count();
    }
    Ok(found)
}

/// Check one Rust expression, as far as it can be wrong on its own.
///
/// What Python asks `ast.parse(source, mode="eval")`; asked here rather than
/// left to rustc so the error names the `.nml` line rather than the generated
/// file's.  The reason comes back as text for the caller to place.
pub fn check_expression(source: &str) -> Result<(), String> {
    check(source, false)
}

/// The same for a handler body, which is one statement and may `.await`.
pub fn check_statement(source: &str) -> Result<(), String> {
    check(source, true)
}

fn check(source: &str, is_statement: bool) -> Result<(), String> {
    let found = tokens(source)?;
    if found.is_empty() {
        return Err("there is nothing to read".to_string());
    }
    let mut open: Vec<char> = Vec::new();
    for (index, token) in found.iter().enumerate() {
        match token {
            Token::Comment => {
                return Err(
                    "a '//' or '/*' comment inside a value would swallow the rest of the \
                     generated line; navml's comment is '# '"
                        .to_string(),
                );
            }
            Token::Open(char) => open.push(*char),
            Token::Close(char) => {
                let expected = match open.pop() {
                    Some('(') => ')',
                    Some('[') => ']',
                    Some('{') => '}',
                    _ => return Err(format!("a '{char}' with nothing open")),
                };
                if *char != expected {
                    return Err(format!("a '{char}' where '{expected}' closes"));
                }
            }
            Token::Punctuation(punctuation)
                if punctuation == ";" && open.is_empty() && index + 1 < found.len() =>
            {
                return Err(if is_statement {
                    "two statements: one line is one statement".to_string()
                } else {
                    "a ';' ends a statement, and a value is one expression".to_string()
                });
            }
            _ => {}
        }
    }
    if let Some(char) = open.pop() {
        return Err(format!("a '{char}' that never closes"));
    }
    if let Some(Token::Punctuation(first)) = found.first()
        && NEEDS_OPERAND_BEFORE.contains(&first.as_str())
    {
        return Err(format!(
            "it starts with '{first}', which needs something before it"
        ));
    }
    let last = match found.last() {
        Some(Token::Punctuation(semicolon)) if semicolon == ";" && found.len() > 1 => {
            found.get(found.len() - 2)
        }
        last => last,
    };
    if let Some(Token::Punctuation(last)) = last
        && NEEDS_OPERAND_AFTER.contains(&last.as_str())
    {
        return Err(format!(
            "it ends with '{last}', which needs something after it"
        ));
    }
    Ok(())
}

// -- reading the document -----------------------------------------------------

pub(crate) fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_alphabetic() || first == '_')
        && chars.all(is_ident_char)
}

/// `name` as a name generated code can carry, or an error saying why.
fn identifier(name: &str, what: &str, line: usize, filename: &str) -> Result<(), MarkupError> {
    if !is_identifier(name) {
        return Err(MarkupError::new(
            format!(
                "'{name}' cannot be {what}: it is emitted into generated source as a field name, \
                 so it has to be a Rust identifier"
            ),
            line,
            filename,
        ));
    }
    if KEYWORDS.contains(&name) {
        return Err(MarkupError::new(
            format!("'{name}' is a Rust keyword, so it cannot be {what}"),
            line,
            filename,
        ));
    }
    Ok(())
}

/// The same, for a name that also has to stay out of the reserved list.
fn declared(name: &str, what: &str, line: usize, filename: &str) -> Result<String, MarkupError> {
    identifier(name, what, line, filename)?;
    if RESERVED.contains(&name) {
        return Err(MarkupError::new(
            format!(
                "'{name}' is reserved and cannot be {what}: it already names something in every \
                 expression in this document"
            ),
            line,
            filename,
        ));
    }
    Ok(name.to_string())
}

fn expression(source: &str, what: &str, line: usize, filename: &str) -> Result<(), MarkupError> {
    check_expression(source)
        .map_err(|reason| MarkupError::new(format!("cannot read {what}: {reason}"), line, filename))
}

/// Does this line open a block?  It ends with a `:` and says no more.
fn is_head(text: &str) -> bool {
    text.ends_with(':') && !text[..text.len() - 1].trim_end().ends_with(':')
}

fn is_import(text: &str) -> bool {
    text.split_whitespace().next() == Some("use")
}

/// The type a block head names, and the base if the root declares one.
fn head(
    line: &Line,
    filename: &str,
    is_root: bool,
) -> Result<(String, Option<String>), MarkupError> {
    let unreadable = || {
        MarkupError::new(
            format!(
                "cannot read '{}' as a block: a block head is a type name, optionally with the \
                 base it extends -- 'Panel:' or 'FramedButton(Button):'",
                line.text
            ),
            line.line,
            filename,
        )
    };
    let body = line
        .text
        .strip_suffix(':')
        .ok_or_else(unreadable)?
        .trim_end();
    let (name, base) = match body.split_once('(') {
        Some((name, rest)) => {
            let base = rest.strip_suffix(')').ok_or_else(unreadable)?.trim();
            let is_path = base
                .chars()
                .all(|char| is_ident_char(char) || char == ':' || char == '.');
            if base.is_empty() || !is_path {
                return Err(unreadable());
            }
            (name.trim(), Some(base.to_string()))
        }
        None => (body, None),
    };
    if !name.chars().all(is_ident_char) || name.is_empty() {
        return Err(unreadable());
    }
    identifier(name, "a type name", line.line, filename)?;
    if let Some(base) = &base {
        if !is_root {
            return Err(MarkupError::new(
                format!(
                    "'{}' names a base, and only the root block declares one: a child block \
                     constructs a type that already exists",
                    line.text
                ),
                line.line,
                filename,
            ));
        }
        if base.contains("::") || base.contains('.') {
            return Err(MarkupError::new(
                format!(
                    "a base is a single name, not '{base}': say where it comes from with a 'use' \
                     line at the top of the document"
                ),
                line.line,
                filename,
            ));
        }
        identifier(base, "a base", line.line, filename)?;
    }
    Ok((name.to_string(), base))
}

/// Split `text` at the commas no brace encloses.
fn top_level_items(text: &str) -> Vec<&str> {
    let mut items = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for (index, char) in text.char_indices() {
        match char {
            '{' => depth += 1,
            '}' => depth -= 1,
            ',' if depth == 0 => {
                items.push(&text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    items.push(&text[start..]);
    items
        .into_iter()
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .collect()
}

/// Is this a path segment a `use` line may write?
fn is_segment(segment: &str) -> bool {
    matches!(segment, "crate" | "self" | "super")
        || (is_identifier(segment) && !KEYWORDS.contains(&segment))
}

/// One use tree under `prefix`: what it binds, and where each name is taken
/// from.
fn use_tree(
    tree: &str,
    prefix: &[String],
    paths: &mut Vec<(String, String)>,
    modules: &mut Vec<String>,
) -> Result<(), String> {
    if let Some(open) = tree.find('{') {
        let inner = tree[open + 1..]
            .strip_suffix('}')
            .ok_or("a '{' group that does not end the line")?;
        let path = tree[..open].trim().trim_end_matches("::");
        let mut segments = prefix.to_vec();
        for segment in path.split("::").map(str::trim).filter(|s| !s.is_empty()) {
            if !is_segment(segment) {
                return Err(format!("'{segment}' is not a path segment"));
            }
            segments.push(segment.to_string());
        }
        for item in top_level_items(inner) {
            use_tree(item, &segments, paths, modules)?;
        }
        return Ok(());
    }
    let (path, alias) = match tree.split_once(" as ") {
        Some((path, alias)) => (path.trim(), Some(alias.trim())),
        None => (tree.trim(), None),
    };
    let mut segments = prefix.to_vec();
    for segment in path.split("::").map(str::trim) {
        if segment == "*" {
            return Err("*".to_string());
        }
        if !is_segment(segment) {
            return Err(format!("'{segment}' is not a path segment"));
        }
        segments.push(segment.to_string());
    }
    if segments.last().is_some_and(|last| last == "self") {
        segments.pop();
    }
    let Some(last) = segments.last().cloned() else {
        return Err("a 'self' with no path before it".to_string());
    };
    let parent = segments[..segments.len() - 1].join("::");
    let module = if parent.is_empty() {
        last.clone()
    } else {
        parent
    };
    if !modules.contains(&module) {
        modules.push(module);
    }
    let full = segments.join("::");
    match alias {
        Some("_") => {}
        Some(alias) if is_identifier(alias) => paths.push((alias.to_string(), full)),
        Some(alias) => return Err(format!("'{alias}' cannot be a name")),
        None => paths.push((last, full)),
    }
    Ok(())
}

/// What the body of one `use` item binds -- `crate::a::{B, c::D as E}` --
/// as `(name, full path)` pairs, in the order written.  The reader a
/// document's import block goes through, offered to the reader of a
/// hand-written `.rs`, which has `use` items of its own to follow.
pub fn use_paths(body: &str) -> Result<Vec<(String, String)>, String> {
    let mut paths = Vec::new();
    let mut modules = Vec::new();
    use_tree(body, &[], &mut paths, &mut modules)?;
    Ok(paths)
}

/// One `use` line, read with Rust's own grammar for it.
fn import(line: &Line, filename: &str) -> Result<Import, MarkupError> {
    let unreadable = |reason: &str| {
        MarkupError::new(
            format!("cannot read the use line: {reason}"),
            line.line,
            filename,
        )
    };
    let body = line
        .text
        .strip_prefix("use")
        .and_then(|rest| rest.strip_suffix(';'))
        .ok_or_else(|| unreadable("it ends with ';'"))?
        .trim();
    let mut paths = Vec::new();
    let mut modules = Vec::new();
    if let Err(reason) = use_tree(body, &[], &mut paths, &mut modules) {
        if reason == "*" {
            return Err(MarkupError::new(
                "a glob import is refused: it makes the names this document binds unknowable, so \
                 a block head could no longer be checked",
                line.line,
                filename,
            ));
        }
        return Err(unreadable(&reason));
    }
    let module = match body.find('{') {
        Some(open) => body[..open].trim().trim_end_matches("::").to_string(),
        None => {
            let path = body.split(" as ").next().unwrap_or(body).trim();
            path.rsplit_once("::")
                .map(|(parent, _)| parent.to_string())
                .unwrap_or_default()
        }
    };
    let names: Vec<String> = paths.iter().map(|(name, _)| name.clone()).collect();
    for name in &names {
        if RESERVED.contains(&name.as_str()) {
            return Err(MarkupError::new(
                format!(
                    "'{name}' is reserved and cannot be imported: it would be shadowed inside \
                     every handler body and nowhere else"
                ),
                line.line,
                filename,
            ));
        }
    }
    Ok(Import {
        source: line.text.clone(),
        line: line.line,
        module,
        names,
        modules,
        paths,
    })
}

/// The right-hand side of `style_property`: the default, and the rest.
///
/// A `.nss` value rather than a Rust expression, and the default's own form is
/// the kind -- which is what [`navkit::stylesheet::StyleProperty`] does with
/// the default it is given, so this decodes through navkit's own reader rather
/// than inventing a second one.  No `$variable` is meaningful here: there is
/// no sheet loaded when the component is compiled.
fn style_property(
    name: &str,
    source: &str,
    line: usize,
    filename: &str,
) -> Result<(Value, Option<Vec<Value>>), MarkupError> {
    let mut alternatives = Vec::new();
    for piece in source.split('|') {
        let text = piece.trim();
        if text.is_empty() {
            return Err(MarkupError::new(
                format!("an empty alternative in '{source}'"),
                line,
                filename,
            ));
        }
        if text.starts_with('$') {
            return Err(MarkupError::new(
                format!(
                    "a variable is not meaningful in a style_property: {text} could not be \
                     resolved until a sheet was loaded, and a component is compiled before any \
                     sheet is"
                ),
                line,
                filename,
            ));
        }
        let value = parse_value(name, text, &BTreeMap::new(), line, filename)
            .map_err(|error| MarkupError::new(error.message, line, filename))?;
        alternatives.push(value);
    }
    let default = alternatives[0].clone();
    if alternatives
        .iter()
        .any(|value| discriminant(value) != discriminant(&default))
    {
        return Err(MarkupError::new(
            format!(
                "the alternatives of '{name}' are not all the same kind of value; the default's \
                 form is the kind and '|' only narrows it"
            ),
            line,
            filename,
        ));
    }
    let values = (alternatives.len() > 1).then_some(alternatives);
    Ok((default, values))
}

/// One non-block line.
enum Leaf {
    Id(String),
    Directive(Directive),
    Handler(Handler),
    Property(Property),
}

fn root_only(directive: &str, line: &Line, filename: &str) -> MarkupError {
    MarkupError::new(
        format!(
            "'{directive}' is declared in the root block only: it becomes a field of the \
             component this document declares, and every other block is an instance of a type \
             that already exists -- give this child a document of its own, or declare it in the \
             .rs half"
        ),
        line.line,
        filename,
    )
}

fn leaf(line: &Line, filename: &str, is_root: bool) -> Result<Leaf, MarkupError> {
    let text = line.text.as_str();
    let at = line.line;
    if is_import(text) {
        return Err(MarkupError::new(
            "an import comes before the root block, at the left margin",
            at,
            filename,
        ));
    }
    let (head, rest, has_colon) = match text.split_once(':') {
        Some((head, rest)) => (head.trim(), rest.trim(), true),
        None => (text.trim(), "", false),
    };
    let words: Vec<&str> = head.split_whitespace().collect();

    if !has_colon {
        if words.first() == Some(&"event") {
            if words.len() != 2 {
                return Err(MarkupError::new(
                    "an event declaration names one type: 'event ClickEvent'",
                    at,
                    filename,
                ));
            }
            if !is_root {
                return Err(root_only("event", line, filename));
            }
            let name = declared(words[1], "an event", at, filename)?;
            return Ok(Leaf::Directive(Directive::Event(EventDecl {
                name,
                line: at,
                doc: line.doc.clone(),
            })));
        }
        if let Some(keyword) = words
            .first()
            .filter(|word| DIRECTIVES.contains(word) || MODEL_DIRECTIVES.contains(word))
        {
            let name = if words.len() > 1 {
                words[1..].join(" ")
            } else {
                "name".to_string()
            };
            return Err(MarkupError::new(
                format!("a value is required: '{keyword} {name}: <value>'"),
                at,
                filename,
            ));
        }
        return Err(MarkupError::new(
            format!(
                "cannot read '{text}': a line is 'name: value', a directive, or a block head \
                 ending in ':'"
            ),
            at,
            filename,
        ));
    }

    if words.len() == 2 && MODEL_DIRECTIVES.contains(&words[0]) {
        let (keyword, name) = (words[0], words[1]);
        if !is_root {
            return Err(root_only(keyword, line, filename));
        }
        let name = declared(name, &format!("a {keyword}"), at, filename)?;
        if rest.is_empty() {
            return Err(MarkupError::new(
                format!("a value is required: '{keyword} {name}: <value>'"),
                at,
                filename,
            ));
        }
        // The head is cut at the first colon, which a default may hold.
        let rest = text.split_once(':').map_or("", |(_, rest)| rest).trim();
        let declaration = if keyword == "field" {
            Directive::Field(field(name, rest, line, filename)?)
        } else {
            Directive::Index(index(name, rest, keyword == "unique", line, filename)?)
        };
        return Ok(Leaf::Directive(declaration));
    }

    if words.len() == 2 && DIRECTIVES.contains(&words[0]) {
        let (keyword, name) = (words[0], words[1]);
        if !is_root {
            return Err(root_only(keyword, line, filename));
        }
        let name = declared(
            name,
            &format!("a {}", keyword.replace('_', " ")),
            at,
            filename,
        )?;
        if rest.is_empty() {
            return Err(MarkupError::new(
                format!("a value is required: '{keyword} {name}: <value>'"),
                at,
                filename,
            ));
        }
        let doc = line.doc.clone();
        let declaration = match keyword {
            "property" => {
                expression(rest, &format!("the value of '{name}'"), at, filename)?;
                Directive::Property(PropertyDecl {
                    name,
                    expression: rest.to_string(),
                    line: at,
                    doc,
                })
            }
            "style_property" => {
                let (default, values) = style_property(&name, rest, at, filename)?;
                Directive::StyleProperty(StylePropertyDecl {
                    name,
                    default,
                    values,
                    line: at,
                    doc,
                })
            }
            _ => {
                let chain: Vec<&str> = rest.split('.').map(str::trim).collect();
                if chain.len() != 2 {
                    return Err(MarkupError::new(
                        format!(
                            "an alias is one property deep: 'alias {name}: <id>.<field>', never \
                             a chain"
                        ),
                        at,
                        filename,
                    ));
                }
                let (target, attribute) = (chain[0], chain[1]);
                identifier(target, "an alias target", at, filename)?;
                identifier(attribute, "an alias target", at, filename)?;
                if RESERVED.contains(&target) {
                    return Err(MarkupError::new(
                        format!(
                            "an alias names an id declared in this document, not '{target}': it \
                             has no stable meaning from the other side of the boundary"
                        ),
                        at,
                        filename,
                    ));
                }
                Directive::Alias(AliasDecl {
                    name,
                    target: target.to_string(),
                    attribute: attribute.to_string(),
                    line: at,
                    doc,
                })
            }
        };
        return Ok(Leaf::Directive(declaration));
    }

    if words.len() != 1 {
        if words.first() == Some(&"event") {
            return Err(MarkupError::new(
                "an event declaration carries no value: markup says what a component emits, Rust \
                 says what it emits about",
                at,
                filename,
            ));
        }
        return Err(MarkupError::new(
            format!(
                "cannot read '{head}' as a name: a directive is two words and a property is one"
            ),
            at,
            filename,
        ));
    }

    let name = words[0];
    if rest.is_empty() {
        return Err(MarkupError::new(
            format!("a value is required: '{name}: <value>'"),
            at,
            filename,
        ));
    }
    if name == "id" {
        if is_root {
            return Err(MarkupError::new(
                "the root block is named 'root' in every expression in this document, so it \
                 takes no id",
                at,
                filename,
            ));
        }
        return Ok(Leaf::Id(declared(rest, "an id", at, filename)?));
    }
    identifier(name, "a property", at, filename)?;
    if name.starts_with("on_") {
        check_statement(rest).map_err(|reason| {
            MarkupError::new(format!("cannot read the handler: {reason}"), at, filename)
        })?;
        return Ok(Leaf::Handler(Handler {
            name: name.to_string(),
            body: rest.to_string(),
            line: at,
            doc: line.doc.clone(),
        }));
    }
    expression(rest, &format!("the value of '{name}'"), at, filename)?;
    Ok(Leaf::Property(Property {
        name: name.to_string(),
        expression: rest.to_string(),
        line: at,
        doc: line.doc.clone(),
    }))
}

/// `TYPE [= DEFAULT]`, read as the typed `let` it looks like.
///
/// `TYPE` is a name (`Vec<u8>` counting as one), or one inside `Option<..>`
/// for a column that may be empty; `DEFAULT` is a literal, because it
/// becomes the column's SQL `DEFAULT` as well as the field's, and the build
/// has to be able to write both.
fn field(
    name: String,
    source: &str,
    line: &Line,
    filename: &str,
) -> Result<FieldDecl, MarkupError> {
    let at = line.line;
    let (type_source, default) = match top_level_equals(source) {
        Some(index) => (source[..index].trim(), Some(source[index + 1..].trim())),
        None => (source.trim(), None),
    };
    if type_source.is_empty() || default.is_some_and(str::is_empty) {
        return Err(MarkupError::new(
            format!(
                "cannot read '{source}' as a field: 'field {name}: Type' or 'field {name}: Type = \
                 default'"
            ),
            at,
            filename,
        ));
    }
    let (inner, null) = match type_source
        .strip_prefix("Option<")
        .and_then(|inner| inner.strip_suffix('>'))
    {
        Some(inner) => (inner.trim(), true),
        None => (type_source, false),
    };
    if !is_type_name(inner) {
        return Err(MarkupError::new(
            format!(
                "a field's type is one imported or builtin name, optionally inside Option<..>: \
                 not '{type_source}'"
            ),
            at,
            filename,
        ));
    }
    if let Some(default) = default
        && read_literal(default).is_none()
    {
        return Err(MarkupError::new(
            format!(
                "a field's default is a literal, not '{default}': it becomes the column's SQL \
                 DEFAULT too"
            ),
            at,
            filename,
        ));
    }
    Ok(FieldDecl {
        name,
        type_name: inner.to_string(),
        null,
        default: default.map(str::to_string),
        line: at,
        doc: line.doc.clone(),
    })
}

/// Where the `=` between a field's type and its default is, outside any
/// string or brackets.
fn top_level_equals(source: &str) -> Option<usize> {
    let mut depth = 0i32;
    let mut quoted = false;
    let mut escaped = false;
    for (index, char) in source.char_indices() {
        if quoted {
            match char {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => quoted = false,
                _ => {}
            }
            continue;
        }
        match char {
            '"' => quoted = true,
            '<' | '(' | '[' | '{' => depth += 1,
            '>' | ')' | ']' | '}' => depth -= 1,
            '=' if depth == 0 => return Some(index),
            _ => {}
        }
    }
    None
}

/// `Name` or `Name<Name>`: what a field's type may be spelled as.
fn is_type_name(text: &str) -> bool {
    match text.split_once('<') {
        Some((outer, rest)) => {
            is_identifier(outer) && rest.strip_suffix('>').is_some_and(is_identifier)
        }
        None => is_identifier(text),
    }
}

/// `column, column` -- the fields an index covers, in order.
fn index(
    name: String,
    source: &str,
    unique: bool,
    line: &Line,
    filename: &str,
) -> Result<IndexDecl, MarkupError> {
    let at = line.line;
    let columns: Vec<String> = source
        .split(',')
        .map(|part| part.trim().to_string())
        .collect();
    for column in &columns {
        identifier(column, "an indexed field", at, filename)?;
    }
    let distinct: BTreeSet<&String> = columns.iter().collect();
    if distinct.len() != columns.len() {
        return Err(MarkupError::new(
            format!("'{source}' names one field twice"),
            at,
            filename,
        ));
    }
    Ok(IndexDecl {
        name,
        columns,
        unique,
        line: at,
        doc: line.doc.clone(),
    })
}

/// `source` as a [`FieldLiteral`], or `None` when it is not one.
pub fn read_literal(source: &str) -> Option<FieldLiteral> {
    let source = source.trim();
    match source {
        "None" => return Some(FieldLiteral::None),
        "true" => return Some(FieldLiteral::Bool(true)),
        "false" => return Some(FieldLiteral::Bool(false)),
        _ => {}
    }
    if let Some(inner) = source
        .strip_prefix("Some(")
        .and_then(|inner| inner.strip_suffix(')'))
    {
        return match read_literal(inner)? {
            FieldLiteral::None | FieldLiteral::Some(_) => None,
            literal => Some(FieldLiteral::Some(Box::new(literal))),
        };
    }
    if let Some(body) = source.strip_prefix("b\"") {
        let bytes = unescape(body.strip_suffix('"')?, true)?;
        return Some(FieldLiteral::Bytes(bytes));
    }
    if let Some(body) = source.strip_prefix('"') {
        let bytes = unescape(body.strip_suffix('"')?, false)?;
        return String::from_utf8(bytes).ok().map(FieldLiteral::Text);
    }
    let digits: String = source.chars().filter(|char| *char != '_').collect();
    let unsigned = digits.strip_prefix('-').unwrap_or(&digits);
    if !unsigned.starts_with(|char: char| char.is_ascii_digit()) {
        return None;
    }
    if unsigned.bytes().all(|byte| byte.is_ascii_digit()) {
        return digits.parse().ok().map(FieldLiteral::Integer);
    }
    if unsigned
        .bytes()
        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'.' | b'e' | b'E' | b'+' | b'-'))
    {
        return digits.parse().ok().map(FieldLiteral::Float);
    }
    None
}

/// The body of a string literal, its escapes undone; `bytes` for a byte
/// string, whose `\x` may pass 0x7F and which takes no `\u`.
fn unescape(body: &str, bytes: bool) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut chars = body.chars();
    while let Some(char) = chars.next() {
        match char {
            '"' => return None,
            '\\' => {
                let escaped = match chars.next()? {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    '0' => '\0',
                    '\\' => '\\',
                    '"' => '"',
                    '\'' => '\'',
                    'x' => {
                        let hex: String = [chars.next()?, chars.next()?].iter().collect();
                        let value = u8::from_str_radix(&hex, 16).ok()?;
                        if !bytes && value > 0x7F {
                            return None;
                        }
                        out.push(value);
                        continue;
                    }
                    'u' if !bytes => {
                        let rest: String = chars.by_ref().take_while(|char| *char != '}').collect();
                        let code = u32::from_str_radix(rest.strip_prefix('{')?, 16).ok()?;
                        char::from_u32(code)?
                    }
                    _ => return None,
                };
                let mut buffer = [0; 4];
                out.extend_from_slice(escaped.encode_utf8(&mut buffer).as_bytes());
            }
            _ if bytes && !char.is_ascii() => return None,
            _ => {
                let mut buffer = [0; 4];
                out.extend_from_slice(char.encode_utf8(&mut buffer).as_bytes());
            }
        }
    }
    Some(out)
}

fn is_style_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|char| is_ident_char(char) || char == '-')
}

/// A `style:` block: declarations in the `.nss` grammar, not Rust.
fn read_style(
    lines: &[Line],
    mut index: usize,
    filename: &str,
) -> Result<(StyleBlock, usize), MarkupError> {
    let head = &lines[index];
    index += 1;
    let mut declarations = Vec::new();
    if index < lines.len() && lines[index].indent > head.indent {
        let indent = lines[index].indent;
        while index < lines.len() && lines[index].indent >= indent {
            let line = &lines[index];
            if line.indent > indent {
                return Err(MarkupError::new(
                    "unexpected indent inside a style block",
                    line.line,
                    filename,
                ));
            }
            let (name, value) = match line.text.split_once(':') {
                Some((name, value)) if !value.trim().is_empty() => (name.trim(), value.trim()),
                _ => {
                    return Err(MarkupError::new(
                        format!(
                            "'{}' is not a declaration; expected 'property: value'",
                            line.text
                        ),
                        line.line,
                        filename,
                    ));
                }
            };
            if !is_style_name(name) {
                return Err(MarkupError::new(
                    format!("cannot read '{name}' as a property name"),
                    line.line,
                    filename,
                ));
            }
            declarations.push(StyleDeclaration {
                name: name.to_string(),
                value: value.to_string(),
                line: line.line,
            });
            index += 1;
        }
    }
    if declarations.is_empty() {
        return Err(MarkupError::new(
            "a style block says nothing",
            head.line,
            filename,
        ));
    }
    Ok((
        StyleBlock {
            declarations,
            line: head.line,
        },
        index,
    ))
}

/// A `keys:` block: a key spec, a colon, and a Rust expression.
fn read_keys(
    lines: &[Line],
    mut index: usize,
    filename: &str,
) -> Result<(KeyTable, usize), MarkupError> {
    let head = &lines[index];
    index += 1;
    let mut bindings: Vec<KeyBinding> = Vec::new();
    if index < lines.len() && lines[index].indent > head.indent {
        let indent = lines[index].indent;
        while index < lines.len() && lines[index].indent >= indent {
            let line = &lines[index];
            if line.indent > indent {
                return Err(MarkupError::new(
                    "unexpected indent inside a keys block",
                    line.line,
                    filename,
                ));
            }
            let (spec, command) = match line.text.split_once(':') {
                Some((spec, command)) if !command.trim().is_empty() => {
                    (spec.trim(), command.trim())
                }
                _ => {
                    return Err(MarkupError::new(
                        format!("'{}' is not a binding; expected 'key: Command'", line.text),
                        line.line,
                        filename,
                    ));
                }
            };
            let key = navkit::commands::parse_key(spec)
                .map_err(|error| MarkupError::new(error, line.line, filename))?;
            if let Some(first) = bindings.iter().find(|binding| binding.key == key) {
                return Err(MarkupError::new(
                    format!(
                        "'{key}' is already bound on line {}; one key asks for one command",
                        first.line
                    ),
                    line.line,
                    filename,
                ));
            }
            expression(
                command,
                &format!("the command '{spec}' asks for"),
                line.line,
                filename,
            )?;
            bindings.push(KeyBinding {
                key,
                command: command.to_string(),
                line: line.line,
            });
            index += 1;
        }
    }
    if bindings.is_empty() {
        return Err(MarkupError::new(
            "a keys block binds nothing",
            head.line,
            filename,
        ));
    }
    Ok((
        KeyTable {
            bindings,
            line: head.line,
            doc: head.doc.clone(),
        },
        index,
    ))
}

/// What an indented line under a leaf means, which is always a mistake.
fn too_long(is_handler: bool, line: &Line, filename: &str) -> MarkupError {
    let message = if is_handler {
        "a handler written in markup is one line: anything longer is a method in the \
         component's .rs half that this line calls"
    } else {
        "an expression continues only inside brackets; an indented line under a property opens \
         nothing"
    };
    MarkupError::new(message, line.line, filename)
}

/// One block and everything indented under it.
fn read_block(
    lines: &[Line],
    mut index: usize,
    filename: &str,
    is_root: bool,
) -> Result<(Block, usize), MarkupError> {
    let head_line = &lines[index];
    let (type_name, base) = head(head_line, filename, is_root)?;
    index += 1;
    let mut block = Block {
        type_name,
        line: head_line.line,
        base,
        id: None,
        id_line: None,
        declarations: Vec::new(),
        properties: Vec::new(),
        handlers: Vec::new(),
        style: None,
        keys: None,
        children: Vec::new(),
        doc: head_line.doc.clone(),
    };
    if index < lines.len() && lines[index].indent > head_line.indent {
        let indent = lines[index].indent;
        while index < lines.len() && lines[index].indent >= indent {
            let line = &lines[index];
            if line.indent > indent {
                return Err(MarkupError::new(
                    format!("unexpected indent under '{}'", head_line.text),
                    line.line,
                    filename,
                ));
            }
            if is_head(&line.text) {
                if line.text.trim_end_matches(':').trim() == STYLE {
                    if block.style.is_some() {
                        return Err(MarkupError::new(
                            "a second style block; one widget has one style",
                            line.line,
                            filename,
                        ));
                    }
                    let (style, next) = read_style(lines, index, filename)?;
                    block.style = Some(style);
                    index = next;
                } else if line.text.trim_end_matches(':').trim() == KEYS {
                    if !is_root {
                        return Err(root_only(KEYS, line, filename));
                    }
                    if block.keys.is_some() {
                        return Err(MarkupError::new(
                            "a second keys block; a component has one table",
                            line.line,
                            filename,
                        ));
                    }
                    let (keys, next) = read_keys(lines, index, filename)?;
                    block.keys = Some(keys);
                    index = next;
                } else {
                    let (child, next) = read_block(lines, index, filename, false)?;
                    block.children.push(child);
                    index = next;
                }
                continue;
            }
            let node = leaf(line, filename, is_root)?;
            if index + 1 < lines.len() && lines[index + 1].indent > indent {
                let is_handler = matches!(node, Leaf::Handler(_));
                return Err(too_long(is_handler, &lines[index + 1], filename));
            }
            let second = |name: &str| {
                MarkupError::new(
                    format!("a second '{name}' on one widget; the first would be lost"),
                    line.line,
                    filename,
                )
            };
            match node {
                Leaf::Id(id) => {
                    if block.id.is_some() {
                        return Err(MarkupError::new(
                            "a second id on one widget; the first would be lost",
                            line.line,
                            filename,
                        ));
                    }
                    block.id = Some(id);
                    block.id_line = Some(line.line);
                }
                Leaf::Directive(declaration) => block.declarations.push(declaration),
                Leaf::Handler(handler) => {
                    if block.handlers.iter().any(|h| h.name == handler.name) {
                        return Err(second(&handler.name));
                    }
                    block.handlers.push(handler);
                }
                Leaf::Property(property) => {
                    if block.properties.iter().any(|p| p.name == property.name) {
                        return Err(second(&property.name));
                    }
                    block.properties.push(property);
                }
            }
            index += 1;
        }
    }
    Ok((block, index))
}

// -- what a whole document has to agree about ---------------------------------

/// The collisions a document can have with itself, and nothing further.
fn check_document(document: &Document) -> Result<(), MarkupError> {
    let filename = document.filename.as_str();
    let root = &document.root;
    let mut taken: BTreeMap<String, usize> = BTreeMap::new();
    let mut claim = |name: &str, line: usize, what: &str| {
        if let Some(&first) = taken.get(name) {
            let verb = if first != line { "declared" } else { "used" };
            return Err(MarkupError::new(
                format!(
                    "'{name}' is already {verb} on line {first}; {what} and it would both be the \
                     field '{name}' of the generated markup struct"
                ),
                line,
                filename,
            ));
        }
        taken.insert(name.to_string(), line);
        Ok(())
    };
    let mut indexes: BTreeMap<&str, usize> = BTreeMap::new();
    for declaration in &root.declarations {
        match declaration {
            Directive::Event(_) => {}
            // An index is named in the database, never on the struct.
            Directive::Index(index) => {
                if let Some(first) = indexes.insert(&index.name, index.line) {
                    return Err(MarkupError::new(
                        format!("index '{}' is already declared on line {first}", index.name),
                        index.line,
                        filename,
                    ));
                }
            }
            _ => claim(declaration.name(), declaration.line(), "a declaration")?,
        }
    }
    for block in root.walk() {
        if let Some(id) = &block.id {
            claim(id, block.line, "an id")?;
        }
    }

    let bound = document.bound();
    for declaration in &root.declarations {
        if let Directive::Event(event) = declaration
            && bound.contains_key(&event.name)
        {
            return Err(MarkupError::new(
                format!(
                    "'{}' is already imported, and a declared event becomes a name of the \
                     generated module too",
                    event.name
                ),
                event.line,
                filename,
            ));
        }
    }

    let ids = document.ids();
    for declaration in &root.declarations {
        if let Directive::Alias(alias) = declaration
            && !ids.iter().any(|(id, _)| *id == alias.target)
        {
            return Err(MarkupError::new(
                format!(
                    "an alias names an id declared in this document, and '{}' is not one",
                    alias.target
                ),
                alias.line,
                filename,
            ));
        }
    }
    Ok(())
}

// -- the way in ---------------------------------------------------------------

/// Read one document.
pub fn parse(text: &str, filename: &str) -> Result<Document, MarkupError> {
    let lines = logical_lines(text, filename)?;
    let mut index = 0;
    let mut imports = Vec::new();
    while index < lines.len() && lines[index].indent == 0 && is_import(&lines[index].text) {
        imports.push(import(&lines[index], filename)?);
        index += 1;
    }
    let Some(first) = lines.get(index) else {
        return Err(MarkupError::new(
            "a document declares one component, and this one declares none",
            lines.last().map_or(1, |line| line.line),
            filename,
        ));
    };
    if first.indent > 0 {
        return Err(MarkupError::new(
            "the root block sits at the left margin",
            first.line,
            filename,
        ));
    }
    if !is_head(&first.text) {
        return Err(MarkupError::new(
            format!(
                "cannot read '{}': a document opens with its imports and then the component it \
                 declares",
                first.text
            ),
            first.line,
            filename,
        ));
    }
    let (root, index) = read_block(&lines, index, filename, true)?;
    if let Some(line) = lines.get(index) {
        let message = if is_import(&line.text) {
            "an import comes before the root block".to_string()
        } else if line.indent > 0 {
            format!(
                "unexpected indent: {} spaces match no block that is open here",
                line.indent
            )
        } else {
            "a document declares one component, and this is a second".to_string()
        };
        return Err(MarkupError::new(message, line.line, filename));
    }
    let document = Document {
        filename: filename.to_string(),
        imports,
        root,
    };
    check_document(&document)?;
    Ok(document)
}

/// The file name a document is reported under, and its text.
fn read(path: &Path) -> Result<(String, String), MarkupError> {
    let filename = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let text = std::fs::read_to_string(path)
        .map_err(|error| MarkupError::new(format!("cannot be read: {error}"), 0, &filename))?;
    Ok((filename, text))
}

/// Read the document at `path`, named by its file name in every error.
pub fn parse_file(path: &Path) -> Result<Document, MarkupError> {
    let (filename, text) = read(path)?;
    parse(&text, &filename)
}

/// The import block of the document at `path`, and nothing else.
///
/// What a build orders a directory of documents by: the edges of the import
/// graph are readable without compiling anything, so a cold build -- where no
/// component has been generated yet -- can still work out which document to
/// compile first.  Reading stops at the root block, so a document whose body
/// does not parse still answers this.
pub fn imports_of(path: &Path) -> Result<Vec<Import>, MarkupError> {
    let (filename, text) = read(path)?;
    let mut imports = Vec::new();
    for line in logical_lines(&text, &filename)? {
        if line.indent > 0 || !is_import(&line.text) {
            break;
        }
        imports.push(import(&line, &filename)?);
    }
    Ok(imports)
}
