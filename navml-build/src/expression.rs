//! Turning the text right of a `:` into Rust.
//!
//! Python's `navml/expression.py`.  The parser keeps every expression as
//! source text with its line, and this is where one is compiled -- by a
//! **rewrite** of its free names, not by wrapping it:
//!
//! ```text
//! width: (parent.width - 2).max(0)  ->  (geometry.width.get() - 2).max(0)
//! ```
//!
//! The bare `parent` names something about the widget.  Python rewrites names
//! on the syntax tree; no allowed crate parses Rust, so here it is done on
//! tokens, which is enough because the question is the same one -- *which
//! free names refer to a widget* -- and the scopes an expression can open for
//! itself are few: a closure's parameters, a `let`, a `for` pattern and a
//! match arm's pattern.
//!
//! **Name resolution, in the order it is asked**, Python's table:
//!
//! | a free name in the expression        | is                                      |
//! |--------------------------------------|-----------------------------------------|
//! | bound by the expression itself       | left alone                              |
//! | `self`                               | the widget the line belongs to          |
//! | `root`                               | the component                           |
//! | `parent`                             | the widget's parent                     |
//! | an attribute the widget declares     | that attribute of the widget            |
//! | an `id` the document declares        | the widget carrying it                  |
//! | anything else                        | left alone, for rustc to resolve        |
//!
//! The widget's own property wins over an id, so adding an `id` elsewhere in
//! a document can never change what an existing expression refers to.
//!
//! **What a reference becomes is not this module's to say.**  Python's answer
//! is always an attribute of an object; Rust's depends on where the value
//! lives -- a field of the widget's `Geometry`, a reactive the component
//! declared, a widget's own field reached through the tree -- and that is the
//! generator's knowledge.  So every widget reference is handed to a resolver
//! as a [`Reference`], and its answer is spliced in.  Rust adds one rule
//! Python has no need of: a name followed by `(` is a function being called,
//! never a property read, so `max(0, x)` is left alone even beside a property
//! called `max`.

use std::collections::BTreeSet;

use crate::errors::MarkupError;
use crate::lexer::{Kind, Token, closing, lex};
use crate::parser::KEYWORDS;

/// Which widget a reference names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    /// The widget the line belongs to: `self`, or a bare attribute.
    Owner,
    /// The component: `root`.
    Root,
    /// The widget's parent: `parent`.
    Parent,
    /// The widget carrying an id.
    Id(String),
}

/// One widget reference in an expression, for the resolver to answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    pub subject: Subject,
    /// `parent.width` reads `width`; a bare `parent` reads nothing and names
    /// the widget itself.
    pub attribute: Option<String>,
    /// `root.show_info(event)`: the attribute is a method being called.
    pub is_call: bool,
}

/// What the names in an expression may mean.
#[derive(Debug, Clone, Copy)]
pub struct Names<'a> {
    /// Every attribute the widget the line belongs to declares.
    pub own: &'a BTreeSet<String>,
    /// Every id the document declares.
    pub ids: &'a BTreeSet<String>,
}

/// One expression, and the two things the emitter decides by.
///
/// `constant` and `rewritten` are separate questions, as in Python: a
/// declaration asks both -- a literal is a default, an expression reading
/// nothing about any widget is a value computed once, and one that reads
/// something is a binding -- while a property line asks only `rewritten`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compiled {
    pub expression: String,
    /// Whether any free name was resolved to a widget.
    pub rewritten: bool,
    /// Whether the whole expression was a literal.
    pub constant: bool,
}

/// A handler body: an assignment to a property, or an expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Statement {
    /// `self.text = event.key.clone()`, and the compound `count += 1`.
    Assign {
        target: Reference,
        /// `=`, or a compound operator such as `+=`.
        operator: String,
        value: Compiled,
    },
    Expression(Compiled),
}

/// A compiled handler body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledHandler {
    pub statement: Statement,
    /// Every method called on a widget -- `root.show_info(event).await` --
    /// with its subject and whether the call is awaited, for the check that
    /// an `async fn` is awaited and nothing else is.
    pub calls: Vec<(Subject, String, bool)>,
}

/// The resolver's answer to a reference: the code standing for it, or why
/// there is none.
pub type Resolve<'r> = dyn FnMut(&Reference) -> Result<String, String> + 'r;

/// Compile one property expression.
pub fn compile_expression(
    source: &str,
    names: Names<'_>,
    resolve: &mut Resolve<'_>,
    line: usize,
    filename: &str,
) -> Result<Compiled, MarkupError> {
    let fail = |message: String| MarkupError::new(message, line, filename);
    let tokens = lex(source).map_err(fail)?;
    let chars: Vec<char> = source.chars().collect();
    let mut rewriter = Rewriter::new(&tokens, &chars, names, BTreeSet::new());
    let expression = rewriter.rewrite(0, tokens.len(), resolve).map_err(fail)?;
    Ok(Compiled {
        expression,
        rewritten: rewriter.rewrote,
        constant: is_constant(&tokens),
    })
}

