//! Minimal Lisp interpreter for inlining expressions in tiles.
//!
//! S-expression reader + evaluator with lexical scope, `def`/`let`/`fn`,
//! arithmetic and list primitives. Not a full Scheme — just enough for
//! tile-local computation (e.g. deriving links from a post).

use std::collections::HashMap;

/// A Lisp value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Nil,
    Bool(bool),
    Num(i64),
    Str(String),
    Sym(String),
    List(Vec<Value>),
    Closure { params: Vec<String>, body: Box<Value>, env: Env },
}

/// Lexical environment: name -> value, with parent chain.
#[derive(Clone, Debug, PartialEq)]
pub struct Env(pub HashMap<String, Value>, pub Option<Box<Env>>);

impl Env {
    pub fn new() -> Self {
        Env(HashMap::new(), None)
    }

    pub fn child(&self) -> Env {
        Env(HashMap::new(), Some(Box::new(self.clone())))
    }

    pub fn get(&self, name: &str) -> Option<Value> {
        if let Some(v) = self.0.get(name) {
            return Some(v.clone());
        }
        match &self.1 {
            Some(parent) => parent.get(name),
            None => None,
        }
    }

    pub fn set(&mut self, name: String, value: Value) {
        self.0.insert(name, value);
    }
}

/// Reader: parse one S-expression from the front of `input`.
/// Returns the value and the remainder.
pub fn read(input: &str) -> Result<(Value, &str), String> {
    let input = input.trim_start();
    if input.is_empty() {
        return Err("unexpected eof".into());
    }
    let first = input.chars().next().unwrap();
    match first {
        '(' => {
            let mut items = Vec::new();
            let mut rest = &input[1..];
            loop {
                rest = rest.trim_start();
                if rest.is_empty() {
                    return Err("unclosed list".into());
                }
                if rest.starts_with(')') {
                    return Ok((Value::List(items), &rest[1..]));
                }
                let (item, r) = read(rest)?;
                items.push(item);
                rest = r;
            }
        }
        ')' => Err("unexpected )".into()),
        '"' => {
            // string literal (no escapes beyond \" and \\)
            let mut out = String::new();
            let mut prev_backslash = false;
            for (i, ch) in input[1..].char_indices() {
                if prev_backslash {
                    match ch {
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        other => out.push(other),
                    }
                    prev_backslash = false;
                } else if ch == '\\' {
                    prev_backslash = true;
                } else if ch == '"' {
                    return Ok((Value::Str(out), &input[1 + i + 1..]));
                    // note: i is byte index into &input[1..], ok for ascii
                } else {
                    out.push(ch);
                }
            }
            Err("unterminated string".into())
        }
        ';' => {
            // comment to end of line
            let end = input.find('\n').unwrap_or(input.len());
            let rest = if end < input.len() { &input[end + 1..] } else { "" };
            read(rest)
        }
        _ => {
            // atom: read until whitespace or paren
            let end = input.find(|c: char| c.is_whitespace() || c == '(' || c == ')')
                .unwrap_or(input.len());
            let tok = &input[..end];
            let rest = &input[end..];
            if tok == "nil" {
                Ok((Value::Nil, rest))
            } else if tok == "true" {
                Ok((Value::Bool(true), rest))
            } else if tok == "false" {
                Ok((Value::Bool(false), rest))
            } else if let Ok(n) = tok.parse::<i64>() {
                Ok((Value::Num(n), rest))
            } else {
                Ok((Value::Sym(tok.to_string()), rest))
            }
        }
    }
}

