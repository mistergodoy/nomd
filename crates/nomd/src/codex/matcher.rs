//! The matcher of a group of hooks, read as Codex reads it, and the ones nomd
//! writes: the names given, or every name but those.

use regex_syntax::hir::{Class, ClassUnicodeRange, Hir, HirKind, Look};

/// A group's `matcher` as Codex reads it (`HookMatcher::new`,
/// `hooks/src/engine/matcher.rs` of rust-v0.178.0): none, empty or `*`
/// matches everything; one of letters, digits, `_` and `|` alone is a list
/// of names, each matched whole; any other is a regular expression, of the
/// `regex` crate as in Codex, found anywhere in what it is matched against
/// (`mcp__nomd__.*`, `Bash|mcp__nomd__.*`). One that is not a valid
/// expression, or not text, matches nothing: Codex skips its group.
pub(super) enum Matcher {
    All,
    Names(String),
    Pattern(regex::Regex),
    Invalid,
}

impl Matcher {
    pub(super) fn of(group: &serde_json::Value) -> Matcher {
        match group.get("matcher") {
            None | Some(serde_json::Value::Null) => Matcher::All,
            Some(serde_json::Value::String(m)) if m.is_empty() || m == "*" => Matcher::All,
            Some(serde_json::Value::String(m)) if m.chars().all(|c| word(c) || c == '|') => {
                Matcher::Names(m.clone())
            }
            Some(serde_json::Value::String(m)) => {
                regex::Regex::new(m).map_or(Matcher::Invalid, Matcher::Pattern)
            }
            Some(_) => Matcher::Invalid,
        }
    }

    /// Whether Codex runs the group for `input` (a source, a tool's name).
    pub(super) fn matches(&self, input: &str) -> bool {
        match self {
            Matcher::All => true,
            Matcher::Names(names) => names.split('|').any(|n| n == input),
            Matcher::Pattern(re) => re.is_match(input),
            Matcher::Invalid => false,
        }
    }

    /// Whether Codex runs the group for every input, whatever it is: none,
    /// empty or `*`, or a regular expression that matches every name by its
    /// structure ([`matches_every`]). A list of names never does.
    pub(super) fn every(&self) -> bool {
        match self {
            Matcher::All => true,
            Matcher::Pattern(re) => matches_every(re.as_str()),
            Matcher::Names(_) | Matcher::Invalid => false,
        }
    }
}

/// Whether the regular expression `pattern` matches every name, whatever
/// it is, as Codex matches one (`is_match`, anywhere in the name), told by
/// its structure (`regex_syntax`, the parser of the `regex` crate), never by
/// names tried: review of b6794c0, where four names taken as samples of
/// every subagent type (`default`, `explorer`, `worker` and one of the
/// user's) were matched by `^(?:default|explorer|worker|my-.*)$`, which
/// was then taken to match every type, and a custom agent `reviewer` got
/// no hook of nomd's and no word of it. It does when it matches the empty
/// text at the start of any name, whatever follows (`.*`, `^`, `x?`,
/// `(?:)`), at its end, whatever comes before (`$`), or the whole of any
/// name (`(?s)^.*$`, `\A[\s\S]*\z`): each of these, for every name, is a
/// match. One it cannot tell so is taken not to, even one that does
/// (`^(?s:.+)?$`): that costs a note of `init`'s, the other way a subagent
/// without nomd's hook. `.+` does not (the empty name), nor `^.*$` (a name
/// with a line break).
fn matches_every(pattern: &str) -> bool {
    regex_syntax::Parser::new()
        .parse(pattern)
        .is_ok_and(|hir| empty_at(&hir, Edge::Start) || empty_at(&hir, Edge::End) || whole(&hir))
}

/// An end of a text, where [`empty_at`] looks.
#[derive(Clone, Copy)]
enum Edge {
    Start,
    End,
}

/// Whether `hir` matches the empty text at `edge` of any text, whatever
/// the text is: with no assertion but the ones that hold there in any text
/// (`^`, `\A`, `(?m)^` at the start; `$`, `\z`, `(?m)$` at the end), and
/// none of a word's boundary, which hold by the characters around.
fn empty_at(hir: &Hir, edge: Edge) -> bool {
    match hir.kind() {
        HirKind::Empty => true,
        HirKind::Literal(l) => l.0.is_empty(),
        HirKind::Class(_) => false,
        HirKind::Look(look) => match edge {
            Edge::Start => matches!(look, Look::Start | Look::StartLF | Look::StartCRLF),
            Edge::End => matches!(look, Look::End | Look::EndLF | Look::EndCRLF),
        },
        HirKind::Repetition(r) => r.min == 0 || empty_at(&r.sub, edge),
        HirKind::Capture(c) => empty_at(&c.sub, edge),
        HirKind::Concat(hs) => hs.iter().all(|h| empty_at(h, edge)),
        HirKind::Alternation(hs) => hs.iter().any(|h| empty_at(h, edge)),
    }
}

