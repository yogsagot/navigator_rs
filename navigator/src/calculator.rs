//! Ctrl+F6's calculator: DOS Navigator's `CCALC.PAS` and the parser in `PAR.PAS`
//! (Python's `navigator/calculator.py`).
//!
//! **What it reads.**  Numbers as DN wrote them: `12`, `1.5`, `.5`, `1E+3`;
//! hexadecimal as `$FF`, `0FFh` (a digit first) or `0x1F`; binary `101b` or
//! `0b101`; octal `17o`, or any number led by `0`.  `PI`.  The operators
//! `+ - * / ^` (a power), `%` (the remainder of two whole numbers), `& | \`
//! (bitwise and, or, xor), `~` (bitwise not), `<< >>`, the comparisons
//! `= == <> >< < > <= =< >= =>` and `&& || ^^` (and, or, xor of truths) -- a
//! comparison or a truth is 1 or 0.  The functions `IF(c, a[, b])`, `SIN COS
//! TAN TG CTAN CTG COTAN ARCTAN SQR SQRT LN LG EXP SIGN`, and `RAD` (radians
//! to degrees) and `GRAD` (degrees to radians), DN's names the wrong way round
//! as they were.  Case does not matter; blanks are dropped.
//!
//! **A departure in precedence** (Python's): DN's table put `^` below `*` and
//! `/`, and `+` below `-`.  Here the order is arithmetic's: `|| ^^ &&`, the
//! comparisons, `|`, `\`, `&`, the shifts, `+ -`, `* / %`, a sign or `~`, and
//! `^` binding tightest, from the right.
//!
//! **The integer forms** (hexadecimal, binary, octal) are of the whole part, a
//! negative one in two's complement of [`BITS`] bits.
//!
//! Python matches its tokens with a regular expression; no allowed crate has
//! one, so [`tokens`] reads them by hand, in the same order of alternatives.
//! **Known difference**: Python's whole numbers have no end; here they are
//! `i128`, and one that would pass it becomes a float, so `2^200` shows the
//! float's digits and a bitwise operator refuses it where Python's is exact.

use std::fmt;

/// How far the integer forms go: two's complement in this many bits.
pub const BITS: u32 = 64;

/// A value: a whole number while every step keeps it one, else a float --
/// Python's `int | float`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Number {
    Int(i128),
    Float(f64),
}

impl Number {
    fn float(self) -> f64 {
        match self {
            Number::Int(value) => value as f64,
            Number::Float(value) => value,
        }
    }

    fn is_zero(self) -> bool {
        match self {
            Number::Int(value) => value == 0,
            Number::Float(value) => value == 0.0,
        }
    }
}

impl From<i128> for Number {
    fn from(value: i128) -> Number {
        Number::Int(value)
    }
}

impl From<f64> for Number {
    fn from(value: f64) -> Number {
        Number::Float(value)
    }
}

/// What DN's indicator showed as *Error*.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalcError(pub String);

impl fmt::Display for CalcError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for CalcError {}

fn error<T>(text: impl Into<String>) -> Result<T, CalcError> {
    Err(CalcError(text.into()))
}

/// A token's kind: Python's group names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Number,
    Name,
    Op,
}

/// The two-character operators, before the one-character ones.
const LONG_OPS: [&str; 12] = [
    "||", "&&", "^^", "==", "<>", "><", "<=", "=<", ">=", "=>", "<<", ">>",
];
const SHORT_OPS: &str = "-+*/^%&|\\~<>=(),";

fn digits(chars: &[char], at: usize) -> usize {
    chars[at..]
        .iter()
        .take_while(|c| c.is_ascii_digit())
        .count()
}