/// Evaluate a value in an environment.
pub fn eval(expr: &Value, env: &mut Env) -> Result<Value, String> {
    match expr {
        Value::Nil | Value::Bool(_) | Value::Num(_) | Value::Str(_) => Ok(expr.clone()),
        Value::Sym(name) => env.get(name).ok_or_else(|| format!("unbound symbol: {name}")),
        Value::List(items) => {
            if items.is_empty() {
                return Ok(Value::Nil);
            }
            let head = &items[0];
            if let Value::Sym(op) = head {
                match op.as_str() {
                    "if" => {
                        if items.len() < 3 { return Err("if needs condition and then".into()); }
                        let cond = eval(&items[1], env)?;
                        let truthy = !matches!(cond, Value::Nil | Value::Bool(false));
                        if truthy {
                            eval(&items[2], env)
                        } else if items.len() >= 4 {
                            eval(&items[3], env)
                        } else {
                            Ok(Value::Nil)
                        }
                    }
                    "quote" => {
                        if items.len() != 2 { return Err("quote needs 1 arg".into()); }
                        Ok(items[1].clone())
                    }
                    "def" => {
                        if items.len() != 3 { return Err("def needs name and value".into()); }
                        if let Value::Sym(name) = &items[1] {
                            let v = eval(&items[2], env)?;
                            env.set(name.clone(), v.clone());
                            Ok(v)
                        } else {
                            Err("def name must be symbol".into())
                        }
                    }
                    "let" => {
                        if items.len() != 3 { return Err("let needs bindings and body".into()); }
                        let mut child = env.child();
                        if let Value::List(bindings) = &items[1] {
                            if bindings.len() % 2 != 0 {
                                return Err("let bindings must be even".into());
                            }
                            let mut i = 0;
                            while i < bindings.len() {
                                if let Value::Sym(name) = &bindings[i] {
                                    let v = eval(&bindings[i + 1], env)?;
                                    child.set(name.clone(), v);
                                } else {
                                    return Err("let name must be symbol".into());
                                }
                                i += 2;
                            }
                        } else {
                            return Err("let bindings must be list".into());
                        }
                        eval(&items[2], &mut child)
                    }
                    "fn" => {
                        if items.len() != 3 { return Err("fn needs params and body".into()); }
                        let mut params = Vec::new();
                        if let Value::List(ps) = &items[1] {
                            for p in ps {
                                if let Value::Sym(s) = p {
                                    params.push(s.clone());
                                } else {
                                    return Err("fn param must be symbol".into());
                                }
                            }
                        } else {
                            return Err("fn params must be list".into());
                        }
                        Ok(Value::Closure {
                            params,
                            body: Box::new(items[2].clone()),
                            env: env.clone(),
                        })
                    }
                    "do" => {
                        let mut last = Value::Nil;
                        for e in &items[1..] {
                            last = eval(e, env)?;
                        }
                        Ok(last)
                    }
                    _ => {
                        // function call: a bound variable wins, otherwise
                        // treat the head symbol as a builtin name
                        let f = eval(head, env).unwrap_or_else(|_| head.clone());
                        let mut args = Vec::new();
                        for a in &items[1..] {
                            args.push(eval(a, env)?);
                        }
                        apply(&f, args)
                    }
                }
            } else {
                // e.g. ((fn (x) ...) arg)
                let f = eval(head, env)?;
                let mut args = Vec::new();
                for a in &items[1..] {
                    args.push(eval(a, env)?);
                }
                apply(&f, args)
            }
        }
        Value::Closure { .. } => Ok(expr.clone()),
    }
}

/// Apply a function value to arguments.
fn apply(f: &Value, args: Vec<Value>) -> Result<Value, String> {
    match f {
        Value::Closure { params, body, env } => {
            if params.len() != args.len() {
                return Err(format!("arity: expected {} got {}", params.len(), args.len()));
            }
            let mut local = env.child();
            for (p, a) in params.iter().zip(args.iter()) {
                local.set(p.clone(), a.clone());
            }
            eval(body, &mut local)
        }
        Value::Sym(name) => apply_builtin(name, args),
        _ => Err(format!("not callable: {f:?}")),
    }
}

