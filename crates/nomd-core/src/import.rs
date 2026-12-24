//! `nomd import-md`: brings the markdown files nomd replaces into the
//! database. The file name says what a file is, by the first line of this
//! table that has a word in it (`api-overview.md` is a brief, not notes;
//! `rules-overview.md` too, not rules):
//!
//! | file name has | becomes |
//! |---|---|
//! | `brief`, `overview` | the project brief, read at the start of every session; a note when it is too long for one; one that fits is skipped when the project already has a brief |
//! | `claude`, `agents`, `rules`, `conventions`, `guidelines` | `always` rules: one per bullet or paragraph |
//! | `handoff`, `progress`, `session`, `status` | a past session's handoff (shown by `todo` and at session start) |
//! | `debt`, `divida`, `dívida` | debts: one per bullet; `[x]`, or a "done" heading over a plain bullet, closes them |
//! | `bug`, `issue` | bugs, the same way |
//! | `todo`, `task`, `tarefa`, `backlog`, `roadmap` | tasks, the same way |
//! | `decision`, `adr`, `decis` | decisions: one per section (heading + text) |
//! | anything else (memory, notes, context…) | notes: one per section |
//!
//! A folder of decision records (`adr`, `decisions`, `decisoes`…) speaks
//! where the name does not (#597): a file in it whose name says nothing is
//! decisions, and so is a numbered one (`0004-session-tokens.md`, as
//! adr-tools names them) whatever words follow the number, `overview`
//! included: they are the title of the decision. Its `README.md`,
//! `index.md` and `template.md` are none.
//!
//! Checkboxes (`- [ ]`, `- [x]`) become tasks in any file, nested ones as
//! subtasks; the box alone says whether one is done, whatever the heading
//! above it says. A "done" heading closes the plain bullets of a list file
//! under it; `Not done`, `To be done` or `Unfinished` is not one. A
//! bullet wrapped onto the next lines, indented past its marker, is one
//! text: one rule, or the title of one item. What a task
//! has indented under it after a blank line (paragraphs, a code block) is
//! its body. A code block fenced with backticks or tildes, read as
//! CommonMark reads it ([`crate::markdown`]), is code: a checkbox or a
//! heading shown in it is neither a task nor a section (#353). A `#` line
//! indented four columns or more past the margin, or past the text of its
//! list item, is indented code, or text going on with a paragraph, and no
//! heading either (#358); a checkbox or a bullet indented so is one right
//! under a line of text, where a list was likely meant, and none after a
//! blank line, where it is code (#566). Every imported item is tagged `imported` and
//! references its file by its path from the root of the worktree, however
//! the command named it ([`source_path`]). A section heading the file repeats
//! (`## Context` in each ADR) is titled with the level-1 heading it falls
//! under (`ADR-002: Use FTS5 > Context`), and so is every section under
//! the level-1 heading of a file that has only one (an ADR in a file of
//! its own, as adr-tools writes them: `1. Use SQLite > Status`). Where
//! the two are too long for a title, the heading above is cut first, and
//! the body opens with the whole title (#613).
//!
//! Importing twice adds nothing new: an item of the same kind and title
//! that an import of the same file wrote (one with the file as a
//! reference) is already there, and so is a rule of the same text; they
//! are skipped. An item with the title made by hand, or from another
//! file, is not: the entry comes in with its text (#478). Each item there
//! stands for one entry, so a title the file repeats (a `Testes` subtask
//! under two tasks) is two items, never one entry skipped as already
//! there because of the other.
//!
//! A checked item closes after the import writes everything, children
//! first, and one that waits on another the file checks after it (linked
//! since) once that one closes. Work that waits on an item that stays open
//! (a checked task over an unchecked subtask) cannot start, so it cannot
//! close: it stays open, the
//! report names it with what it waits on, and the rest closes. Importing
//! the file again closes what it checks and an earlier import of it left
//! open; an item closed and reopened since, or one someone started, is
//! left as it is.
//!
//! The brief and the pending handoffs are read whole at the start of
//! every session, up to `START_BUDGET` tokens (decision #172). A handoff,
//! or a brief, that would take them past it is not refused, which would
//! stop the import halfway: it is kept as a note, as a brief too long for
//! any session is, and the report names it (#279). Importing the file
//! again finds that note and writes nothing.
//!
//! While the project has an objective, a decision goes through the check
//! the caller gives before it is written (#668: one that diverges from it
//! is the owner's to settle; [`Store::import_entries_checked`]): `nomd
//! import-md` gives its judge's, which reads it against the objective, or,
//! with no judge, one that reads nothing and puts every decision to the
//! owner, who reads it after (the owner's answer of 20/12/2026). One the
//! check asks about comes in with a question to the owner, and the report
//! names both. A
//! check that does not run, or none given, stops the import there, since
//! the decision would come in unchecked; importing the file again goes on
//! from it. What the file checks before that decision (its checkboxes,
//! entries before every section) closes all the same, and the refusal
//! says what came of it.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;

use rusqlite::OptionalExtension;

use crate::markdown::{Fenced, Fences, Line};
use crate::model::{ItemPatch, Kind, NewItem, RefKind, Status};
use crate::{AskOwner, Error, Kept, Result, Store};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileClass {
    Rules,
    List(Kind),
    Sections(Kind),
    Handoff,
    /// The project brief (Memory Bank's projectbrief.md).
    Brief,
}

/// Whether `source` is in a folder of decision records: one with a word
/// for them in its name (`adr`, `architecture-decisions`), the whole word,
/// so `adriano` is none. Any folder from the root of the project counts;
/// of an absolute path (a file outside it) only the one the file is in,
/// since those above say nothing of the file.
fn in_decision_folder(source: &str) -> bool {
    const WORDS: [&str; 6] = [
        "adr",
        "adrs",
        "decision",
        "decisions",
        "decisoes",
        "decisões",
    ];
    let path = Path::new(source);
    let depth = if path.is_absolute() { 1 } else { usize::MAX };
    path.ancestors()
        .skip(1)
        .take(depth)
        .filter_map(|dir| dir.file_name()?.to_str())
        .any(|dir| {
            dir.to_lowercase()
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| WORDS.contains(&word))
        })
}

/// What a markdown file is, from its name and, where the name does not
/// say, the folders it is in. `source` is its path as [`source_path`]
/// gives it.
pub fn classify(source: &str) -> FileClass {
    let n = name(source).to_lowercase();
    let decisions = in_decision_folder(source);
    if decisions && n.starts_with(|c: char| c.is_ascii_digit()) {
        return FileClass::Sections(Kind::Decision);
    }
    let about_folder = ["readme.", "index.", "template."]
        .iter()
        .any(|w| n.starts_with(w));
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&["brief", "overview"]) {
        FileClass::Brief
    } else if has(&["claude", "agents", "rules", "conventions", "guidelines"]) {
        FileClass::Rules
    } else if has(&["handoff", "progress", "session", "status"]) {
        FileClass::Handoff
    } else if has(&["debt", "divida", "dívida"]) {
        FileClass::List(Kind::Debt)
    } else if has(&["bug", "issue"]) {
        FileClass::List(Kind::Bug)
    } else if has(&["todo", "task", "tarefa", "backlog", "roadmap"]) {
        FileClass::List(Kind::Task)
    } else if has(&["decision", "decis", "adr"]) || (decisions && !about_folder) {
        FileClass::Sections(Kind::Decision)
    } else {
        FileClass::Sections(Kind::Note)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Item {
        kind: Kind,
        title: String,
        body: Option<String>,
        done: bool,
        /// Index (in the entries of the same file) of the parent item.
        parent: Option<usize>,
    },
    Rule {
        text: String,
    },
    Handoff {
        summary: String,
        next_step: String,
    },
    Brief {
        text: String,
    },
}

impl Entry {
    /// The entry with every secret in its text masked (#169).
    pub fn masked(&self) -> Entry {
        let m = |t: &str| crate::secrets::mask(t).into_owned();
        match self {
            Entry::Item {
                kind,
                title,
                body,
                done,
                parent,
            } => Entry::Item {
                kind: *kind,
                title: m(title),
                body: body.as_deref().map(m),
                done: *done,
                parent: *parent,
            },
            Entry::Rule { text } => Entry::Rule { text: m(text) },
            Entry::Handoff { summary, next_step } => Entry::Handoff {
                summary: m(summary),
                next_step: m(next_step),
            },
            Entry::Brief { text } => Entry::Brief { text: m(text) },
        }
    }
}

const TITLE_MAX: usize = 120;
/// What a long section name leaves, in a title, to the heading above it.
const UNDER_MIN: usize = 40;

/// `text` without the byte order mark an editor may put at its start
/// (U+FEFF: the Notepad of older Windows, `Out-File -Encoding utf8` in
/// PowerShell 5.1). It is not whitespace to `trim`, so left there it
/// hides the first heading or bullet of the file (#275).
pub fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// The file name of `source`, a path as the import was given it.
fn name(source: &str) -> &str {
    let path = Path::new(source);
    path.file_name().and_then(|n| n.to_str()).unwrap_or(source)
}

/// The file name of `source` without its extension, as the stem [`parse`]
/// is given.
fn stem(source: &str) -> &str {
    let path = Path::new(source);
    path.file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or_else(|| name(source))
}

/// How an import records `file`, a path as the command line gave it
/// (relative to `cwd`, or absolute): from `root`, the root of the
/// worktree, with forward slashes, as git names it and as the other file
/// references are (#352). It is the reference of every item the file
/// gives and the key that keeps its handoff from coming in twice, so
/// `docs/HANDOFF.md`, `./docs/HANDOFF.md`, `HANDOFF.md` from inside
/// `docs`, its absolute path and, on Windows, `docs\HANDOFF.md` or the
/// drive letter in the other case all record one `docs/HANDOFF.md`.
///
/// Read through the file system: `..`, a short 8.3 name and a case
/// Windows ignores come out as the disk has them. A link keeps its own
/// name, not that of what it points to. A file outside `root` keeps its
/// absolute path.
pub fn source_path(root: &Path, cwd: &Path, file: &Path) -> String {
    let given = cwd.join(file);
    let canonical = |p: &Path| std::fs::canonicalize(p).ok();
    let is_link = std::fs::symlink_metadata(&given).is_ok_and(|m| m.file_type().is_symlink());
    let resolved = if is_link {
        given
            .parent()
            .and_then(canonical)
            .zip(given.file_name())
            .map(|(dir, name)| dir.join(name))
    } else {
        canonical(&given)
    };
    let lexical = crate::location::lexical(&given);
    let inside = resolved
        .as_deref()
        .zip(canonical(root))
        .and_then(|(f, r)| f.strip_prefix(r).ok())
        .or_else(|| lexical.strip_prefix(root).ok());
    let path = inside.unwrap_or_else(|| resolved.as_deref().unwrap_or(&lexical));
    let text = path.to_string_lossy().replace('\\', "/");
    // `canonicalize` gives `\\?\C:\...` on Windows: the drive is enough.
    match text.strip_prefix("//?/") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_owned(),
        _ => text,
    }
}

/// How a file reference given as `file` is recorded (#562): as
/// [`source_path`] gives it, from `root`. The contract is a path from the
/// root of the worktree, but one typed in a folder below it (`cwd`; `None`
/// where the caller has none, as over MCP) is that folder's when the file
/// is there, or when it starts with `./` or `../`. A file that is not on
/// disk (not written yet, or gone) is otherwise from the root. A URL, or
/// a text that comes to no path, stays as given.
pub fn file_ref(root: &Path, cwd: Option<&Path>, file: &str) -> String {
    use std::path::Component;
    let path = Path::new(file.trim());
    if path.as_os_str().is_empty() || file.contains("://") {
        return file.to_owned();
    }
    let dotted = matches!(
        path.components().next(),
        Some(Component::CurDir | Component::ParentDir)
    );
    let from = cwd
        .filter(|c| dotted || std::fs::symlink_metadata(c.join(path)).is_ok())
        .unwrap_or(root);
    match source_path(root, from, path) {
        p if p.is_empty() => file.to_owned(),
        p => p,
    }
}