/// `(?:\d+\.?\d*|\.\d+)[Ee][+-]?\d+(?![0-9A-Za-z])`: its length, if it
/// matches at `at`.  Greedy is exact here: giving back a digit always leaves
/// a digit where the next part wants something else.
fn exponent_form(chars: &[char], at: usize) -> Option<usize> {
    let mut end = at;
    let lead = digits(chars, end);
    if lead > 0 {
        end += lead;
        if chars.get(end) == Some(&'.') {
            end += 1;
        }
        end += digits(chars, end);
    } else if chars.get(end) == Some(&'.') && digits(chars, end + 1) > 0 {
        end += 1 + digits(chars, end + 1);
    } else {
        return None;
    }
    if !matches!(chars.get(end), Some('E' | 'e')) {
        return None;
    }
    end += 1;
    if matches!(chars.get(end), Some('+' | '-')) {
        end += 1;
    }
    let power = digits(chars, end);
    if power == 0 {
        return None;
    }
    end += power;
    if chars.get(end).is_some_and(char::is_ascii_alphanumeric) {
        return None;
    }
    Some(end - at)
}

/// Python's `number` group: its length at `at`, if any.
fn number_token(chars: &[char], at: usize) -> Option<usize> {
    // `\$[0-9A-Fa-f]+`
    if chars[at] == '$' {
        let hex = chars[at + 1..]
            .iter()
            .take_while(|c| c.is_ascii_hexdigit())
            .count();
        return (hex > 0).then_some(1 + hex);
    }
    if let Some(length) = exponent_form(chars, at) {
        return Some(length);
    }
    // `\.\d+`
    if chars[at] == '.' {
        let after = digits(chars, at + 1);
        return (after > 0).then_some(1 + after);
    }
    // `\d[0-9A-Za-z]*(?:\.\d*)?`
    if chars[at].is_ascii_digit() {
        let mut end = at + 1;
        end += chars[end..]
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric())
            .count();
        if chars.get(end) == Some(&'.') {
            end += 1 + digits(chars, end + 1);
        }
        return Some(end - at);
    }
    None
}

/// `text` as `(kind, text)` pairs.
pub fn tokens(text: &str) -> Result<Vec<(Kind, String)>, CalcError> {
    let chars: Vec<char> = text.trim_end().chars().collect();
    let mut found = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        while chars[at].is_whitespace() {
            at += 1;
        }
        let take = |kind: Kind, length: usize, found: &mut Vec<(Kind, String)>| {
            found.push((kind, chars[at..at + length].iter().collect()));
            at + length
        };
        if let Some(length) = number_token(&chars, at) {
            at = take(Kind::Number, length, &mut found);
            continue;
        }
        // `[A-Za-z_][A-Za-z_0-9]*`
        if chars[at].is_ascii_alphabetic() || chars[at] == '_' {
            let length = chars[at..]
                .iter()
                .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
                .count();
            at = take(Kind::Name, length, &mut found);
            continue;
        }
        let pair: String = chars[at..(at + 2).min(chars.len())].iter().collect();
        if LONG_OPS.contains(&pair.as_str()) {
            at = take(Kind::Op, 2, &mut found);
            continue;
        }
        if SHORT_OPS.contains(chars[at]) {
            at = take(Kind::Op, 1, &mut found);
            continue;
        }
        return error(format!("unexpected {:?}", chars[at]));
    }
    Ok(found)
}

/// Python's `int(text, base)` on what a token can hold: no sign, no blank.
/// A number past `i128` goes on as a float (the known difference).
fn whole_in(text: &str, base: u32) -> Option<Number> {
    if text.is_empty() {
        return None;
    }
    let mut value: Option<i128> = Some(0);
    let mut float = 0.0f64;
    for c in text.chars() {
        let digit = c.to_digit(base)?;
        value = value
            .and_then(|value| value.checked_mul(base as i128))
            .and_then(|value| value.checked_add(digit as i128));
        float = float * base as f64 + digit as f64;
    }
    Some(match value {
        Some(value) => Number::Int(value),
        None => Number::Float(float),
    })
}

