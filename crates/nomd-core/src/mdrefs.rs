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
//! A folder with a space (`My Docs/a.md`, `My%20Docs/a.md`,
//! `My\ Docs/a.md`) is told from the words before it by the folders the
//! project's markdown files are in.
//!
//! A `\` in a mention is a separator, as Windows writes it, and on Unix it
//! may also be part of a name (#851): `cat 'a\b.md'` reads the file `a\b.md`.
//! The line does not tell which, so with both `a/b.md` and `a\b.md` there,
//! it names both (`named_by`). A mention with `/` names only the first. So
//! too `a\ b.md`, which a shell reads as `a b.md` (#900, `named_in`).
//!
//! On Unix a name may not be UTF-8: the inventory has it with U+FFFD, and so
//! has a line that writes it. A mention with that character may be of such a
//! file or of one really named so: it names both (#881, `resolve`).
//!
//! **Read or cited** ([`Mention::code`]): a name in a file that is not prose,
//! out of a comment, may be what the code opens, and is listed apart, first.
//! It is a guess by the line alone, with no parser: a docstring or a block
//! comment whose lines have no mark of their own counts as code, which errs
//! to the side of looking at it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use crate::git;
use crate::mdarchive::{Found, MdFile, MdStatus, is_markdown, markdown_files};

/// How many files are listed for each archived file, code and citations
/// each, and how many lines of each.
const LISTED_FILES: usize = 8;
const LISTED_LINES: usize = 5;

/// How many archived files are listed with who names them.
const LISTED_TARGETS: usize = 40;

/// What stands in a path for the bytes that are not UTF-8.
const CONVERTED: char = char::REPLACEMENT_CHARACTER;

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
        .filter(|f| f.to_archive())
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
        .filter(|f| {
            f.status != MdStatus::Restored && !f.is_memory() && !root.join(&f.path).exists()
        })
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
    let (names, folders) = names_and_folders(&known);
    let mut by_name = Known::new(&known);
    // An archived one was read by its path: it is really named so.
    by_name.converted = known
        .difference(targets)
        .filter(|p| p.contains(CONVERTED) && !root.join(p).exists())
        .map(String::as_str)
        .collect();
    for (from, line, text) in git::grep(root, &[".md", ".markdown"])? {
        // It leaves with them.
        if targets.contains(&from) {
            continue;
        }
        for (path, code) in named_in(&from, &text, &names, &folders, &by_name) {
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
    for of in out.values_mut() {
        of.sort();
    }
    Some(out)
}

/// The files of `known` that `line`, of the file `from`, names, each with
/// whether it is in code ([`Mention::code`]). One named twice comes twice.
fn named_in<'a>(
    from: &str,
    line: &str,
    names: &HashSet<String>,
    folders: &HashSet<String>,
    known: &Known<'a>,
) -> Vec<(&'a str, bool)> {
    let line = line.replace("%20", " ");
    // A space as a shell writes it.
    let text = line.replace("\\ ", " ");
    let mut out = Vec::new();
    for (at, token) in tokens(&text, names, folders) {
        let code = !is_prose(from) && !in_comment(from, &text, at);
        let mut named = named_by(from, &token, known);
        // The folder may be another's, that ends as the words before this
        // one do (`cat a/b.md`, with a folder `cat a`): then fewer words.
        let mut rest = token.as_str();
        while named.is_empty()
            && let Some((_, fewer)) = rest.split_once(' ')
            && fewer.contains(['/', '\\'])
        {
            rest = fewer;
            named = named_by(from, rest, known);
        }
        out.extend(named.into_iter().map(|p| (p, code)));
    }
    // Or the `\` before the space is of the name, on Unix.
    if text != line {
        for (at, token) in tokens(&line, names, folders) {
            let code = !is_prose(from) && !in_comment(from, &line, at);
            let named = named_by(from, &token, known).into_iter();
            out.extend(named.filter(|p| p.contains("\\ ")).map(|p| (p, code)));
        }
    }
    out
}