/// Compile one handler body, which is one statement.
///
/// `event` is the one name the handler binds for itself.  The `async`
/// closure around the statement and the `true` it returns are the emitter's:
/// a markup handler always consumes, and the document never says so.
pub fn compile_handler(
    body: &str,
    names: Names<'_>,
    resolve: &mut Resolve<'_>,
    line: usize,
    filename: &str,
) -> Result<CompiledHandler, MarkupError> {
    let fail = |message: String| MarkupError::new(message, line, filename);
    let mut tokens = lex(body).map_err(fail)?;
    if tokens.last().is_some_and(|token| token.is(";")) {
        tokens.pop();
    }
    if tokens.is_empty() {
        return Err(fail("a handler is one statement".to_string()));
    }
    let depth_zero_semicolon = top_level(&tokens).any(|index| tokens[index].is(";"));
    if depth_zero_semicolon {
        return Err(fail("a handler is one statement".to_string()));
    }
    let chars: Vec<char> = body.chars().collect();
    let bound = BTreeSet::from(["event".to_string()]);
    let assignment = top_level(&tokens).find(|index| {
        tokens[*index].kind == Kind::Punctuation
            && ASSIGNMENTS.contains(&tokens[*index].text.as_str())
    });
    let mut rewriter = Rewriter::new(&tokens, &chars, names, bound);
    let statement = match assignment {
        Some(at) => {
            let target = rewriter.target(0, at).ok_or_else(|| {
                fail(format!(
                    "the left of '{}' must be a property -- `self.text`, `text` or \
                     `caption.text`: a handler has no variables of its own",
                    tokens[at].text
                ))
            })?;
            let expression = rewriter
                .rewrite(at + 1, tokens.len(), resolve)
                .map_err(fail)?;
            let constant = is_constant(&tokens[at + 1..]);
            Statement::Assign {
                target,
                operator: tokens[at].text.clone(),
                value: Compiled {
                    expression,
                    rewritten: rewriter.rewrote,
                    constant,
                },
            }
        }
        None => {
            let expression = rewriter.rewrite(0, tokens.len(), resolve).map_err(fail)?;
            Statement::Expression(Compiled {
                expression,
                rewritten: rewriter.rewrote,
                constant: is_constant(&tokens),
            })
        }
    };
    Ok(CompiledHandler {
        statement,
        calls: rewriter.calls,
    })
}

/// The operators that make a handler body an assignment.
const ASSIGNMENTS: [&str; 11] = [
    "=", "+=", "-=", "*=", "/=", "%=", "^=", "&=", "|=", "<<=", ">>=",
];

/// The indices of the tokens outside every bracket and every closure.
fn top_level(tokens: &[Token]) -> impl Iterator<Item = usize> + '_ {
    let mut depth = 0i32;
    let mut in_closure = false;
    tokens.iter().enumerate().filter_map(move |(index, token)| {
        match token.kind {
            Kind::Open => depth += 1,
            Kind::Close => depth -= 1,
            _ => {}
        }
        if depth == 0 && token.kind == Kind::Punctuation && (token.is("|") || token.is("||")) {
            in_closure = true;
        }
        (depth == 0 && token.kind != Kind::Close && !in_closure).then_some(index)
    })
}