impl Store {
    /// The files `patch` adds to item `id` and takes off it, as they are
    /// recorded ([`file_ref`]). One to take off that the item lists as
    /// given is that one: a reference from before #562, spelled some other
    /// way, still comes off. So does one with a secret, from before they
    /// were refused (#325), given masked, as `show` lists it: each the item
    /// has under that mask.
    pub fn place_files(
        &self,
        id: i64,
        patch: &mut ItemPatch,
        root: &Path,
        cwd: Option<&Path>,
    ) -> Result<()> {
        let is_file = |(kind, _): &(RefKind, String)| *kind == RefKind::File;
        if patch.remove_refs.iter().any(is_file) {
            let listed = self.show(id)?.refs;
            let mut remove = Vec::new();
            for mut r in std::mem::take(&mut patch.remove_refs) {
                if is_file(&r) && !listed.iter().any(|l| is_file(l) && l.1 == r.1.trim()) {
                    let masked = listed.iter().filter(|l| {
                        r.1.contains(crate::secrets::MASK_PREFIX)
                            && is_file(l)
                            && crate::secrets::mask(&l.1) == r.1.trim()
                    });
                    let before = remove.len();
                    remove.extend(masked.cloned());
                    if remove.len() > before {
                        continue;
                    }
                    r.1 = file_ref(root, cwd, &r.1);
                }
                remove.push(r);
            }
            patch.remove_refs = remove;
        }
        for r in patch.add_refs.iter_mut().filter(|r| is_file(r)) {
            r.1 = file_ref(root, cwd, &r.1);
        }
        Ok(())
    }
}

/// The bytes of whitespace `line` starts with.
fn indentation(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// `- text`, `* text`, `+ text`, `1. text` → (indent, text).
fn bullet(line: &str) -> Option<(usize, &str)> {
    let indent = indentation(line);
    let t = line.trim_start();
    if let Some(rest) = t
        .strip_prefix("- ")
        .or_else(|| t.strip_prefix("* "))
        .or_else(|| t.strip_prefix("+ "))
    {
        return Some((indent, rest.trim()));
    }
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && t[digits..].starts_with(". ") {
        return Some((indent, t[digits + 2..].trim()));
    }
    None
}

/// `[ ] text` / `[x] text` → (done, text).
fn checkbox(text: &str) -> Option<(bool, &str)> {
    let rest = text.strip_prefix('[')?;
    let mut chars = rest.chars();
    let mark = chars.next()?;
    let rest = chars.as_str().strip_prefix(']')?;
    match mark {
        ' ' => Some((false, rest.trim())),
        'x' | 'X' => Some((true, rest.trim())),
        _ => None,
    }
}

/// Whether heading `h` says that what is under it is done (`## Done`,
/// `## Concluídas`). A word says it only from its start, so `Undone`,
/// `Unfinished` and `Abandoned` do not, and not after a word that denies
/// it or puts it ahead (`Not done`, `Não concluído`, `To be done`, `A ser
/// feito`), up to two words before it (`Not yet done`, `Não está pronto`):
/// review of 508816d, where `## Not done` closed the tasks under it.
fn is_done_heading(h: &str) -> bool {
    const DONE: [&str; 7] = [
        "done",
        "feito",
        "concluíd",
        "concluid",
        "finished",
        "completed",
        "pronto",
    ];
    const DENIED: [&str; 10] = [
        "not", "não", "nao", "never", "nunca", "sem", "be", "being", "ser", "sendo",
    ];
    let h = h.to_lowercase();
    let words: Vec<&str> = h
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    words.iter().enumerate().any(|(i, w)| {
        DONE.iter().any(|d| w.starts_with(d))
            && !words[i.saturating_sub(2)..i]
                .iter()
                .any(|p| DENIED.contains(p))
    })
}

fn is_next_heading(h: &str) -> bool {
    let h = h.to_lowercase();
    ["next", "próximo", "proximo", "pendente", "a fazer", "todo"]
        .iter()
        .any(|w| h.contains(w))
}

/// Long first lines become a short title, with the full text as the body.
/// The title is one line, as the store asks (#363): a line break in the
/// text (a file name that has one) becomes a space, not a refusal that
/// would stop the whole import.
fn title_and_body(text: &str) -> (String, Option<String>) {
    let text = crate::render::one_line(text.trim());
    let text = text.as_ref();
    if text.chars().count() <= TITLE_MAX {
        return (text.to_owned(), None);
    }
    (cut_at_word(text, TITLE_MAX), Some(text.to_owned()))
}

/// `text` in at most `max` characters, `…` included when it is cut: at
/// the last space, if one is past the middle.
fn cut_at_word(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let cut: String = text.chars().take(max - 1).collect();
    let cut = match cut.rfind(' ') {
        Some(i) if i > max / 2 => &cut[..i],
        _ => &cut,
    };
    format!("{cut}…")
}

/// The title of a section named with the heading it falls under
/// (`Use SQLite > Status`), and the whole of it when it had to be cut.
/// The heading above gives way first, down to [`UNDER_MIN`]: the name of
/// the section is what tells it from its siblings (#613).
fn section_title(under: &str, section: &str) -> (String, Option<String>) {
    const SEP: &str = " > ";
    let (whole, full) = title_and_body(&format!("{under}{SEP}{section}"));
    if full.is_none() {
        return (whole, None);
    }
    let room = TITLE_MAX - SEP.len();
    let section = cut_at_word(section, room - under.chars().count().min(UNDER_MIN));
    let under = cut_at_word(under, room - section.chars().count());
    (format!("{under}{SEP}{section}"), full)
}

fn clean_body(lines: &[&str]) -> Option<String> {
    let body = lines.join("\n").trim().to_owned();
    (!body.is_empty()).then_some(body)
}

/// `lines` without the indentation they all have, as a body. Counted in
/// characters, so a wide space (U+3000) is never cut in half.
fn dedent(lines: &[&str]) -> Option<String> {
    let cut = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.chars().take_while(|c| c.is_whitespace()).count())
        .min()?;
    let lines: Vec<&str> = lines
        .iter()
        .map(|l| l.char_indices().nth(cut).map_or("", |(i, _)| &l[i..]))
        .collect();
    clean_body(&lines)
}

/// An item while its file is read: the text of its bullet, wrapped lines
/// included, and the lines indented under it after a blank line (#277).
struct Draft<'a> {
    kind: Kind,
    /// Where its marker starts.
    indent: usize,
    text: String,
    under: Vec<&'a str>,
    done: bool,
    parent: Option<usize>,
}

impl<'a> Draft<'a> {
    /// Its title, and as body the whole text when the title had to be
    /// cut, followed by what is indented under it.
    fn entry(self) -> Entry {
        let (title, full) = title_and_body(&self.text);
        let body = match (full, dedent(&self.under)) {
            (Some(full), Some(under)) => Some(format!("{full}\n\n{under}")),
            (full, under) => full.or(under),
        };
        Entry::Item {
            kind: self.kind,
            title,
            body,
            done: self.done,
            parent: self.parent,
        }
    }

    /// `line` is under it: a blank line before it, between two lines it
    /// already has, separates them.
    fn take(&mut self, line: &'a str, after_blank: bool) {
        if after_blank && !self.under.is_empty() {
            self.under.push("");
        }
        self.under.push(line);
    }
}

/// Entries of one file. `stem` is the file name without extension, used as
/// the title of text before the first heading. A byte order mark at the
/// start of `text` is not part of it.
pub fn parse(class: FileClass, stem: &str, text: &str) -> Vec<Entry> {
    let text = strip_bom(text);
    // Checkboxes are tasks everywhere; nesting by indentation.
    let mut items: Vec<Draft> = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new(); // (indent, item index)
    // Lines that are not items, each with what it is: fenced code, a
    // heading (#353, #358).
    let mut rest: Vec<(&str, Line)> = Vec::new();
    let mut section_done = false;
    let list_kind = match class {
        FileClass::List(k) => Some(k),
        _ => None,
    };
    // The item whose bullet the next line indented past its marker
    // continues: none after a blank line (#277).
    let mut wrapping: Option<usize> = None;
    // Whether the items in `stack` still take the lines indented under
    // them: not after a line that went to `rest`.
    let mut nested = false;
    let mut after_blank = false;
    // Which lines are code in a fence (#353) or headings (#358), and the
    // item the block being read is indented under, if any.
    let mut fences = Fences::default();
    let mut fence_owner: Option<usize> = None;

    for line in text.lines() {
        let deepest_under = |n: usize| {
            stack
                .iter()
                .rev()
                .find(|&&(i, _)| i < n)
                .filter(|_| nested)
                .map(|&(_, idx)| idx)
        };
        let read = fences.read(line);
        let fenced = read.fenced;
        if fenced.is_code() {
            if fenced == Fenced::Open {
                wrapping = None;
                fence_owner = deepest_under(indentation(line));
                nested &= fence_owner.is_some();
            }
            match fence_owner {
                Some(idx) if fenced == Fenced::Open => items[idx].take(line, after_blank),
                Some(idx) => items[idx].under.push(line),
                None => rest.push((line, read)),
            }
            after_blank = false;
            continue;
        }
        if let Some((_, h)) = read.heading {
            section_done = is_done_heading(h);
            stack.clear();
            wrapping = None;
            after_blank = false;
            rest.push((line, read));
            continue;
        }
        if line.trim().is_empty() {
            wrapping = None;
            after_blank = true;
            // One is enough between what is left once the items took
            // their lines.
            if !rest.last().is_some_and(|l| l.0.trim().is_empty()) {
                rest.push((line, read));
            }
            continue;
        }
        let blank_before = std::mem::take(&mut after_blank);
        // One in indented code is an example (#566).
        let b = bullet(line).filter(|_| !read.indented_code);
        let check = b.and_then(|(indent, t)| checkbox(t).map(|(d, t)| (indent, d, t)));
        // A box says itself whether it is done: an empty one under a
        // "done" heading is not (review of 508816d), nor is one under a
        // decision titled with the word. The heading decides for a plain
        // bullet of a list file only.
        let as_item = match (check, b) {
            (Some((indent, done, t)), _) => {
                Some((indent, done, t, list_kind.unwrap_or(Kind::Task)))
            }
            (None, Some((indent, t))) if list_kind.is_some() => {
                Some((indent, section_done, t, list_kind.unwrap_or(Kind::Task)))
            }
            _ => None,
        };
        let Some((indent, done, t, kind)) = as_item else {
            let n = indentation(line);
            if b.is_none()
                && let Some(idx) = wrapping
                && n > items[idx].indent
            {
                // The bullet wrapped onto this line.
                items[idx].text.push(' ');
                items[idx].text.push_str(line.trim());
            } else if b.is_none()
                && wrapping.is_none()
                && let Some(idx) = deepest_under(n)
            {
                items[idx].take(line, blank_before);
            } else {
                wrapping = None;
                nested = false;
                rest.push((line, read));
            }
            continue;
        };
        if t.is_empty() {
            wrapping = None;
            nested = false;
            continue;
        }
        while stack.last().is_some_and(|&(i, _)| i >= indent) {
            stack.pop();
        }
        items.push(Draft {
            kind,
            indent,
            text: t.to_owned(),
            under: Vec::new(),
            done,
            parent: stack.last().map(|&(_, idx)| idx),
        });
        stack.push((indent, items.len() - 1));
        wrapping = Some(items.len() - 1);
        nested = true;
    }
    let mut out: Vec<Entry> = items.into_iter().map(Draft::entry).collect();

    match class {
        FileClass::List(_) => {}
        // Too long to be read every session: kept as a note instead.
        FileClass::Brief => {
            let lines: Vec<&str> = rest.iter().map(|l| l.0).collect();
            if let Some(text) = clean_body(&lines) {
                if text.chars().count() <= crate::store::BRIEF_MAX_CHARS {
                    out.push(Entry::Brief { text });
                } else {
                    out.push(Entry::Item {
                        kind: Kind::Note,
                        title: title_and_body(stem).0,
                        body: Some(text),
                        done: false,
                        parent: None,
                    });
                }
            }
        }
        FileClass::Rules => {
            let mut para: Vec<&str> = Vec::new();
            let flush = |para: &mut Vec<&str>, out: &mut Vec<Entry>| {
                let text = para.join(" ").trim().to_owned();
                if !text.is_empty() {
                    out.push(Entry::Rule { text });
                }
                para.clear();
            };
            // Where the marker of the bullet in `para` starts: the lines
            // indented past it, up to a blank line, are its text (#277).
            let mut bullet_at: Option<usize> = None;
            for (line, read) in rest {
                if read.fenced == Fenced::Open && bullet_at.take().is_some() {
                    flush(&mut para, &mut out);
                }
                if read.fenced.is_code() || read.indented_code {
                    para.push(line.trim());
                    continue;
                }
                if line.trim().is_empty() || read.heading.is_some() {
                    flush(&mut para, &mut out);
                    bullet_at = None;
                } else if let Some((at, t)) = bullet(line) {
                    flush(&mut para, &mut out);
                    para.push(t);
                    bullet_at = Some(at);
                } else if bullet_at.is_some_and(|at| indentation(line) > at) {
                    para.push(line.trim());
                } else {
                    if bullet_at.take().is_some() {
                        flush(&mut para, &mut out);
                    }
                    para.push(line.trim());
                }
            }
            flush(&mut para, &mut out);
        }
        FileClass::Sections(kind) => {
            // One entry per heading of level 2 when the file has any, of
            // level 1 otherwise.
            let levels: Vec<usize> = rest
                .iter()
                .filter_map(|(_, read)| read.heading.map(|h| h.0))
                .collect();
            let level = if levels.iter().filter(|&&l| l == 2).count() > 0 {
                2
            } else {
                1
            };
            // A file with one level-1 heading over its sections (an ADR
            // of adr-tools, one per file: `# 1. Use SQLite`, then Status,
            // Context and Decision) names every section with it: the
            // next file repeats the headings, and only its title tells
            // its sections apart from these (#478).
            let one_title = levels.iter().filter(|&&l| l == 1).count() == 1;
            // (the level-1 heading it falls under, title, text) of each
            // section with text.
            let mut sections: Vec<(Option<&str>, &str, String)> = Vec::new();
            let mut under: Option<&str> = None;
            let mut current: (Option<&str>, &str) = (None, stem);
            let mut lines: Vec<&str> = Vec::new();
            for (line, read) in rest {
                match read.heading {
                    Some((l, h)) if l <= level => {
                        if let Some(body) = clean_body(&lines) {
                            sections.push((current.0, current.1, body));
                        }
                        lines.clear();
                        if l < level {
                            under = Some(h);
                            current = (None, h);
                        } else {
                            current = (under, h);
                        }
                    }
                    _ => lines.push(line),
                }
            }
            if let Some(body) = clean_body(&lines) {
                sections.push((current.0, current.1, body));
            }
            // A heading repeated in the file (Context, Decision and
            // Consequences in each ADR, Done and Next in each day of a
            // log) is named with the heading it falls under, which tells
            // the sections apart and keeps the ADR's own title (#276).
            let mut count: HashMap<String, usize> = HashMap::new();
            for (_, title, _) in &sections {
                *count.entry(title.to_lowercase()).or_default() += 1;
            }
            for (under, title, body) in sections {
                let (title, full) = match under {
                    Some(u) if one_title || count[&title.to_lowercase()] > 1 => {
                        section_title(u, title)
                    }
                    _ => title_and_body(title),
                };
                // A title that was cut is whole in the body, as that of a
                // long bullet is.
                let body = match full {
                    Some(full) => format!("{full}\n\n{body}"),
                    None => body,
                };
                out.push(Entry::Item {
                    kind,
                    title,
                    body: Some(body),
                    done: false,
                    parent: None,
                });
            }
        }
        FileClass::Handoff => {
            let mut next: Vec<&str> = Vec::new();
            let mut summary: Vec<&str> = Vec::new();
            let mut in_next = false;
            for (line, read) in rest {
                if let Some((_, h)) = read.heading {
                    in_next = is_next_heading(h);
                }
                if in_next {
                    next.push(line);
                } else {
                    summary.push(line);
                }
            }
            let summary = clean_body(&summary);
            let next_step = clean_body(&next);
            if summary.is_some() || next_step.is_some() {
                out.push(Entry::Handoff {
                    summary: summary.unwrap_or_else(|| format!("(imported from {stem})")),
                    next_step: next_step.unwrap_or_else(|| "see the imported summary".to_owned()),
                });
            }
        }
    }
    out
}