/// The file names and the folder names of `known`, folded, as [`tokens`]
/// looks for them: a `\` in a path parts them too, since `tokens` goes back
/// over it as over a `/`.
fn names_and_folders(known: &BTreeSet<String>) -> (HashSet<String>, HashSet<String>) {
    let mut names = HashSet::new();
    let mut folders = HashSet::new();
    for path in known {
        let mut parts = path.split(['/', '\\']).filter(|p| !p.is_empty());
        names.extend(parts.next_back().map(fold));
        folders.extend(parts.map(fold));
    }
    (names, folders)
}

fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// `s` in lowercase, accented letters too, the same length byte for byte:
/// the few letters whose lowercase has another length stay as they are.
fn fold(s: &str) -> String {
    s.chars()
        .map(|c| {
            let mut lower = c.to_lowercase();
            match (lower.next(), lower.next()) {
                (Some(l), None) if l.len_utf8() == c.len_utf8() => l,
                _ => c,
            }
        })
        .collect()
}

/// Part of a file name, for where a name starts and ends.
fn in_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-')
}

/// The mentions of a file of `names` in `line`: where each starts, and the
/// path as written, its `\` kept. A name may have spaces, and so may
/// the folders before it that are of `folders` (both folded).
fn tokens(line: &str, names: &HashSet<String>, folders: &HashSet<String>) -> Vec<(usize, String)> {
    let lower = fold(line);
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
            let mut start = at;
            while lower[..start].ends_with(['/', '\\']) {
                let head = &lower[..start - 1];
                start = head.len() - folder_len(head, folders);
            }
            out.push((start, line[start..end].to_owned()));
        }
    }
    out
}

/// The length of the folder name `head` ends in: one of `folders`, or the
/// characters a name has without spaces, whichever is longer.
fn folder_len(head: &str, folders: &HashSet<String>) -> usize {
    let plain = head
        .chars()
        .rev()
        .take_while(|c| in_name(*c) || matches!(c, '.' | '@' | '$'))
        .map(char::len_utf8)
        .sum();
    folders
        .iter()
        .filter(|f| {
            head.strip_suffix(f.as_str())
                .is_some_and(|left| !left.chars().next_back().is_some_and(in_name))
        })
        .map(String::len)
        .fold(plain, usize::max)
}

fn is_mentioned(lower: &str) -> bool {
    lower.contains(".md") || lower.contains(".markdown")
}

/// The project's markdown files by their name, folded, each with its path
/// and the path folded: folded once, not at each mention (#726), and a
/// mention looks only at the files of its own name.
struct Known<'a> {
    by_name: HashMap<String, Vec<(String, &'a str)>>,
    /// Those that are not on the disk by this path: their name is not UTF-8
    /// and was converted (#881).
    converted: HashSet<&'a str>,
}

impl<'a> Known<'a> {
    fn new(paths: &'a BTreeSet<String>) -> Self {
        let mut by_name: HashMap<String, Vec<(String, &'a str)>> = HashMap::new();
        for p in paths {
            let folded = fold(p);
            by_name
                .entry(base(&folded).to_owned())
                .or_default()
                .push((folded, p));
        }
        Known {
            by_name,
            converted: HashSet::new(),
        }
    }

    /// The files named as `path` (folded) is whose folded path `is` takes,
    /// in the order of their paths.
    fn named(&self, path: &str, is: impl Fn(&str) -> bool) -> Vec<&'a str> {
        self.by_name
            .get(base(path))
            .into_iter()
            .flatten()
            .filter(|(folded, _)| is(folded))
            .map(|(_, p)| *p)
            .collect()
    }
}

/// The files of `known` that `written`, a path as the file `from` has it,
/// names: with its `\` as separators, and those with a `\` in their own path
/// (only on Unix) that it names with its `\` as they are, or escaped (`\\`).
fn named_by<'a>(from: &str, written: &str, known: &Known<'a>) -> Vec<&'a str> {
    let mut out = resolve(from, &written.replace('\\', "/"), known);
    if written.contains('\\') {
        for literal in [written.to_owned(), written.replace(r"\\", r"\")] {
            for path in resolve(from, &literal, known) {
                if path.contains('\\') && !out.contains(&path) {
                    out.push(path);
                }
            }
        }
    }
    out
}

