//! Who names a markdown file that leaves the worktree (#701).
//!
//! `nomd md scan --apply` takes the `.md` files out ([`crate::mdarchive`]),
//! but code, tests, scripts, skills and agents may cite one, or read it: a
//! test that opens `docs/SCOPE.md` fails without it. So the scan, dry run
//! included, and the inventory (`md_read` without an id, `nomd md ls`)
//! list, for each file archived, the files that name it. The inventory
//! looks at the worktree as it is then: a reference fixed is off the list.
//!
//! Looked into: the files git tracks, as they are in the worktree
//! (`git grep`), but those archived with it. Outside git there is no list,
//! and the text says so.
//!
//! Claude Code's auto memory (#702) is not looked for: it stays where it
//! is, and its `MEMORY.md` is no file of the project.
//!
//! **What a mention names** (`resolve`): a path is read relative to the
//! folder of the file it is in, then to the root, then by its end
//! (`$ROOT/docs/a.md`). A name alone is the file of that folder, or else
//! every one of that name: which one cannot be told. A file that stays
//! counts here, so a skill that cites a file next to it is not taken for
//! citing another of the same name. A name written without its extension
//! (`HANDOFF`) is not looked for: `README` or `notes` would match prose.
//!
//! **Read or cited** ([`Mention::code`]): a name in a file that is not prose,
//! out of a comment, may be what the code opens, and is listed apart, first.
//! It is a guess by the line alone, with no parser: a docstring or a block
//! comment whose lines have no mark of their own counts as code, which errs
//! to the side of looking at it.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use crate::git;
use crate::mdarchive::{Action, Found, MdFile, is_markdown, markdown_files};

/// How many files are listed for each archived file, code and citations
/// each, and how many lines of each.
const LISTED_FILES: usize = 8;
const LISTED_LINES: usize = 5;

/// How many archived files are listed with who names them.
const LISTED_TARGETS: usize = 40;

/// One line that names an archived file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Mention {
    /// The file it is in, relative to the root.
    pub from: String,
    pub line: usize,
    /// In code, out of a comment: it may be read, not only cited.
    pub code: bool,
}

/// The mentions of each archived file that has any, by its path.
pub type References = BTreeMap<String, Vec<Mention>>;

/// Who names the files `found` marks to archive, in the worktree at
/// `root`, before they move. `None` when git does not answer.
pub fn of_scan(root: &Path, found: &[Found]) -> Option<References> {
    let ours = || found.iter().filter(|f| f.memory.is_none());
    let targets = ours()
        .filter(|f| !matches!(f.action, Action::Keep(_)))
        .map(|f| f.path.clone())
        .collect();
    references(root, &targets, ours().map(|f| f.path.clone()))
}

/// Who still names the archived `files`, in the worktree at `root`: not
/// those put back, nor one whose path has a file again. `None` when git
/// does not answer.
pub fn of_inventory(root: &Path, files: &[MdFile]) -> Option<References> {
    let targets: BTreeSet<String> = files
        .iter()
        .filter(|f| f.status != "restored" && !f.is_memory() && !root.join(&f.path).exists())
        .map(|f| f.path.clone())
        .collect();
    let there = markdown_files(root).unwrap_or_default();
    references(root, &targets, there.into_iter())
}

fn references(
    root: &Path,
    targets: &BTreeSet<String>,
    others: impl Iterator<Item = String>,
) -> Option<References> {
    let mut out = References::new();
    if targets.is_empty() {
        return Some(out);
    }
    let known: BTreeSet<String> = targets.iter().cloned().chain(others).collect();
    let names: HashSet<String> = known.iter().map(|p| base(p).to_ascii_lowercase()).collect();
    for (from, line, text) in git::grep(root, &[".md", ".markdown"])? {
        // It leaves with them.
        if targets.contains(&from) {
            continue;
        }
        for (at, token) in tokens(&text, &names) {
            let code = !is_prose(&from) && !in_comment(&text, at);
            for path in resolve(&from, &token, &known) {
                if !targets.contains(path) {
                    continue;
                }
                let of = out.entry(path.to_owned()).or_default();
                match of.iter_mut().find(|m| m.from == from && m.line == line) {
                    Some(m) => m.code |= code,
                    None => of.push(Mention {
                        from: from.clone(),
                        line,
                        code,
                    }),
                }
            }
        }
    }
    for of in out.values_mut() {
        of.sort();
    }
    Some(out)
}

fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// Part of a file name, for where a name starts and ends.
fn in_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-')
}

