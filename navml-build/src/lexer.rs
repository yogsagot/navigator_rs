//! Rust source as tokens, for the two passes that need more than the
//! parser's check of an expression: rewriting one ([`crate::expression`]) and
//! reading a hand-written `.rs` ([`crate::source`]).
//!
//! The parser's own tokenizer answers only *is this well formed*; these
//! tokens carry where they came from, so a rewrite can splice its
//! replacement into the original text and keep the author's spacing, and a
//! reader can cite a line.  Strings, characters and lifetimes follow the
//! parser's rules, which are shared rather than restated.  Comments are
//! skipped: a value in markup can hold none (the parser refused them), and in
//! a `.rs` they say nothing the reader asks about.

use crate::parser::{PUNCTUATION, char_end, is_ident_char, opens_string, string_end};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Word,
    /// A string, character or number literal.
    Literal,
    Lifetime,
    Open,
    Close,
    Punctuation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Token {
    pub kind: Kind,
    pub text: String,
    /// Character offsets into the source, end exclusive.
    pub start: usize,
    pub end: usize,
    /// The line the token starts on, counted from 1.
    pub line: usize,
}

impl Token {
    pub fn is(&self, text: &str) -> bool {
        self.text == text
    }

    pub fn is_word(&self, text: &str) -> bool {
        self.kind == Kind::Word && self.text == text
    }
}

/// Every token of `source`, or the reason it is not Rust.
pub(crate) fn lex(source: &str) -> Result<Vec<Token>, String> {
    lex_lines(source).map_err(|(message, _)| message)
}

/// [`lex`], the refusal carrying the line it was met on, for a reader of a
/// whole file.
pub(crate) fn lex_lines(source: &str) -> Result<Vec<Token>, (String, usize)> {
    let chars: Vec<char> = source.chars().collect();
    let mut found = Vec::new();
    let mut index = 0;
    let mut line = 1;
    let advance = |from: usize, to: usize, line: &mut usize| {
        *line += chars[from..to.min(chars.len())]
            .iter()
            .filter(|char| **char == '\n')
            .count();
    };
    while index < chars.len() {
        let char = chars[index];
        if char.is_whitespace() {
            if char == '\n' {
                line += 1;
            }
            index += 1;
            continue;
        }
        if char == '/' && chars.get(index + 1) == Some(&'/') {
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            continue;
        }
        if char == '/' && chars.get(index + 1) == Some(&'*') {
            let start = index;
            let mut depth = 0;
            while index < chars.len() {
                if chars[index] == '/' && chars.get(index + 1) == Some(&'*') {
                    depth += 1;
                    index += 2;
                } else if chars[index] == '*' && chars.get(index + 1) == Some(&'/') {
                    depth -= 1;
                    index += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    index += 1;
                }
            }
            if depth != 0 {
                return Err(("a '/*' comment that never closes".to_string(), line));
            }
            advance(start, index, &mut line);
            continue;
        }
        let start = index;
        let kind = if opens_string(&chars, index) {
            index = string_end(&chars, index)
                .ok_or_else(|| ("a string that never closes".to_string(), line))?;
            Kind::Literal
        } else if char == '\'' {
            if let Some(end) = char_end(&chars, index) {
                index = end;
                Kind::Literal
            } else {
                index += 1;
                while index < chars.len() && is_ident_char(chars[index]) {
                    index += 1;
                }
                Kind::Lifetime
            }
        } else if char.is_ascii_digit() {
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
            Kind::Literal
        } else if is_ident_char(char) {
            while index < chars.len() && is_ident_char(chars[index]) {
                index += 1;
            }
            Kind::Word
        } else if matches!(char, '(' | '[' | '{') {
            index += 1;
            Kind::Open
        } else if matches!(char, ')' | ']' | '}') {
            index += 1;
            Kind::Close
        } else {
            let rest: String = chars[index..chars.len().min(index + 3)].iter().collect();
            let Some(punctuation) = PUNCTUATION.iter().find(|p| rest.starts_with(**p)) else {
                return Err((format!("'{char}' is not Rust"), line));
            };
            index += punctuation.chars().count();
            Kind::Punctuation
        };
        found.push(Token {
            kind,
            text: chars[start..index].iter().collect(),
            start,
            end: index,
            line,
        });
        advance(start, index, &mut line);
    }
    Ok(found)
}

/// The source text from `first`'s start to `last`'s end, its runs of
/// whitespace collapsed to one space -- how a type or a constructor written
/// across lines is cited in generated code.
pub(crate) fn span(source: &[char], first: &Token, last: &Token) -> String {
    let text: String = source[first.start..last.end].iter().collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The index of the token closing the bracket opened at `open`.
pub(crate) fn closing(tokens: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match token.kind {
            Kind::Open => depth += 1,
            Kind::Close => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}
