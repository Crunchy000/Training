//! Formulas: a part of the Common Expression Language (CEL,
//! github.com/google/cel-spec), parsed and evaluated here (matt,
//! 2026-12-25: "I think start with CEL since there is a rust
//! implementation". That implementation, the `cel` crate, needs the
//! standard library and a parser runtime with threads, and the db task
//! has neither; so this is the language's core written for the store,
//! and the crate is what the tests check it against: `tests/cel.rs`).
//! `formulas` is what the store does with one.
//!
//! What is here, as CEL has it:
//!
//! * Literals: whole numbers (`42`, `0x2A`), decimals (`1.5`, `2e3`),
//!   text (`"a"`, `'a'`, `"""a"""`, `r"a\d"`, with CEL's escapes),
//!   `true`, `false`, `null`, lists `[1, 2]`, maps `{"a": 1}` with
//!   text keys. `// comments`.
//! * Operators, with CEL's precedence: `? :`, `||`, `&&` (which pass
//!   over an error on one side when the other side decides, as CEL's
//!   do), `!`, `-`, `==`, `!=`, `<`, `<=`, `>`, `>=`, `in`, `+` (also
//!   of text and of lists), `-`, `*`, `/`, `%`, `a[i]`, `a.b`.
//! * `has(a.b)`, and the macros on a list (or a map's keys):
//!   `all`, `exists`, `exists_one`, `map` (two and three arguments),
//!   `filter`.
//! * Functions: `size`, `contains`, `startsWith`, `endsWith`, `int`,
//!   `double`, `string`, `bool`, `timestamp`, `duration`, `dyn`; a
//!   timestamp's `getFullYear`, `getMonth` (from 0), `getDate` (from
//!   1), `getDayOfMonth` (from 0), `getDayOfWeek` (Sunday is 0),
//!   `getDayOfYear` (from 0), `getHours`, `getMinutes`, `getSeconds`,
//!   `getMilliseconds`, in UTC; a duration's `getHours`, `getMinutes`,
//!   `getSeconds` (the whole of it in each); timestamps and durations
//!   added, subtracted and compared.
//! * From cel-go's extensions: text's `lowerAscii`, `upperAscii`,
//!   `trim`, `replace`, `split`, `substring`, `indexOf`, `charAt`, a
//!   list's `join`; `math.round`, `math.floor`, `math.ceil`,
//!   `math.trunc`, `math.abs`, `math.greatest`, `math.least`.
//!
//! Where it differs from CEL, on purpose:
//!
//! * **Numbers are JSON's**: one kind. CEL keeps whole numbers and
//!   decimals apart (`1 + 1.5` is an error there, `7 / 2` is `3`), and
//!   a record's numbers come from JSON, where `10` and `10.5` are one
//!   field's values. Here they mix, `7 / 2` is `3.5` and `6 / 2` is
//!   `3`, and a result that is whole is kept as a whole number. A whole
//!   number is 64 bits, as CEL's; past that is an error, not a wrap.
//! * A division by zero is an error, of decimals as of whole numbers
//!   (CEL's decimals give infinity, which no field holds).
//! * A field with no value is `null`, not an error to name; `has(Qty)`
//!   says whether a field has one (CEL's takes `has(fields.Qty)`,
//!   which is also taken).
//! * `timestamp()` also takes a date (`"2026-12-25"`), and times are
//!   kept to the millisecond, as the store's date-time fields are.
//!
//! What is left out: `matches` (no regular expressions), unsigned
//! numbers (`1u`) and bytes (`b"..."`), `type()`, time zones (the
//! getters' argument), optional values (`a.?b`), messages (`Foo{...}`)
//! and enums, and every extension not listed above. A formula that
//! uses one is refused when it is parsed, saying so.
//!
//! An evaluation is bounded: [`MAX_STEPS`] steps, a text or a list of
//! [`MAX_BYTES`] bytes or [`MAX_ITEMS`] items at most, nesting of
//! [`MAX_DEPTH`].

use alloc::collections::BTreeMap;
use core::cmp::Ordering;

use serde_json::{Map, Value};

use crate::prelude::*;

/// A formula's text, at most.
pub const MAX_TEXT: usize = 2048;
/// Parentheses, brackets and operators within one another, at most.
pub const MAX_DEPTH: usize = 32;
/// The steps of one evaluation, at most (a macro's steps are its
/// expression's, once an item).
pub const MAX_STEPS: u32 = 20_000;
/// The bytes of a text an evaluation makes, at most.
pub const MAX_BYTES: usize = 64 << 10;
/// The items of a list an evaluation makes, at most.
pub const MAX_ITEMS: usize = 10_000;

/// The variable that is the record's fields as a map (`fields["Unit
/// price"]`: a field whose name is no identifier).
pub const FIELDS: &str = "fields";

const GLOBALS: [&str; 15] = ["size", "int", "double", "string", "bool", "timestamp", "duration", "dyn", "math.round", "math.floor", "math.ceil", "math.trunc", "math.abs", "math.greatest", "math.least"];
const METHODS: [&str; 26] = [
    "size", "contains", "startsWith", "endsWith", "lowerAscii", "upperAscii", "trim", "replace", "split", "join", "substring", "indexOf", "charAt", "getFullYear", "getMonth", "getDate", "getDayOfMonth",
    "getDayOfWeek", "getDayOfYear", "getHours", "getMinutes", "getSeconds", "getMilliseconds", "all", "exists", "exists_one",
];
const MACROS: [&str; 5] = ["all", "exists", "exists_one", "map", "filter"];
const RESERVED: [&str; 17] = ["as", "break", "const", "continue", "else", "for", "function", "if", "import", "let", "loop", "package", "namespace", "return", "var", "void", "while"];

/// A value as a formula has it.
#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Null,
    Bool(bool),
    Int(i64),
    Double(f64),
    Str(String),
    List(Vec<Val>),
    Map(BTreeMap<String, Val>),
    /// ms from 1970, UTC.
    Time(i64),
    /// ms.
    Dur(i64),
}

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Lit(Val),
    Ident(String),
    List(Vec<Node>),
    Map(Vec<(Node, Node)>),
    Not(Box<Node>),
    Neg(Box<Node>),
    Binary(&'static str, Box<Node>, Box<Node>),
    Cond(Box<Node>, Box<Node>, Box<Node>),
    Select(Box<Node>, String),
    Index(Box<Node>, Box<Node>),
    Call(&'static str, Vec<Node>),
    Method(Box<Node>, &'static str, Vec<Node>),
    Has(Box<Node>, String),
    /// `range.kind(var, exprs...)`.
    Macro(&'static str, Box<Node>, String, Vec<Node>),
}

/// A parsed formula.
#[derive(Debug, Clone, PartialEq)]
pub struct Formula {
    root: Node,
}

/// The fields a formula reads, as far as its text says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reads {
    /// Named bare (`Qty`).
    pub bare: Vec<String>,
    /// Named through the map (`fields.Qty`, `fields["Unit price"]`).
    pub keyed: Vec<String>,
    /// The map used some other way (`fields[Which]`, `size(fields)`):
    /// any field may be read.
    pub any: bool,
}

impl Reads {
    /// Every field named, either way.
    pub fn all(&self) -> impl Iterator<Item = &String> {
        self.bare.iter().chain(self.keyed.iter())
    }
}

// ---- the text into tokens ----

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    /// A whole number's digits (its sign is an operator).
    Int(u64),
    Double(f64),
    Str(String),
    Ident(String),
    Op(&'static str),
    End,
}

const OPS: [&str; 24] = ["&&", "||", "==", "!=", "<=", ">=", "<", ">", "+", "-", "*", "/", "%", "!", "?", ":", ".", ",", "(", ")", "[", "]", "{", "}"];

fn at(pos: usize) -> String {
    format!(" (at character {})", pos + 1)
}

fn lex(src: &str) -> Result<Vec<(Tok, usize)>, String> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b[i..].starts_with(b"//") {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let start = i;
        // Text, with its prefixes (r: raw; b: bytes, which are left out).
        let raw = matches!(c, b'r' | b'R') && matches!(b.get(i + 1), Some(b'"' | b'\''));
        if matches!(c, b'b' | b'B') && (matches!(b.get(i + 1), Some(b'"' | b'\'')) || (matches!(b.get(i + 1), Some(b'r' | b'R')) && matches!(b.get(i + 2), Some(b'"' | b'\'')))) {
            return Err(format!("bytes (b\"...\") are left out of formulas{}", at(start)));
        }
        if raw || c == b'"' || c == b'\'' {
            if raw {
                i += 1;
            }
            let (s, next) = text(src, i, raw)?;
            out.push((Tok::Str(s), start));
            i = next;
            continue;
        }
        if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let (t, next) = number(src, i)?;
            out.push((t, start));
            i = next;
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push((Tok::Ident(src[start..i].to_string()), start));
            continue;
        }
        match OPS.iter().find(|op| b[i..].starts_with(op.as_bytes())) {
            Some(op) => {
                out.push((Tok::Op(op), start));
                i += op.len();
            }
            None => {
                let ch = src[i..].chars().next().unwrap_or('?');
                return Err(format!("{ch} is not part of a formula{}", at(start)));
            }
        }
    }
    out.push((Tok::End, b.len()));
    Ok(out)
}

