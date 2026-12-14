//! Code-inlining interpreters for tiles: Prolog, Lisp and a JavaScript subset.
//!
//! Tiles are editable pages; a tile fragment can inline a small program in
//! one of these languages and have it run inside the tile server. The
//! interpreters are deliberately tiny and deterministic — no I/O, no
//! network, no ambient state beyond the globals the host tile supplies —
//! so inlined tile code is safe to evaluate on render.

pub mod js;
pub mod lisp;
pub mod prolog;

/// Which inline language a fragment uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Prolog,
    Lisp,
    Js,
}

impl Lang {
    pub fn from_mime(mime: &str) -> Option<Self> {
        match mime {
            "text/prolog" | "application/prolog" => Some(Lang::Prolog),
            "text/lisp" | "application/lisp" | "text/x-lisp" => Some(Lang::Lisp),
            "text/javascript" | "application/javascript" | "text/js" => Some(Lang::Js),
            _ => None,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Lang::Prolog => "prolog",
            Lang::Lisp => "lisp",
            Lang::Js => "js",
        }
    }
}

/// Evaluate an inlined fragment in `lang` and return its string result.
/// Lisp and JS return the rendered value; Prolog returns the first
/// solution (or an empty string when there is none).
pub fn eval_inline(lang: Lang, source: &str) -> Result<String, String> {
    match lang {
        Lang::Js => {
            let v = js::run_value(source)?;
            Ok(js::js_display(&v))
        }
        Lang::Lisp => {
            let v = lisp::run_program(source)?;
            Ok(lisp::to_string(&v))
        }
        Lang::Prolog => {
            // A prolog fragment is a program plus a trailing goal query
            // `?goal.` after the clauses; without one we just report
            // that it parsed. Keep it simple: caller passes clauses
            // and, in the last line starting with ?, the goal.
            let mut goal_text: Option<String> = None;
            let mut prog_text = String::new();
            // A goal may share a line with the last clause (`parent(a,b). ?parent(a,X).`,
            // which is how the zos CLI receives joined argv), so split
            // inline `. ?` boundaries onto their own line first.
            let normalized = source.replace(". ?", ".\n?");
            for line in normalized.lines() {
                let t = line.trim();
                if let Some(g) = t.strip_prefix('?') {
                    goal_text = Some(g.trim().trim_end_matches('.').to_string());
                } else {
                    prog_text.push_str(line);
                    prog_text.push('\n');
                }
            }
            let db = prolog::parse_program(&prog_text)?;
            match goal_text {
                Some(gt) => {
                    let goal = prolog::parse_term(&gt)?;
                    let sols = prolog::solve(&db, &goal);
                    match sols.first() {
                        Some(subst) => {
                            let mut parts: Vec<String> = subst
                                .iter()
                                .map(|(k, v)| format!("{k} = {}", prolog::term_to_string(v)))
                                .collect();
                            parts.sort();
                            Ok(parts.join(", "))
                        }
                        None => Ok(String::new()),
                    }
                }
                None => Ok(format!("{} clauses", db.clauses.len())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_each_language() {
        assert_eq!(eval_inline(Lang::Js, "1 + 2").unwrap(), "3");
        assert_eq!(eval_inline(Lang::Lisp, "(+ 1 2)").unwrap(), "3");
        let p = "parent(tom, bob).\n?parent(tom, X).";
        assert_eq!(eval_inline(Lang::Prolog, p).unwrap(), "X = bob");
    }
}