/// The mentions of a file of `names` (lowercase) in `line`: where each
/// starts, and the path written, with forward slashes. A name may have
/// spaces, the folders before it may not.
fn tokens(line: &str, names: &HashSet<String>) -> Vec<(usize, String)> {
    // The same length as `line`, byte for byte.
    let lower = line.to_ascii_lowercase();
    if !is_mentioned(&lower) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for name in names {
        for (at, _) in lower.match_indices(name.as_str()) {
            let end = at + name.len();
            let before = line[..at].chars().next_back();
            if before.is_some_and(|c| in_name(c) || c == '.')
                || line[end..].chars().next().is_some_and(in_name)
            {
                continue;
            }
            let start = if matches!(before, Some('/' | '\\')) {
                line[..at]
                    .char_indices()
                    .rev()
                    .take_while(|(_, c)| in_name(*c) || matches!(c, '/' | '\\' | '.' | '@' | '$'))
                    .last()
                    .map_or(at, |(k, _)| k)
            } else {
                at
            };
            out.push((start, line[start..end].replace('\\', "/")));
        }
    }
    out
}

fn is_mentioned(lower: &str) -> bool {
    lower.contains(".md") || lower.contains(".markdown")
}

/// The files of `known` that `token`, written in the file `from`, names.
fn resolve<'a>(from: &str, token: &str, known: &'a BTreeSet<String>) -> Vec<&'a str> {
    let is = |path: &str| -> Vec<&'a str> {
        known
            .iter()
            .filter(|k| k.eq_ignore_ascii_case(path))
            .map(String::as_str)
            .collect()
    };
    let parts: Vec<&str> = token
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    // Relative to the folder it is written in.
    let mut at: Vec<&str> = dir(from).split('/').filter(|p| !p.is_empty()).collect();
    let mut inside = true;
    for p in &parts {
        if *p == ".." {
            inside &= at.pop().is_some();
        } else {
            at.push(p);
        }
    }
    if inside {
        let here = is(&at.join("/"));
        if !here.is_empty() {
            return here;
        }
    }
    // Then to the root, its `..` and a variable (`$ROOT/`) dropped.
    let rest: Vec<&str> = parts
        .into_iter()
        .skip_while(|p| *p == ".." || p.starts_with('$'))
        .collect();
    let rest = rest.join("/");
    let root = is(&rest);
    if rest.contains('/') && !root.is_empty() {
        return root;
    }
    // Then by the end of either: a file at the root, which any path of
    // that name ends in, only by its name alone.
    let (rest, bare) = (rest.to_ascii_lowercase(), !rest.contains('/'));
    known
        .iter()
        .filter(|k| {
            let k = k.to_ascii_lowercase();
            if bare {
                base(&k) == rest
            } else {
                k.ends_with(&format!("/{rest}"))
                    || (k.contains('/') && rest.ends_with(&format!("/{k}")))
            }
        })
        .map(String::as_str)
        .collect()
}

/// A file made of text, or of patterns, that no program runs.
fn is_prose(path: &str) -> bool {
    let name = base(path).to_lowercase();
    is_markdown(&name)
        || matches!(
            name.as_str(),
            ".gitignore" | ".gitattributes" | ".dockerignore" | "codeowners"
        )
        || name.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(
                ext,
                "mdx" | "mdc" | "txt" | "rst" | "adoc" | "org" | "tex" | "html" | "htm"
            )
        })
}

/// Whether what is at `at` in `line` is in a comment, by the marks of the
/// common languages before it on the line.
fn in_comment(line: &str, at: usize) -> bool {
    let before = &line[..at];
    let start = before.trim_start();
    // `* text`, a line of a block comment; `-- text`, of SQL and Lua.
    if ["* ", "-- ", ";", "REM ", "rem "]
        .iter()
        .any(|m| start.starts_with(m))
    {
        return true;
    }
    ["//", "/*", "#", "<!--", "-- "].iter().any(|mark| {
        before.match_indices(mark).any(|(k, _)| {
            let (left, right) = (&before[..k], &before[k + mark.len()..]);
            // Not `https://`, `docs/*` or `a#b`; nor in a string.
            left.chars().next_back().is_none_or(char::is_whitespace)
                && left.matches('"').count() % 2 == 0
                // Rust's attributes and C's directives are code.
                && !(*mark == "#"
                    && ["[", "![", "include", "embed"]
                        .iter()
                        .any(|d| right.starts_with(d)))
        })
    })
}