/// A number from `i`: the token and where it ends.
fn number(src: &str, mut i: usize) -> Result<(Tok, usize), String> {
    let b = src.as_bytes();
    let start = i;
    let big = || format!("the number is too big{}", at(start));
    if b[i] == b'0' && matches!(b.get(i + 1), Some(b'x' | b'X')) {
        i += 2;
        let d = i;
        while i < b.len() && b[i].is_ascii_hexdigit() {
            i += 1;
        }
        if d == i {
            return Err(format!("0x is followed by hexadecimal digits{}", at(start)));
        }
        let n = u64::from_str_radix(&src[d..i], 16).map_err(|_| big())?;
        return unsigned(b, i, start).map(|_| (Tok::Int(n), i));
    }
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let mut decimal = false;
    if b.get(i) == Some(&b'.') && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
        decimal = true;
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        if matches!(b.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        if b.get(j).is_some_and(u8::is_ascii_digit) {
            decimal = true;
            i = j;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
        }
    }
    unsigned(b, i, start)?;
    if decimal {
        let d: f64 = src[start..i].parse().map_err(|_| big())?;
        if !d.is_finite() {
            return Err(big());
        }
        return Ok((Tok::Double(d), i));
    }
    Ok((Tok::Int(src[start..i].parse().map_err(|_| big())?), i))
}

/// (CEL's `1u`: not here.)
fn unsigned(b: &[u8], i: usize, start: usize) -> Result<(), String> {
    match b.get(i) {
        Some(b'u' | b'U') => Err(format!("unsigned numbers (1u) are left out of formulas{}", at(start))),
        _ => Ok(()),
    }
}

/// A text literal whose quote is at `i`: its value and where it ends.
fn text(src: &str, i: usize, raw: bool) -> Result<(String, usize), String> {
    let rest = &src[i..];
    let q = &rest[..1];
    let triple = rest.len() >= 3 && rest[1..].starts_with(q) && rest[2..].starts_with(q);
    let quote = if triple { &rest[..3] } else { q };
    let unended = || format!("a text is not ended{}", at(i));
    let mut out = String::new();
    let mut it = rest[quote.len()..].char_indices();
    let body = i + quote.len();
    while let Some((p, c)) = it.next() {
        if src[body + p..].starts_with(quote) {
            return Ok((out, body + p + quote.len()));
        }
        if c == '\n' && !triple {
            return Err(unended());
        }
        if c != '\\' || raw {
            out.push(c);
            continue;
        }
        let (ep, e) = it.next().ok_or_else(unended)?;
        let mut hex = |n: usize| -> Result<char, String> {
            let mut v = 0u32;
            for _ in 0..n {
                let d = it.next().and_then(|(_, h)| h.to_digit(16)).ok_or_else(|| format!("\\{e} is followed by {n} hexadecimal digits{}", at(body + ep)))?;
                v = v * 16 + d;
            }
            char::from_u32(v).ok_or_else(|| format!("\\{e} names no character{}", at(body + ep)))
        };
        out.push(match e {
            '\\' | '?' | '"' | '\'' | '`' => e,
            'a' => '\u{7}',
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'v' => '\u{b}',
            'x' | 'X' => hex(2)?,
            'u' => hex(4)?,
            'U' => hex(8)?,
            _ => return Err(format!("\\{e} is no escape in a text{}", at(body + ep))),
        });
    }
    Err(unended())
}

// ---- the tokens into a tree ----

struct Parser {
    toks: Vec<(Tok, usize)>,
    i: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.i].0
    }

    fn pos(&self) -> usize {
        self.toks[self.i].1
    }

    fn next(&mut self) -> Tok {
        let t = self.toks[self.i].0.clone();
        if self.i + 1 < self.toks.len() {
            self.i += 1;
        }
        t
    }

    fn is(&self, op: &str) -> bool {
        matches!(self.peek(), Tok::Op(o) if *o == op)
    }

    fn take(&mut self, op: &str) -> bool {
        let yes = self.is(op);
        if yes {
            self.next();
        }
        yes
    }

    fn want(&mut self, op: &str) -> Result<(), String> {
        match self.take(op) {
            true => Ok(()),
            false => Err(format!("{op} is expected here{}", at(self.pos()))),
        }
    }

    fn deeper(&mut self) -> Result<(), String> {
        self.depth += 1;
        match self.depth > MAX_DEPTH {
            true => Err(format!("a formula nests at most {MAX_DEPTH} deep{}", at(self.pos()))),
            false => Ok(()),
        }
    }

    /// `a ? b : c`.
    fn expr(&mut self) -> Result<Node, String> {
        self.deeper()?;
        let c = self.binary(0)?;
        let out = if self.take("?") {
            let a = self.binary(0)?;
            self.want(":")?;
            let b = self.expr()?;
            Node::Cond(Box::new(c), Box::new(a), Box::new(b))
        } else {
            c
        };
        self.depth -= 1;
        Ok(out)
    }

    /// The operators of two sides, from level `min` (0: `||`) up, each
    /// level's from the left.
    fn binary(&mut self, min: usize) -> Result<Node, String> {
        const LEVELS: [&[&str]; 5] = [&["||"], &["&&"], &["==", "!=", "<=", ">=", "<", ">", "in"], &["+", "-"], &["*", "/", "%"]];
        if min == LEVELS.len() {
            return self.unary();
        }
        let mut left = self.binary(min + 1)?;
        loop {
            let op = match self.peek() {
                Tok::Op(o) => LEVELS[min].iter().find(|l| *l == o).copied(),
                Tok::Ident(w) if w == "in" => LEVELS[min].iter().find(|l| **l == "in").copied(),
                _ => None,
            };
            let Some(op) = op else { return Ok(left) };
            self.next();
            let right = self.binary(min + 1)?;
            left = Node::Binary(op, Box::new(left), Box::new(right));
        }
    }

    fn unary(&mut self) -> Result<Node, String> {
        if self.is("!") || self.is("-") {
            self.deeper()?;
            let neg = self.is("-");
            self.next();
            // (The least whole number is written with its sign.)
            if let (true, Tok::Int(n)) = (neg, self.peek().clone()) {
                if n == 1 << 63 {
                    self.next();
                    self.depth -= 1;
                    return self.member(Node::Lit(Val::Int(i64::MIN)));
                }
            }
            let inner = self.unary()?;
            self.depth -= 1;
            return Ok(match neg {
                true => Node::Neg(Box::new(inner)),
                false => Node::Not(Box::new(inner)),
            });
        }
        let p = self.primary()?;
        self.member(p)
    }

    /// What follows a value: `.name`, `.name(...)`, `[...]`.
    fn member(&mut self, mut left: Node) -> Result<Node, String> {
        loop {
            if self.take(".") {
                let pos = self.pos();
                let Tok::Ident(name) = self.next() else {
                    return Err(match self.toks[self.i.saturating_sub(1)].0 {
                        Tok::Op("?") => format!("optional values (a.?b) are left out of formulas{}", at(pos)),
                        _ => format!("a name is expected after the dot{}", at(pos)),
                    });
                };
                if !self.take("(") {
                    left = Node::Select(Box::new(left), name);
                    continue;
                }
                let args = self.args(")")?;
                // math.round(x): a function, of a name with a dot.
                if left == Node::Ident("math".into()) {
                    let full = format!("math.{name}");
                    let Some(f) = GLOBALS.iter().find(|g| **g == full) else { return Err(no_function(&full, pos)) };
                    left = Node::Call(f, args);
                    continue;
                }
                if let Some(m) = MACROS.iter().find(|m| **m == name) {
                    let fits = if *m == "map" { args.len() == 2 || args.len() == 3 } else { args.len() == 2 };
                    let Some(Node::Ident(var)) = args.first().filter(|_| fits) else {
                        return Err(format!("{m} takes a name for each item and what to work out of it: list.{m}(x, x > 0){}", at(pos)));
                    };
                    left = Node::Macro(m, Box::new(left), var.clone(), args[1..].to_vec());
                    continue;
                }
                let Some(m) = METHODS.iter().find(|m| **m == name) else { return Err(no_function(&name, pos)) };
                left = Node::Method(Box::new(left), m, args);
            } else if self.take("[") {
                if self.is("?") {
                    return Err(format!("optional values (a[?i]) are left out of formulas{}", at(self.pos())));
                }
                let i = self.expr()?;
                self.want("]")?;
                left = Node::Index(Box::new(left), Box::new(i));
            } else {
                return Ok(left);
            }
        }
    }

    /// Expressions with commas between, to `close` (one may follow the
    /// last).
    fn args(&mut self, close: &str) -> Result<Vec<Node>, String> {
        let mut out = Vec::new();
        while !self.take(close) {
            out.push(self.expr()?);
            if !self.is(close) {
                self.want(",")?;
            }
        }
        Ok(out)
    }

    fn primary(&mut self) -> Result<Node, String> {
        let pos = self.pos();
        match self.next() {
            Tok::Int(n) => match i64::try_from(n) {
                Ok(n) => Ok(Node::Lit(Val::Int(n))),
                Err(_) => Err(format!("the number is too big{}", at(pos))),
            },
            Tok::Double(d) => Ok(Node::Lit(Val::Double(d))),
            Tok::Str(s) => Ok(Node::Lit(Val::Str(s))),
            Tok::Op("(") => {
                let e = self.expr()?;
                self.want(")")?;
                Ok(e)
            }
            Tok::Op("[") => Ok(Node::List(self.args("]")?)),
            Tok::Op("{") => {
                let mut out = Vec::new();
                while !self.take("}") {
                    let k = self.expr()?;
                    self.want(":")?;
                    out.push((k, self.expr()?));
                    if !self.is("}") {
                        self.want(",")?;
                    }
                }
                Ok(Node::Map(out))
            }
            Tok::Ident(w) => match w.as_str() {
                "true" => Ok(Node::Lit(Val::Bool(true))),
                "false" => Ok(Node::Lit(Val::Bool(false))),
                "null" => Ok(Node::Lit(Val::Null)),
                "in" => Err(format!("in stands between a value and a list{}", at(pos))),
                w if RESERVED.contains(&w) => Err(format!("{w} is a word CEL keeps for itself: name the field {FIELDS}[\"{w}\"]{}", at(pos))),
                _ if self.is("{") => Err(format!("messages ({w}{{...}}) are left out of formulas{}", at(pos))),
                _ if !self.take("(") => Ok(Node::Ident(w)),
                "has" => {
                    let mut a = self.args(")")?;
                    match (a.pop(), a.is_empty()) {
                        (Some(Node::Select(of, name)), true) => Ok(Node::Has(of, name)),
                        // (has(Qty): the field, as has(fields.Qty).)
                        (Some(Node::Ident(name)), true) => Ok(Node::Has(Box::new(Node::Ident(FIELDS.into())), name)),
                        _ => Err(format!("has takes a field: has(Qty), has({FIELDS}.Qty){}", at(pos))),
                    }
                }
                "matches" => Err(format!("matches is left out of formulas: there are no regular expressions here (contains, startsWith and endsWith are){}", at(pos))),
                "type" => Err(format!("type is left out of formulas{}", at(pos))),
                _ => match GLOBALS.iter().find(|g| **g == w) {
                    Some(f) => Ok(Node::Call(f, self.args(")")?)),
                    None => Err(no_function(&w, pos)),
                },
            },
            Tok::Op(o) => Err(format!("{o} is not expected here{}", at(pos))),
            Tok::End => Err(format!("the formula ends where a value is expected{}", at(pos))),
        }
    }
}