/// One of DN's numbers, as written.
pub fn number(text: &str) -> Result<Number, CalcError> {
    let upper = text.to_uppercase();
    let refused = || CalcError(format!("not a number: {text}"));
    let whole = |digits: &str, base: u32| whole_in(digits, base).ok_or_else(refused);
    if let Some(rest) = upper.strip_prefix('$') {
        return whole(rest, 16);
    }
    if let Some(rest) = upper.strip_prefix("0X") {
        return whole(rest, 16);
    }
    if !upper.contains('.') && !upper.contains("E+") && !upper.contains("E-") {
        if upper.starts_with("0B") && upper.len() > 2 {
            return whole(&upper[2..], 2);
        }
        if let Some(rest) = upper.strip_suffix('H') {
            return whole(rest, 16);
        }
        if let Some(rest) = upper.strip_suffix('B')
            && !rest.is_empty()
            && rest.chars().all(|c| c == '0' || c == '1')
        {
            return whole(rest, 2);
        }
        if let Some(rest) = upper.strip_suffix('O') {
            return whole(rest, 8);
        }
        if upper.starts_with('0') && upper.len() > 1 {
            return whole(&upper, 8);
        }
        if !upper.is_empty() && upper.chars().all(|c| c.is_ascii_digit()) {
            return whole(&upper, 10);
        }
    }
    upper
        .parse::<f64>()
        .ok()
        .filter(|_| upper.starts_with(|c: char| c.is_ascii_digit() || c == '.'))
        .map(Number::Float)
        .ok_or_else(refused)
}

fn whole(value: Number) -> Result<i128, CalcError> {
    match value {
        Number::Int(value) => Ok(value),
        Number::Float(value) => {
            if !value.is_finite() || value != value.trunc() || value.abs() >= 1.7e38 {
                return error("a whole number is needed");
            }
            Ok(value as i128)
        }
    }
}

fn truth(value: Number) -> i128 {
    i128::from(!value.is_zero())
}

/// An exact sum, product or difference, or the floats' when either is one or
/// the whole numbers would pass `i128`.
fn arithmetic(
    a: Number,
    b: Number,
    exact: fn(i128, i128) -> Option<i128>,
    float: fn(f64, f64) -> f64,
) -> Number {
    if let (Number::Int(a), Number::Int(b)) = (a, b)
        && let Some(value) = exact(a, b)
    {
        return Number::Int(value);
    }
    Number::Float(float(a.float(), b.float()))
}

/// Python's floats compare as numbers, and a whole number with a float
/// exactly; here a mixed pair is compared as floats.
fn compare(a: Number, b: Number) -> Option<std::cmp::Ordering> {
    match (a, b) {
        (Number::Int(a), Number::Int(b)) => Some(a.cmp(&b)),
        _ => a.float().partial_cmp(&b.float()),
    }
}

/// A float result: Python's `math` raises on a NaN or an infinity made from
/// finite operands, and passes one an infinite operand already gave.
fn checked(result: f64, operands: &[f64]) -> Result<f64, CalcError> {
    let finite = operands.iter().all(|value| value.is_finite());
    if result.is_nan() && !operands.iter().any(|value| value.is_nan()) {
        return error("math domain error");
    }
    if result.is_infinite() && finite {
        return error("overflow");
    }
    Ok(result)
}

fn power(a: Number, b: Number) -> Result<Number, CalcError> {
    if let (Number::Int(base), Number::Int(exponent)) = (a, b)
        && exponent >= 0
    {
        if exponent > 4096 {
            return error("overflow");
        }
        if let Some(value) = base.checked_pow(exponent as u32) {
            return Ok(Number::Int(value));
        }
    }
    let (base, exponent) = (a.float(), b.float());
    if base == 0.0 && exponent < 0.0 {
        return error("division by zero");
    }
    let result = base.powf(exponent);
    if result.is_nan() && base < 0.0 {
        return error("no real power");
    }
    Ok(Number::Float(checked(result, &[base, exponent])?))
}

fn divide(a: Number, b: Number) -> Result<Number, CalcError> {
    if b.is_zero() {
        return error("division by zero");
    }
    let result = a.float() / b.float();
    if let (Number::Int(a), Number::Int(b)) = (a, b)
        && a.wrapping_rem(b) == 0
    {
        return Ok(Number::Int(result as i128));
    }
    Ok(Number::Float(result))
}

fn remainder(a: Number, b: Number) -> Result<Number, CalcError> {
    let (a, b) = (whole(a)?, whole(b)?);
    if b == 0 {
        return error("division by zero");
    }
    // Python's `int(math.fmod(a, b))`, on floats: Pascal's `mod`, the sign of
    // the dividend.
    Ok(Number::Int((a as f64 % b as f64) as i128))
}