/// The references as text, for the scan and the inventory: empty when
/// there is none.
pub fn text(refs: Option<&References>) -> String {
    let Some(refs) = refs else {
        return "\nnot checked: which files name these markdown files (git does not answer \
                here). Look for them before relying on the files being gone.\n"
            .to_owned();
    };
    if refs.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "\nnamed by tracked files, which are left with a dead reference, or stop working if \
         they read the file; fix them before committing the removal (names written without \
         the extension are not looked for):\n",
    );
    // Those code may read first.
    let mut order: Vec<(&String, &Vec<Mention>)> = refs.iter().collect();
    order.sort_by_key(|(_, of)| !of.iter().any(|m| m.code));
    for (path, of) in order.iter().take(LISTED_TARGETS) {
        out.push_str(&format!("  {path}\n"));
        for (label, code) in [("IN CODE, may be read", true), ("cited", false)] {
            let mut files: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
            for m in of.iter().filter(|m| m.code == code) {
                files.entry(&m.from).or_default().push(m.line);
            }
            if files.is_empty() {
                continue;
            }
            let mut said: Vec<String> = files
                .iter()
                .take(LISTED_FILES)
                .map(|(from, lines)| {
                    let shown: Vec<String> = lines
                        .iter()
                        .take(LISTED_LINES)
                        .map(usize::to_string)
                        .collect();
                    let more = match lines.len().saturating_sub(LISTED_LINES) {
                        0 => String::new(),
                        n => format!(" (+{n} lines)"),
                    };
                    format!("{from}:{}{more}", shown.join(","))
                })
                .collect();
            if files.len() > LISTED_FILES {
                said.push(format!("{} more file(s)", files.len() - LISTED_FILES));
            }
            out.push_str(&format!("    {label}: {}\n", said.join("; ")));
        }
    }
    if order.len() > LISTED_TARGETS {
        out.push_str(&format!(
            "  and {} more markdown file(s) named\n",
            order.len() - LISTED_TARGETS
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(paths: &[&str]) -> BTreeSet<String> {
        paths.iter().map(|p| (*p).to_owned()).collect()
    }

    #[test]
    fn a_mention_names_the_file_it_leads_to() {
        let k = known(&[
            "README.md",
            "docs/SCOPE.md",
            "docs/README.md",
            "web/README.md",
        ]);
        let r = |from: &str, token: &str| resolve(from, token, &k);
        assert_eq!(r("tools/t.py", "docs/SCOPE.md"), ["docs/SCOPE.md"]);
        assert_eq!(r("tools/t.py", "SCOPE.md"), ["docs/SCOPE.md"]);
        assert_eq!(r("tools/t.py", "../docs/scope.md"), ["docs/SCOPE.md"]);
        assert_eq!(r("t.py", "$ROOT/docs/SCOPE.md"), ["docs/SCOPE.md"]);
        assert_eq!(r("t.py", "C/repo/docs/SCOPE.md"), ["docs/SCOPE.md"]);
        // The one of its folder; else which one cannot be told.
        assert_eq!(r("web/a.js", "README.md"), ["web/README.md"]);
        assert_eq!(r("web/a.js", "../README.md"), ["README.md"]);
        assert_eq!(r("src/a.js", "README.md").len(), 3);
        // Another folder's is not the root's.
        assert!(r("a.js", "other/README.md").is_empty());
    }

    #[test]
    fn a_name_is_found_whole_with_its_folders() {
        let names: HashSet<String> = ["scope.md", "my notes.md"].map(str::to_owned).into();
        let t = |line: &str| -> Vec<String> {
            tokens(line, &names).into_iter().map(|(_, t)| t).collect()
        };
        assert_eq!(t(r#"open("docs/SCOPE.md")"#), ["docs/SCOPE.md"]);
        assert_eq!(t(r"type docs\SCOPE.md."), ["docs/SCOPE.md"]);
        assert_eq!(t("see 'My notes.md'"), ["My notes.md"]);
        assert_eq!(t("é SCOPE.md, à SCOPE.md").len(), 2);
        assert!(t("TELESCOPE.md x-scope.md scope.mdx scope.md5").is_empty());
    }

    #[test]
    fn a_comment_is_told_from_code() {
        let c = |line: &str| in_comment(line, line.find("A.md").unwrap());
        for line in [
            "// see A.md",
            "    /// see A.md",
            "# see A.md",
            "x = 1  # see A.md",
            "run(); // see A.md",
            " * see A.md",
            "-- see A.md",
            "<!-- A.md -->",
        ] {
            assert!(c(line), "{line}");
        }
        for line in [
            r#"open("A.md")"#,
            r#"#![doc = include_str!("../A.md")]"#,
            r##"x = "a # b" + open("A.md")"##,
            r#"get("https://x.test/A.md")"#,
            r#"#include "A.md""#,
            "cat docs/* A.md",
        ] {
            assert!(!c(line), "{line}");
        }
    }
}