fn no_function(name: &str, pos: usize) -> String {
    match name {
        "matches" => format!("matches is left out of formulas: there are no regular expressions here (contains, startsWith and endsWith are){}", at(pos)),
        _ => format!("there is no function {name} in formulas{} (there are: {}, {}, {})", at(pos), GLOBALS.join(", "), METHODS[1..23].join(", "), MACROS.join(", ")),
    }
}

impl Formula {
    /// A formula from its text, or why it is none.
    pub fn parse(text: &str) -> Result<Formula, String> {
        if text.len() > MAX_TEXT {
            return Err(format!("a formula is at most {MAX_TEXT} bytes"));
        }
        let mut p = Parser { toks: lex(text)?, i: 0, depth: 0 };
        let root = p.expr()?;
        match p.peek() {
            Tok::End => Ok(Formula { root }),
            Tok::Op("?") => Err(format!("a ? b : c within another is written in parentheses{}", at(p.pos()))),
            _ => Err(format!("the formula goes on where it should end{}", at(p.pos()))),
        }
    }

    /// The fields it reads.
    pub fn reads(&self) -> Reads {
        let mut r = Reads::default();
        reads(&self.root, &mut Vec::new(), &mut r);
        r.bare.sort();
        r.bare.dedup();
        r.keyed.sort();
        r.keyed.dedup();
        r
    }

    /// Its value for a record's `fields`: none where it is `null`. An
    /// error says why it has none.
    pub fn eval(&self, fields: &Map<String, Value>) -> Result<Option<Value>, String> {
        let mut e = Eval { fields, locals: Vec::new(), steps: 0 };
        match e.eval(&self.root)? {
            Val::Null => Ok(None),
            v => to_json(&v).map(Some),
        }
    }
}

fn reads(n: &Node, scope: &mut Vec<String>, r: &mut Reads) {
    let is_fields = |n: &Node, scope: &Vec<String>| matches!(n, Node::Ident(i) if i == FIELDS && !scope.contains(i));
    match n {
        Node::Lit(_) => {}
        Node::Ident(i) if scope.contains(i) => {}
        Node::Ident(i) if i == FIELDS => r.any = true,
        Node::Ident(i) => r.bare.push(i.clone()),
        Node::List(l) | Node::Call(_, l) => l.iter().for_each(|x| reads(x, scope, r)),
        Node::Map(m) => m.iter().for_each(|(k, v)| {
            reads(k, scope, r);
            reads(v, scope, r);
        }),
        Node::Not(a) | Node::Neg(a) => reads(a, scope, r),
        Node::Binary(_, a, b) => {
            reads(a, scope, r);
            reads(b, scope, r);
        }
        Node::Cond(a, b, c) => [a, b, c].into_iter().for_each(|x| reads(x, scope, r)),
        Node::Select(of, k) | Node::Has(of, k) if is_fields(of, scope) => r.keyed.push(k.clone()),
        Node::Index(of, i) if is_fields(of, scope) && matches!(**i, Node::Lit(Val::Str(_))) => {
            if let Node::Lit(Val::Str(k)) = &**i {
                r.keyed.push(k.clone());
            }
        }
        Node::Select(of, _) | Node::Has(of, _) => reads(of, scope, r),
        Node::Index(a, b) => {
            reads(a, scope, r);
            reads(b, scope, r);
        }
        Node::Method(of, _, args) => {
            reads(of, scope, r);
            args.iter().for_each(|x| reads(x, scope, r));
        }
        Node::Macro(_, range, var, exprs) => {
            reads(range, scope, r);
            scope.push(var.clone());
            exprs.iter().for_each(|x| reads(x, scope, r));
            scope.pop();
        }
    }
}

// ---- values ----

fn from_json(v: &Value) -> Val {
    match v {
        Value::Null => Val::Null,
        Value::Bool(b) => Val::Bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Val::Int(i),
            None => Val::Double(n.as_f64().unwrap_or(f64::NAN)),
        },
        Value::String(s) => Val::Str(s.clone()),
        Value::Array(a) => Val::List(a.iter().map(from_json).collect()),
        Value::Object(o) => Val::Map(o.iter().map(|(k, v)| (k.clone(), from_json(v))).collect()),
    }
}

/// A whole decimal is kept as a whole number, up to where a double
/// holds every one (2^53).
fn whole(d: f64) -> Option<i64> {
    let t = trunc(d);
    (t == d && (-9_007_199_254_740_992.0..=9_007_199_254_740_992.0).contains(&d)).then_some(t as i64)
}

fn to_json(v: &Val) -> Result<Value, String> {
    Ok(match v {
        Val::Null => Value::Null,
        Val::Bool(b) => Value::Bool(*b),
        Val::Int(i) => Value::from(*i),
        Val::Double(d) => match whole(*d) {
            Some(i) => Value::from(i),
            None => serde_json::Number::from_f64(*d).map(Value::Number).ok_or("the result is not a number")?,
        },
        Val::Str(s) => Value::String(s.clone()),
        Val::List(l) => Value::Array(l.iter().map(to_json).collect::<Result<_, _>>()?),
        Val::Map(m) => Value::Object(m.iter().map(|(k, v)| Ok((k.clone(), to_json(v)?))).collect::<Result<_, String>>()?),
        Val::Time(ms) => Value::String(crate::fields::iso_ms(*ms).ok_or("the time is outside the years 1 to 9999")?),
        Val::Dur(ms) => Value::String(dur_text(*ms)),
    })
}

fn kind(v: &Val) -> &'static str {
    match v {
        Val::Null => "nothing",
        Val::Bool(_) => "true or false",
        Val::Int(_) | Val::Double(_) => "a number",
        Val::Str(_) => "text",
        Val::List(_) => "a list",
        Val::Map(_) => "a map",
        Val::Time(_) => "a time",
        Val::Dur(_) => "a duration",
    }
}

fn as_f64(v: &Val) -> Option<f64> {
    match v {
        Val::Int(i) => Some(*i as f64),
        Val::Double(d) => Some(*d),
        _ => None,
    }
}

/// A number that is whole, as one.
fn as_int(v: &Val) -> Option<i64> {
    match v {
        Val::Int(i) => Some(*i),
        Val::Double(d) => whole(*d),
        _ => None,
    }
}

fn trunc(d: f64) -> f64 {
    // (Past 2^63 every double is whole.)
    if (-9.2e18..9.2e18).contains(&d) {
        (d as i64) as f64
    } else {
        d
    }
}