fn shift_left(a: Number, b: Number) -> Result<Number, CalcError> {
    let (a, by) = (whole(a)?, whole(b)?);
    if by < 0 {
        return error("negative shift count");
    }
    let by = by.min(BITS as i128) as u32;
    match a.checked_mul(1i128 << by) {
        Some(value) => Ok(Number::Int(value)),
        None => Ok(Number::Float(a as f64 * 2f64.powi(by as i32))),
    }
}

fn shift_right(a: Number, b: Number) -> Result<Number, CalcError> {
    let (a, by) = (whole(a)?, whole(b)?);
    if by < 0 {
        return error("negative shift count");
    }
    Ok(Number::Int(a >> by.min(127) as u32))
}

/// A binary operator: its level and what it does.
fn operator(text: &str) -> Option<u8> {
    Some(match text {
        "||" => 1,
        "^^" => 2,
        "&&" => 3,
        "=" | "==" | "<>" | "><" | "<" | ">" | "<=" | "=<" | ">=" | "=>" => 4,
        "|" => 5,
        "\\" => 6,
        "&" => 7,
        "<<" | ">>" => 8,
        "+" | "-" => 9,
        "*" | "/" | "%" => 10,
        _ => return None,
    })
}

fn apply(text: &str, a: Number, b: Number) -> Result<Number, CalcError> {
    use std::cmp::Ordering::{Equal, Greater, Less};
    let test = |holds: bool| Ok(Number::Int(i128::from(holds)));
    let order = compare(a, b);
    match text {
        "||" => Ok(Number::Int(truth(a) | truth(b))),
        "^^" => Ok(Number::Int(truth(a) ^ truth(b))),
        "&&" => Ok(Number::Int(truth(a) & truth(b))),
        "=" | "==" => test(order == Some(Equal)),
        "<>" | "><" => test(order != Some(Equal)),
        "<" => test(order == Some(Less)),
        ">" => test(order == Some(Greater)),
        "<=" | "=<" => test(matches!(order, Some(Less | Equal))),
        ">=" | "=>" => test(matches!(order, Some(Greater | Equal))),
        "|" => Ok(Number::Int(whole(a)? | whole(b)?)),
        "\\" => Ok(Number::Int(whole(a)? ^ whole(b)?)),
        "&" => Ok(Number::Int(whole(a)? & whole(b)?)),
        "<<" => shift_left(a, b),
        ">>" => shift_right(a, b),
        "+" => Ok(arithmetic(a, b, i128::checked_add, |a, b| a + b)),
        "-" => Ok(arithmetic(a, b, i128::checked_sub, |a, b| a - b)),
        "*" => Ok(arithmetic(a, b, i128::checked_mul, |a, b| a * b)),
        "/" => divide(a, b),
        "%" => remainder(a, b),
        _ => unreachable!("{text} is no operator"),
    }
}

/// What the parser builds: evaluated afterwards, so `IF` asks only the side
/// it takes -- Python's closures.
#[derive(Debug, Clone)]
enum Node {
    Value(Number),
    Binary(String, Box<Node>, Box<Node>),
    Negate(Box<Node>),
    Not(Box<Node>),
    Power(Box<Node>, Box<Node>),
    Call(String, Vec<Node>),
}

impl Node {
    fn value(&self) -> Result<Number, CalcError> {
        match self {
            Node::Value(value) => Ok(*value),
            Node::Binary(text, left, right) => {
                let left = left.value()?;
                apply(text, left, right.value()?)
            }
            Node::Negate(operand) => Ok(match operand.value()? {
                Number::Int(value) => value
                    .checked_neg()
                    .map_or(Number::Float(-(value as f64)), Number::Int),
                Number::Float(value) => Number::Float(-value),
            }),
            Node::Not(operand) => Ok(Number::Int(!whole(operand.value()?)?)),
            Node::Power(base, exponent) => {
                let base = base.value()?;
                power(base, exponent.value()?)
            }
            Node::Call(name, args) => function(name, args),
        }
    }
}

