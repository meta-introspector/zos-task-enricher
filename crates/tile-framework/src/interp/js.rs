//! Minimal JavaScript-subset interpreter for inlining code in tiles.
//! Literals, variables, let/const/var, if, return, calls, member/index
//! access, arrow functions, arrays/objects, common operators and a few
//! string/array builtins. No DOM, no async, no modules.

use std::collections::HashMap;
use tile_core::json::Json;

#[derive(Clone, Debug, PartialEq)]
pub enum JVal {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<JVal>),
    Obj(HashMap<String, JVal>),
    Func { params: Vec<String>, body: Vec<Stmt>, env: JEnv },
    Builtin(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct JEnv {
    pub vars: HashMap<String, JVal>,
    pub parent: Option<Box<JEnv>>,
}

impl JEnv {
    pub fn new() -> Self { JEnv { vars: HashMap::new(), parent: None } }
    pub fn child(&self) -> Self {
        JEnv { vars: HashMap::new(), parent: Some(Box::new(self.clone())) }
    }
    pub fn get(&self, name: &str) -> Option<JVal> {
        if let Some(v) = self.vars.get(name) { return Some(v.clone()); }
        match &self.parent { Some(p) => p.get(name), None => None }
    }
    pub fn set(&mut self, name: String, value: JVal) {
        // update nearest existing binding, else current scope
        if self.vars.contains_key(&name) {
            self.vars.insert(name, value);
        } else if let Some(p) = &mut self.parent {
            if p.has(&name) { p.set(name, value); return; }
            self.vars.insert(name, value);
        } else {
            self.vars.insert(name, value);
        }
    }
    fn has(&self, name: &str) -> bool {
        self.vars.contains_key(name)
            || self.parent.as_ref().map(|p| p.has(name)).unwrap_or(false)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Lit(JVal),
    Var(String),
    Arr(Vec<Expr>),
    Obj(Vec<(String, Expr)>),
    Member(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    Unary(String, Box<Expr>),
    Binary(String, Box<Expr>, Box<Expr>),
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    Func { params: Vec<String>, body: Vec<Stmt> },
    Assign(Box<Expr>, Box<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    Expr(Expr),
    Let(String, Option<Expr>),
    Return(Option<Expr>),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    Block(Vec<Stmt>),
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    Punct(String),
}

fn tokenize(src: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() { i += 1; continue; }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            while i < chars.len() && chars[i] != '\n' { i += 1; }
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') { i += 1; }
            i += 2;
            continue;
        }
        if c == '"' || c == '\'' {
            let quote = c;
            i += 1;
            let mut out = String::new();
            let mut closed = false;
            while i < chars.len() {
                let ch = chars[i];
                if ch == '\\' && i + 1 < chars.len() {
                    match chars[i + 1] {
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        'r' => out.push('\r'),
                        other => out.push(other),
                    }
                    i += 2;
                } else if ch == quote {
                    closed = true;
                    i += 1;
                    break;
                } else {
                    out.push(ch);
                    i += 1;
                }
            }
            if !closed { return Err("unterminated string".into()); }
            toks.push(Tok::Str(out));
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit()) {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') { i += 1; }
            let text: String = chars[start..i].iter().collect();
            let n: f64 = text.parse().map_err(|_| format!("bad number {text}"))?;
            toks.push(Tok::Num(n));
            continue;
        }
        if c.is_alphabetic() || c == '_' || c == '$' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '$') { i += 1; }
            let text: String = chars[start..i].iter().collect();
            toks.push(Tok::Ident(text));
            continue;
        }
        // punctuation, longest match first
        let rest: String = chars[i..].iter().take(3).collect();
        let mut matched: Option<String> = None;
        for cand in ["===", "!==", "=>", "==", "!=", "<=", ">=", "&&", "||", "++", "--"] {
            if rest.starts_with(cand) { matched = Some(cand.to_string()); break; }
        }
        if let Some(m) = matched {
            i += m.len();
            toks.push(Tok::Punct(m));
            continue;
        }
        i += 1;
        toks.push(Tok::Punct(c.to_string()));
    }
    Ok(toks)
}

struct Parser { toks: Vec<Tok>, pos: usize }