fn equal(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Int(x), Val::Int(y)) => x == y,
        (Val::Int(_) | Val::Double(_), Val::Int(_) | Val::Double(_)) => as_f64(a) == as_f64(b),
        (Val::List(x), Val::List(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| equal(p, q)),
        (Val::Map(x), Val::Map(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| equal(v, w))),
        _ => a == b,
    }
}

fn order(op: &str, a: &Val, b: &Val) -> Result<Ordering, String> {
    let o = match (a, b) {
        (Val::Int(x), Val::Int(y)) => Some(x.cmp(y)),
        (Val::Int(_) | Val::Double(_), Val::Int(_) | Val::Double(_)) => as_f64(a).partial_cmp(&as_f64(b)),
        (Val::Str(x), Val::Str(y)) => Some(x.cmp(y)),
        (Val::Bool(x), Val::Bool(y)) => Some(x.cmp(y)),
        (Val::Time(x), Val::Time(y)) | (Val::Dur(x), Val::Dur(y)) => Some(x.cmp(y)),
        _ => None,
    };
    o.ok_or_else(|| format!("{op} compares two numbers, two texts, two times or two durations, not {} and {}", kind(a), kind(b)))
}

fn dur_text(ms: i64) -> String {
    let (neg, ms) = (ms < 0, ms.unsigned_abs());
    let frac = match ms % 1000 {
        0 => String::new(),
        f => format!(".{f:03}").trim_end_matches('0').to_string(),
    };
    format!("{}{}{frac}s", if neg { "-" } else { "" }, ms / 1000)
}

/// `1h30m`, `90s`, `1.5h`, `250ms`: ms.
fn parse_dur(s: &str) -> Option<i64> {
    let (neg, mut rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s),
    };
    if rest.is_empty() {
        return None;
    }
    let mut total = 0f64;
    while !rest.is_empty() {
        let n = rest.bytes().take_while(|c| c.is_ascii_digit() || *c == b'.').count();
        let v: f64 = rest[..n].parse().ok()?;
        rest = &rest[n..];
        let (unit, len) = [("ms", 1.0), ("us", 0.001), ("ns", 0.000_001), ("h", 3_600_000.0), ("m", 60_000.0), ("s", 1000.0)].iter().find(|(u, _)| rest.starts_with(u)).map(|(u, ms)| (*ms, u.len()))?;
        total += v * unit;
        rest = &rest[len..];
    }
    let ms = trunc(total);
    (ms < 9.0e18).then_some(if neg { -(ms as i64) } else { ms as i64 })
}

/// (year, month from 1, day from 1) of the days from 1970.
fn civil(days: i64) -> (i64, i64, i64) {
    crate::fields::civil_from_days(days)
}

// ---- evaluation ----

struct Eval<'a> {
    fields: &'a Map<String, Value>,
    locals: Vec<(String, Val)>,
    steps: u32,
}

fn too_big() -> String {
    "the number is too big for a whole number".into()
}

fn sized_text(s: String) -> Result<Val, String> {
    match s.len() > MAX_BYTES {
        true => Err(format!("a text of a formula is at most {} KiB", MAX_BYTES >> 10)),
        false => Ok(Val::Str(s)),
    }
}

fn sized_list(l: Vec<Val>) -> Result<Val, String> {
    match l.len() > MAX_ITEMS {
        true => Err(format!("a list of a formula has at most {MAX_ITEMS} items")),
        false => Ok(Val::List(l)),
    }
}

impl Eval<'_> {
    fn local(&self, name: &str) -> Option<&Val> {
        self.locals.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v)
    }

    /// Is `n` the record's fields (and no item's name of a macro)?
    fn is_fields(&self, n: &Node) -> bool {
        matches!(n, Node::Ident(i) if i == FIELDS && self.local(i).is_none())
    }

    fn field(&self, name: &str) -> Val {
        self.fields.get(name).map(from_json).unwrap_or(Val::Null)
    }

    fn eval(&mut self, n: &Node) -> Result<Val, String> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return Err(format!("the formula takes more than {MAX_STEPS} steps"));
        }
        match n {
            Node::Lit(v) => Ok(v.clone()),
            Node::Ident(i) => Ok(match self.local(i) {
                Some(v) => v.clone(),
                None if i == FIELDS => Val::Map(self.fields.iter().map(|(k, v)| (k.clone(), from_json(v))).collect()),
                None => self.field(i),
            }),
            Node::List(l) => sized_list(l.iter().map(|x| self.eval(x)).collect::<Result<_, _>>()?),
            Node::Map(m) => {
                let mut out = BTreeMap::new();
                for (k, v) in m {
                    let Val::Str(k) = self.eval(k)? else { return Err("a map's keys are text".into()) };
                    if out.insert(k.clone(), self.eval(v)?).is_some() {
                        return Err(format!("{k} is a map's key twice"));
                    }
                }
                Ok(Val::Map(out))
            }
            Node::Not(a) => match self.eval(a)? {
                Val::Bool(b) => Ok(Val::Bool(!b)),
                v => Err(self.not(a, &v, "! takes true or false")),
            },
            Node::Neg(a) => match self.eval(a)? {
                Val::Int(i) => i.checked_neg().map(Val::Int).ok_or_else(too_big),
                Val::Double(d) => Ok(Val::Double(-d)),
                Val::Dur(d) => Ok(Val::Dur(-d)),
                v => Err(self.not(a, &v, "- takes a number")),
            },
            Node::Binary(op @ ("||" | "&&"), a, b) => {
                // The side that decides wins, whichever it is; an error
                // of the other is passed over.
                let decides = *op == "||";
                let side = |me: &mut Self, x: &Node| match me.eval(x) {
                    Ok(Val::Bool(v)) => Ok(v),
                    Ok(v) => Err(me.not(x, &v, &format!("{op} takes true or false"))),
                    Err(e) => Err(e),
                };
                match side(self, a) {
                    Ok(v) if v == decides => Ok(Val::Bool(v)),
                    Ok(_) => side(self, b).map(Val::Bool),
                    Err(e) => match side(self, b) {
                        Ok(v) if v == decides => Ok(Val::Bool(v)),
                        _ => Err(e),
                    },
                }
            }
            Node::Binary(op, a, b) => {
                let (x, y) = (self.eval(a)?, self.eval(b)?);
                binary(op, &x, &y).map_err(|e| match (&x, &y) {
                    // (Which field it is that has no value.)
                    (Val::Null, _) if !matches!(*op, "==" | "!=" | "in") => self.not(a, &x, &e),
                    (_, Val::Null) if !matches!(*op, "==" | "!=" | "in") => self.not(b, &y, &e),
                    _ => e,
                })
            }
            Node::Cond(c, a, b) => match self.eval(c)? {
                Val::Bool(true) => self.eval(a),
                Val::Bool(false) => self.eval(b),
                v => Err(self.not(c, &v, "what stands before ? is true or false")),
            },
            Node::Select(of, k) if self.is_fields(of) => Ok(self.field(k)),
            Node::Select(of, k) => match self.eval(of)? {
                Val::Map(m) => m.get(k).cloned().ok_or_else(|| format!("the map has no {k}")),
                v => Err(self.not(of, &v, &format!(".{k} is of a map"))),
            },
            Node::Has(of, k) if self.is_fields(of) => Ok(Val::Bool(self.fields.get(k).is_some_and(|v| !v.is_null()))),
            Node::Has(of, k) => match self.eval(of)? {
                Val::Map(m) => Ok(Val::Bool(m.contains_key(k))),
                v => Err(self.not(of, &v, &format!("has(... .{k}) is of a map"))),
            },
            Node::Index(of, i) => {
                let i = self.eval(i)?;
                if let (true, Val::Str(k)) = (self.is_fields(of), &i) {
                    return Ok(self.field(k));
                }
                match (self.eval(of)?, &i) {
                    (Val::List(l), i) if as_int(i).is_some() => {
                        let n = as_int(i).unwrap_or(-1);
                        usize::try_from(n).ok().and_then(|n| l.get(n)).cloned().ok_or_else(|| format!("the list has no item {n} (it has {}, from 0)", l.len()))
                    }
                    (Val::Map(m), Val::Str(k)) => m.get(k).cloned().ok_or_else(|| format!("the map has no {k}")),
                    (v, i) => Err(self.not(of, &v, &format!("[...] takes a list and a whole number, or a map and a text, not {} and {}", kind(&v), kind(i)))),
                }
            }
            Node::Call(f, args) => {
                let vals = args.iter().map(|a| self.eval(a)).collect::<Result<Vec<_>, _>>()?;
                call(f, &vals).map_err(|e| match (vals.first(), args.first()) {
                    (Some(v @ Val::Null), Some(a)) => self.not(a, v, &e),
                    _ => e,
                })
            }
            Node::Method(of, f, args) => {
                let v = self.eval(of)?;
                let vals = args.iter().map(|a| self.eval(a)).collect::<Result<Vec<_>, _>>()?;
                method(f, &v, &vals).map_err(|e| self.not(of, &v, &e))
            }
            Node::Macro(m, range, var, exprs) => {
                let items = match self.eval(range)? {
                    Val::List(l) => l,
                    Val::Map(m) => m.into_keys().map(Val::Str).collect(),
                    v => return Err(self.not(range, &v, &format!("{m} is of a list"))),
                };
                self.macro_(m, items, var, exprs)
            }
        }
    }

    /// Why `v`, which `n` gave, will not do: a field with no value is
    /// named.
    fn not(&self, n: &Node, v: &Val, why: &str) -> String {
        match (n, v) {
            (Node::Ident(i), Val::Null) if self.local(i).is_none() => format!("{i} has no value"),
            (Node::Select(of, k), Val::Null) if self.is_fields(of) => format!("{k} has no value"),
            (Node::Index(of, i), Val::Null) if self.is_fields(of) => match &**i {
                Node::Lit(Val::Str(k)) => format!("{k} has no value"),
                _ => why.into(),
            },
            _ => why.into(),
        }
    }

    fn macro_(&mut self, m: &str, items: Vec<Val>, var: &str, exprs: &[Node]) -> Result<Val, String> {
        let mut out = Vec::new();
        let (mut count, mut failed) = (0usize, None);
        for item in items {
            self.locals.push((var.to_string(), item.clone()));
            let r = self.eval(&exprs[0]);
            let r = match (m, exprs.len(), r) {
                // map(x, p, e): e of the items p holds of.
                ("map", 2, Ok(Val::Bool(true))) => self.eval(&exprs[1]).map(Some),
                ("map", 2, Ok(Val::Bool(false))) => Ok(None),
                ("map", 1, Ok(v)) => Ok(Some(v)),
                ("filter", _, Ok(Val::Bool(true))) => Ok(Some(item)),
                ("filter", _, Ok(Val::Bool(false))) => Ok(None),
                ("all" | "exists" | "exists_one", _, Ok(Val::Bool(b))) => {
                    count += b as usize;
                    // (As && and ||: the item that decides wins over
                    // another's error.)
                    if (m == "all" && !b) || (m == "exists" && b) {
                        self.locals.pop();
                        return Ok(Val::Bool(b));
                    }
                    Ok(None)
                }
                (_, _, Ok(_)) => Err(format!("{m}'s test of an item is true or false")),
                (_, _, Err(e)) => Err(e),
            };
            self.locals.pop();
            match r {
                Ok(Some(v)) => out.push(v),
                Ok(None) => {}
                Err(e) if matches!(m, "all" | "exists") => failed = failed.or(Some(e)),
                Err(e) => return Err(e),
            }
        }
        if let Some(e) = failed {
            return Err(e);
        }
        match m {
            "all" => Ok(Val::Bool(true)),
            "exists" => Ok(Val::Bool(false)),
            "exists_one" => Ok(Val::Bool(count == 1)),
            _ => sized_list(out),
        }
    }
}