/// One line per entry, for the dry run.
pub fn describe(entries: &[Entry]) -> String {
    let mut out = String::new();
    for e in entries {
        match e {
            Entry::Item {
                kind,
                title,
                done,
                parent,
                ..
            } => {
                let mark = match (kind, done) {
                    (Kind::Note | Kind::Decision, _) => "   ",
                    (_, true) => "[x]",
                    (_, false) => "[ ]",
                };
                let indent = if parent.is_some() { "    " } else { "  " };
                let _ = writeln!(out, "{indent}{kind:<8} {mark} {title}");
            }
            Entry::Rule { text } => {
                let short: String = text.chars().take(100).collect();
                let more = if short.len() < text.len() { "…" } else { "" };
                let _ = writeln!(out, "  rule     always: {short}{more}");
            }
            Entry::Handoff { next_step, .. } => {
                let short: String = next_step
                    .lines()
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(80)
                    .collect();
                let _ = writeln!(out, "  handoff  next: {short}");
            }
            Entry::Brief { text } => {
                let short: String = text.chars().take(80).collect();
                let more = if short.len() < text.len() { "…" } else { "" };
                let _ = writeln!(out, "  brief    {}{more}", short.replace('\n', " "));
            }
        }
    }
    out
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ImportReport {
    pub items: usize,
    pub rules: usize,
    pub handoffs: usize,
    pub brief: bool,
    /// Already in the database before this import.
    pub skipped: usize,
    /// Items closed because the file checks them as done: new ones, and
    /// ones an earlier import of the file left open.
    pub closed: usize,
    /// Items the file checks as done that stay open: work waiting on
    /// another item does not close (#278).
    pub left_open: Vec<LeftOpen>,
    /// A handoff or a brief kept as a note: with the brief and the
    /// pending handoffs it would pass what the start of every session
    /// reads whole (#279). Counted in `items` too.
    pub as_notes: Vec<AsNote>,
    /// Decisions the [`DecisionCheck`] put to the owner (#668): read as
    /// diverging from the project objective, or, with no judge, every one
    /// (`nomd import-md`). Each with the task that asks the owner (not
    /// counted in `items`).
    pub asked: Vec<(i64, i64)>,
}

/// What an import asks of each decision before it writes it, when the
/// project has an objective (#668), as the creation of a decision asks
/// its judge: given the objective, the decision's title and body, the
/// question to the owner when the decision diverges from it (with no
/// judge, `nomd import-md` asks about every one), or `None` when it does
/// not; an error, saying why, when the check did not run.
pub type DecisionCheck<'a> = dyn FnMut(&str, &str, Option<&str>) -> std::result::Result<Option<AskOwner<'static>>, String>
    + 'a;

/// A handoff or a brief the import kept as a note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsNote {
    pub id: i64,
    /// `handoff` or `brief`.
    pub what: &'static str,
}

/// An item the file checks as done that the import left open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOpen {
    pub id: i64,
    pub title: String,
    /// What it waits on, as `start` says it (`open work under it: #8`).
    pub waits_on: String,
}

impl Store {
    /// The item an entry of `kind` and `title` under `parent`, from
    /// `source`, already is: one of that kind and title (case aside) that
    /// an import of `source` wrote, with it as a file reference, and that
    /// no other entry of this import stands for, the one under the same
    /// parent first. One made by hand, or from another file, with the
    /// title is another item (#478): the `## Context` of the second ADR
    /// is not that of the first. What this import created is in `taken`,
    /// so a title the file repeats (a `Testes` subtask under two tasks)
    /// is not "already there" because of the first one (#276).
    fn imported_before(
        &self,
        kind: Kind,
        title: &str,
        source: &str,
        parent: Option<i64>,
        taken: &HashSet<i64>,
    ) -> Result<Option<i64>> {
        let mut stmt = self.connection().prepare(
            "SELECT i.id, i.parent_id FROM items i
              WHERE i.kind = ?1 AND lower(i.title) = lower(?2)
                AND EXISTS (SELECT 1 FROM refs r
                             WHERE r.item_id = i.id AND r.kind = 'file' AND r.value = ?3)
              ORDER BY i.id",
        )?;
        let found: Vec<(i64, Option<i64>)> = stmt
            .query_map(rusqlite::params![kind, title, source.trim()], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let free: Vec<&(i64, Option<i64>)> =
            found.iter().filter(|(id, _)| !taken.contains(id)).collect();
        let same_parent = free.iter().find(|(_, p)| *p == parent);
        Ok(same_parent.or(free.first()).map(|(id, _)| *id))
    }

    /// Whether item `id`, found already there for an entry the file
    /// checks, is one an earlier import of `source` left open (#278):
    /// open work with `source` as a file reference, never closed. One
    /// closed and reopened since was reopened on purpose, and work that
    /// someone started or blocked is theirs: the check mark does not
    /// close them.
    fn left_open_by_import(&self, id: i64, source: &str) -> Result<bool> {
        Ok(self.connection().query_row(
            "SELECT EXISTS (
               SELECT 1 FROM items i
                WHERE i.id = ?1 AND i.status = 'open' AND i.kind IN ('task','bug','debt')
                  AND EXISTS (SELECT 1 FROM refs r
                               WHERE r.item_id = i.id AND r.kind = 'file' AND r.value = ?2)
                  AND NOT EXISTS (SELECT 1 FROM events e
                                   WHERE e.target_type = 'item' AND e.target_id = ?3
                                     AND e.field = 'status'
                                     AND e.new_value IN ('done','discarded')
                                     AND e.reverted_at IS NULL))",
            rusqlite::params![id, source.trim(), id.to_string()],
            |r| r.get(0),
        )?)
    }

    /// Closes item `id`, which `source` checks as done. A checked box
    /// says only that it was done (#225); done goes through in_progress
    /// (#229), and work waiting on another item does not start: then it
    /// stays open, and what it waits on comes back.
    fn close_checked(&mut self, id: i64, source: &str) -> Result<Option<String>> {
        if let Some(why) = crate::store::waiting_reason(self.connection(), id)? {
            return Ok(Some(why));
        }
        let how = format!("checked as done in {source} when it was imported");
        self.set_status(id, Status::InProgress, None)?;
        let kept = Kept::Nothing(format!("imported from {source}: only the check mark"));
        // Done before it was imported: no review to wait for (#553).
        self.finish(id, Some(&how), Some(&kept), true)?;
        Ok(None)
    }

    /// The note titled `title` an import of `source` wrote: a handoff or a
    /// brief kept as one, which importing the file again does not write
    /// twice in any form.
    fn kept_note(&self, title: &str, source: &str) -> Result<Option<i64>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT i.id FROM items i
                  WHERE i.kind = 'note' AND lower(i.title) = lower(?1)
                    AND EXISTS (SELECT 1 FROM refs r
                                 WHERE r.item_id = i.id AND r.kind = 'file' AND r.value = ?2)
                  ORDER BY i.id LIMIT 1",
                rusqlite::params![title, source.trim()],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Writes `body`, from `source`, as a note titled `title`: what the
    /// start of a session cannot hold (#279).
    fn keep_as_note(&mut self, title: String, body: String, source: &str) -> Result<i64> {
        let mut new = NewItem::new(Kind::Note, title);
        new.body = Some(body);
        new.refs = vec![(RefKind::File, source.to_owned())];
        new.tags = vec![crate::topics::IMPORTED.to_owned()];
        self.create_item(new)
    }

    /// Writes the decision `new` an import of `source` brings (#668). While
    /// the project has an objective, it is checked against it by `check`
    /// first, as the creation of a decision is, and written in one
    /// transaction with its question to the owner when the check asks one
    /// ([`Store::create_checked_decision`]); a check that did not run, no
    /// `check` at all, or an objective changed meanwhile (set while there
    /// was none included: the write reads it again) stops the import
    /// there, an error: what came before stays, and importing the file
    /// again goes on from it. No decision comes in unchecked while there
    /// is an objective (the owner's answer of 20/12/2026: `nomd import-md`
    /// with no judge gives a check that puts each one to the owner).
    fn import_decision(
        &mut self,
        new: NewItem,
        source: &str,
        check: Option<&mut DecisionCheck<'_>>,
        report: &mut ImportReport,
    ) -> Result<i64> {
        // Read before the check, which may wait on the network: the write
        // refuses it if it changed meanwhile.
        let objective = self.objective()?;
        let title = new.title.clone();
        let stop = |why: &str| {
            Error::invalid(format!(
                "{source}: the decision \"{title}\" was not imported, nor what follows it: {why}. \
                 What came before it is imported: import the file again to go on"
            ))
        };
        let ask = match (&objective, check) {
            (None, _) => None,
            (Some(o), Some(check)) => check(o, &new.title, new.body.as_deref()).map_err(|why| {
                stop(&format!(
                    "its check against the project objective did not run ({why}), and a \
                     decision that diverges from the objective is the owner's to settle: one \
                     not read against it is not imported"
                ))
            })?,
            (Some(_), None) => {
                return Err(stop(
                    "nothing was given to check it against the project objective, and a \
                     decision that diverges from the objective is the owner's to settle: one \
                     not read against it is not imported",
                ));
            }
        };
        let (id, task) = self
            .create_checked_decision(new, objective.as_deref(), ask)
            .map_err(|e| match e {
                Error::Invalid(why) => stop(&why),
                e => e,
            })?;
        if let Some(task) = task {
            report.asked.push((id, task));
        }
        Ok(id)
    }