/// Whether `hir` matches any text whole, from its start to its end: any
/// character, any number of times (`(?s:.)*`, `[\s\S]*`), after what
/// matches the empty text at the start of any text ([`empty_at`]) and
/// before what does at its end.
fn whole(hir: &Hir) -> bool {
    match hir.kind() {
        HirKind::Repetition(r) => {
            (r.min == 0 && r.max.is_none() && any_char(&r.sub))
                || (r.min <= 1 && r.max != Some(0) && whole(&r.sub))
        }
        HirKind::Capture(c) => whole(&c.sub),
        HirKind::Alternation(hs) => hs.iter().any(whole),
        HirKind::Concat(hs) => (0..hs.len()).any(|i| {
            whole(&hs[i])
                && hs[..i].iter().all(|h| empty_at(h, Edge::Start))
                && hs[i + 1..].iter().all(|h| empty_at(h, Edge::End))
        }),
        _ => false,
    }
}

/// Whether `hir` is a class of every character, a line break too.
fn any_char(hir: &Hir) -> bool {
    matches!(hir.kind(), HirKind::Class(Class::Unicode(c))
        if c.ranges() == [ClassUnicodeRange::new('\0', char::MAX)])
}

/// A character of the names Codex matches whole ([`Matcher::Names`]).
fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The matcher that Codex reads as `names`, each matched whole: the names
/// joined by `|` when each is of letters, digits and `_` alone (as Codex
/// reads such a matcher); otherwise an expression that matches each from
/// its start to its end.
pub(super) fn names_matcher(names: &[&str]) -> String {
    if names.iter().all(|n| !n.is_empty() && n.chars().all(word)) {
        names.join("|")
    } else {
        let names: Vec<String> = names.iter().map(|n| regex::escape(n)).collect();
        format!("^(?:{})$", names.join("|"))
    }
}

/// A matcher Codex reads as every name but `names`: a regular expression
/// matched from the start of the name to its end (`^...$`). The `regex`
/// crate, Codex's, has no lookaround to say "not these", so it spells out,
/// one character after another, where a name leaves each of `names`: at a
/// character none of them has there, ending sooner, or going on after one
/// ends. `(?s:.)` takes any character, a line break too. Added at the end
/// of SubagentStart's or SubagentStop's groups for every type but the names
/// of nomd's groups of names (`worker`, `default|explorer`), it runs nomd's
/// hook once for each subagent, the groups there each with its own options
/// for its types (review of 8739e19: the earlier fix gave every subagent
/// the options of one group and took out the others). The same names give
/// the same matcher, in any order and repeated: `every_left` knows it so.
pub(super) fn all_but<S: AsRef<str>>(names: &[S]) -> String {
    let mut names: Vec<Vec<char>> = names.iter().map(|n| n.as_ref().chars().collect()).collect();
    names.sort();
    names.dedup();
    let names: Vec<&[char]> = names.iter().map(Vec::as_slice).collect();
    format!("^{}$", rest_but(&names, 0))
}