/// The files of `known` that `token`, with `/` as separator, written in the
/// file `from`, names. A converted path it leads to does not hide the file
/// that really has the U+FFFD of `token` in its path (#881).
fn resolve<'a>(from: &str, token: &str, known: &Known<'a>) -> Vec<&'a str> {
    let mut out = resolve_among(from, token, known, |_| true);
    if token.contains(CONVERTED) && out.iter().any(|p| known.converted.contains(p)) {
        for path in resolve_among(from, token, known, |p| !known.converted.contains(p)) {
            if !out.contains(&path) {
                out.push(path);
            }
        }
    }
    out
}

/// [`resolve`], with only the files of `known` that `counts` takes.
fn resolve_among<'a>(
    from: &str,
    token: &str,
    known: &Known<'a>,
    counts: impl Fn(&str) -> bool,
) -> Vec<&'a str> {
    let named = |path: &str, is: &dyn Fn(&str) -> bool| -> Vec<&'a str> {
        let mut found = known.named(path, is);
        found.retain(|p| counts(p));
        found
    };
    let is = |path: &str| -> Vec<&'a str> {
        let path = fold(path);
        named(&path, &|k| k == path)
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
    // Then by the end of either, which have the same name: a file at the
    // root, which any path of that name ends in, only by its name alone.
    let (rest, bare) = (fold(&rest), !rest.contains('/'));
    let ends = |long: &str, short: &str| {
        long.strip_suffix(short)
            .is_some_and(|left| left.ends_with('/'))
    };
    named(&rest, &|k| {
        bare || ends(k, &rest) || (k.contains('/') && ends(&rest, k))
    })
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

/// Whether `--` starts a comment in the file `path`: elsewhere it ends the
/// options of a command (`cat -- docs/a.md`).
fn has_dash_comments(path: &str) -> bool {
    let name = base(path).to_lowercase();
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        matches!(
            ext,
            "sql"
                | "psql"
                | "plsql"
                | "pks"
                | "pkb"
                | "ddl"
                | "lua"
                | "luau"
                | "hs"
                | "elm"
                | "purs"
                | "adb"
                | "ads"
                | "vhd"
                | "vhdl"
                | "applescript"
        )
    })
}

/// Whether a comment mark at `k` in `text` starts one: not `https://`,
/// `docs/*` or `a#b`, nor in a string.
fn opens(text: &str, k: usize) -> bool {
    let left = &text[..k];
    left.chars().next_back().is_none_or(char::is_whitespace)
        && left.matches('"').count().is_multiple_of(2)
}

/// `before` without the block comments that end in it: what comes after
/// one is code again (`/* x */ load("a.md")`).
fn without_closed_blocks(before: &str) -> String {
    let mut text = before.to_owned();
    // A line that goes on with a block comment, and ends it.
    if text.trim_start().starts_with("* ")
        && let Some(end) = text.find("*/")
    {
        text.replace_range(..end + 2, " ");
    }
    for (open, close) in [("/*", "*/"), ("<!--", "-->")] {
        let mut from = 0;
        while let Some(k) = text[from..].find(open).map(|k| from + k) {
            let inside = k + open.len();
            from = inside;
            if opens(&text, k)
                && let Some(end) = text[inside..].find(close)
            {
                text.replace_range(k..inside + end + close.len(), " ");
                from = k;
            }
        }
    }
    text
}