    /// Writes the entries of one file. `source` is recorded as a file
    /// reference of each item. With nothing to check a decision against
    /// the project objective, one while there is an objective stops the
    /// import ([`Store::import_entries_checked`]).
    pub fn import_entries(&mut self, source: &str, entries: &[Entry]) -> Result<ImportReport> {
        self.import_entries_checked(source, entries, None)
    }

    /// [`Store::import_entries`], each decision, while the project has an
    /// objective, put through `check` before it is written (#668: one that
    /// diverges from it is the owner's to settle): a judge reading it
    /// against the objective, or one that reads nothing and asks the owner
    /// about every decision.
    /// A check that does not run, none given while there is an objective,
    /// or an objective that changes while one runs, stops the import there,
    /// an error: what came before stays, and importing the file again goes
    /// on from it.
    pub fn import_entries_checked(
        &mut self,
        source: &str,
        entries: &[Entry],
        mut check: Option<&mut DecisionCheck<'_>>,
    ) -> Result<ImportReport> {
        // A markdown file may hold a key: it comes in masked (#169), not
        // refused, or one secret would stop the whole import.
        let entries: Vec<Entry> = entries.iter().map(Entry::masked).collect();
        let entries = entries.as_slice();
        let mut report = ImportReport::default();
        let mut ids: Vec<Option<i64>> = vec![None; entries.len()];
        // The items each entry stands for, created or found: one item is
        // never two entries (#276).
        let mut taken: HashSet<i64> = HashSet::new();
        let mut to_close: Vec<i64> = Vec::new();

        for (n, e) in entries.iter().enumerate() {
            match e {
                Entry::Item {
                    kind,
                    title,
                    body,
                    done,
                    parent,
                } => {
                    let parent_id = parent.and_then(|p| ids[p]);
                    if let Some(id) =
                        self.imported_before(*kind, title, source, parent_id, &taken)?
                    {
                        taken.insert(id);
                        ids[n] = Some(id);
                        report.skipped += 1;
                        // Checked, and left open by an import that could
                        // not close it then (#278): closed now.
                        if *done && self.left_open_by_import(id, source)? {
                            to_close.push(id);
                        }
                        continue;
                    }
                    let mut new = NewItem::new(*kind, title.clone());
                    new.body = body.clone();
                    new.parent_id = parent_id;
                    new.refs = vec![(RefKind::File, source.to_owned())];
                    new.tags = vec![crate::topics::IMPORTED.to_owned()];
                    // A parent closed in the database refuses open children.
                    if let Some(p) = new.parent_id
                        && self.get_item(p)?.status.is_closed()
                    {
                        new.parent_id = None;
                    }
                    let id = if *kind == Kind::Decision {
                        match self.import_decision(new, source, check.as_deref_mut(), &mut report) {
                            Ok(id) => id,
                            Err(e) => return Err(self.stopped(source, to_close, report, e)),
                        }
                    } else {
                        self.create_item(new)?
                    };
                    taken.insert(id);
                    ids[n] = Some(id);
                    if *done {
                        to_close.push(id);
                    }
                    report.items += 1;
                }
                Entry::Rule { text } => {
                    let exists: bool = self.connection().query_row(
                        "SELECT EXISTS (SELECT 1 FROM rules WHERE text = ?1)",
                        [text],
                        |r| r.get(0),
                    )?;
                    if exists {
                        report.skipped += 1;
                        continue;
                    }
                    self.create_rule("project", text, true)?;
                    report.rules += 1;
                }
                // Read whole at the start of every session: one that does
                // not fit there is kept as a note, not refused (#279), or
                // the import would stop halfway.
                Entry::Handoff { summary, next_step } => {
                    let external = format!("import:{source}");
                    let exists: bool = self.connection().query_row(
                        "SELECT EXISTS (SELECT 1 FROM sessions WHERE external_id = ?1)",
                        [&external],
                        |r| r.get(0),
                    )?;
                    let title =
                        title_and_body(&format!("Handoff imported from {}", name(source))).0;
                    if exists || self.kept_note(&title, source)?.is_some() {
                        report.skipped += 1;
                        continue;
                    }
                    if self
                        .record_handoff_apart_if_fits(Some(&external), summary, next_step)?
                        .is_some()
                    {
                        report.handoffs += 1;
                        continue;
                    }
                    let id =
                        self.keep_as_note(title, format!("{summary}\n\n{next_step}"), source)?;
                    taken.insert(id);
                    report.items += 1;
                    report.as_notes.push(AsNote {
                        id,
                        what: "handoff",
                    });
                }
                // A brief already written is not replaced.
                Entry::Brief { text } => {
                    // Titled as a brief too long for any session is.
                    let title = title_and_body(stem(source)).0;
                    if self.brief()?.is_some() || self.kept_note(&title, source)?.is_some() {
                        report.skipped += 1;
                        continue;
                    }
                    if self.set_brief_if_fits(text)?.is_some() {
                        report.brief = true;
                        continue;
                    }
                    let id = self.keep_as_note(title, text.clone(), source)?;
                    taken.insert(id);
                    report.items += 1;
                    report.as_notes.push(AsNote { id, what: "brief" });
                }
            }
        }
        self.close_all_checked(source, to_close, &mut report)?;
        Ok(report)
    }

    /// Closes the items in `to_close`, written or found by an import of
    /// `source` in the file's order, that the file checks as done. Children
    /// first: a parent closes after what is under it. Then, while a round
    /// closes something, again what waited in it: a checked item may wait
    /// on one the file checks after it (B blocks A, a link made since an
    /// earlier import, and the file checks B, then A), which closes later
    /// in the round (review of 508816d). One that still waits (a checked
    /// task over an unchecked subtask) stays open and is told in `report`,
    /// with what it waits on once the rest closed, and the rest closes
    /// (#278): the items are all written by now, so stopping at one would
    /// leave the checked ones before it open.
    fn close_all_checked(
        &mut self,
        source: &str,
        to_close: Vec<i64>,
        report: &mut ImportReport,
    ) -> Result<()> {
        let mut round: Vec<i64> = to_close.into_iter().rev().collect();
        loop {
            let mut waiting: Vec<LeftOpen> = Vec::new();
            let mut closed = false;
            for id in round {
                let item = self.get_item(id)?;
                if item.status.is_closed() {
                    continue;
                }
                match self.close_checked(id, source)? {
                    None => {
                        report.closed += 1;
                        closed = true;
                    }
                    Some(waits_on) => waiting.push(LeftOpen {
                        id,
                        title: item.title,
                        waits_on,
                    }),
                }
            }
            if !closed || waiting.is_empty() {
                // In the file's order.
                report.left_open.extend(waiting.into_iter().rev());
                return Ok(());
            }
            round = waiting.into_iter().map(|l| l.id).collect();
        }
    }