/// What may follow, from the character `at` on, a beginning that each of
/// `names` (sorted) has until `at`, for the whole not to be one of them.
fn rest_but(names: &[&[char]], at: usize) -> String {
    let next: Vec<char> = {
        let mut next: Vec<char> = names.iter().filter_map(|n| n.get(at).copied()).collect();
        next.dedup();
        next
    };
    let one = |c: &char| regex::escape(c.encode_utf8(&mut [0; 4]));
    let mut ways: Vec<String> = next
        .iter()
        .map(|c| {
            let on: Vec<&[char]> = names
                .iter()
                .copied()
                .filter(|n| n.get(at) == Some(c))
                .collect();
            format!("{}{}", one(c), rest_but(&on, at + 1))
        })
        .collect();
    ways.push(if next.is_empty() {
        "(?s:.)+".to_owned()
    } else {
        format!("[^{}](?s:.)*", next.iter().map(one).collect::<String>())
    });
    // Ending here is a name other than these when none of them ends here.
    let may_end = names.iter().all(|n| n.len() > at);
    if ways.len() == 1 && !may_end {
        ways.remove(0)
    } else {
        format!("(?:{}){}", ways.join("|"), if may_end { "?" } else { "" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Review of b6794c0 (#649): a regular expression is taken to match
    /// every name only by its structure ([`matches_every`]), and then it
    /// does: Codex's reading of it (`is_match`) matches each name tried,
    /// the empty one, line breaks and the review's `reviewer` among them.
    /// One it cannot tell so is not taken to: each of these leaves a name
    /// out, but the last two, which match every name and nomd does not tell
    /// so (a note of `init`'s more, not a hook less).
    #[test]
    fn an_expression_matches_every_name_only_by_its_structure() {
        let tried = [
            "",
            "\n",
            "\r\n",
            "a\nb",
            "reviewer",
            "default",
            "my-agent 2.é",
            " ",
            "-",
            "日本",
        ];
        for every in [
            ".*",
            ".*?",
            "^",
            "$",
            "\\A",
            "\\z",
            "(?m)^",
            "(?m)$",
            "(?mR)$",
            "(?:)",
            "x?",
            "(x|)",
            "x*y*",
            "^.*",
            ".*$",
            "[^\\n]*\\z",
            "^|$",
            "^(?:a|.*)",
            "(?s)^.*$",
            "^(?s:.*)$",
            "\\A[\\s\\S]*\\z",
            "^(?:(?s).*)$",
            "^(?s:.)*$",
            "(?s)^(.*)$",
            "^(?:x|(?s:.*))$",
        ] {
            assert!(matches_every(every), "{every}");
            let re = regex::Regex::new(every).unwrap();
            for t in tried {
                assert!(re.is_match(t), "{every} {t:?}");
            }
        }
        let all_but_reviewer = all_but(&["reviewer"]);
        for (some, out) in [
            ("^(?:default|explorer|worker|my-.*)$", "reviewer"),
            (".+", ""),
            (".", ""),
            ("^.*$", "a\nb"),
            ("^$", "a"),
            ("\\b", "-"),
            ("\\B", "a"),
            ("\\b{start-half}$", "a"),
            ("work.*", "reviewer"),
            ("(?i)WORK.*", "reviewer"),
            ("^(?:x|.*)$", "a\nb"),
            ("^(?s:.)+$", ""),
            ("^(?s:.)*x$", ""),
            ("^x(?s:.*)", ""),
            ("(?s:.*)x", ""),
            ("(?:^(?s:.*)x){1,2}", ""),
            (all_but_reviewer.as_str(), "reviewer"),
        ] {
            assert!(!matches_every(some), "{some}");
            assert!(
                !regex::Regex::new(some).unwrap().is_match(out),
                "{some} {out:?}"
            );
        }
        for every_untold in ["^(?s:.+)?$", "(?m)^.*$"] {
            assert!(!matches_every(every_untold), "{every_untold}");
            let re = regex::Regex::new(every_untold).unwrap();
            for t in tried {
                assert!(re.is_match(t), "{every_untold} {t:?}");
            }
        }
        assert!(!matches_every("(bad"));
    }

    /// Review of 8739e19 (#649): the matcher of every name but some, as
    /// Codex reads it (a regular expression, its `is_match`), matches each
    /// name that is not one of them, the empty one, their beginnings, more
    /// after them, line breaks and characters of any script included, and
    /// none of them.
    #[test]
    fn the_matcher_of_all_but_some_names_matches_every_other() {
        let sets: &[&[&str]] = &[
            &["worker"],
            &["worker", "explorer", "default"],
            &["a", "ab", "abc", "b"],
            &["a_b", "ab", "a_b"],
            &["é-1", "x y"],
        ];
        for &names in sets {
            let m = Matcher::of(&json!({ "matcher": all_but(names) }));
            assert!(matches!(m, Matcher::Pattern(_)), "{names:?}");
            let mut tried: Vec<String> = vec![
                String::new(),
                "\n".into(),
                "default".into(),
                "my-agent 2.é".into(),
            ];
            for n in names {
                let chars: Vec<char> = n.chars().collect();
                for i in 0..chars.len() {
                    tried.push(chars[..i].iter().collect());
                    tried.push(chars[i + 1..].iter().collect());
                }
                for more in ["x", "\n", "é", "_"] {
                    tried.push(format!("{n}{more}"));
                    tried.push(format!("{more}{n}"));
                }
            }
            for t in &tried {
                assert_eq!(
                    m.matches(t),
                    !names.contains(&t.as_str()),
                    "{names:?} {t:?}"
                );
            }
            for n in names {
                assert!(!m.matches(n), "{names:?} {n}");
            }
        }
        assert_eq!(
            all_but(&["ab", "a"]),
            "^(?:a(?:b(?s:.)+|[^b](?s:.)*)|[^a](?s:.)*)?$"
        );
    }
}
