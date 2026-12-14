//! Minimal Prolog interpreter for inlining logic in tiles.
//!
//! Supports simple Horn clauses, facts, and rules, with unification
//! and SLD resolution. Intended for tile-local reasoning, not full
//! Prolog I/O or meta-programming.

use std::collections::HashMap;

/// A Prolog term: atom, variable, or compound.
#[derive(Clone, Debug, PartialEq)]
pub enum Term {
    Atom(String),
    Var(String),
    Compound(String, Vec<Term>),
}

/// A Horn clause: head :- body.
#[derive(Clone, Debug)]
pub struct Clause {
    pub head: Term,
    pub body: Vec<Term>,
}

impl Clause {
    /// Create a fact (empty body).
    pub fn fact(head: Term) -> Self {
        Clause { head, body: vec![] }
    }

    /// Create a rule.
    pub fn rule(head: Term, body: Vec<Term>) -> Self {
        Clause { head, body }
    }
}

/// A Prolog database: a set of clauses plus a variable counter.
#[derive(Clone, Debug, Default)]
pub struct Database {
    pub clauses: Vec<Clause>,
    counter: u32,
}

impl Database {
    pub fn new() -> Self {
        Database { clauses: Vec::new(), counter: 0 }
    }

    pub fn add(&mut self, clause: Clause) {
        self.clauses.push(clause);
    }

    /// Fresh variable name for renaming.
    fn fresh(&mut self) -> String {
        self.counter += 1;
        format!("_V{}", self.counter)
    }

    /// Rename variables in a term to avoid capture.
    fn rename(term: &Term, map: &mut HashMap<String, String>, db: &mut Database) -> Term {
        match term {
            Term::Var(v) => {
                let fresh = map.entry(v.clone()).or_insert_with(|| db.fresh());
                Term::Var(fresh.clone())
            }
            Term::Compound(name, args) => {
                Term::Compound(name.clone(), args.iter().map(|a| Self::rename(a, map, db)).collect())
            }
            Term::Atom(_) => term.clone(),
        }
    }

    fn rename_clause(&mut self, clause: &Clause) -> Clause {
        let mut map = HashMap::new();
        let head = Self::rename(&clause.head, &mut map, self);
        let body: Vec<Term> = clause.body.iter().map(|t| Self::rename(t, &mut map, self)).collect();
        Clause { head, body }
    }
}

/// Substitutions: variable name -> term.
type Subst = HashMap<String, Term>;

/// Apply a substitution to a term (with chasing).
fn apply(subst: &Subst, term: &Term) -> Term {
    match term {
        Term::Var(v) => {
            if let Some(t) = subst.get(v) {
                apply(subst, t)
            } else {
                term.clone()
            }
        }
        Term::Compound(name, args) => {
            Term::Compound(name.clone(), args.iter().map(|a| apply(subst, a)).collect())
        }
        Term::Atom(_) => term.clone(),
    }
}

/// Unify two terms, extending `subst`. Returns true on success.
fn unify(subst: &mut Subst, a: &Term, b: &Term) -> bool {
    let a = apply(subst, a);
    let b = apply(subst, b);
    match (&a, &b) {
        (Term::Var(v), t) | (t, Term::Var(v)) => {
            if let Term::Var(v2) = t {
                if v == v2 { return true; }
            }
            subst.insert(v.clone(), t.clone());
            true
        }
        (Term::Atom(x), Term::Atom(y)) => x == y,
        (Term::Compound(n1, a1), Term::Compound(n2, a2)) => {
            if n1 != n2 || a1.len() != a2.len() { return false; }
            let mut ok = true;
            for (x, y) in a1.iter().zip(a2.iter()) {
                if !unify(subst, x, y) { ok = false; break; }
            }
            ok
        }
        _ => false,
    }
}

/// Solve a goal against the database. Returns all substitutions that satisfy it.
pub fn solve(db: &Database, goal: &Term) -> Vec<Subst> {
    let mut db_mut = db.clone();
    let mut results = Vec::new();
    solve_goal(&mut db_mut, goal, &mut Subst::new(), &mut results, 0);
    results
}

fn solve_goal(
    db: &mut Database,
    goal: &Term,
    subst: &mut Subst,
    results: &mut Vec<Subst>,
    depth: u32,
) {
    if depth > 64 { return; } // avoid infinite loops
    for clause in db.clauses.clone() {
        let renamed = db.rename_clause(&clause);
        let mut trial = subst.clone();
        if unify(&mut trial, goal, &renamed.head) {
            if renamed.body.is_empty() {
                let mut final_subst = trial.clone();
                // Apply to resolve chains
                for (k, v) in trial.clone() {
                    final_subst.insert(k, apply(&trial, &v));
                }
                results.push(final_subst);
            } else {
                // Solve body goals sequentially
                let body_results = solve_body(db, &renamed.body, &trial, depth + 1);
                for br in body_results {
                    let mut final_subst = br.clone();
                    for (k, v) in br.clone() {
                        final_subst.insert(k, apply(&br, &v));
                    }
                    results.push(final_subst);
                }
            }
        }
    }
}