    /// What an import of `source` that stops at a decision (`e`: its check
    /// did not run, or the objective changed while it ran) returns, once
    /// the items it wrote or found before it that the file checks
    /// (`to_close`) are closed, as they would be at the end (review of
    /// 64f7f76): what came before the decision is imported, and importing
    /// the file again would stop at the decision again, leaving them open
    /// for as long as its check fails. Every checkbox of a file is an entry
    /// before its sections, so none of them waits on what the stop left out.
    /// The refusal says what came of what was before it, which the report
    /// would have said; another error (the database's) goes on as it is,
    /// with nothing closed.
    fn stopped(
        &mut self,
        source: &str,
        to_close: Vec<i64>,
        mut report: ImportReport,
        e: Error,
    ) -> Error {
        let why = match e {
            Error::Invalid(why) => why,
            e => return e,
        };
        if let Err(closing) = self.close_all_checked(source, to_close, &mut report) {
            return Error::invalid(format!(
                "{why}. Closing what it checks before the decision failed too: {closing}"
            ));
        }
        let mut before = Vec::new();
        if report.closed > 0 {
            before.push(format!("{} item(s) closed as checked", report.closed));
        }
        for l in &report.left_open {
            before.push(format!("#{} checked but left open ({})", l.id, l.waits_on));
        }
        for (decision, task) in &report.asked {
            before.push(format!(
                "decision #{decision} went to the owner: task #{task} waits on them \
                 (awaiting_owner)"
            ));
        }
        if before.is_empty() {
            return Error::Invalid(why);
        }
        Error::invalid(format!("{why}. Before it: {}", before.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_by_name() {
        assert_eq!(classify("CLAUDE.md"), FileClass::Rules);
        assert_eq!(classify("TODO.md"), FileClass::List(Kind::Task));
        assert_eq!(classify("TECH_DEBT.md"), FileClass::List(Kind::Debt));
        assert_eq!(classify("HANDOFF.md"), FileClass::Handoff);
        assert_eq!(
            classify("decisions.md"),
            FileClass::Sections(Kind::Decision)
        );
        assert_eq!(classify("MEMORY.md"), FileClass::Sections(Kind::Note));
        assert_eq!(classify("projectbrief.md"), FileClass::Brief);
    }

    /// #356: a name with words of two classes is the first of them in the
    /// table at the top of the module.
    #[test]
    fn classify_takes_the_first_class_the_name_has_a_word_of() {
        for (source, class) in [
            ("docs/api-overview.md", FileClass::Brief),
            ("rules-overview.md", FileClass::Brief),
            ("agents-status.md", FileClass::Rules),
            ("debt-status.md", FileClass::Handoff),
            ("bug-debt.md", FileClass::List(Kind::Debt)),
            ("dívida.md", FileClass::List(Kind::Debt)),
            ("todo-bugs.md", FileClass::List(Kind::Bug)),
            ("tarefas-decisions.md", FileClass::List(Kind::Task)),
            ("adr/0001-overview.md", FileClass::Sections(Kind::Decision)),
        ] {
            assert_eq!(classify(source), class, "{source}");
        }
    }

    /// #597: the ADRs of adr-tools have no word for a decision in their
    /// names, only in their folder's.
    #[test]
    fn classify_by_folder_where_the_name_does_not_say() {
        let decision = FileClass::Sections(Kind::Decision);
        let note = FileClass::Sections(Kind::Note);
        for source in [
            "adr/0001-use-sqlite.md",
            "doc/adr/0004-session-tokens.md",
            "docs/Architecture-Decisions/backend/0002-task-queue.md",
            "docs/decisões/usar-sqlite.md",
        ] {
            assert_eq!(classify(source), decision, "{source}");
        }
        // The name, where it says something.
        assert_eq!(classify("adr/TODO.md"), FileClass::List(Kind::Task));
        for source in [
            "adr/README.md",
            "adr/index.md",
            "adr/template.md",
            "adriano/0001-use-sqlite.md",
            "docs/0001-use-sqlite.md",
            "0001-use-sqlite.md",
        ] {
            assert_eq!(classify(source), note, "{source}");
        }
        // Outside the project: only the folder the file is in.
        let root = if cfg!(windows) { "C:/" } else { "/" };
        assert_eq!(classify(&format!("{root}x/adr/0001-a.md")), decision);
        assert_eq!(classify(&format!("{root}decisions/x/0001-a.md")), note);
    }

    #[test]
    fn a_brief_file_becomes_the_brief_unless_too_long() {
        let md = "# Project\n\nA tracker for agents.\n\n- [ ] write docs\n";
        let e = parse(FileClass::Brief, "projectbrief", md);
        assert_eq!(
            e[1],
            Entry::Brief {
                text: "# Project\n\nA tracker for agents.".into()
            }
        );
        assert!(matches!(&e[0], Entry::Item { title, .. } if title == "write docs"));

        let long = "x".repeat(crate::store::BRIEF_MAX_CHARS + 1);
        let e = parse(FileClass::Brief, "projectbrief", &long);
        assert!(matches!(
            &e[0],
            Entry::Item {
                kind: Kind::Note,
                ..
            }
        ));

        let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
        let entries = parse(FileClass::Brief, "projectbrief", md);
        assert!(s.import_entries("projectbrief.md", &entries).unwrap().brief);
        // Imported again, or over a brief already written: kept as it is.
        let again = s.import_entries("projectbrief.md", &entries).unwrap();
        assert!(!again.brief);
        assert_eq!(
            s.brief().unwrap().as_deref(),
            Some("# Project\n\nA tracker for agents.")
        );
    }

    #[test]
    fn todo_list_with_nesting_and_done_section() {
        let md = "# TODO\n\n- [ ] Parser\n  - [x] Lexer\n  - [ ] AST\n- plain bullet\n\n## Done\n\n- Setup CI\n";
        let e = parse(FileClass::List(Kind::Task), "TODO", md);
        let items: Vec<(&str, bool, Option<usize>)> = e
            .iter()
            .map(|e| match e {
                Entry::Item {
                    title,
                    done,
                    parent,
                    ..
                } => (title.as_str(), *done, *parent),
                _ => panic!("{e:?}"),
            })
            .collect();
        assert_eq!(
            items,
            [
                ("Parser", false, None),
                ("Lexer", true, Some(0)),
                ("AST", false, Some(0)),
                ("plain bullet", false, None),
                ("Setup CI", true, None),
            ]
        );
    }

    #[test]
    fn notes_by_section_and_checkboxes_anywhere() {
        let md =
            "intro line\n\n## Banco\n\nUsa WAL.\n- [ ] medir checkpoint\n\n## Busca\n\nFTS5.\n";
        let e = parse(FileClass::Sections(Kind::Note), "MEMORY", md);
        assert_eq!(e.len(), 4, "{e:?}");
        assert!(
            matches!(&e[0], Entry::Item { kind: Kind::Task, title, .. } if title == "medir checkpoint")
        );
        assert!(
            matches!(&e[1], Entry::Item { kind: Kind::Note, title, body: Some(b), .. } if title == "MEMORY" && b == "intro line")
        );
        assert!(
            matches!(&e[2], Entry::Item { title, body: Some(b), .. } if title == "Banco" && b == "Usa WAL.")
        );
        assert!(matches!(&e[3], Entry::Item { title, .. } if title == "Busca"));
    }

    const ADRS: &str = "# ADR-001: Use SQLite\n\n## Context\n\nOne file.\n\n## Decision\n\n\
        SQLite with WAL.\n\n## Consequences\n\nNo server.\n\n\
        # ADR-002: Use FTS5\n\n## Context\n\nSearch speed matters.\n\n## Decision\n\nFTS5.\n\n\
        ## Consequences\n\nTriggers keep it in sync.\n\n## Alternatives\n\nTantivy.\n";

    /// #276: the sections of each ADR keep its title, and a heading only
    /// one ADR has keeps its own.
    #[test]
    fn a_repeated_section_heading_is_titled_with_the_heading_above_it() {
        let e = parse(FileClass::Sections(Kind::Decision), "decisions", ADRS);
        let titles: Vec<(&str, &str)> = e
            .iter()
            .map(|e| match e {
                Entry::Item {
                    title,
                    body: Some(b),
                    ..
                } => (title.as_str(), b.as_str()),
                _ => panic!("{e:?}"),
            })
            .collect();
        assert_eq!(
            titles,
            [
                ("ADR-001: Use SQLite > Context", "One file."),
                ("ADR-001: Use SQLite > Decision", "SQLite with WAL."),
                ("ADR-001: Use SQLite > Consequences", "No server."),
                ("ADR-002: Use FTS5 > Context", "Search speed matters."),
                ("ADR-002: Use FTS5 > Decision", "FTS5."),
                (
                    "ADR-002: Use FTS5 > Consequences",
                    "Triggers keep it in sync."
                ),
                ("Alternatives", "Tantivy."),
            ]
        );
    }

    fn items(s: &Store) -> Vec<(i64, String, Option<String>, Option<i64>)> {
        let mut stmt = s
            .connection()
            .prepare("SELECT id, title, body, parent_id FROM items ORDER BY id")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    /// #276: a title the file repeats is not skipped as already there
    /// because of the item made a moment before by the same import; a
    /// second import still adds nothing.
    #[test]
    fn a_title_repeated_in_the_file_is_two_items_and_importing_again_adds_none() {
        let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
        let todo = "- [ ] Parser\n  - [ ] Testes\n- [ ] Docs\n  - [ ] Testes\n    - [ ] Exemplos\n";
        let e = parse(FileClass::List(Kind::Task), "TODO", todo);
        let r = s.import_entries("TODO.md", &e).unwrap();
        assert_eq!((r.items, r.skipped), (5, 0), "{r:?}");
        let got = items(&s);
        let parents: Vec<(&str, Option<i64>)> =
            got.iter().map(|(_, t, _, p)| (t.as_str(), *p)).collect();
        assert_eq!(
            parents,
            [
                ("Parser", None),
                ("Testes", Some(1)),
                ("Docs", None),
                ("Testes", Some(3)),
                ("Exemplos", Some(4)),
            ]
        );

        // Two sections of the same title with nothing above them to tell
        // them apart: two notes, each with its text.
        let notes = "## Banco\n\nUsa WAL.\n\n## Banco\n\nCheckpoint a cada 1000 páginas.\n";
        let e = parse(FileClass::Sections(Kind::Note), "MEMORY", notes);
        let r = s.import_entries("MEMORY.md", &e).unwrap();
        assert_eq!((r.items, r.skipped), (2, 0), "{r:?}");

        let e = parse(FileClass::Sections(Kind::Decision), "decisions", ADRS);
        let r = s.import_entries("decisions.md", &e).unwrap();
        assert_eq!((r.items, r.skipped), (7, 0), "{r:?}");
        let bodies: Vec<String> = items(&s).into_iter().filter_map(|i| i.2).collect();
        for text in ["Checkpoint a cada", "Search speed", "Triggers keep it"] {
            assert!(
                bodies.iter().any(|b| b.contains(text)),
                "{text}: {bodies:?}"
            );
        }

        // Again, with the tasks in another order and a new subtask under
        // the second Testes: it hangs on the Testes of its own parent.
        let before = items(&s).len();
        let todo = "- [ ] Docs\n  - [ ] Testes\n    - [ ] Exemplos\n    - [ ] Integração\n\
                    - [ ] Parser\n  - [ ] Testes\n";
        let e = parse(FileClass::List(Kind::Task), "TODO", todo);
        let r = s.import_entries("TODO.md", &e).unwrap();
        assert_eq!((r.items, r.skipped), (1, 5), "{r:?}");
        let new = items(&s).pop().unwrap();
        assert_eq!((new.1.as_str(), new.3), ("Integração", Some(4)));
        for (file, stem, text, kind) in [
            ("MEMORY.md", "MEMORY", notes, Kind::Note),
            ("decisions.md", "decisions", ADRS, Kind::Decision),
        ] {
            let e = parse(FileClass::Sections(kind), stem, text);
            let r = s.import_entries(file, &e).unwrap();
            assert_eq!(r.items, 0, "{file}: {r:?}");
            assert_eq!(r.skipped, e.len(), "{file}: {r:?}");
        }
        assert_eq!(items(&s).len(), before + 1);
    }

    /// #278: a checked task over an unchecked subtask stays open, named
    /// with what it waits on, and the rest closes; once the subtask is
    /// checked, importing again closes both. An item closed and reopened
    /// since, one someone started, or one with the title but from another
    /// file is left as it is.
    #[test]
    fn a_checked_parent_over_open_work_stays_open_and_the_rest_closes() {
        use Status::{Done, InProgress, Open};
        let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
        let status = |s: &Store, id: i64| s.get_item(id).unwrap().status;
        let statuses = |s: &Store| (1..=5).map(|id| status(s, id)).collect::<Vec<_>>();
        let tasks = |text: &str| parse(FileClass::List(Kind::Task), "TODO", text);
        let todo =
            "- [x] Alpha done\n- [x] Beta done\n- [ ] Gamma open\n- [x] Parser\n  - [ ] AST\n";
        let r = s.import_entries("TODO.md", &tasks(todo)).unwrap();
        assert_eq!((r.items, r.closed), (5, 2), "{r:?}");
        assert_eq!(
            r.left_open,
            [LeftOpen {
                id: 4,
                title: "Parser".into(),
                waits_on: "open work under it: #5".into(),
            }]
        );
        assert_eq!(statuses(&s), [Done, Done, Open, Open, Open]);

        // Nothing new in the file: nothing more closes, the same is told.
        let r = s.import_entries("TODO.md", &tasks(todo)).unwrap();
        assert_eq!((r.items, r.skipped, r.closed), (0, 5, 0), "{r:?}");
        assert_eq!(r.left_open.len(), 1, "{r:?}");

        // The subtask checked: it closes, then the parent over it.
        let todo = todo.replace("  - [ ] AST", "  - [x] AST");
        let r = s.import_entries("TODO.md", &tasks(&todo)).unwrap();
        assert_eq!((r.items, r.skipped, r.closed), (0, 5, 2), "{r:?}");
        assert!(r.left_open.is_empty(), "{r:?}");
        assert_eq!(statuses(&s), [Done, Done, Open, Done, Done]);

        // Reopened on purpose, or started: the check mark is old news.
        s.set_status(1, Open, None).unwrap();
        s.set_status(3, InProgress, None).unwrap();
        let todo = todo.replace("[ ] Gamma", "[x] Gamma");
        let r = s.import_entries("TODO.md", &tasks(&todo)).unwrap();
        assert_eq!((r.items, r.skipped, r.closed), (0, 5, 0), "{r:?}");
        assert_eq!(statuses(&s), [Open, Done, InProgress, Done, Done]);

        // The same title checked in another file is not that file's item:
        // it is one of its own, closed (#478).
        let r = s
            .import_entries("BACKLOG.md", &tasks("- [x] Alpha done\n"))
            .unwrap();
        assert_eq!((r.items, r.skipped, r.closed), (1, 0, 1), "{r:?}");
        assert_eq!((status(&s, 1), status(&s, 6)), (Open, Done));
    }

    /// #668 (review of 64f7f76): an import that stops at a decision whose
    /// check did not run still closes what the file checks before it, and
    /// says what came of it; importing again, once the check runs, goes on.
    #[test]
    fn an_import_stopped_at_a_decision_closes_what_it_checks_before_it() {
        use crate::{Choice, OwnerQuestion};
        let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
        s.set_objective("A local memory for any harness.").unwrap();
        let md = "- [x] Write the parser\n- [ ] Write the docs\n\n\
                  ## Only Claude Code is supported\n\nCodex is refused.\n\n\
                  ## Items live in SQLite\n\nOne file, no server.\n";
        let entries = parse(FileClass::Sections(Kind::Decision), "decisions", md);
        // The first decision diverges; the check of the second fails.
        let mut calls = 0;
        let mut failing = |_: &str, _: &str, _: Option<&str>| {
            calls += 1;
            if calls > 1 {
                return Err("no answer in 10 s".to_owned());
            }
            let ask: AskOwner<'static> = Box::new(|id| OwnerQuestion {
                title: format!("Decision #{id} diverges from the project objective"),
                body: "What it says against the objective.".into(),
                question: format!("Does #{id} hold?"),
                choices: ["Keep it", "Discard it"]
                    .map(|l| Choice {
                        label: l.into(),
                        text: None,
                        wait: false,
                    })
                    .into(),
            });
            Ok(Some(ask))
        };
        let err = s
            .import_entries_checked("decisions.md", &entries, Some(&mut failing))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(
                "the decision \"Items live in SQLite\" was not imported, nor what follows it: its \
                 check against the project objective did not run (no answer in 10 s)"
            ),
            "{err}"
        );
        assert!(
            err.ends_with(
                "Before it: 1 item(s) closed as checked; decision #3 went to the owner: task #4 \
                 waits on them (awaiting_owner)"
            ),
            "{err}"
        );
        let status = |s: &Store, id: i64| s.get_item(id).unwrap().status;
        assert_eq!(
            (1..=4).map(|id| status(&s, id)).collect::<Vec<_>>(),
            [
                Status::Done,
                Status::Open,
                Status::Open,
                Status::AwaitingOwner
            ]
        );
        assert_eq!(s.get_item(1).unwrap().title, "Write the parser");

        // The check runs: the rest comes in, nothing closes twice.
        let mut agreeing = |_: &str, _: &str, _: Option<&str>| Ok(None);
        let r = s
            .import_entries_checked("decisions.md", &entries, Some(&mut agreeing))
            .unwrap();
        assert_eq!((r.items, r.skipped, r.closed), (1, 3, 0), "{r:?}");
        assert!(r.asked.is_empty(), "{r:?}");
        assert_eq!(s.get_item(5).unwrap().title, "Items live in SQLite");
    }

    /// #668 (the owner's answer of 20/12/2026 on the review of 508816d): no
    /// decision comes in unchecked while there is an objective. An import
    /// with nothing to check it stops at it, what the file checks before
    /// it closed; with no objective, it comes in.
    #[test]
    fn an_import_with_no_check_stops_at_a_decision_while_there_is_an_objective() {
        let md = "- [x] Write the parser\n\n## Items live in SQLite\n\nOne file, no server.\n";
        let entries = parse(FileClass::Sections(Kind::Decision), "decisions", md);
        let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
        s.set_objective("A local memory for any harness.").unwrap();
        let err = s
            .import_entries("decisions.md", &entries)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(
                "the decision \"Items live in SQLite\" was not imported, nor what follows it: \
                 nothing was given to check it against the project objective"
            ) && err.ends_with("Before it: 1 item(s) closed as checked"),
            "{err}"
        );
        assert_eq!(s.get_item(1).unwrap().status, Status::Done);
        assert!(s.get_item(2).is_err(), "the decision came in unchecked");
        let mut none = Store::open_in_memory(crate::Actor::default()).unwrap();
        let r = none.import_entries("decisions.md", &entries).unwrap();
        assert_eq!((r.items, r.closed), (2, 1), "{r:?}");
    }