impl Parser {
    fn peek(&self) -> Option<&Tok> { self.toks.get(self.pos) }
    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        if t.is_some() { self.pos += 1; }
        t
    }
    fn at_punct(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Punct(p)) if p == s)
    }
    fn at_ident(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Ident(p)) if p == s)
    }
    fn eat_punct(&mut self, s: &str) -> bool {
        if self.at_punct(s) { self.pos += 1; true } else { false }
    }
    fn expect_punct(&mut self, s: &str) -> Result<(), String> {
        if self.eat_punct(s) { Ok(()) } else { Err(format!("expected {s}, found {:?}", self.peek())) }
    }
    fn eat_semi(&mut self) { while self.eat_punct(";") {} }

    fn parse_program(&mut self) -> Result<Vec<Stmt>, String> {
        let mut stmts = Vec::new();
        while self.peek().is_some() {
            self.eat_semi();
            if self.peek().is_none() { break; }
            stmts.push(self.parse_stmt()?);
            self.eat_semi();
        }
        Ok(stmts)
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, String> {
        self.expect_punct("{")?;
        let mut stmts = Vec::new();
        while !self.at_punct("}") {
            if self.peek().is_none() { return Err("unclosed block".into()); }
            self.eat_semi();
            if self.at_punct("}") { break; }
            stmts.push(self.parse_stmt()?);
            self.eat_semi();
        }
        self.expect_punct("}")?;
        Ok(stmts)
    }

    fn parse_stmt_or_block(&mut self) -> Result<Vec<Stmt>, String> {
        if self.at_punct("{") {
            self.parse_block()
        } else {
            Ok(vec![self.parse_stmt()?])
        }
    }

    fn parse_stmt(&mut self) -> Result<Stmt, String> {
        if self.at_punct("{") {
            return Ok(Stmt::Block(self.parse_block()?));
        }
        if self.at_ident("return") {
            self.next();
            if self.at_punct(";") || self.at_punct("}") || self.peek().is_none() {
                return Ok(Stmt::Return(None));
            }
            let e = self.parse_expr()?;
            return Ok(Stmt::Return(Some(e)));
        }
        if self.at_ident("if") {
            self.next();
            self.expect_punct("(")?;
            let cond = self.parse_expr()?;
            self.expect_punct(")")?;
            let then = self.parse_stmt_or_block()?;
            let mut els = Vec::new();
            if self.at_ident("else") {
                self.next();
                els = self.parse_stmt_or_block()?;
            }
            return Ok(Stmt::If(cond, then, els));
        }
        if self.at_ident("let") || self.at_ident("const") || self.at_ident("var") {
            self.next();
            let name = match self.next() {
                Some(Tok::Ident(n)) => n,
                other => return Err(format!("expected name, found {other:?}")),
            };
            let init = if self.eat_punct("=") { Some(self.parse_expr()?) } else { None };
            return Ok(Stmt::Let(name, init));
        }
        Ok(Stmt::Expr(self.parse_expr()?))
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        let lhs = self.parse_cond()?;
        if self.eat_punct("=") {
            let rhs = self.parse_expr()?;
            return Ok(Expr::Assign(Box::new(lhs), Box::new(rhs)));
        }
        Ok(lhs)
    }

    fn parse_cond(&mut self) -> Result<Expr, String> {
        let e = self.parse_binary(0)?;
        if self.eat_punct("?") {
            let then = self.parse_expr()?;
            self.expect_punct(":")?;
            let els = self.parse_cond()?;
            return Ok(Expr::Cond(Box::new(e), Box::new(then), Box::new(els)));
        }
        Ok(e)
    }

    fn parse_binary(&mut self, level: usize) -> Result<Expr, String> {
        const LEVELS: &[&[&str]] = &[
            &["||"],
            &["&&"],
            &["==", "!=", "===", "!=="],
            &["<", ">", "<=", ">="],
            &["+", "-"],
            &["*", "/", "%"],
        ];
        if level >= LEVELS.len() {
            return self.parse_unary();
        }
        let mut lhs = self.parse_binary(level + 1)?;
        loop {
            let op = match self.peek() {
                Some(Tok::Punct(p)) if LEVELS[level].contains(&p.as_str()) => p.clone(),
                _ => break,
            };
            self.next();
            let rhs = self.parse_binary(level + 1)?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        if self.at_punct("!") || self.at_punct("-") || self.at_punct("+") {
            let op = match self.next() { Some(Tok::Punct(p)) => p, _ => unreachable!() };
            let e = self.parse_unary()?;
            return Ok(Expr::Unary(op, Box::new(e)));
        }
        if self.at_ident("typeof") {
            self.next();
            let e = self.parse_unary()?;
            return Ok(Expr::Unary("typeof".into(), Box::new(e)));
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let mut e = self.parse_primary()?;
        loop {
            if self.eat_punct(".") {
                match self.next() {
                    Some(Tok::Ident(n)) => e = Expr::Member(Box::new(e), n),
                    other => return Err(format!("expected member name, found {other:?}")),
                }
            } else if self.eat_punct("[") {
                let idx = self.parse_expr()?;
                self.expect_punct("]")?;
                e = Expr::Index(Box::new(e), Box::new(idx));
            } else if self.eat_punct("(") {
                let mut args = Vec::new();
                if !self.at_punct(")") {
                    loop {
                        args.push(self.parse_expr()?);
                        if !self.eat_punct(",") { break; }
                    }
                }
                self.expect_punct(")")?;
                e = Expr::Call(Box::new(e), args);
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn parse_params(&mut self) -> Result<Vec<String>, String> {
        self.expect_punct("(")?;
        let mut params = Vec::new();
        if !self.at_punct(")") {
            loop {
                match self.next() {
                    Some(Tok::Ident(n)) => params.push(n),
                    other => return Err(format!("expected param, found {other:?}")),
                }
                if !self.eat_punct(",") { break; }
            }
        }
        self.expect_punct(")")?;
        Ok(params)
    }

    fn parse_fn_body(&mut self) -> Result<Vec<Stmt>, String> {
        if self.at_punct("{") {
            self.parse_block()
        } else {
            Ok(vec![Stmt::Return(Some(self.parse_expr()?))])
        }
    }

    fn try_parse_arrow(&mut self) -> Option<Result<Expr, String>> {
        // single ident param: x => body
        let save = self.pos;
        if let Some(Tok::Ident(name)) = self.peek().cloned() {
            self.pos += 1;
            if self.eat_punct("=>") {
                let name2 = name;
                return Some((|| {
                    let body = self.parse_fn_body()?;
                    Ok(Expr::Func { params: vec![name2], body })
                })());
            }
            self.pos = save;
        }
        // (params) => body
        if self.at_punct("(") {
            let mut depth = 0i32;
            let mut i = self.pos;
            let mut close: Option<usize> = None;
            while i < self.toks.len() {
                match &self.toks[i] {
                    Tok::Punct(p) if p == "(" => depth += 1,
                    Tok::Punct(p) if p == ")" => {
                        depth -= 1;
                        if depth == 0 { close = Some(i); break; }
                    }
                    _ => {}
                }
                i += 1;
            }
            if let Some(ci) = close {
                if matches!(self.toks.get(ci + 1), Some(Tok::Punct(p)) if p == "=>") {
                    return Some((|| {
                        let params = self.parse_params()?;
                        self.expect_punct("=>")?;
                        let body = self.parse_fn_body()?;
                        Ok(Expr::Func { params, body })
                    })());
                }
            }
        }
        None
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        if let Some(r) = self.try_parse_arrow() { return r; }
        match self.next() {
            Some(Tok::Num(n)) => Ok(Expr::Lit(JVal::Num(n))),
            Some(Tok::Str(s)) => Ok(Expr::Lit(JVal::Str(s))),
            Some(Tok::Ident(name)) => {
                match name.as_str() {
                    "true" => Ok(Expr::Lit(JVal::Bool(true))),
                    "false" => Ok(Expr::Lit(JVal::Bool(false))),
                    "null" | "undefined" => Ok(Expr::Lit(JVal::Null)),
                    "function" => {
                        // optional name
                        if matches!(self.peek(), Some(Tok::Ident(_))) { self.next(); }
                        let params = self.parse_params()?;
                        let body = self.parse_block()?;
                        Ok(Expr::Func { params, body })
                    }
                    _ => Ok(Expr::Var(name)),
                }
            }
            Some(Tok::Punct(p)) if p == "(" => {
                let e = self.parse_expr()?;
                self.expect_punct(")")?;
                Ok(e)
            }
            Some(Tok::Punct(p)) if p == "[" => {
                let mut items = Vec::new();
                if !self.at_punct("]") {
                    loop {
                        items.push(self.parse_expr()?);
                        if !self.eat_punct(",") { break; }
                    }
                }
                self.expect_punct("]")?;
                Ok(Expr::Arr(items))
            }
            Some(Tok::Punct(p)) if p == "{" => {
                let mut pairs = Vec::new();
                if !self.at_punct("}") {
                    loop {
                        let key = match self.next() {
                            Some(Tok::Ident(n)) => n,
                            Some(Tok::Str(s)) => s,
                            other => return Err(format!("expected object key, found {other:?}")),
                        };
                        if self.eat_punct(":") {
                            let v = self.parse_expr()?;
                            pairs.push((key, v));
                        } else {
                            pairs.push((key.clone(), Expr::Var(key)));
                        }
                        if !self.eat_punct(",") { break; }
                    }
                }
                self.expect_punct("}")?;
                Ok(Expr::Obj(pairs))
            }
            other => Err(format!("unexpected token {other:?}")),
        }
    }
}

enum Flow { Normal(JVal), Return(JVal) }

fn truthy(v: &JVal) -> bool {
    match v {
        JVal::Null => false,
        JVal::Bool(b) => *b,
        JVal::Num(n) => *n != 0.0 && !n.is_nan(),
        JVal::Str(s) => !s.is_empty(),
        _ => true,
    }
}

fn to_num(v: &JVal) -> Result<f64, String> {
    match v {
        JVal::Num(n) => Ok(*n),
        JVal::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        JVal::Null => Ok(0.0),
        JVal::Str(s) => s.trim().parse().map_err(|_| format!("not a number: {s}")),
        _ => Err("not a number".into()),
    }
}

pub fn js_display(v: &JVal) -> String {
    match v {
        JVal::Null => "null".to_string(),
        JVal::Bool(b) => b.to_string(),
        JVal::Num(n) => {
            if n.fract() == 0.0 && n.is_finite() && n.abs() < 9.0e15 {
                format!("{}", *n as i64)
            } else {
                format!("{n}")
            }
        }
        JVal::Str(s) => s.clone(),
        JVal::Arr(items) => {
            let parts: Vec<String> = items.iter().map(js_display).collect();
            parts.join(",")
        }
        JVal::Obj(_) => "[object Object]".to_string(),
        JVal::Func { .. } => "function".to_string(),
        JVal::Builtin(name) => format!("[builtin {name}]"),
    }
}

fn js_eq(a: &JVal, b: &JVal) -> bool {
    match (a, b) {
        (JVal::Num(x), JVal::Num(y)) => x == y,
        (JVal::Str(x), JVal::Str(y)) => x == y,
        (JVal::Bool(x), JVal::Bool(y)) => x == y,
        (JVal::Null, JVal::Null) => true,
        (JVal::Num(x), JVal::Str(y)) | (JVal::Str(y), JVal::Num(x)) => {
            y.trim().parse::<f64>().map(|n| n == *x).unwrap_or(false)
        }
        (JVal::Arr(x), JVal::Arr(y)) => x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| js_eq(p, q)),
        _ => a == b,
    }
}

fn get_member(base: &JVal, key: &str) -> JVal {
    match base {
        JVal::Obj(m) => m.get(key).cloned().unwrap_or(JVal::Null),
        JVal::Arr(items) => {
            if key == "length" { JVal::Num(items.len() as f64) } else { JVal::Null }
        }
        JVal::Str(s) => {
            if key == "length" { JVal::Num(s.chars().count() as f64) } else { JVal::Null }
        }
        _ => JVal::Null,
    }
}

fn get_index(base: &JVal, idx: &JVal) -> JVal {
    match (base, idx) {
        (JVal::Obj(m), JVal::Str(k)) => m.get(k).cloned().unwrap_or(JVal::Null),
        (JVal::Arr(items), JVal::Num(n)) => {
            let i = *n as i64;
            if i >= 0 && (i as usize) < items.len() { items[i as usize].clone() } else { JVal::Null }
        }
        (JVal::Str(s), JVal::Num(n)) => {
            let i = *n as i64;
            if i >= 0 {
                s.chars().nth(i as usize)
                    .map(|c| JVal::Str(c.to_string()))
                    .unwrap_or(JVal::Null)
            } else { JVal::Null }
        }
        (_, JVal::Str(k)) => get_member(base, k),
        _ => JVal::Null,
    }
}

fn set_on(base: &mut JVal, key: &JVal, value: JVal) -> Result<(), String> {
    match (base, key) {
        (JVal::Obj(m), JVal::Str(k)) => { m.insert(k.clone(), value); Ok(()) }
        (JVal::Arr(items), JVal::Num(n)) => {
            let i = *n as usize;
            if (*n as i64) < 0 { return Err("negative index".into()); }
            while items.len() <= i { items.push(JVal::Null); }
            items[i] = value;
            Ok(())
        }
        _ => Err("assignment target is not an object/array".into()),
    }
}

fn assign(env: &mut JEnv, lhs: &Expr, value: JVal) -> Result<JVal, String> {
    match lhs {
        Expr::Var(name) => {
            env.set(name.clone(), value.clone());
            Ok(value)
        }
        Expr::Member(base, key) => {
            assign_prop(env, base, &JVal::Str(key.clone()), value)
        }
        Expr::Index(base, idx) => {
            let k = eval_expr(env, idx)?;
            assign_prop(env, base, &k, value)
        }
        _ => Err("invalid assignment target".into()),
    }
}

fn assign_prop(env: &mut JEnv, base: &Expr, key: &JVal, value: JVal) -> Result<JVal, String> {
    match base {
        Expr::Var(name) => {
            let mut cur = env.get(name).ok_or_else(|| format!("unbound symbol: {name}"))?;
            set_on(&mut cur, key, value.clone())?;
            env.set(name.clone(), cur);
            Ok(value)
        }
        _ => Err("assignment to non-variable base".into()),
    }
}

fn call_value(f: &JVal, args: Vec<JVal>) -> Result<JVal, String> {
    match f {
        JVal::Builtin(name) => apply_builtin(name, args),
        JVal::Func { params, body, env } => {
            if params.len() != args.len() {
                return Err(format!("arity: expected {} got {}", params.len(), args.len()));
            }
            let mut local = env.child();
            for (p, a) in params.iter().zip(args.iter()) {
                local.vars.insert(p.clone(), a.clone());
            }
            match exec_stmts(body, &mut local)? {
                Flow::Return(v) => Ok(v),
                Flow::Normal(v) => Ok(v),
            }
        }
        _ => Err("not callable".into()),
    }
}

fn eval_expr(env: &mut JEnv, expr: &Expr) -> Result<JVal, String> {
    match expr {
        Expr::Lit(v) => Ok(v.clone()),
        Expr::Var(name) => env.get(name).ok_or_else(|| format!("unbound symbol: {name}")),
        Expr::Arr(items) => {
            let mut out = Vec::new();
            for it in items { out.push(eval_expr(env, it)?); }
            Ok(JVal::Arr(out))
        }
        Expr::Obj(pairs) => {
            let mut m = HashMap::new();
            for (k, ve) in pairs {
                let v = eval_expr(env, ve)?;
                m.insert(k.clone(), v);
            }
            Ok(JVal::Obj(m))
        }
        Expr::Member(base, key) => {
            let b = eval_expr(env, base)?;
            Ok(get_member(&b, key))
        }
        Expr::Index(base, idx) => {
            let b = eval_expr(env, base)?;
            let k = eval_expr(env, idx)?;
            Ok(get_index(&b, &k))
        }
        Expr::Call(callee, args) => {
            let f = eval_expr(env, callee)?;
            let mut vals = Vec::new();
            for a in args { vals.push(eval_expr(env, a)?); }
            call_value(&f, vals)
        }
        Expr::Func { params, body } => Ok(JVal::Func {
            params: params.clone(),
            body: body.clone(),
            env: env.clone(),
        }),
        Expr::Assign(lhs, rhs) => {
            let v = eval_expr(env, rhs)?;
            assign(env, lhs, v)
        }
        Expr::Cond(cond, then_e, else_e) => {
            let c = eval_expr(env, cond)?;
            if truthy(&c) { eval_expr(env, then_e) } else { eval_expr(env, else_e) }
        }
        Expr::Unary(op, e) => {
            let v = eval_expr(env, e)?;
            match op.as_str() {
                "!" => Ok(JVal::Bool(!truthy(&v))),
                "-" => Ok(JVal::Num(-to_num(&v)?)),
                "+" => Ok(JVal::Num(to_num(&v)?)),
                "typeof" => Ok(JVal::Str(match v {
                    JVal::Null => "object",
                    JVal::Bool(_) => "boolean",
                    JVal::Num(_) => "number",
                    JVal::Str(_) => "string",
                    JVal::Arr(_) | JVal::Obj(_) => "object",
                    JVal::Func { .. } | JVal::Builtin(_) => "function",
                }.to_string())),
                _ => Err(format!("unknown unary {op}")),
            }
        }
        Expr::Binary(op, l, r) => {
            match op.as_str() {
                "&&" => {
                    let lv = eval_expr(env, l)?;
                    if !truthy(&lv) { return Ok(lv); }
                    return eval_expr(env, r);
                }
                "||" => {
                    let lv = eval_expr(env, l)?;
                    if truthy(&lv) { return Ok(lv); }
                    return eval_expr(env, r);
                }
                _ => {}
            }
            let lv = eval_expr(env, l)?;
            let rv = eval_expr(env, r)?;
            match op.as_str() {
                "+" => {
                    if matches!(lv, JVal::Str(_)) || matches!(rv, JVal::Str(_)) {
                        Ok(JVal::Str(format!("{}{}", js_display(&lv), js_display(&rv))))
                    } else {
                        Ok(JVal::Num(to_num(&lv)? + to_num(&rv)?))
                    }
                }
                "-" => Ok(JVal::Num(to_num(&lv)? - to_num(&rv)?)),
                "*" => Ok(JVal::Num(to_num(&lv)? * to_num(&rv)?)),
                "/" => Ok(JVal::Num(to_num(&lv)? / to_num(&rv)?)),
                "%" => Ok(JVal::Num(to_num(&lv)? % to_num(&rv)?)),
                "==" | "===" => Ok(JVal::Bool(js_eq(&lv, &rv))),
                "!=" | "!==" => Ok(JVal::Bool(!js_eq(&lv, &rv))),
                "<" | ">" | "<=" | ">=" => {
                    let ord = match (&lv, &rv) {
                        (JVal::Str(a), JVal::Str(b)) => a.partial_cmp(b),
                        _ => to_num(&lv)?.partial_cmp(&to_num(&rv)?),
                    };
                    let res = match ord {
                        Some(std::cmp::Ordering::Less) => op == "<" || op == "<=",
                        Some(std::cmp::Ordering::Greater) => op == ">" || op == ">=",
                        Some(std::cmp::Ordering::Equal) => op == "<=" || op == ">=",
                        None => false,
                    };
                    Ok(JVal::Bool(res))
                }
                _ => Err(format!("unknown operator {op}")),
            }
        }
    }
}

fn exec_stmts(stmts: &[Stmt], env: &mut JEnv) -> Result<Flow, String> {
    let mut last = JVal::Null;
    for stmt in stmts {
        match exec_stmt(stmt, env)? {
            Flow::Return(v) => return Ok(Flow::Return(v)),
            Flow::Normal(v) => last = v,
        }
    }
    Ok(Flow::Normal(last))
}

fn exec_stmt(stmt: &Stmt, env: &mut JEnv) -> Result<Flow, String> {
    match stmt {
        Stmt::Expr(e) => Ok(Flow::Normal(eval_expr(env, e)?)),
        Stmt::Let(name, init) => {
            let v = match init {
                Some(e) => eval_expr(env, e)?,
                None => JVal::Null,
            };
            env.vars.insert(name.clone(), v.clone());
            Ok(Flow::Normal(v))
        }
        Stmt::Return(e) => {
            let v = match e {
                Some(ex) => eval_expr(env, ex)?,
                None => JVal::Null,
            };
            Ok(Flow::Return(v))
        }
        Stmt::If(cond, then, els) => {
            let c = eval_expr(env, cond)?;
            let mut child = env.child();
            if truthy(&c) {
                exec_stmts(then, &mut child)
            } else {
                exec_stmts(els, &mut child)
            }
        }
        Stmt::Block(stmts) => {
            let mut child = env.child();
            exec_stmts(stmts, &mut child)
        }
    }
}

fn need_str(v: &JVal) -> Result<String, String> {
    match v {
        JVal::Str(s) => Ok(s.clone()),
        _ => Ok(js_display(v)),
    }
}

fn apply_builtin(name: &str, args: Vec<JVal>) -> Result<JVal, String> {
    match name {
        "len" | "length" => {
            let v = args.into_iter().next().ok_or("len needs 1 arg")?;
            let n = match &v {
                JVal::Str(s) => s.chars().count() as f64,
                JVal::Arr(a) => a.len() as f64,
                JVal::Obj(m) => m.len() as f64,
                _ => return Err("len of unsupported value".into()),
            };
            Ok(JVal::Num(n))
        }
        "str" | "String" => {
            let v = args.into_iter().next().unwrap_or(JVal::Null);
            Ok(JVal::Str(js_display(&v)))
        }
        "num" | "Number" => {
            let v = args.into_iter().next().ok_or("num needs 1 arg")?;
            Ok(JVal::Num(to_num(&v)?))
        }
        "upper" | "toUpperCase" => {
            let v = args.into_iter().next().ok_or("upper needs 1 arg")?;
            Ok(JVal::Str(need_str(&v)?.to_uppercase()))
        }
        "lower" | "toLowerCase" => {
            let v = args.into_iter().next().ok_or("lower needs 1 arg")?;
            Ok(JVal::Str(need_str(&v)?.to_lowercase()))
        }
        "trim" => {
            let v = args.into_iter().next().ok_or("trim needs 1 arg")?;
            Ok(JVal::Str(need_str(&v)?.trim().to_string()))
        }
        "contains" | "includes" => {
            if args.len() != 2 { return Err("contains needs 2 args".into()); }
            let hay = need_str(&args[0])?;
            let needle = need_str(&args[1])?;
            Ok(JVal::Bool(hay.contains(&needle)))
        }
        "join" => {
            if args.len() != 2 { return Err("join needs 2 args".into()); }
            let sep = need_str(&args[1])?;
            match &args[0] {
                JVal::Arr(items) => {
                    let parts: Vec<String> = items.iter().map(js_display).collect();
                    Ok(JVal::Str(parts.join(&sep)))
                }
                _ => Err("join needs array".into()),
            }
        }
        "split" => {
            if args.len() != 2 { return Err("split needs 2 args".into()); }
            let s = need_str(&args[0])?;
            let sep = need_str(&args[1])?;
            if sep.is_empty() {
                let items = s.chars().map(|c| JVal::Str(c.to_string())).collect();
                Ok(JVal::Arr(items))
            } else {
                let items: Vec<JVal> = s.split(&sep).map(|p| JVal::Str(p.to_string())).collect();
                Ok(JVal::Arr(items))
            }
        }
        "keys" => {
            let v = args.into_iter().next().ok_or("keys needs 1 arg")?;
            match &v {
                JVal::Obj(m) => {
                    let mut ks: Vec<JVal> = m.keys().map(|k| JVal::Str(k.clone())).collect();
                    ks.sort_by(|a, b| js_display(a).cmp(&js_display(b)));
                    Ok(JVal::Arr(ks))
                }
                _ => Err("keys needs object".into()),
            }
        }
        "push" => {
            if args.len() != 2 { return Err("push needs 2 args".into()); }
            match &args[0] {
                JVal::Arr(items) => {
                    let mut out = items.clone();
                    out.push(args[1].clone());
                    Ok(JVal::Arr(out))
                }
                _ => Err("push needs array".into()),
            }
        }
        "slice" => {
            if args.len() != 3 { return Err("slice needs 3 args".into()); }
            let start = to_num(&args[1])? as i64;
            let end = to_num(&args[2])? as i64;
            match &args[0] {
                JVal::Arr(items) => {
                    let len = items.len() as i64;
                    let s = start.clamp(0, len) as usize;
                    let e = end.clamp(0, len) as usize;
                    if e < s { return Ok(JVal::Arr(vec![])); }
                    Ok(JVal::Arr(items[s..e].to_vec()))
                }
                JVal::Str(text) => {
                    let chars: Vec<char> = text.chars().collect();
                    let len = chars.len() as i64;
                    let s = start.clamp(0, len) as usize;
                    let e = end.clamp(0, len) as usize;
                    if e < s { return Ok(JVal::Str(String::new())); }
                    Ok(JVal::Str(chars[s..e].iter().collect()))
                }
                _ => Err("slice needs array or string".into()),
            }
        }
        "json" | "stringify" => {
            let v = args.into_iter().next().unwrap_or(JVal::Null);
            Ok(JVal::Str(to_json(&v).dump()))
        }
        _ => Err(format!("unknown builtin: {name}")),
    }
}

/// Convert a tile_core Json value into a JS value.
pub fn from_json(j: &Json) -> JVal {
    match j {
        Json::Null => JVal::Null,
        Json::Bool(b) => JVal::Bool(*b),
        Json::Num(n) => JVal::Num(*n),
        Json::Str(s) => JVal::Str(s.clone()),
        Json::Arr(items) => JVal::Arr(items.iter().map(from_json).collect()),
        Json::Obj(_) => {
            let mut m = HashMap::new();
            if let Json::Obj(map) = j {
                for (k, v) in map {
                    m.insert(k.clone(), from_json(v));
                }
            }
            JVal::Obj(m)
        }
    }
}

/// Convert a JS value back to tile_core Json.
pub fn to_json(v: &JVal) -> Json {
    match v {
        JVal::Null => Json::Null,
        JVal::Bool(b) => Json::Bool(*b),
        JVal::Num(n) => Json::Num(*n),
        JVal::Str(s) => Json::Str(s.clone()),
        JVal::Arr(items) => Json::Arr(items.iter().map(to_json).collect()),
        JVal::Obj(m) => {
            let pairs: Vec<(String, Json)> = m.iter().map(|(k, val)| (k.clone(), to_json(val))).collect();
            let mut obj = Json::obj([]);
            for (k, val) in pairs { obj.insert(k, val); }
            obj
        }
        JVal::Func { .. } | JVal::Builtin(_) => Json::Null,
    }
}

/// Default scope with the string/array builtins bound by name.
pub fn default_env() -> JEnv {
    let mut env = JEnv::new();
    for name in [
        "len", "length", "str", "String", "num", "Number", "upper", "toUpperCase",
        "lower", "toLowerCase", "trim", "contains", "includes", "join", "split",
        "keys", "push", "slice", "json", "stringify",
    ] {
        env.vars.insert(name.to_string(), JVal::Builtin(name.to_string()));
    }
    env
}

/// Run a JS-subset program. `globals`, when given, is injected as variables
/// (an object injects its fields; anything else is bound as `input`).
/// A top-level `return` or the last expression statement is the result.
pub fn run(source: &str, globals: Option<&Json>) -> Result<JVal, String> {
    let toks = tokenize(source)?;
    let mut parser = Parser { toks, pos: 0 };
    let program = parser.parse_program()?;
    let mut env = default_env();
    if let Some(g) = globals {
        match g {
            Json::Obj(_) => {
                let gv = from_json(g);
                if let JVal::Obj(m) = gv {
                    for (k, v) in m { env.vars.insert(k, v); }
                }
            }
            other => {
                env.vars.insert("input".to_string(), from_json(other));
            }
        }
    }
    match exec_stmts(&program, &mut env)? {
        Flow::Return(v) => Ok(v),
        Flow::Normal(v) => Ok(v),
    }
}

/// Convenience: run with no globals.
pub fn run_value(source: &str) -> Result<JVal, String> {
    run(source, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_and_precedence() {
        assert_eq!(run_value("1 + 2 * 3").unwrap(), JVal::Num(7.0));
        assert_eq!(run_value("(1 + 2) * 3").unwrap(), JVal::Num(9.0));
    }

    #[test]
    fn arrow_closure() {
        let v = run_value("let add = (x) => (y) => x + y; add(5)(3)").unwrap();
        assert_eq!(v, JVal::Num(8.0));
    }

    #[test]
    fn members_globals_and_builtins() {
        let g = tile_core::json::parse("{\"post\": {\"title\": \"hello\"}, \"tags\": [\"a\", \"b\"]}").unwrap();
        let v = run("upper(post.title) + ':' + join(tags, ',')", Some(&g)).unwrap();
        assert_eq!(v, JVal::Str("HELLO:a,b".to_string()));
    }

    #[test]
    fn assignment_and_if() {
        let v = run_value("let o = {n: 1}; o.n = o.n + 4; if (o.n > 3) { return o.n; } return 0;").unwrap();
        assert_eq!(v, JVal::Num(5.0));
    }
}