fn binary(op: &str, a: &Val, b: &Val) -> Result<Val, String> {
    let int = |r: Option<i64>| r.map(Val::Int).ok_or_else(too_big);
    let double = |d: f64| match d.is_finite() {
        true => Ok(Val::Double(d)),
        false => Err("the result is not a number".to_string()),
    };
    match (op, a, b) {
        ("==", _, _) => Ok(Val::Bool(equal(a, b))),
        ("!=", _, _) => Ok(Val::Bool(!equal(a, b))),
        ("<", _, _) => order(op, a, b).map(|o| Val::Bool(o == Ordering::Less)),
        ("<=", _, _) => order(op, a, b).map(|o| Val::Bool(o != Ordering::Greater)),
        (">", _, _) => order(op, a, b).map(|o| Val::Bool(o == Ordering::Greater)),
        (">=", _, _) => order(op, a, b).map(|o| Val::Bool(o != Ordering::Less)),
        ("in", _, Val::List(l)) => Ok(Val::Bool(l.iter().any(|x| equal(a, x)))),
        ("in", Val::Str(k), Val::Map(m)) => Ok(Val::Bool(m.contains_key(k))),
        ("in", _, _) => Err(format!("in takes a list (or a text and a map) after it, not {}", kind(b))),
        ("+", Val::Str(x), Val::Str(y)) => sized_text(format!("{x}{y}")),
        ("+", Val::List(x), Val::List(y)) => sized_list(x.iter().chain(y).cloned().collect()),
        ("+", Val::Time(t), Val::Dur(d)) | ("+", Val::Dur(d), Val::Time(t)) => t.checked_add(*d).map(Val::Time).ok_or_else(too_big),
        ("+", Val::Dur(x), Val::Dur(y)) => x.checked_add(*y).map(Val::Dur).ok_or_else(too_big),
        ("-", Val::Time(x), Val::Time(y)) => x.checked_sub(*y).map(Val::Dur).ok_or_else(too_big),
        ("-", Val::Time(t), Val::Dur(d)) => t.checked_sub(*d).map(Val::Time).ok_or_else(too_big),
        ("-", Val::Dur(x), Val::Dur(y)) => x.checked_sub(*y).map(Val::Dur).ok_or_else(too_big),
        (_, Val::Int(x), Val::Int(y)) => match op {
            "+" => int(x.checked_add(*y)),
            "-" => int(x.checked_sub(*y)),
            "*" => int(x.checked_mul(*y)),
            _ if *y == 0 => Err("a division by zero".into()),
            // (A quotient that is whole is a whole number; one that is
            // not is the decimal: numbers are JSON's.)
            "/" if x % y == 0 => int(x.checked_div(*y)),
            "/" => double(*x as f64 / *y as f64),
            _ => int(x.checked_rem(*y)),
        },
        (_, Val::Int(_) | Val::Double(_), Val::Int(_) | Val::Double(_)) => {
            let (x, y) = (as_f64(a).unwrap_or(0.0), as_f64(b).unwrap_or(0.0));
            match op {
                "+" => double(x + y),
                "-" => double(x - y),
                "*" => double(x * y),
                _ if y == 0.0 => Err("a division by zero".into()),
                "/" => double(x / y),
                _ => double(x - y * trunc(x / y)),
            }
        }
        ("+", _, _) => Err(format!("+ takes two numbers, two texts or two lists, not {} and {}", kind(a), kind(b))),
        _ => Err(format!("{op} takes two numbers, not {} and {}", kind(a), kind(b))),
    }
}

fn takes(f: &str, what: &str, v: &[Val]) -> String {
    let got = match v {
        [] => "nothing given".to_string(),
        v => v.iter().map(kind).collect::<Vec<_>>().join(" and "),
    };
    format!("{f} takes {what}, not {got}")
}