    /// Review of 508816d: a heading that denies "done" is not a done
    /// heading, and an empty box is open whatever the heading above it says.
    #[test]
    fn a_heading_that_denies_done_and_an_empty_box_close_nothing() {
        for h in [
            "Done",
            "DONE ✅",
            "Feito",
            "Concluídas",
            "Already-done",
            "Finished work",
            "Completed",
            "Prontos",
        ] {
            assert!(is_done_heading(h), "{h}");
        }
        for h in [
            "Not done",
            "Not yet done",
            "Não concluído",
            "Não está pronto",
            "nao feito",
            "To be done",
            "A ser feito",
            "Being done",
            "Undone",
            "Unfinished",
            "Abandoned",
            "Conclusão",
            "A concluir",
            "Next",
        ] {
            assert!(!is_done_heading(h), "{h}");
        }

        let done = |class: FileClass, md: &str| -> Vec<(String, bool)> {
            parse(class, "file", md)
                .into_iter()
                .filter_map(|e| match e {
                    Entry::Item {
                        kind: Kind::Task,
                        title,
                        done,
                        ..
                    } => Some((title, done)),
                    _ => None,
                })
                .collect()
        };
        let todo = "## Not done\n\n- Alpha\n- [x] Beta\n\n## Done\n\n- Gamma\n- [ ] Delta\n";
        assert_eq!(
            done(FileClass::List(Kind::Task), todo),
            [
                ("Alpha".into(), false),
                ("Beta".into(), true),
                ("Gamma".into(), true),
                ("Delta".into(), false),
            ]
        );
        // In a file of sections a heading is a title, and its boxes say
        // themselves whether they are done.
        let decisions = "## Not done\n\n- [ ] Write it\n\nText.\n\n\
                         ## Deploys are done by CI\n\n- [ ] Move the secrets\n\nText.\n";
        assert_eq!(
            done(FileClass::Sections(Kind::Decision), decisions),
            [
                ("Write it".into(), false),
                ("Move the secrets".into(), false)
            ]
        );
    }

    /// Review of 508816d: an import that stops at the decision `## Not
    /// done` leaves open the empty box under it, which the file does not
    /// check.
    #[test]
    fn an_import_stopped_under_a_not_done_heading_closes_no_empty_box() {
        let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
        s.set_objective("A local memory for any harness.").unwrap();
        let md = "## Not done\n\n- [ ] Write the docs\n\nThe docs wait for the parser.\n";
        let entries = parse(FileClass::Sections(Kind::Decision), "decisions", md);
        let mut failing = |_: &str, _: &str, _: Option<&str>| {
            Err::<Option<AskOwner<'static>>, String>("down".to_owned())
        };
        let err = s
            .import_entries_checked("decisions.md", &entries, Some(&mut failing))
            .unwrap_err()
            .to_string();
        assert!(!err.contains("Before it"), "{err}");
        let task = s.get_item(1).unwrap();
        assert_eq!(
            (task.title.as_str(), task.status),
            ("Write the docs", Status::Open)
        );
    }

    /// Review of 508816d: an item that waits on another the file checks
    /// after it closes once that one does, in the same import, stopped at a
    /// decision or not.
    #[test]
    fn a_checked_item_waiting_on_one_checked_after_it_closes_too() {
        use crate::model::LinkKind;
        let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
        s.set_objective("A local memory for any harness.").unwrap();
        let md = "- [ ] Write the parser\n- [ ] Write the docs\n\n\
                  ## Items live in SQLite\n\nOne file, no server.\n";
        let mut failing = |_: &str, _: &str, _: Option<&str>| {
            Err::<Option<AskOwner<'static>>, String>("down".to_owned())
        };
        let mut import = |s: &mut Store, md: &str| {
            let entries = parse(FileClass::Sections(Kind::Decision), "decisions", md);
            s.import_entries_checked("decisions.md", &entries, Some(&mut failing))
                .unwrap_err()
                .to_string()
        };
        import(&mut s, md);
        // Linked since: the docs wait on the parser, checked before them.
        s.link(1, LinkKind::Blocks, 2).unwrap();
        let err = import(&mut s, &md.replace("[ ]", "[x]"));
        assert!(
            err.ends_with("Before it: 2 item(s) closed as checked"),
            "{err}"
        );
        let status = |s: &Store, id: i64| s.get_item(id).unwrap().status;
        assert_eq!((status(&s, 1), status(&s, 2)), (Status::Done, Status::Done));

        // The same in an import that goes to its end.
        let todo = "- [ ] Test it\n- [ ] Ship it\n";
        let tasks = |md: &str| parse(FileClass::List(Kind::Task), "TODO", md);
        s.import_entries("TODO.md", &tasks(todo)).unwrap();
        s.link(3, LinkKind::Blocks, 4).unwrap();
        let r = s
            .import_entries("TODO.md", &tasks(&todo.replace("[ ]", "[x]")))
            .unwrap();
        assert_eq!(r.closed, 2, "{r:?}");
        assert!(r.left_open.is_empty(), "{r:?}");
    }

    /// An ADR per file, as adr-tools writes them.
    const ADR_1: &str = "# 1. Use SQLite\n\nDate: 2026-12-01\n\n## Status\n\nAccepted\n\n\
        ## Context\n\nOne file, no server.\n\n## Decision\n\nSQLite with WAL.\n";
    const ADR_2: &str = "# 2. Use FTS5\n\nDate: 2026-12-02\n\n## Status\n\nAccepted\n\n\
        ## Context\n\nOffline relevance matters.\n\n## Decision\n\nFTS5 with triggers.\n";

    /// #478: the one level-1 heading of a file names every section under
    /// it; a section before it, or in a file with more than one, keeps its
    /// own heading unless the file repeats it (#276).
    #[test]
    fn the_one_title_of_a_file_names_the_sections_under_it() {
        let titles = |stem: &str, md: &str| -> Vec<String> {
            parse(FileClass::Sections(Kind::Decision), stem, md)
                .iter()
                .map(|e| item(e).0.to_owned())
                .collect()
        };
        assert_eq!(
            titles("0001-use-sqlite", ADR_1),
            [
                "1. Use SQLite",
                "1. Use SQLite > Status",
                "1. Use SQLite > Context",
                "1. Use SQLite > Decision",
            ]
        );
        let md = "Intro.\n\n## Antes\n\nTexto.\n\n# Memory\n\n## Banco\n\nUsa WAL.\n";
        assert_eq!(titles("MEMORY", md), ["MEMORY", "Antes", "Memory > Banco"]);
        // Two level-1 headings: only what the file repeats (#276).
        let e = parse(FileClass::Sections(Kind::Decision), "decisions", ADRS);
        assert_eq!(item(&e[6]).0, "Alternatives");
        // One heading, of level 1 only: it is the section.
        assert_eq!(titles("MEMORY", "# Banco\n\nUsa WAL.\n"), ["Banco"]);
    }

    /// #613: under a long level-1 heading, the cut takes from it, not from
    /// the name of the section, and the body has the whole title.
    #[test]
    fn a_long_title_above_leaves_the_name_of_the_section() {
        let h1 = "ação ".repeat(30).trim().to_owned();
        let md = format!("# {h1}\n\n## Status\n\nAccepted.\n\n## Context\n\nOffline.\n");
        let e = parse(FileClass::Sections(Kind::Decision), "0001", &md);
        assert_eq!(e.len(), 2);
        for (e, name, text) in [
            (&e[0], "Status", "Accepted."),
            (&e[1], "Context", "Offline."),
        ] {
            let (title, body, ..) = item(e);
            assert!(title.chars().count() <= TITLE_MAX, "{title}");
            assert!(title.starts_with("ação ação"), "{title}");
            assert!(title.ends_with(&format!("ação… > {name}")), "{title}");
            assert_eq!(body, Some(format!("{h1} > {name}\n\n{text}").as_str()));
        }
        let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
        for want in [(2, 0), (0, 2)] {
            let r = s.import_entries("doc/adr/0001.md", &e).unwrap();
            assert_eq!((r.items, r.skipped), want);
        }

        // Both long: each keeps its start. A short one above stays whole.
        let long = "word ".repeat(40);
        let (t, full) = section_title(&h1, long.trim());
        assert!(t.chars().count() <= TITLE_MAX, "{t}");
        assert!(
            t.starts_with("ação ação") && t.contains("… > word word"),
            "{t}"
        );
        assert_eq!(full, Some(format!("{h1} > {}", long.trim())));
        let (t, _) = section_title("Use SQLite", long.trim());
        assert!(t.chars().count() <= TITLE_MAX, "{t}");
        assert!(
            t.starts_with("Use SQLite > word") && t.ends_with("word…"),
            "{t}"
        );
        // No space to cut at, and a title that just fits.
        let (t, _) = section_title(&"x".repeat(200), &"y".repeat(200));
        assert_eq!(t.chars().count(), TITLE_MAX);
        let (t, full) = section_title(&"x".repeat(TITLE_MAX - 9), "Status");
        assert_eq!((t.chars().count(), full), (TITLE_MAX, None));
    }

    /// #478: a section is already there only when an import of the same
    /// file wrote it. The Status, Context and Decision of the second ADR
    /// come in with their text, and so does an entry with the title of an
    /// item made by hand; importing each file again adds nothing.
    #[test]
    fn only_an_item_of_the_same_file_is_already_there() {
        let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
        let mut by_hand = NewItem::new(Kind::Decision, "Glossary");
        by_hand.body = Some("Written by hand.".into());
        s.create_item(by_hand).unwrap();
        let glossary = "## Glossary\n\nADR: architecture decision record.\n";
        let files = [
            ("doc/adr/0001-use-sqlite.md", "0001-use-sqlite", ADR_1),
            ("doc/adr/0002-use-fts5.md", "0002-use-fts5", ADR_2),
            ("doc/adr/glossary.md", "glossary", glossary),
        ];
        let import = |s: &mut Store, (source, stem, md): (&str, &str, &str)| {
            let e = parse(FileClass::Sections(Kind::Decision), stem, md);
            s.import_entries(source, &e).unwrap()
        };
        for (file, want) in files.into_iter().zip([4, 4, 1]) {
            let r = import(&mut s, file);
            assert_eq!((r.items, r.skipped), (want, 0), "{}: {r:?}", file.0);
        }
        let bodies: Vec<String> = items(&s).into_iter().filter_map(|i| i.2).collect();
        for text in [
            "Offline relevance",
            "FTS5 with triggers",
            "ADR: architecture",
            "Written by hand",
        ] {
            assert!(
                bodies.iter().any(|b| b.contains(text)),
                "{text}: {bodies:?}"
            );
        }
        let before = items(&s).len();
        for (file, want) in files.into_iter().zip([4, 4, 1]) {
            let r = import(&mut s, file);
            assert_eq!((r.items, r.skipped), (0, want), "{}: {r:?}", file.0);
        }
        assert_eq!(items(&s).len(), before);
    }