/// Whether what is at `at` in `line`, of the file `from`, is in a comment,
/// by the marks of the common languages before it on the line.
fn in_comment(from: &str, line: &str, at: usize) -> bool {
    let before = without_closed_blocks(&line[..at]);
    let start = before.trim_start();
    // `* text`, a line of a block comment.
    if ["* ", ";", "REM ", "rem "]
        .iter()
        .any(|m| start.starts_with(m))
    {
        return true;
    }
    let dashes = has_dash_comments(from).then_some("--");
    ["//", "/*", "#", "<!--"]
        .into_iter()
        .chain(dashes)
        .any(|mark| {
            before.match_indices(mark).any(|(k, _)| {
                let right = &before[k + mark.len()..];
                opens(&before, k)
                    // Rust's attributes and C's directives are code.
                    && !(mark == "#"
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
        let k = Known::new(&k);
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
        let accents = known(&["My Docs/Decisão.md"]);
        assert_eq!(
            resolve("t.py", "my docs/DECISÃO.md", &Known::new(&accents)),
            ["My Docs/Decisão.md"]
        );
        // Another folder's is not the root's.
        assert!(r("a.js", "other/README.md").is_empty());
    }

    /// #881: a path converted from a name not UTF-8 does not hide the file
    /// really named so in another folder; nor is it dropped.
    #[test]
    fn a_converted_path_does_not_hide_the_real_one() {
        let odd = "caf\u{fffd}/a.md";
        let real = "sub/caf\u{fffd}/a.md";
        let k = known(&[odd, real, "x/a.md"]);
        let mut k = Known::new(&k);
        // Both real: the one the path leads to.
        assert_eq!(resolve("t.py", odd, &k), [odd]);
        k.converted.insert(odd);
        assert_eq!(resolve("t.py", odd, &k), [odd, real]);
        assert_eq!(resolve("t.py", real, &k), [real]);
        // The file next to it, whatever its folder's name, is still the one.
        assert_eq!(resolve("caf\u{fffd}/t.py", "a.md", &k), [odd]);
    }

    /// #851: on Unix a `\` may be part of a name, and the line does not tell
    /// it from a separator.
    #[test]
    fn a_backslash_in_a_mention_is_a_separator_or_part_of_a_name() {
        let named = |paths: &[&str], from: &str, line: &str| -> Vec<String> {
            let k = known(paths);
            let (names, folders) = names_and_folders(&k);
            let by_name = Known::new(&k);
            let mut out: Vec<String> = named_in(from, line, &names, &folders, &by_name)
                .into_iter()
                .map(|(path, _)| path.to_owned())
                .collect();
            out.sort();
            out
        };
        let both = ["a/b.md", r"a\b.md"];
        assert_eq!(named(&both, "run.sh", r"cat 'a\b.md'"), both);
        assert_eq!(named(&both, "run.py", r#"open("a\\b.md")"#), both);
        assert_eq!(named(&both, "x/run.sh", r"cat '../a\b.md'"), both);
        // With `/` there is no doubt, nor with one of them alone.
        assert_eq!(named(&both, "run.sh", "cat a/b.md"), ["a/b.md"]);
        assert_eq!(named(&both[..1], "run.ps1", r"type a\b.md"), ["a/b.md"]);
        assert_eq!(named(&both[1..], "run.sh", r"cat 'a\b.md'"), [r"a\b.md"]);
        assert!(named(&both[1..], "run.sh", "cat a/b.md").is_empty());
        // In the name of a folder, spaces included.
        let folder = [r"my x\y z/b.md"];
        assert_eq!(named(&folder, "t.sh", r"cat 'my x\y z/b.md'"), folder);
        assert_eq!(named(&folder, r"my x\y z/t.sh", "cat b.md"), folder);
        // #900: before a space, which a shell escapes with it.
        let spaced = ["a b.md", r"a\ b.md"];
        assert_eq!(named(&spaced, "run.sh", r"cat a\ b.md"), spaced);
        assert_eq!(named(&spaced[1..], "run.sh", r"cat 'a\ b.md'"), spaced[1..]);
        assert_eq!(named(&spaced, "run.sh", "cat 'a b.md'"), ["a b.md"]);
        let docs = ["Docs/a.md", "My Docs/a.md"];
        assert_eq!(named(&docs, "run.sh", r"cat My\ Docs/a.md"), docs[1..]);
        // #900: a folder that ends as the words before the path do.
        let words = ["a/b.md", r"weird\cat a/other.md"];
        assert_eq!(named(&words, "run.sh", "cat a/b.md"), ["a/b.md"]);
        let words = ["a/b.md", "cat a/other.md"];
        assert_eq!(named(&words, "run.sh", "cat a/b.md"), ["a/b.md"]);
        let words = ["cat my docs/x.md", "docs/b.md", "my docs/b.md"];
        assert_eq!(
            named(&words, "run.sh", "cat my docs/b.md"),
            ["my docs/b.md"]
        );
        let words = ["a/b.md", "cat a/b.md"];
        assert_eq!(named(&words, "run.sh", "cat a/b.md"), ["cat a/b.md"]);
    }

    /// #726: the known paths are folded once, and a mention looks only at
    /// the files of its name: 20 000 mentions with 5000 files folded every
    /// path again each time, 100 million of them, some minutes.
    #[test]
    fn a_mention_does_not_go_through_every_known_file() {
        let k: BTreeSet<String> = (0..5000).map(|n| format!("docs/f{n}/n{n}.md")).collect();
        let k = Known::new(&k);
        let clock = std::time::Instant::now();
        for n in 0..20_000 {
            let n = n % 5000;
            assert_eq!(
                resolve("src/a.rs", &format!("$ROOT/f{n}/N{n}.md"), &k),
                [format!("docs/f{n}/n{n}.md")]
            );
        }
        // Well under a second alone; the bar is far above any load.
        assert!(clock.elapsed().as_secs() < 30, "{:?}", clock.elapsed());
    }

    #[test]
    fn a_name_is_found_whole_with_its_folders() {
        let names: HashSet<String> = ["scope.md", "my notes.md", "decisão.md"]
            .map(str::to_owned)
            .into();
        let folders: HashSet<String> = ["docs", "my docs", "área (velha)"]
            .map(str::to_owned)
            .into();
        let t = |line: &str| -> Vec<String> {
            tokens(line, &names, &folders)
                .into_iter()
                .map(|(_, t)| t.replace('\\', "/"))
                .collect()
        };
        assert_eq!(t(r#"open("docs/SCOPE.md")"#), ["docs/SCOPE.md"]);
        assert_eq!(t(r"type docs\SCOPE.md."), ["docs/SCOPE.md"]);
        assert_eq!(t("see 'My notes.md'"), ["My notes.md"]);
        // A folder with spaces, told from the words before it.
        assert_eq!(t(r#"open("My Docs/SCOPE.md")"#), ["My Docs/SCOPE.md"]);
        assert_eq!(t(r"see ..\My Docs\SCOPE.md"), ["../My Docs/SCOPE.md"]);
        assert_eq!(t("see docs/SCOPE.md"), ["docs/SCOPE.md"]);
        assert_eq!(
            t("em x/Área (velha)/My notes.md"),
            ["x/Área (velha)/My notes.md"]
        );
        // The case of an accented letter.
        assert_eq!(t("ver DECISÃO.md"), ["DECISÃO.md"]);
        assert_eq!(t("é SCOPE.md, à SCOPE.md").len(), 2);
        assert!(t("TELESCOPE.md x-scope.md scope.mdx scope.md5").is_empty());
    }

    #[test]
    fn a_comment_is_told_from_code() {
        let of = |from: &str, line: &str| in_comment(from, line, line.find("A.md").unwrap());
        let c = |line: &str| of("a.x", line);
        for line in [
            "// see A.md",
            "    /// see A.md",
            "# see A.md",
            "x = 1  # see A.md",
            "run(); // see A.md",
            " * see A.md",
            "<!-- A.md -->",
            "/* see A.md */",
            "/* x */ load(); /* A.md */",
            "/* x */ load(); // A.md",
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
            "cat -- A.md",
            "git log -- A.md",
            "-- A.md",
            r#"/* x */ load("A.md")"#,
            r#"/* x // y */ load("A.md")"#,
            r#" * the end */ load("A.md")"#,
            r#"<!-- x --> <Doc src="A.md">"#,
        ] {
            assert!(!c(line), "{line}");
        }
        assert!(of("a.sql", "-- see A.md"));
        assert!(of("a.lua", "x = 1 --see A.md"));
    }
}