fn call(f: &str, v: &[Val]) -> Result<Val, String> {
    let num = |d: f64| match whole(d) {
        Some(i) => Val::Int(i),
        None => Val::Double(d),
    };
    match (f, v) {
        ("size", [x]) => method("size", x, &[]),
        ("dyn", [x]) => Ok(x.clone()),
        ("int", [Val::Int(i)]) => Ok(Val::Int(*i)),
        ("int", [Val::Double(d)]) if d.is_finite() && (-9.2e18..9.2e18).contains(d) => Ok(Val::Int(*d as i64)),
        ("int", [Val::Double(_)]) => Err(too_big()),
        ("int", [Val::Str(s)]) => s.trim().parse().map(Val::Int).map_err(|_| format!("int: {s:?} is no whole number")),
        ("int", [Val::Time(t)]) => Ok(Val::Int(t.div_euclid(1000))),
        ("int", [Val::Bool(b)]) => Ok(Val::Int(*b as i64)),
        ("double", [Val::Int(_) | Val::Double(_)]) => Ok(v[0].clone()),
        ("double", [Val::Str(s)]) => match s.trim().parse::<f64>() {
            Ok(d) if d.is_finite() => Ok(Val::Double(d)),
            _ => Err(format!("double: {s:?} is no number")),
        },
        ("string", [Val::Str(_)]) => Ok(v[0].clone()),
        ("string", [Val::Int(i)]) => Ok(Val::Str(format!("{i}"))),
        ("string", [Val::Double(d)]) => Ok(Val::Str(format!("{d}"))),
        ("string", [Val::Bool(b)]) => Ok(Val::Str(format!("{b}"))),
        ("string", [x @ (Val::Time(_) | Val::Dur(_))]) => match to_json(x)? {
            Value::String(s) => Ok(Val::Str(s)),
            _ => Err("string: no text".into()),
        },
        ("bool", [Val::Bool(_)]) => Ok(v[0].clone()),
        ("bool", [Val::Str(s)]) => match s.as_str() {
            "true" | "True" | "TRUE" | "t" | "1" => Ok(Val::Bool(true)),
            "false" | "False" | "FALSE" | "f" | "0" => Ok(Val::Bool(false)),
            _ => Err(format!("bool: {s:?} is neither true nor false")),
        },
        ("timestamp", [Val::Time(_)]) => Ok(v[0].clone()),
        ("timestamp", [Val::Str(s)]) => crate::fields::parse_date_time(s)
            .or_else(|| crate::fields::parse_date(s).map(|d| d * 86_400_000))
            .map(Val::Time)
            .ok_or_else(|| format!("timestamp: {s:?} is no date and time (2026-12-25T14:30:00Z, or a date)")),
        ("timestamp", [Val::Int(s)]) => s.checked_mul(1000).map(Val::Time).ok_or_else(too_big),
        ("duration", [Val::Dur(_)]) => Ok(v[0].clone()),
        ("duration", [Val::Str(s)]) => parse_dur(s).map(Val::Dur).ok_or_else(|| format!("duration: {s:?} is no duration (1h30m, 90s, 250ms)")),
        ("math.round" | "math.floor" | "math.ceil" | "math.trunc" | "math.abs", [Val::Int(i)]) => match f {
            "math.abs" => i.checked_abs().map(Val::Int).ok_or_else(too_big),
            _ => Ok(Val::Int(*i)),
        },
        ("math.round" | "math.floor" | "math.ceil" | "math.trunc" | "math.abs", [Val::Double(d)]) => {
            let t = trunc(*d);
            Ok(num(match f {
                "math.trunc" => t,
                "math.floor" if t > *d => t - 1.0,
                "math.ceil" if t < *d => t + 1.0,
                "math.floor" | "math.ceil" => t,
                "math.abs" if *d < 0.0 => -d,
                "math.abs" => *d,
                // Halves away from zero.
                _ if d - t >= 0.5 => t + 1.0,
                _ if d - t <= -0.5 => t - 1.0,
                _ => t,
            }))
        }
        ("math.greatest" | "math.least", items) => {
            let items = match items {
                [Val::List(l)] => l.as_slice(),
                items => items,
            };
            let mut best: Option<&Val> = None;
            for x in items {
                if as_f64(x).is_none() {
                    return Err(takes(f, "numbers, or a list of them", items));
                }
                let better = match best {
                    None => true,
                    Some(b) => order(f, x, b)? == if f == "math.greatest" { Ordering::Greater } else { Ordering::Less },
                };
                if better {
                    best = Some(x);
                }
            }
            best.cloned().ok_or_else(|| takes(f, "numbers, or a list of them", items))
        }
        ("size", _) | ("dyn", _) => Err(takes(f, "one value", v)),
        ("int", _) => Err(takes(f, "a number, a text or a time", v)),
        ("double", _) => Err(takes(f, "a number or a text", v)),
        ("string", _) => Err(takes(f, "a text, a number, true or false, a time or a duration", v)),
        ("bool", _) => Err(takes(f, "true or false, or a text that says so", v)),
        ("timestamp", _) => Err(takes(f, "a text (2026-12-25T14:30:00Z, or a date) or seconds from 1970", v)),
        ("duration", _) => Err(takes(f, "a text (1h30m, 90s)", v)),
        _ => Err(takes(f, "a number", v)),
    }
}

/// The character positions of a text as byte positions (and its end).
fn chars(s: &str) -> Vec<usize> {
    s.char_indices().map(|(i, _)| i).chain([s.len()]).collect()
}