fn apply_builtin(name: &str, args: Vec<Value>) -> Result<Value, String> {
    match name {
        "+" => {
            let mut sum = 0i64;
            for a in &args {
                if let Value::Num(n) = a { sum += n; } else { return Err("+ needs nums".into()); }
            }
            Ok(Value::Num(sum))
        }
        "-" => {
            if args.is_empty() { return Err("- needs args".into()); }
            let mut nums = Vec::new();
            for a in &args {
                if let Value::Num(n) = a { nums.push(*n); } else { return Err("- needs nums".into()); }
            }
            if nums.len() == 1 { return Ok(Value::Num(-nums[0])); }
            let mut acc = nums[0];
            for n in &nums[1..] { acc -= n; }
            Ok(Value::Num(acc))
        }
        "*" => {
            let mut prod = 1i64;
            for a in &args {
                if let Value::Num(n) = a { prod *= n; } else { return Err("* needs nums".into()); }
            }
            Ok(Value::Num(prod))
        }
        "=" => {
            if args.len() != 2 { return Err("= needs 2 args".into()); }
            Ok(Value::Bool(args[0] == args[1]))
        }
        "<" => {
            if args.len() != 2 { return Err("< needs 2 args".into()); }
            match (&args[0], &args[1]) {
                (Value::Num(a), Value::Num(b)) => Ok(Value::Bool(a < b)),
                _ => Err("< needs nums".into()),
            }
        }
        ">" => {
            if args.len() != 2 { return Err("> needs 2 args".into()); }
            match (&args[0], &args[1]) {
                (Value::Num(a), Value::Num(b)) => Ok(Value::Bool(a > b)),
                _ => Err("> needs nums".into()),
            }
        }
        "cons" => {
            if args.len() != 2 { return Err("cons needs 2 args".into()); }
            match &args[1] {
                Value::List(items) => {
                    let mut v = vec![args[0].clone()];
                    v.extend(items.iter().cloned());
                    Ok(Value::List(v))
                }
                Value::Nil => Ok(Value::List(vec![args[0].clone()])),
                other => Ok(Value::List(vec![args[0].clone(), other.clone()])),
            }
        }
        "car" => {
            if args.len() != 1 { return Err("car needs 1 arg".into()); }
            match &args[0] {
                Value::List(items) if !items.is_empty() => Ok(items[0].clone()),
                _ => Err("car of empty/non-list".into()),
            }
        }
        "cdr" => {
            if args.len() != 1 { return Err("cdr needs 1 arg".into()); }
            match &args[0] {
                Value::List(items) if !items.is_empty() => Ok(Value::List(items[1..].to_vec())),
                _ => Err("cdr of empty/non-list".into()),
            }
        }
        "list" => Ok(Value::List(args)),
        "concat" => {
            let mut out = String::new();
            for a in &args {
                match a {
                    Value::Str(s) => out.push_str(s),
                    Value::Sym(s) => out.push_str(s),
                    Value::Num(n) => out.push_str(&n.to_string()),
                    _ => return Err("concat needs strings/syms/nums".into()),
                }
            }
            Ok(Value::Str(out))
        }
        _ => Err(format!("unknown builtin: {name}")),
    }
}

/// Evaluate a program (sequence of expressions) in a fresh environment.
pub fn run_program(text: &str) -> Result<Value, String> {
    let mut env = Env::new();
    let mut rest = text;
    let mut last = Value::Nil;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() { break; }
        let (expr, r) = read(rest)?;
        last = eval(&expr, &mut env)?;
        rest = r;
    }
    Ok(last)
}

/// Render a value back to Lisp syntax.
pub fn to_string(v: &Value) -> String {
    match v {
        Value::Nil => "nil".to_string(),
        Value::Bool(b) => if *b { "true".into() } else { "false".into() },
        Value::Num(n) => n.to_string(),
        Value::Str(s) => format!("\"{}\"", s.replace('"', "\\\"")),
        Value::Sym(s) => s.clone(),
        Value::List(items) => {
            let inner: Vec<String> = items.iter().map(to_string).collect();
            format!("({})", inner.join(" "))
        }
        Value::Closure { .. } => "<fn>".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic() {
        assert_eq!(run_program("(+ 1 2 3)").unwrap(), Value::Num(6));
        assert_eq!(run_program("(* 2 3)"), Ok(Value::Num(6)));
    }

    #[test]
    fn closures() {
        let prog = "(def add (fn (x) (fn (y) (+ x y)))) ((add 5) 3)";
        assert_eq!(run_program(prog).unwrap(), Value::Num(8));
    }

    #[test]
    fn lists() {
        assert_eq!(to_string(&run_program("(car (list 1 2 3))").unwrap()), "1");
        assert_eq!(to_string(&run_program("(cdr (list 1 2 3))").unwrap()), "(2 3)");
    }
}