fn solve_body(
    db: &mut Database,
    goals: &[Term],
    subst: &Subst,
    depth: u32,
) -> Vec<Subst> {
    if goals.is_empty() {
        return vec![subst.clone()];
    }
    let mut results = Vec::new();
    let first = apply(subst, &goals[0]);
    let mut intermediate = Vec::new();
    solve_goal(db, &first, &mut subst.clone(), &mut intermediate, depth);
    for s in intermediate {
        let rest = solve_body(db, &goals[1..], &s, depth);
        for r in rest {
            results.push(r);
        }
    }
    results
}

/// Parse a simple Prolog term from text (atoms, vars, compounds like `f(a,b)`).
pub fn parse_term(s: &str) -> Result<Term, String> {
    let s = s.trim();
    // Compound?
    if let Some(paren) = s.find('(') {
        if s.ends_with(')') {
            let name = s[..paren].trim().to_string();
            let inner = s[paren + 1..s.len() - 1].trim();
            if inner.is_empty() {
                return Ok(Term::Compound(name, vec![]));
            }
            let mut args = Vec::new();
            let mut depth = 0;
            let mut cur = String::new();
            for ch in inner.chars() {
                match ch {
                    '(' => { depth += 1; cur.push(ch); }
                    ')' => { depth -= 1; cur.push(ch); }
                    ',' if depth == 0 => {
                        args.push(parse_term(cur.trim())?);
                        cur.clear();
                    }
                    _ => cur.push(ch),
                }
            }
            if !cur.trim().is_empty() {
                args.push(parse_term(cur.trim())?);
            }
            return Ok(Term::Compound(name, args));
        }
    }
    // Variable? Uppercase start
    if s.chars().next().map(|c| c.is_uppercase()).unwrap_or(false) && !s.contains('_') {
        // Check if it's all uppercase/underscores/digits (likely var)
        if s.chars().all(|c| c.is_uppercase() || c.is_ascii_digit() || c == '_') {
            return Ok(Term::Var(s.to_string()));
        }
    }
    Ok(Term::Atom(s.to_string()))
}

/// Parse a clause: `head.` or `head :- body1, body2.`
pub fn parse_clause(s: &str) -> Result<Clause, String> {
    let s = s.trim().trim_end_matches('.').trim();
    if let Some(idx) = s.find(":-") {
        let head = parse_term(s[..idx].trim())?;
        let body_str = s[idx + 2..].trim();
        let mut body = Vec::new();
        let mut depth = 0;
        let mut cur = String::new();
        for ch in body_str.chars() {
            match ch {
                '(' => { depth += 1; cur.push(ch); }
                ')' => { depth -= 1; cur.push(ch); }
                ',' if depth == 0 => {
                    body.push(parse_term(cur.trim())?);
                    cur.clear();
                }
                _ => cur.push(ch),
            }
        }
        if !cur.trim().is_empty() {
            body.push(parse_term(cur.trim())?);
        }
        Ok(Clause::rule(head, body))
    } else {
        Ok(Clause::fact(parse_term(s)?))
    }
}

/// Parse a whole program (one clause per line ending with `.`).
pub fn parse_program(text: &str) -> Result<Database, String> {
    let mut db = Database::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('%') { continue; }
        db.add(parse_clause(line)?);
    }
    Ok(db)
}

/// Render a term back to Prolog syntax.
pub fn term_to_string(t: &Term) -> String {
    match t {
        Term::Atom(a) => a.clone(),
        Term::Var(v) => v.clone(),
        Term::Compound(name, args) => {
            if args.is_empty() {
                format!("{name}()")
            } else {
                let inner: Vec<String> = args.iter().map(term_to_string).collect();
                format!("{}({})", name, inner.join(", "))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn family() {
        let prog = "\
parent(tom, bob).\n\
parent(tom, liz).\n\
parent(bob, ann).\n\
parent(liz, pat).\n\
grandparent(X, Z) :- parent(X, Y), parent(Y, Z).\n";
        let db = parse_program(prog).unwrap();
        let goal = parse_term("grandparent(tom, W)").unwrap();
        let sols = solve(&db, &goal);
        assert_eq!(sols.len(), 2);
        let vals: Vec<String> = sols.iter()
            .filter_map(|s| s.get("W").map(term_to_string))
            .collect();
        assert!(vals.contains(&"ann".to_string()));
    }
}