fn method(f: &str, of: &Val, args: &[Val]) -> Result<Val, String> {
    let int = |n: usize| Val::Int(n as i64);
    match (f, of, args) {
        ("size", Val::Str(s), []) => Ok(int(s.chars().count())),
        ("size", Val::List(l), []) => Ok(int(l.len())),
        ("size", Val::Map(m), []) => Ok(int(m.len())),
        ("size", _, []) => Err(format!("size is of a text, a list or a map, not {}", kind(of))),
        ("contains", Val::Str(s), [Val::Str(x)]) => Ok(Val::Bool(s.contains(x.as_str()))),
        ("startsWith", Val::Str(s), [Val::Str(x)]) => Ok(Val::Bool(s.starts_with(x.as_str()))),
        ("endsWith", Val::Str(s), [Val::Str(x)]) => Ok(Val::Bool(s.ends_with(x.as_str()))),
        ("lowerAscii", Val::Str(s), []) => Ok(Val::Str(s.to_ascii_lowercase())),
        ("upperAscii", Val::Str(s), []) => Ok(Val::Str(s.to_ascii_uppercase())),
        ("trim", Val::Str(s), []) => Ok(Val::Str(s.trim().to_string())),
        ("replace", Val::Str(s), [Val::Str(x), Val::Str(y)]) => {
            // (Each replacement is at most y's bytes for one of x's.)
            if s.len().saturating_mul(y.len().max(1)) / x.len().max(1) > MAX_BYTES * 4 {
                return sized_text(s.replacen(x.as_str(), y, MAX_BYTES));
            }
            sized_text(s.replace(x.as_str(), y))
        }
        ("split", Val::Str(s), [Val::Str(x)]) => sized_list(match x.is_empty() {
            true => s.chars().map(|c| Val::Str(c.to_string())).collect(),
            false => s.split(x.as_str()).map(|p| Val::Str(p.to_string())).collect(),
        }),
        ("join", Val::List(l), [] | [Val::Str(_)]) => {
            let sep = match args {
                [Val::Str(x)] => x.as_str(),
                _ => "",
            };
            let mut out = String::new();
            for (i, x) in l.iter().enumerate() {
                let Val::Str(x) = x else { return Err(format!("join is of a list of texts, and one item is {}", kind(x))) };
                if i > 0 {
                    out.push_str(sep);
                }
                out.push_str(x);
                if out.len() > MAX_BYTES {
                    break;
                }
            }
            sized_text(out)
        }
        ("substring", Val::Str(s), [a] | [a, _]) if as_int(a).is_some() && args.get(1).is_none_or(|b| as_int(b).is_some()) => {
            let at = chars(s);
            let end = at.len() - 1;
            let from = as_int(a).unwrap_or(0);
            let to = args.get(1).and_then(as_int).unwrap_or(end as i64);
            match (usize::try_from(from), usize::try_from(to)) {
                (Ok(from), Ok(to)) if from <= to && to <= end => Ok(Val::Str(s[at[from]..at[to]].to_string())),
                _ => Err(format!("substring: {from} to {to} is not within the text's {end} characters")),
            }
        }
        ("indexOf", Val::Str(s), [Val::Str(x)]) => Ok(Val::Int(match s.find(x.as_str()) {
            Some(b) => s[..b].chars().count() as i64,
            None => -1,
        })),
        ("charAt", Val::Str(s), [i]) if as_int(i).is_some() => {
            let n = as_int(i).unwrap_or(-1);
            let len = s.chars().count();
            match usize::try_from(n) {
                Ok(n) if n < len => Ok(Val::Str(s.chars().nth(n).map(String::from).unwrap_or_default())),
                Ok(n) if n == len => Ok(Val::Str(String::new())),
                _ => Err(format!("charAt: the text has no character {n} (it has {len}, from 0)")),
            }
        }
        ("getFullYear" | "getMonth" | "getDate" | "getDayOfMonth" | "getDayOfWeek" | "getDayOfYear" | "getHours" | "getMinutes" | "getSeconds" | "getMilliseconds", Val::Time(ms), []) => {
            let (days, rem) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
            let (y, m, d) = civil(days);
            Ok(Val::Int(match f {
                "getFullYear" => y,
                "getMonth" => m - 1,
                "getDate" => d,
                "getDayOfMonth" => d - 1,
                "getDayOfWeek" => (days + 4).rem_euclid(7),
                "getDayOfYear" => days - crate::fields::days_from_civil(y, 1, 1),
                "getHours" => rem / 3_600_000,
                "getMinutes" => rem / 60_000 % 60,
                "getSeconds" => rem / 1000 % 60,
                _ => rem % 1000,
            }))
        }
        ("getHours", Val::Dur(ms), []) => Ok(Val::Int(ms / 3_600_000)),
        ("getMinutes", Val::Dur(ms), []) => Ok(Val::Int(ms / 60_000)),
        ("getSeconds", Val::Dur(ms), []) => Ok(Val::Int(ms / 1000)),
        ("getFullYear" | "getMonth" | "getDate" | "getDayOfMonth" | "getDayOfWeek" | "getDayOfYear" | "getHours" | "getMinutes" | "getSeconds" | "getMilliseconds", Val::Time(_), [_]) => {
            Err(format!("{f}: time zones are left out of formulas, and the time is taken in UTC ({f}())"))
        }
        ("getFullYear" | "getMonth" | "getDate" | "getDayOfMonth" | "getDayOfWeek" | "getDayOfYear" | "getMilliseconds", _, _) => Err(format!("{f} is of a time (timestamp(...)), not {}", kind(of))),
        ("getHours" | "getMinutes" | "getSeconds", _, _) => Err(format!("{f} is of a time or a duration, not {}", kind(of))),
        ("join", _, _) => Err(format!("join is of a list of texts, with the text to put between them, not {}", kind(of))),
        ("all" | "exists" | "exists_one", _, _) => Err(format!("{f} takes a name for each item and a test of it: list.{f}(x, x > 0)")),
        ("substring" | "charAt", Val::Str(_), _) => Err(format!("{f} takes whole numbers: where in the text, from 0")),
        (_, Val::Str(_), _) => Err(takes(f, "text", args)),
        _ => Err(format!("{f} is of a text, not {}", kind(of))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(text: &str, fields: Value) -> Result<Option<Value>, String> {
        Formula::parse(text)?.eval(fields.as_object().unwrap())
    }

    fn is(text: &str, want: Value) {
        assert_eq!(ev(text, json!({})), Ok(Some(want)), "{text}");
    }

    fn says(text: &str, fields: Value, what: &str) {
        match ev(text, fields) {
            Err(e) if e.contains(what) => {}
            r => panic!("{text}: {r:?}, not an error saying {what:?}"),
        }
    }

    #[test]
    fn literals_and_operators() {
        is("1 + 2 * 3", json!(7));
        is("(1 + 2) * 3", json!(9));
        is("10 - 4 - 3", json!(3));
        is("2 * 3 % 4", json!(2));
        is("-7 % 3", json!(-1));
        is("0x2A", json!(42));
        is("1.5e2", json!(150));
        is(".5 + .25", json!(0.75));
        is("-9223372036854775808", json!(i64::MIN));
        is("- -3", json!(3));
        is("!!true", json!(true));
        is(r#""a" + 'b' + """c"d""" + r"\n" + "\u00e9\x41\n""#, json!("abc\"d\\n\u{e9}A\n"));
        is("[1, 2,] + [3]", json!([1, 2, 3]));
        is(r#"{"a": 1, "b": [true, null]}"#, json!({"a": 1, "b": [true, null]}));
        is("1 < 2 && 2 <= 2 && 3 > 2 && 2 >= 2 && 1 != 2 && 1 == 1", json!(true));
        is(r#""a" < "b" && false < true"#, json!(true));
        is("true ? 1 : 2", json!(1));
        is("false ? 1 : true ? 2 : 3", json!(2));
        is("2 in [1, 2] && !(3 in [1, 2]) && 'a' in {'a': 1}", json!(true));
        is("[1, 2, 3][1] + {'a': 5}['a'] + {'a': {'b': 7}}.a.b", json!(14));
        is("1 == 1.0 && [1, 2] == [1.0, 2] && {'a': 1} == {'a': 1} && 1 != '1' && null == null", json!(true));
        is("1 // a comment\n + 1", json!(2));
        assert_eq!(ev("null", json!({})), Ok(None));
    }

    #[test]
    fn numbers_are_jsons() {
        // Where it differs from CEL, which keeps the two kinds apart.
        is("1 + 1.5", json!(2.5));
        is("7 / 2", json!(3.5));
        is("6 / 2", json!(3));
        is("2.5 * 2", json!(5));
        is("1 < 1.5 && 2 > 1.5", json!(true));
        is("5.5 % 2", json!(1.5));
        is("[10, 20][1.0]", json!(20));
        is("0.1 + 0.2", json!(0.1 + 0.2));
        says("9223372036854775807 + 1", json!({}), "too big for a whole number");
        says("9223372036854775808", json!({}), "the number is too big");
        says("1 / 0", json!({}), "a division by zero");
        says("1.5 / 0", json!({}), "a division by zero");
        says("5 % 0", json!({}), "a division by zero");
        says("1e308 * 10", json!({}), "not a number");
    }

    #[test]
    fn fields_and_nothing() {
        let f = json!({"Price": 9.5, "Qty": 3, "Name": "Ada", "Unit price": 2, "Tags": ["a", "b"], "Addr": {"city": "Paris"}, "Empty": null});
        let v = |t: &str| ev(t, f.clone());
        assert_eq!(v("Price * Qty"), Ok(Some(json!(28.5))));
        assert_eq!(v(r#"fields["Unit price"] * Qty + fields.Qty"#), Ok(Some(json!(9))));
        assert_eq!(v("Name + ' has ' + string(size(Tags))"), Ok(Some(json!("Ada has 2"))));
        assert_eq!(v("Addr.city"), Ok(Some(json!("Paris"))));
        assert_eq!(v("has(Addr.city) && !has(Addr.street) && 'city' in Addr"), Ok(Some(json!(true))));
        // A field with no value is null: to name, not to work with.
        assert_eq!(v("Missing"), Ok(None));
        assert_eq!(v("Missing == null && Empty == null && fields.Missing == null && fields['Missing'] == null"), Ok(Some(json!(true))));
        assert_eq!(v("has(Qty) && has(fields.Qty) && !has(Missing) && !has(fields.Missing) && !has(Empty)"), Ok(Some(json!(true))));
        assert_eq!(v("has(Missing) ? Missing * 2 : 0"), Ok(Some(json!(0))));
        // (A macro's name for an item is the item within it, and the
        // field again after.)
        assert_eq!(v("[1].map(Qty, Qty)[0] + Qty + [[5]].map(Qty, Qty.map(Qty, Qty + 1)[0])[0]"), Ok(Some(json!(10))));
        assert_eq!(v("size(fields) == 7 && 'Qty' in fields && fields[Name == 'Ada' ? 'Qty' : 'Price'] == 3"), Ok(Some(json!(true))));
        says("Price * Missing", f.clone(), "Missing has no value");
        says("Empty + 1", f.clone(), "Empty has no value");
        says("fields.Missing - 1", f.clone(), "Missing has no value");
        says("fields['Missing'] < 1", f.clone(), "Missing has no value");
        says("-Missing", f.clone(), "Missing has no value");
        says("Missing.size()", f.clone(), "Missing has no value");
        says("size(Missing)", f.clone(), "Missing has no value");
        says("Missing ? 1 : 2", f.clone(), "Missing has no value");
        says("Missing && true", f.clone(), "Missing has no value");
        says("Name * 2", f.clone(), "* takes two numbers, not text and a number");
        says("Name + 2", f.clone(), "+ takes two numbers, two texts or two lists, not text and a number");
        says("Name < 2", f.clone(), "< compares two numbers, two texts, two times or two durations, not text and a number");
        says("Addr.street", f.clone(), "the map has no street");
        says("Tags[2]", f.clone(), "the list has no item 2 (it has 2, from 0)");
        says("Tags[-1]", f.clone(), "the list has no item -1");
        says("Name.city", f.clone(), ".city is of a map");
        says("!Qty", f.clone(), "! takes true or false");
        says("{Qty: 1}", f.clone(), "a map's keys are text");
        says("{'a': 1, 'a': 2}", f.clone(), "a is a map's key twice");
        // What it reads.
        let r = Formula::parse("Price * Qty + fields.Tax + fields['Unit price'] + [1].map(Qty, Qty)[0] + [1].map(x, x + Fee)[0]").unwrap().reads();
        assert_eq!((r.bare, r.keyed, r.any), (vec!["Fee".to_string(), "Price".into(), "Qty".into()], vec!["Tax".to_string(), "Unit price".into()], false));
        assert!(Formula::parse("fields[Which]").unwrap().reads().any && Formula::parse("size(fields)").unwrap().reads().any);
        assert!(!Formula::parse("[1].all(fields, fields > 0)").unwrap().reads().any && !Formula::parse("has(fields.A)").unwrap().reads().any);
    }

    #[test]
    fn errors_passed_over_by_the_side_that_decides() {
        is("true || 1 / 0 > 0", json!(true));
        is("1 / 0 > 0 || true", json!(true));
        is("false && 1 / 0 > 0", json!(false));
        is("1 / 0 > 0 && false", json!(false));
        says("1 / 0 > 0 || false", json!({}), "a division by zero");
        says("true && 1 / 0 > 0", json!({}), "a division by zero");
        // (A side that is no true or false is an error like another.)
        is("1 || true", json!(true));
        says("1 || false", json!({}), "|| takes true or false");
        says("false || 1", json!({}), "|| takes true or false");
        is("[1, 0].exists(x, 1 / x > 0)", json!(true));
        is("[0, -1].all(x, 1 / x > 0)", json!(false));
        says("[0, 1].all(x, 1 / x > 0)", json!({}), "a division by zero");
    }

    #[test]
    fn functions_and_macros() {
        is("size('héllo') + 'héllo'.size() + size([1, 2]) + size({'a': 1})", json!(13));
        is("'hello'.contains('ell') && 'hello'.startsWith('he') && 'hello'.endsWith('lo') && !'hello'.contains('x')", json!(true));
        is("' Hi There '.trim().lowerAscii() + '|' + 'abc'.upperAscii()", json!("hi there|ABC"));
        is("'a-b-c'.replace('-', '+') + 'a,b'.split(',').join('') + ['x', 'y'].join(', ')", json!("a+b+cabx, y"));
        is("'héllo'.substring(1, 3) + 'héllo'.substring(3) + 'héllo'.charAt(1) + string('héllo'.indexOf('l')) + string('abc'.indexOf('z'))", json!("élloé2-1"));
        is("'ab'.split('')", json!(["a", "b"]));
        is("int('42') + int(3.9) + int(-3.9) + int(true)", json!(43));
        is("double('2.5') + double(1)", json!(3.5));
        is("string(1) + string(2.5) + string(3.0) + string(true) + string('x')", json!("12.53truex"));
        is("bool('true') && !bool('false')", json!(true));
        is("dyn(1) + 1", json!(2));
        is("[math.round(2.5), math.round(-2.5), math.round(2.4), math.round(0.49999999999999994), math.floor(-1.5), math.ceil(1.2), math.ceil(-1.2), math.trunc(-1.7), math.abs(-3), math.abs(-2.5), math.round(7)]", json!([3, -3, 2, 0, -2, 2, -1, -1, 3, 2.5, 7]));
        is("math.round(1234.5678 * 100) / 100", json!(1234.57));
        is("[math.greatest(1, 2.5, 2), math.least(3, 1, 2), math.greatest([4, 9, 1]), math.least([4])]", json!([2.5, 1, 9, 4]));
        is("[1, 2, 3].all(x, x > 0) && [1, 2, 3].exists(x, x == 2) && [1, 2, 3].exists_one(x, x > 2) && ![1, 2, 3].exists_one(x, x > 1)", json!(true));
        is("[1, 2, 3].map(x, x * 2) + [1, 2, 3].map(x, x > 1, x * 10) + [1, 2, 3].filter(x, x % 2 == 1)", json!([2, 4, 6, 20, 30, 1, 3]));
        is("{'a': 1, 'b': 2}.map(k, k + '!') + [[1, 2], [3]].map(l, l.map(x, x + 1).size())", json!(["a!", "b!", 2, 1]));
        is("[1, 2].map(x, [10, 20].map(y, x * y))", json!([[10, 20], [20, 40]]));
        says("int('x')", json!({}), "int: \"x\" is no whole number");
        says("int([1])", json!({}), "int takes a number, a text or a time, not a list");
        says("double('x')", json!({}), "double: \"x\" is no number");
        says("size(1)", json!({}), "size is of a text, a list or a map, not a number");
        says("'a'.contains(1)", json!({}), "contains takes text, not a number");
        says("1.contains('a')", json!({}), "contains is of a text, not a number");
        says("[1].join(',')", json!({}), "join is of a list of texts, and one item is a number");
        says("'abc'.substring(2, 1)", json!({}), "substring: 2 to 1 is not within the text's 3 characters");
        says("'abc'.charAt(4)", json!({}), "charAt: the text has no character 4");
        says("math.round('a')", json!({}), "math.round takes a number, not text");
        says("math.greatest()", json!({}), "math.greatest takes numbers, or a list of them");
        says("1.all(x, x)", json!({}), "all is of a list");
        says("[1].all(x, x)", json!({}), "all's test of an item is true or false");
        says("[1].filter(x, x)", json!({}), "filter's test of an item is true or false");
    }

    #[test]
    fn times_and_durations() {
        is("timestamp('2026-12-25T14:30:15.250+01:00')", json!("2026-12-25T13:30:15.250Z"));
        is("timestamp('2026-12-25')", json!("2026-12-25T00:00:00.000Z"));
        is("timestamp(86400)", json!("1970-01-02T00:00:00.000Z"));
        is("int(timestamp('1970-01-02T00:00:00Z'))", json!(86400));
        let t = "timestamp('2024-02-29T13:05:09.007Z')";
        is(&format!("[{t}.getFullYear(), {t}.getMonth(), {t}.getDate(), {t}.getDayOfMonth(), {t}.getDayOfWeek(), {t}.getDayOfYear(), {t}.getHours(), {t}.getMinutes(), {t}.getSeconds(), {t}.getMilliseconds()]"), json!([2024, 1, 29, 28, 4, 59, 13, 5, 9, 7]));
        is("timestamp('1969-12-31T23:59:59Z').getDayOfWeek()", json!(3));
        is("duration('1h30m')", json!("5400s"));
        is("duration('1.5s') + duration('250ms')", json!("1.75s"));
        is("-duration('90s')", json!("-90s"));
        is("[duration('90m').getHours(), duration('90m').getMinutes(), duration('90m').getSeconds()]", json!([1, 90, 5400]));
        is("timestamp('2026-12-25') - timestamp('2026-12-01')", json!("2073600s"));
        is("(timestamp('2026-12-25') - timestamp('2026-12-01')).getHours() / 24", json!(24));
        is("timestamp('2026-12-25') + duration('36h')", json!("2026-12-26T12:00:00.000Z"));
        is("duration('1h') + timestamp('2026-12-25') - duration('2h')", json!("2026-12-24T23:00:00.000Z"));
        is("timestamp('2026-12-25') < timestamp('2026-12-26') && duration('1h') > duration('59m') && timestamp('2026-12-25') == timestamp('2026-12-25T00:00:00Z')", json!(true));
        is("string(timestamp('2026-12-25')) + ' ' + string(duration('2m'))", json!("2026-12-25T00:00:00.000Z 120s"));
        says("timestamp('yesterday')", json!({}), "timestamp: \"yesterday\" is no date and time");
        says("duration('soon')", json!({}), "duration: \"soon\" is no duration");
        says("timestamp('2026-12-25').getHours('Europe/London')", json!({}), "time zones are left out of formulas");
        says("'x'.getFullYear()", json!({}), "getFullYear is of a time (timestamp(...)), not text");
        says("timestamp('9999-12-31') + duration('48h')", json!({}), "the time is outside the years 1 to 9999");
        says("timestamp('2026-12-25') + 1", json!({}), "+ takes two numbers, two texts or two lists, not a time and a number");
        says("timestamp(Due).getFullYear()", json!({}), "Due has no value");
    }

    #[test]
    fn what_is_no_formula() {
        let no = |text: &str, what: &str| match Formula::parse(text) {
            Err(e) if e.contains(what) => {}
            r => panic!("{text}: {r:?}, not an error saying {what:?}"),
        };
        no("", "the formula ends where a value is expected (at character 1)");
        no("1 +", "the formula ends where a value is expected (at character 4)");
        no("1 2", "the formula goes on where it should end (at character 3)");
        no("(1", ") is expected here (at character 3)");
        no("[1, 2", ", is expected here");
        no("a ? b", ": is expected here");
        no("a ? b : c ? d", ": is expected here");
        no("1 ? 2 : 3 ? 4 : 5 ?", "");
        no("* 2", "* is not expected here (at character 1)");
        no("a # b", "# is not part of a formula (at character 3)");
        no("a = b", "= is not part of a formula");
        no("'abc", "a text is not ended (at character 1)");
        no("'a\\qb'", "\\q is no escape in a text");
        no("'\\u12'", "\\u is followed by 4 hexadecimal digits");
        no("1u", "unsigned numbers (1u) are left out of formulas");
        no("b'abc'", "bytes (b\"...\") are left out of formulas");
        no("0x", "0x is followed by hexadecimal digits");
        no("99999999999999999999", "the number is too big");
        no("1e999", "the number is too big");
        no("Name.matches('a.*')", "matches is left out of formulas: there are no regular expressions here");
        no("matches(Name, 'a')", "matches is left out of formulas");
        no("type(Name)", "type is left out of formulas");
        no("a.?b", "optional values (a.?b) are left out of formulas");
        no("a[?0]", "optional values (a[?i]) are left out of formulas");
        no("Point{x: 1}", "messages (Point{...}) are left out of formulas");
        no("round(1.5)", "there is no function round in formulas");
        no("math.sqrt(2)", "there is no function math.sqrt in formulas");
        no("Name.reverse()", "there is no function reverse in formulas");
        no("has(1)", "has takes a field: has(Qty), has(fields.Qty)");
        no("[1].map(1, 2)", "map takes a name for each item and what to work out of it");
        no("[1].all(x)", "all takes a name for each item");
        no("if + 1", "if is a word CEL keeps for itself: name the field fields[\"if\"]");
        no("1 in", "the formula ends where a value is expected");
        no("in [1]", "in stands between a value and a list");
        no("a.", "a name is expected after the dot");
        no(&"(".repeat(40), "a formula nests at most 32 deep");
        no(&"-".repeat(40), "a formula nests at most 32 deep");
        no(&format!("'{}'", "a".repeat(MAX_TEXT)), "a formula is at most 2048 bytes");
        assert!(Formula::parse(&format!("{}1{}", "(".repeat(30), ")".repeat(30))).is_ok());
    }

    #[test]
    fn an_evaluation_is_bounded() {
        let big = "[1,2,3,4,5,6,7,8,9,10]";
        says(&format!("{big}.map(a, {big}.map(b, {big}.map(c, {big}.map(d, {big}.map(e, a + b + c + d + e)))))"), json!({}), "the formula takes more than 20000 steps");
        let s = json!({"S": "ab".repeat(20_000)});
        says("S + S", s.clone(), "a text of a formula is at most 64 KiB");
        says("S.replace('a', S)", s.clone(), "a text of a formula is at most 64 KiB");
        says("S.replace('', 'xx')", s.clone(), "a text of a formula is at most 64 KiB");
        says("S.split('').size() > 0", s.clone(), "a list of a formula has at most 10000 items");
        says("[S, S].join(S)", s.clone(), "a text of a formula is at most 64 KiB");
        says("S.split('a')", s.clone(), "a list of a formula has at most 10000 items");
        let l = json!({"L": (0..6000).collect::<Vec<_>>()});
        says("L + L", l.clone(), "a list of a formula has at most 10000 items");
    }
}