/// A literal, a negative number, or `true` / `false`.
fn is_constant(tokens: &[Token]) -> bool {
    match tokens {
        [only] => only.kind == Kind::Literal || only.is_word("true") || only.is_word("false"),
        [minus, number] => {
            minus.is("-")
                && number.kind == Kind::Literal
                && number.text.starts_with(|char: char| char.is_ascii_digit())
        }
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameKind {
    /// A `{ }` block, which a `let` binds into.  Ends when the brace closes.
    Block,
    /// A closure body, or a match arm: ends at a `,` or `;` at its own depth,
    /// or when the bracket around it closes.
    Expression,
}

#[derive(Debug, Clone)]
struct Frame {
    names: BTreeSet<String>,
    depth: i32,
    kind: FrameKind,
}

struct Rewriter<'a> {
    tokens: &'a [Token],
    chars: &'a [char],
    names: Names<'a>,
    frames: Vec<Frame>,
    rewrote: bool,
    calls: Vec<(Subject, String, bool)>,
}

impl<'a> Rewriter<'a> {
    fn new(
        tokens: &'a [Token],
        chars: &'a [char],
        names: Names<'a>,
        bound: BTreeSet<String>,
    ) -> Self {
        Rewriter {
            tokens,
            chars,
            names,
            // One frame from the start, as Python's scope stack has: what the
            // handler binds for itself lives here.
            frames: vec![Frame {
                names: bound,
                depth: 0,
                kind: FrameKind::Block,
            }],
            rewrote: false,
            calls: Vec::new(),
        }
    }

    fn token(&self, index: usize) -> Option<&'a Token> {
        self.tokens.get(index)
    }

    fn is_bound(&self, name: &str) -> bool {
        self.frames.iter().any(|frame| frame.names.contains(name))
    }

    /// The subject a word names, if it names a widget rather than one of the
    /// widget's attributes.
    fn subject(&self, word: &str) -> Option<Subject> {
        match word {
            "self" => Some(Subject::Owner),
            "root" => Some(Subject::Root),
            "parent" => Some(Subject::Parent),
            _ if !self.names.own.contains(word) && self.names.ids.contains(word) => {
                Some(Subject::Id(word.to_string()))
            }
            _ => None,
        }
    }

    /// An assignment target spanning `start..end`, or `None` if those tokens
    /// are not one property.
    fn target(&self, start: usize, end: usize) -> Option<Reference> {
        let words: Vec<&Token> = self.tokens[start..end].iter().collect();
        match words.as_slice() {
            [name] if name.kind == Kind::Word && self.names.own.contains(&name.text) => {
                Some(Reference {
                    subject: Subject::Owner,
                    attribute: Some(name.text.clone()),
                    is_call: false,
                })
            }
            [head, dot, name]
                if head.kind == Kind::Word && dot.is(".") && name.kind == Kind::Word =>
            {
                let subject = self.subject(&head.text)?;
                Some(Reference {
                    subject,
                    attribute: Some(name.text.clone()),
                    is_call: false,
                })
            }
            _ => None,
        }
    }

    /// Words naming bindings between `start` and the first `stop` token at
    /// the same depth: a pattern.  Returns the bindings and where it stopped.
    fn pattern(&self, start: usize, stop: &[&str]) -> (BTreeSet<String>, usize) {
        let mut found = BTreeSet::new();
        let mut depth = 0;
        let mut index = start;
        let mut in_type = false;
        while let Some(token) = self.token(index) {
            match token.kind {
                Kind::Open => depth += 1,
                Kind::Close if depth == 0 => break,
                Kind::Close => depth -= 1,
                _ => {}
            }
            if depth == 0 && stop.iter().any(|word| token.text == *word) {
                break;
            }
            if token.is(":") {
                in_type = true;
            } else if token.is(",") && depth == 0 {
                in_type = false;
            }
            let previous = index.checked_sub(1).and_then(|at| self.token(at));
            let next = self.token(index + 1);
            let is_binding = token.kind == Kind::Word
                && !in_type
                && token
                    .text
                    .starts_with(|char: char| char.is_lowercase() || char == '_')
                && !KEYWORDS.contains(&token.text.as_str())
                && !previous.is_some_and(|p| p.is("::") || p.is("."))
                && !next.is_some_and(|n| n.is("::") || n.is("(") || n.is("{") || n.is("!"));
            if is_binding {
                found.insert(token.text.clone());
            }
            index += 1;
        }
        (found, index)
    }

    /// Whether a `|` at `index` opens a closure rather than being an `or`.
    fn opens_closure(&self, index: usize) -> bool {
        let Some(previous) = index.checked_sub(1).and_then(|at| self.token(at)) else {
            return true;
        };
        match previous.kind {
            Kind::Open | Kind::Punctuation => !previous.is("?"),
            Kind::Word => ["move", "return", "in", "else"].contains(&previous.text.as_str()),
            _ => false,
        }
    }

    /// The source of `start..end`, every widget reference replaced by what
    /// `resolve` says it is.
    fn rewrite(
        &mut self,
        start: usize,
        end: usize,
        resolve: &mut Resolve<'_>,
    ) -> Result<String, String> {
        let mut output = String::new();
        let mut cursor = self.token(start).map_or(0, |token| token.start);
        let mut depth = 0i32;
        let mut pending_block: Option<(BTreeSet<String>, i32)> = None;
        let mut match_depth: Option<i32> = None;
        let mut arms: Vec<i32> = Vec::new();
        let mut at_arm = false;
        let mut index = start;
        while index < end {
            let token = &self.tokens[index];
            match token.kind {
                Kind::Open => {
                    depth += 1;
                    let mut names = BTreeSet::new();
                    // The next block takes a `for` pattern, whether or not it
                    // is the loop's own: a pattern never outlives it.
                    if token.is("{")
                        && let Some((pending, at)) = pending_block.take()
                        && at == depth - 1
                    {
                        names = pending;
                    }
                    if token.is("{") && match_depth == Some(depth - 1) {
                        match_depth = None;
                        arms.push(depth);
                        at_arm = true;
                    }
                    self.frames.push(Frame {
                        names,
                        depth,
                        kind: FrameKind::Block,
                    });
                }
                Kind::Close => {
                    depth -= 1;
                    // Whatever opened inside the group ends with it: a block,
                    // and a closure or arm begun inside the brackets.
                    self.frames.retain(|frame| frame.depth <= depth);
                    while arms.last().is_some_and(|arm| *arm > depth) {
                        arms.pop();
                    }
                }
                Kind::Punctuation if token.is(",") || token.is(";") => {
                    self.frames.retain(|frame| {
                        !(frame.kind == FrameKind::Expression && frame.depth == depth)
                    });
                    if token.is(",") && arms.last() == Some(&depth) {
                        at_arm = true;
                    }
                }
                Kind::Punctuation
                    if (token.is("|") || token.is("||")) && self.opens_closure(index) =>
                {
                    let mut names = BTreeSet::new();
                    let mut after = index + 1;
                    if token.is("|") {
                        let (found, stop) = self.pattern(index + 1, &["|"]);
                        names = found;
                        after = stop + 1;
                    }
                    self.frames.push(Frame {
                        names,
                        depth,
                        kind: FrameKind::Expression,
                    });
                    index = after;
                    continue;
                }
                Kind::Word if token.is_word("let") => {
                    let (found, _) = self.pattern(index + 1, &["=", ":"]);
                    if let Some(frame) = self.frames.last_mut() {
                        frame.names.extend(found);
                    }
                }
                Kind::Word if token.is_word("for") => {
                    // The pattern binds inside the loop's block, and is no
                    // read itself: the walk resumes at `in`.
                    let (found, stop) = self.pattern(index + 1, &["in"]);
                    pending_block = Some((found, depth));
                    index = stop;
                    continue;
                }
                Kind::Word if token.is_word("match") => {
                    match_depth = Some(depth);
                }
                _ => {}
            }
            if at_arm && arms.last() == Some(&depth) && token.kind != Kind::Open {
                // The pattern of a match arm binds for that arm alone.
                let (found, stop) = self.pattern(index, &["=>"]);
                if self.token(stop).is_some_and(|t| t.is("=>")) {
                    at_arm = false;
                    self.frames.push(Frame {
                        names: found,
                        depth,
                        kind: FrameKind::Expression,
                    });
                    index = stop + 1;
                    continue;
                }
            }
            if token.kind == Kind::Word
                && let Some((reference, consumed)) = self.reference(index)
            {
                let replacement = resolve(&reference)?;
                self.rewrote = true;
                if reference.is_call
                    && let Some(attribute) = &reference.attribute
                {
                    let open = index + consumed;
                    let awaited = closing(self.tokens, open).is_some_and(|close| {
                        self.token(close + 1).is_some_and(|t| t.is("."))
                            && self.token(close + 2).is_some_and(|t| t.is_word("await"))
                    });
                    self.calls
                        .push((reference.subject.clone(), attribute.clone(), awaited));
                }
                output.extend(&self.chars[cursor..token.start]);
                output.push_str(&replacement);
                cursor = self.tokens[index + consumed - 1].end;
                index += consumed;
                continue;
            }
            index += 1;
        }
        let stop = if end == 0 {
            cursor
        } else {
            self.tokens[end - 1].end
        };
        output.extend(&self.chars[cursor..stop.max(cursor)]);
        Ok(output)
    }

    /// The widget reference a word at `index` begins, and how many tokens it
    /// spans, or `None` if the word is not free or names no widget.
    fn reference(&self, index: usize) -> Option<(Reference, usize)> {
        let token = &self.tokens[index];
        let word = token.text.as_str();
        let previous = index.checked_sub(1).and_then(|at| self.token(at));
        let next = self.token(index + 1);
        if previous.is_some_and(|p| p.is(".") || p.is("::")) {
            return None;
        }
        if next.is_some_and(|n| n.is("::") || n.is("!") || n.is(":")) {
            return None;
        }
        if word != "self" && (KEYWORDS.contains(&word) || self.is_bound(word)) {
            return None;
        }
        if let Some(subject) = self.subject(word) {
            let attribute = self.token(index + 2).filter(|name| {
                next.is_some_and(|n| n.is(".")) && name.kind == Kind::Word && !name.is_word("await")
            });
            return Some(match attribute {
                Some(name) => (
                    Reference {
                        subject,
                        attribute: Some(name.text.clone()),
                        is_call: self.token(index + 3).is_some_and(|t| t.is("(")),
                    },
                    3,
                ),
                None => (
                    Reference {
                        subject,
                        attribute: None,
                        is_call: false,
                    },
                    1,
                ),
            });
        }
        if self.names.own.contains(word) && !next.is_some_and(|n| n.is("(")) {
            return Some((
                Reference {
                    subject: Subject::Owner,
                    attribute: Some(word.to_string()),
                    is_call: false,
                },
                1,
            ));
        }
        None
    }
}