    #[test]
    fn rules_per_bullet_and_paragraph() {
        let md = "# Regras\n\nResponda em português.\nSempre.\n\n- Rode os testes\n- Sem unwrap\n";
        let e = parse(FileClass::Rules, "CLAUDE", md);
        let texts: Vec<&str> = e
            .iter()
            .map(|e| match e {
                Entry::Rule { text } => text.as_str(),
                _ => panic!(),
            })
            .collect();
        assert_eq!(
            texts,
            [
                "Responda em português. Sempre.",
                "Rode os testes",
                "Sem unwrap"
            ]
        );
    }

    /// #277: a bullet wrapped onto lines indented past its marker is one
    /// rule; a line that is not indented past it is still a rule apart.
    #[test]
    fn a_wrapped_bullet_is_one_rule() {
        let md = "# Regras\n\n- Sempre rode os testes antes do commit,\n  inclusive os de \
                  integração.\n- Sem unwrap\nTexto solto.\n\n1. Numerado que\n   continua.\n  \
                  - Aninhado\n    que continua\n";
        let e = parse(FileClass::Rules, "CLAUDE", md);
        let texts: Vec<&str> = e
            .iter()
            .map(|e| match e {
                Entry::Rule { text } => text.as_str(),
                _ => panic!("{e:?}"),
            })
            .collect();
        assert_eq!(
            texts,
            [
                "Sempre rode os testes antes do commit, inclusive os de integração.",
                "Sem unwrap",
                "Texto solto.",
                "Numerado que continua.",
                "Aninhado que continua",
            ]
        );
    }

    fn item(e: &Entry) -> (&str, Option<&str>, bool, Option<usize>) {
        match e {
            Entry::Item {
                title,
                body,
                done,
                parent,
                ..
            } => (title.as_str(), body.as_deref(), *done, *parent),
            _ => panic!("{e:?}"),
        }
    }

    /// #277: a task wrapped onto the next lines keeps its whole title, and
    /// what is indented under it after a blank line, a code block
    /// included, is its body, not dropped.
    #[test]
    fn a_wrapped_task_keeps_its_title_and_what_is_under_it() {
        let md = "- [ ] Implement the parser for the new\n      syntax of rules\n\n  \
                  The grammar is in docs/grammar.md.\n  Keep it LL(1).\n\n  ```sh\n  \
                  cargo test parser\n\n  cargo test lexer\n  ```\n  - [ ] Error\n    \
                  messages\n\n    With the line and column.\n\n  Parent again.\n- [x] Next\n";
        let e = parse(FileClass::List(Kind::Task), "TODO", md);
        let got: Vec<_> = e.iter().map(item).collect();
        assert_eq!(
            got,
            [
                (
                    "Implement the parser for the new syntax of rules",
                    Some(
                        "The grammar is in docs/grammar.md.\nKeep it LL(1).\n\n```sh\n\
                         cargo test parser\n\ncargo test lexer\n```\n\nParent again."
                    ),
                    false,
                    None
                ),
                (
                    "Error messages",
                    Some("With the line and column."),
                    false,
                    Some(0)
                ),
                ("Next", None, true, None),
            ]
        );

        // Too long for a title: the whole text opens the body.
        let first = "palavra ".repeat(20);
        let wrap = "palavra ".repeat(10);
        let md = format!("- {first}\n  {wrap}\n\n  Detalhe.\n");
        let e = parse(FileClass::List(Kind::Debt), "DEBT", &md);
        let (title, body, ..) = item(&e[0]);
        let full = format!("{first}{wrap}");
        assert!(title.ends_with('…'), "{title}");
        assert_eq!(body, Some(format!("{}\n\nDetalhe.", full.trim()).as_str()));
    }

    /// #277: in a file of notes the lines of a checkbox are the task's,
    /// not the note's.
    #[test]
    fn the_lines_of_a_checkbox_are_not_the_section_s() {
        let md = "## Banco\n\nUsa WAL.\n\n- [ ] medir o checkpoint\n  com 1000 páginas\n\n  \
                  Anotar o tempo.\n\nDepois do item.\n";
        let e = parse(FileClass::Sections(Kind::Note), "MEMORY", md);
        let got: Vec<_> = e.iter().map(item).collect();
        assert_eq!(
            got,
            [
                (
                    "medir o checkpoint com 1000 páginas",
                    Some("Anotar o tempo."),
                    false,
                    None
                ),
                ("Banco", Some("Usa WAL.\n\nDepois do item."), false, None),
            ]
        );
    }

    /// #353: an example in a code block, fenced with tildes or with more
    /// backticks than a fence inside it, is code: its checkbox is no
    /// task, and its `#` line is no heading, in any kind of file.
    #[test]
    fn an_example_in_a_code_fence_is_neither_an_item_nor_a_heading() {
        let md = "## Example\n\n~~~md\n- [ ] not a task\n# not a heading\n~~~\n";
        let e = parse(FileClass::Sections(Kind::Note), "notes", md);
        let got: Vec<_> = e.iter().map(item).collect();
        assert_eq!(
            got,
            [(
                "Example",
                Some("~~~md\n- [ ] not a task\n# not a heading\n~~~"),
                false,
                None
            )]
        );

        let md = "````md\n```\n- [ ] inside four\n````\n- [ ] after\n";
        let e = parse(FileClass::List(Kind::Task), "TODO", md);
        let got: Vec<_> = e.iter().map(item).collect();
        assert_eq!(got, [("after", None, false, None)]);

        // A `#` line in code cuts no section, with backticks too.
        let md = "## Setup\n\n```sh\n# install\ncargo build\n```\n\n## Run\n\ncargo run\n";
        let e = parse(FileClass::Sections(Kind::Note), "notes", md);
        let got: Vec<_> = e.iter().map(item).collect();
        assert_eq!(
            got,
            [
                (
                    "Setup",
                    Some("```sh\n# install\ncargo build\n```"),
                    false,
                    None
                ),
                ("Run", Some("cargo run"), false, None),
            ]
        );

        let md = "# Handoff\n\nFiz o parser.\n\n~~~\n## Próximos passos\n~~~\n\n\
                  ## Próximos passos\n\nEscrever testes.\n";
        assert_eq!(
            parse(FileClass::Handoff, "HANDOFF", md),
            [Entry::Handoff {
                summary: "# Handoff\n\nFiz o parser.\n\n~~~\n## Próximos passos\n~~~".into(),
                next_step: "## Próximos passos\n\nEscrever testes.".into(),
            }]
        );

        let md = "# Regras\n\n- Use o formato:\n\n  ~~~\n  - [ ] x\n  ~~~\n- Sem unwrap\n";
        let rule = |t: &str| Entry::Rule { text: t.into() };
        assert_eq!(
            parse(FileClass::Rules, "CLAUDE", md),
            [
                rule("Use o formato:"),
                rule("~~~ - [ ] x ~~~"),
                rule("Sem unwrap")
            ]
        );
    }

    /// #353: a fence may be indented up to three columns past the text of
    /// the list item it is in, however deep; four spaces at the margin
    /// are indented code, which opens no fence that would hide the rest.
    #[test]
    fn a_fence_counts_its_indentation_from_its_list_item() {
        let md = "- [ ] Parent\n  - [ ] Child\n\n    ~~~sh\n    # comment\n    \
                  - [ ] not a task\n    ~~~\n- [ ] Next\n";
        let e = parse(FileClass::List(Kind::Task), "TODO", md);
        let got: Vec<_> = e.iter().map(item).collect();
        assert_eq!(
            got,
            [
                ("Parent", None, false, None),
                (
                    "Child",
                    Some("~~~sh\n# comment\n- [ ] not a task\n~~~"),
                    false,
                    Some(0)
                ),
                ("Next", None, false, None),
            ]
        );

        let md = "Exemplo:\n\n    ```rust\n\n- [ ] real task\n";
        let e = parse(FileClass::Sections(Kind::Note), "notes", md);
        let got: Vec<_> = e.iter().map(item).collect();
        assert_eq!(
            got,
            [
                ("real task", None, false, None),
                ("notes", Some("Exemplo:\n\n    ```rust"), false, None),
            ]
        );
    }

    /// #566: a checkbox or a bullet in an indented code block (after a
    /// blank line) is an example, as in a fence; right under a line of
    /// text it is taken for the list it was likely meant to be.
    #[test]
    fn an_example_in_indented_code_is_no_item() {
        let md = "Formato:\n\n    - [ ] exemplo\n    - outro\n\n- [ ] real\n";
        let e = parse(FileClass::Sections(Kind::Note), "notes", md);
        let got: Vec<_> = e.iter().map(item).collect();
        assert_eq!(
            got,
            [
                ("real", None, false, None),
                (
                    "notes",
                    Some("Formato:\n\n    - [ ] exemplo\n    - outro"),
                    false,
                    None
                ),
            ]
        );
        // Under a task, its body; four columns past the margin and two past
        // the text of the item, a subtask.
        let md = "- [ ] a\n\n      - [ ] b\n- [ ] c\n\n    - [ ] d\n";
        let e = parse(FileClass::List(Kind::Task), "TODO", md);
        let got: Vec<_> = e.iter().map(item).collect();
        assert_eq!(
            got,
            [
                ("a", Some("- [ ] b"), false, None),
                ("c", None, false, None),
                ("d", None, false, Some(1)),
            ]
        );
        let md = "Tarefas:\n    - [ ] a\n    - [ ] b\n";
        let e = parse(FileClass::List(Kind::Task), "TODO", md);
        let got: Vec<_> = e.iter().map(item).collect();
        assert_eq!(got, [("a", None, false, None), ("b", None, false, None)]);

        let md = "- Use o formato:\n\n      - um\n      - dois\n- Sem unwrap\n";
        let rule = |t: &str| Entry::Rule { text: t.into() };
        assert_eq!(
            parse(FileClass::Rules, "CLAUDE", md),
            [
                rule("Use o formato:"),
                rule("- um - dois"),
                rule("Sem unwrap")
            ]
        );
    }

    /// #358: a `#` line indented four columns past the margin (a shell
    /// comment in an indented code block, or under a paragraph line) cuts
    /// no section and starts no next step; one indented under a list
    /// item, up to three columns past its text, is still a heading.
    #[test]
    fn a_hash_line_in_indented_code_is_no_heading() {
        let md = "## Setup\n\nTexto.\n\n    # instale as dependências\n    npm i\n\n\
                  Depois.\n    # não é título\n\n## Run\n\ncargo run\n";
        let e = parse(FileClass::Sections(Kind::Note), "notes", md);
        let got: Vec<_> = e.iter().map(item).collect();
        assert_eq!(
            got,
            [
                (
                    "Setup",
                    Some(
                        "Texto.\n\n    # instale as dependências\n    npm i\n\n\
                         Depois.\n    # não é título"
                    ),
                    false,
                    None
                ),
                ("Run", Some("cargo run"), false, None),
            ]
        );

        let md = "# Handoff\n\nFiz o parser:\n\n\t# Próximos passos\n\tcargo test\n\n\
                  ## Próximos passos\n\nEscrever testes.\n";
        assert_eq!(
            parse(FileClass::Handoff, "HANDOFF", md),
            [Entry::Handoff {
                summary: "# Handoff\n\nFiz o parser:\n\n\t# Próximos passos\n\tcargo test".into(),
                next_step: "## Próximos passos\n\nEscrever testes.".into(),
            }]
        );

        let md = "# Regras\n\n- Rode antes:\n\n      # formata\n      cargo fmt\n- Sem unwrap\n";
        let rule = |t: &str| Entry::Rule { text: t.into() };
        assert_eq!(
            parse(FileClass::Rules, "CLAUDE", md),
            [
                rule("Rode antes:"),
                rule("# formata cargo fmt"),
                rule("Sem unwrap")
            ]
        );

        // Under a list item, counted from its text: two columns past it, a
        // heading (the plain bullet under it is done); four, indented code,
        // the task's body.
        let md = "- [ ] a\n    ## Feito\n- b\n";
        let e = parse(FileClass::List(Kind::Task), "TODO", md);
        let got: Vec<_> = e.iter().map(item).collect();
        assert_eq!(got, [("a", None, false, None), ("b", None, true, None)]);
        let md = "- [ ] a\n\n      ## Feito\n- b\n";
        let e = parse(FileClass::List(Kind::Task), "TODO", md);
        let got: Vec<_> = e.iter().map(item).collect();
        assert_eq!(
            got,
            [
                ("a", Some("## Feito"), false, None),
                ("b", None, false, None)
            ]
        );
    }