fn function(name: &str, args: &[Node]) -> Result<Number, CalcError> {
    if name == "IF" {
        if !(2..=3).contains(&args.len()) {
            return error("IF takes two or three");
        }
        if !args[0].value()?.is_zero() {
            return args[1].value();
        }
        return match args.get(2) {
            Some(otherwise) => otherwise.value(),
            None => Ok(Number::Int(0)),
        };
    }
    if args.len() != 1 {
        return error(format!("{name} takes one"));
    }
    let given = args[0].value()?;
    let x = given.float();
    let math = |result: f64| checked(result, &[x]).map(Number::Float);
    match name {
        "RAD" => Ok(Number::Float(x * 180.0 / std::f64::consts::PI)),
        "GRAD" => Ok(Number::Float(x * std::f64::consts::PI / 180.0)),
        "SIN" => math(x.sin()),
        "COS" => math(x.cos()),
        "TAN" | "TG" => {
            if x.cos() == 0.0 {
                return error("no tangent");
            }
            math(x.tan())
        }
        "CTAN" | "CTG" | "COTAN" => {
            if x.sin() == 0.0 {
                return error("no cotangent");
            }
            Ok(Number::Float(x.cos() / x.sin()))
        }
        "ARCTAN" => math(x.atan()),
        "SQR" => Ok(arithmetic(given, given, i128::checked_mul, |a, b| a * b)),
        "SQRT" => {
            if x < 0.0 {
                return error("no root");
            }
            math(x.sqrt())
        }
        "LN" | "LG" => {
            if x <= 0.0 {
                return error("no logarithm");
            }
            math(if name == "LN" { x.ln() } else { x.log10() })
        }
        "EXP" => math(x.exp()),
        "SIGN" => Ok(Number::Int(i128::from(x > 0.0) - i128::from(x < 0.0))),
        _ => error(format!("no function {name}")),
    }
}

struct Parser {
    tokens: Vec<(Kind, String)>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<(Kind, &str)> {
        self.tokens
            .get(self.at)
            .map(|(kind, text)| (*kind, text.as_str()))
    }

    fn peek_op(&self, text: &str) -> bool {
        self.peek() == Some((Kind::Op, text))
    }

    fn take(&mut self) -> Result<(Kind, String), CalcError> {
        let token = self
            .tokens
            .get(self.at)
            .cloned()
            .ok_or_else(|| CalcError("the expression stops short".into()))?;
        self.at += 1;
        Ok(token)
    }

    fn expect(&mut self, text: &str) -> Result<(), CalcError> {
        let (kind, taken) = self.take()?;
        if kind != Kind::Op || taken != text {
            return error(format!("{text:?} expected"));
        }
        Ok(())
    }

    fn expression(&mut self, floor: u8) -> Result<Node, CalcError> {
        let mut left = self.unary()?;
        loop {
            let level = match self.peek() {
                Some((Kind::Op, text)) => match operator(text) {
                    Some(level) => level,
                    None => return Ok(left),
                },
                _ => return Ok(left),
            };
            if level <= floor {
                return Ok(left);
            }
            let (_, text) = self.take()?;
            let right = self.expression(level)?;
            left = Node::Binary(text, Box::new(left), Box::new(right));
        }
    }

    fn unary(&mut self) -> Result<Node, CalcError> {
        for sign in ["-", "+", "~"] {
            if self.peek_op(sign) {
                self.take()?;
                // `-2^2` is -4, and `--2` is 2.
                let operand = self.unary()?;
                return Ok(match sign {
                    "-" => Node::Negate(Box::new(operand)),
                    "~" => Node::Not(Box::new(operand)),
                    _ => operand,
                });
            }
        }
        self.power()
    }

    fn power(&mut self) -> Result<Node, CalcError> {
        let base = self.atom()?;
        if self.peek_op("^") {
            self.take()?;
            // Right to left, and `2^-1` is a half.
            let exponent = self.unary()?;
            return Ok(Node::Power(Box::new(base), Box::new(exponent)));
        }
        Ok(base)
    }

    fn atom(&mut self) -> Result<Node, CalcError> {
        let (kind, text) = self.take()?;
        match kind {
            Kind::Number => Ok(Node::Value(number(&text)?)),
            Kind::Name => {
                let name = text.to_uppercase();
                if self.peek_op("(") {
                    self.take()?;
                    let mut args = Vec::new();
                    if !self.peek_op(")") {
                        loop {
                            args.push(self.expression(0)?);
                            if self.peek_op(",") {
                                self.take()?;
                                continue;
                            }
                            break;
                        }
                    }
                    self.expect(")")?;
                    return Ok(Node::Call(name, args));
                }
                if name == "PI" {
                    return Ok(Node::Value(Number::Float(std::f64::consts::PI)));
                }
                error(format!("no name {text}"))
            }
            Kind::Op if text == "(" => {
                let inner = self.expression(0)?;
                self.expect(")")?;
                Ok(inner)
            }
            Kind::Op => error(format!("unexpected {text:?}")),
        }
    }
}

/// `text`'s value, or what DN called *Error*.
pub fn evaluate(text: &str) -> Result<Number, CalcError> {
    if text.trim().is_empty() {
        return Ok(Number::Int(0));
    }
    let mut parser = Parser {
        tokens: tokens(text)?,
        at: 0,
    };
    let tree = parser.expression(0)?;
    if let Some((_, rest)) = parser.peek() {
        return error(format!("unexpected {rest:?}"));
    }
    let value = tree.value()?;
    if let Number::Float(value) = value
        && !value.is_finite()
    {
        return error("overflow");
    }
    Ok(value)
}

// -- showing it --------------------------------------------------------------

/// `Str(Value:0:20)` without its trailing zeros: fixed, never `1e+20`.
///
/// Python formats `Decimal(repr(value))` with `"f"`; Rust's `Display` of a
/// float is that already -- the shortest digits that read back, never an
/// exponent.
pub fn decimal(value: Number) -> String {
    match value {
        Number::Int(value) => value.to_string(),
        Number::Float(value) => {
            if value == value.trunc() && value.abs() < 1e21 {
                return (value as i128).to_string();
            }
            let text = value.to_string();
            if text.contains('.') {
                text.trim_end_matches('0').trim_end_matches('.').to_string()
            } else {
                text
            }
        }
    }
}

/// The whole part in `base` (16, 2 or 8), a negative one as [`BITS`] bits of
/// two's complement; None past them -- DN's *Overflow*.
pub fn radix(value: Number, base: u32) -> Option<String> {
    let whole = match value {
        Number::Int(value) => value,
        Number::Float(value) => {
            let value = value.trunc();
            if !value.is_finite() || value.abs() >= 1.7e38 {
                return None;
            }
            value as i128
        }
    };
    if !(-(1i128 << (BITS - 1))..(1i128 << BITS)).contains(&whole) {
        return None;
    }
    let bits = if whole < 0 {
        (whole + (1i128 << BITS)) as u64
    } else {
        whole as u64
    };
    Some(match base {
        16 => format!("{bits:X}"),
        2 => format!("{bits:b}"),
        8 => format!("{bits:o}"),
        _ => panic!("no radix {base}"),
    })
}

/// `Str(Value)`: Turbo Pascal's own floating form, `1.0000000000E+02` --
/// Python's `f"{value:.10E}"`, whose exponent has a sign and two digits at
/// least.
pub fn exponent(value: Number) -> String {
    let text = format!("{:.10E}", value.float());
    let (mantissa, power) = text.split_once('E').expect("an exponent");
    let power: i32 = power.parse().expect("a number");
    let sign = if power < 0 { '-' } else { '+' };
    format!("{mantissa}E{sign}{:02}", power.abs())
}

/// *Copy As*'s five, in the dialog's order.
pub const COPY_AS: [&str; 5] = ["dec", "hex", "bin", "oct", "exp"];

/// `value` as *Copy As*'s `form` puts it on the clipboard; None for an
/// overflow.
pub fn shown(value: Number, form: &str) -> Option<String> {
    match form {
        "dec" => Some(decimal(value)),
        "exp" => Some(exponent(value)),
        "hex" => radix(value, 16),
        "bin" => radix(value, 2),
        "oct" => radix(value, 8),
        _ => panic!("no form {form}"),
    }
}