    /// #275: a file saved as UTF-8 with a byte order mark keeps its first
    /// heading a heading and its first checkbox a task.
    #[test]
    fn a_byte_order_mark_hides_neither_the_first_heading_nor_the_first_bullet() {
        let e = parse(
            FileClass::Rules,
            "CLAUDE",
            "\u{feff}# Regras\n\n- Rode os testes\n",
        );
        assert_eq!(
            e,
            [Entry::Rule {
                text: "Rode os testes".into()
            }]
        );

        let e = parse(
            FileClass::List(Kind::Task),
            "TODO",
            "\u{feff}- [ ] Migrar o banco\n- [ ] Segunda tarefa\n",
        );
        let titles: Vec<&str> = e
            .iter()
            .map(|e| match e {
                Entry::Item { title, .. } => title.as_str(),
                _ => panic!("{e:?}"),
            })
            .collect();
        assert_eq!(titles, ["Migrar o banco", "Segunda tarefa"]);

        let e = parse(
            FileClass::Sections(Kind::Note),
            "MEMORY",
            "\u{feff}# Banco\n\nUsa WAL.\n",
        );
        assert!(
            matches!(&e[..], [Entry::Item { title, body: Some(b), .. }] if title == "Banco" && b == "Usa WAL."),
            "{e:?}"
        );

        let e = parse(FileClass::Brief, "projectbrief", "\u{feff}# Project\n");
        assert_eq!(
            e,
            [Entry::Brief {
                text: "# Project".into()
            }]
        );
    }

    /// Every class of file, for what holds whatever the class.
    const CLASSES: [FileClass; 5] = [
        FileClass::Brief,
        FileClass::Rules,
        FileClass::Handoff,
        FileClass::List(Kind::Task),
        FileClass::Sections(Kind::Note),
    ];

    /// #357: a file with CRLF gives the entries the same file with LF
    /// does.
    #[test]
    fn a_file_with_crlf_gives_the_entries_of_the_same_one_with_lf() {
        let md = "# Título\n\nUm parágrafo\nem duas linhas.\n\n## Feito\n\n\
                  - [x] Um item quebrado\n  em duas linhas\n\n  Detalhe do item.\n\
                  \x20 - [ ] Um filho\n- Um item sem caixa\n  continuado\n\n\
                  ```sh\n# não é título\n\nls\n```\n\n## Próximos passos\n\nSeguir.\n";
        let crlf = md.replace('\n', "\r\n");
        for class in CLASSES {
            let lf = parse(class, "x", md);
            assert!(lf.len() > 2, "{class:?}: {lf:?}");
            assert_eq!(parse(class, "x", &crlf), lf, "{class:?}");
        }
    }

    /// #357: a file with nothing but blank space in it, or a byte order
    /// mark, has no entries.
    #[test]
    fn an_empty_file_has_no_entries() {
        for class in CLASSES {
            for text in ["", "\n", " \r\n\t\r\n", "\u{feff}", "\u{feff}\r\n"] {
                assert_eq!(parse(class, "x", text), [], "{class:?} {text:?}");
            }
        }
    }

    #[test]
    fn handoff_splits_next_step() {
        let md = "# Handoff\n\nFiz o parser.\n\n## Próximos passos\n\nEscrever testes.\n";
        let e = parse(FileClass::Handoff, "HANDOFF", md);
        assert_eq!(
            e,
            [Entry::Handoff {
                summary: "# Handoff\n\nFiz o parser.".into(),
                next_step: "## Próximos passos\n\nEscrever testes.".into(),
            }]
        );
    }

    /// #279: a handoff or a brief the start of a session cannot hold is
    /// kept as a note, not refused: the import goes on, leaves no session
    /// behind, and importing again adds nothing in any form.
    #[test]
    fn what_the_start_of_a_session_cannot_hold_is_kept_as_a_note() {
        let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
        let sessions = |s: &Store| -> i64 {
            s.connection()
                .query_row("SELECT count(*) FROM sessions", [], |r| r.get(0))
                .unwrap()
        };

        // One that fits is a pending handoff.
        let md = "Fiz o parser.\n\n## Next steps\n\nEscrever testes.\n";
        let e = parse(FileClass::Handoff, "HANDOFF", md);
        let r = s.import_entries("HANDOFF.md", &e).unwrap();
        assert_eq!((r.handoffs, r.items, r.as_notes.len()), (1, 0, 0), "{r:?}");
        assert_eq!(s.pending_handoffs().unwrap().len(), 1);

        // One past the budget (a 9 KB progress.md) is a note, and the
        // file's tasks are written.
        let long = "Worked on a long piece of the parser and wrote it all down. ".repeat(150);
        let md =
            format!("# Progress\n\n{long}\n\n## Next steps\n\nGo on.\n\n- [ ] Write the docs\n");
        let e = parse(FileClass::Handoff, "progress", &md);
        let before = sessions(&s);
        let r = s.import_entries("docs/progress.md", &e).unwrap();
        assert_eq!((r.handoffs, r.items), (0, 2), "{r:?}");
        assert_eq!(r.as_notes.len(), 1, "{r:?}");
        assert_eq!(r.as_notes[0].what, "handoff");
        assert_eq!(sessions(&s), before, "no session is left behind");
        let note = s.get_item(r.as_notes[0].id).unwrap();
        assert_eq!(
            (note.kind, note.title.as_str()),
            (Kind::Note, "Handoff imported from progress.md")
        );
        let body = note.body.unwrap();
        assert!(
            body.contains(long.trim()) && body.ends_with("Go on."),
            "{body}"
        );
        let again = s.import_entries("docs/progress.md", &e).unwrap();
        assert_eq!(
            (
                again.items,
                again.handoffs,
                again.skipped,
                again.as_notes.len()
            ),
            (0, 0, 2, 0),
            "{again:?}"
        );
        assert_eq!(sessions(&s), before);

        // A brief past what the pending handoffs leave: a note titled as a
        // brief too long for any session is.
        let account = "Wrote a long account of the session for the next one. ".repeat(116);
        s.record_handoff_apart(None, &account, "Go on").unwrap();
        let md = "The project is a tracker for agents. ".repeat(50);
        let e = parse(FileClass::Brief, "projectbrief", &md);
        assert!(matches!(&e[..], [Entry::Brief { .. }]), "{e:?}");
        let r = s.import_entries("memory-bank/projectbrief.md", &e).unwrap();
        assert!(!r.brief, "{r:?}");
        assert_eq!(r.as_notes.len(), 1, "{r:?}");
        assert_eq!(r.as_notes[0].what, "brief");
        assert_eq!(s.brief().unwrap(), None);
        let note = s.get_item(r.as_notes[0].id).unwrap();
        assert_eq!(note.title, "projectbrief");
        assert_eq!(note.body.as_deref(), Some(md.trim()));
        let again = s.import_entries("memory-bank/projectbrief.md", &e).unwrap();
        assert_eq!((again.items, again.skipped, again.brief), (0, 1, false));
    }

    #[test]
    fn long_bullets_get_a_short_title() {
        let long = "palavra ".repeat(40);
        let (t, b) = title_and_body(&long);
        assert!(t.chars().count() <= TITLE_MAX && t.ends_with('…'));
        assert_eq!(b.as_deref(), Some(long.trim()));
    }

    /// #363: a title is one line, as the store asks. A line break in the
    /// text (a file name with one, on Linux) becomes a space: the store
    /// would refuse it and stop the import.
    #[test]
    fn an_imported_title_is_one_line() {
        let (t, b) = title_and_body("notes\nfrom\r\n  the team");
        assert_eq!((t.as_str(), b), ("notes from the team", None));
        let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
        let e = parse(
            FileClass::Sections(Kind::Note),
            "notes\nfrom the team",
            "Some text.\n",
        );
        let r = s.import_entries("notes\nfrom the team.md", &e).unwrap();
        assert_eq!(r.items, 1);
        let i = s.list_items(&Default::default()).unwrap();
        assert_eq!(i[0].title, "notes from the team");
    }

    /// #352: one file, however the command names it and from wherever it
    /// runs, is recorded as one path from the root of the worktree.
    #[test]
    fn a_source_is_its_path_from_the_root_however_given() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let docs = root.join("docs");
        std::fs::create_dir(&docs).unwrap();
        let file = docs.join("HANDOFF.md");
        std::fs::write(&file, "Fiz o lexer.\n").unwrap();
        let absolute = file.to_string_lossy().into_owned();
        // As git prints the root: forward slashes, even on Windows.
        let git_root = root.to_string_lossy().replace('\\', "/");
        let mut given = vec![
            (root, "docs/HANDOFF.md".to_owned()),
            (root, "./docs/HANDOFF.md".to_owned()),
            (root, "docs/../docs/HANDOFF.md".to_owned()),
            (root, absolute.clone()),
            (docs.as_path(), "HANDOFF.md".to_owned()),
            (docs.as_path(), "./HANDOFF.md".to_owned()),
            (docs.as_path(), "../docs/HANDOFF.md".to_owned()),
            (docs.as_path(), absolute.clone()),
        ];
        if cfg!(windows) {
            let swapped: String = absolute
                .chars()
                .take(1)
                .map(|c| {
                    if c.is_ascii_uppercase() {
                        c.to_ascii_lowercase()
                    } else {
                        c.to_ascii_uppercase()
                    }
                })
                .chain(absolute.chars().skip(1))
                .collect();
            given.extend([
                (root, "docs\\HANDOFF.md".to_owned()),
                (root, ".\\docs\\HANDOFF.md".to_owned()),
                (root, "docs/handoff.md".to_owned()),
                (root, swapped.clone()),
                (root, absolute.replace('\\', "/")),
                (docs.as_path(), "..\\docs\\HANDOFF.md".to_owned()),
                (docs.as_path(), swapped),
            ]);
        }
        for (cwd, path) in &given {
            for r in [root, Path::new(&git_root)] {
                assert_eq!(
                    source_path(r, cwd, Path::new(path)),
                    "docs/HANDOFF.md",
                    "{path:?} from {cwd:?}, root {r:?}"
                );
            }
        }

        // Outside the root: its absolute path, with forward slashes.
        let other = tempfile::tempdir().unwrap();
        let elsewhere = other.path().join("notes.md");
        std::fs::write(&elsewhere, "x").unwrap();
        let s = source_path(root, &docs, &elsewhere);
        assert!(
            Path::new(&s).is_absolute()
                && Path::new(&s).is_file()
                && s.ends_with("/notes.md")
                && !s.contains('\\')
                && !s.starts_with("//?/"),
            "{s}"
        );
        assert_eq!(source_path(root, other.path(), Path::new("notes.md")), s);
    }

    /// #562: a file reference is a path from the root, typed from a folder
    /// below it or not, with the file on disk or not.
    #[test]
    fn a_file_reference_is_its_path_from_the_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let sub = root.join("sub");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("y.rs"), "").unwrap();
        std::fs::write(root.join("y.rs"), "").unwrap();
        std::fs::write(root.join("top.rs"), "").unwrap();
        let absolute = |name: &str| root.join(name).to_string_lossy().into_owned();
        let mut cases = vec![
            (None, "sub/y.rs".to_owned(), "sub/y.rs"),
            (None, " ./sub/y.rs ".to_owned(), "sub/y.rs"),
            (None, absolute("sub/y.rs"), "sub/y.rs"),
            (None, "./sub/new.rs".to_owned(), "sub/new.rs"),
            (None, absolute("sub/new.rs"), "sub/new.rs"),
            (Some(&sub), "y.rs".to_owned(), "sub/y.rs"),
            (Some(&sub), "../y.rs".to_owned(), "y.rs"),
            // Not in the folder: from the root, as the contract says.
            (Some(&sub), "top.rs".to_owned(), "top.rs"),
            (Some(&sub), "sub/y.rs".to_owned(), "sub/y.rs"),
            (Some(&sub), "sub/new.rs".to_owned(), "sub/new.rs"),
            (Some(&sub), "./new.rs".to_owned(), "sub/new.rs"),
            // No path: as given.
            (None, " ".to_owned(), " "),
            (None, ".".to_owned(), "."),
            (
                None,
                "https://a.example/b".to_owned(),
                "https://a.example/b",
            ),
        ];
        if cfg!(windows) {
            cases.push((None, ".\\sub\\y.rs".to_owned(), "sub/y.rs"));
            cases.push((None, "sub\\new.rs".to_owned(), "sub/new.rs"));
        }
        for (cwd, given, want) in &cases {
            assert_eq!(
                file_ref(root, cwd.map(|c| c.as_path()), given),
                *want,
                "{given:?} from {cwd:?}"
            );
        }
    }
}
