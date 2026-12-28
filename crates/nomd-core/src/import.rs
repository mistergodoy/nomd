//! `nomd import-md`: brings the markdown files nomd replaces into the
//! database. The file name says what a file is, by the first line of this
//! table that has a word in it (`api-overview.md` is a brief, not notes;
//! `rules-overview.md` too, not rules). A word is a whole one, its plural
//! included (#854): `debug.md` has no `bug` in it, nor `metodologia.md` a
//! `todo`. What is not a letter separates words, and so does a capital
//! after a small letter (`TechDebt.md`):
//!
//! | file name has | becomes |
//! |---|---|
//! | `brief`, `projectbrief`, `overview` | the project brief, read at the start of every session; a note when it is too long for one; one that fits is skipped when the project already has a brief |
//! | `claude`, `agents`, `rules`, `conventions`, `guidelines` | `always` rules: one per bullet or paragraph |
//! | `handoff`, `progress`, `progresso`, `session`, `status` | a past session's handoff (shown by `todo` and at session start) |
//! | `debt`, `divida`, `dívida` | debts: one per bullet; `[x]`, or a "done" heading over a plain bullet, closes them |
//! | `bug`, `issue` | bugs, the same way |
//! | `todo`, `task`, `tarefa`, `backlog`, `roadmap` | tasks, the same way |
//! | `decision`, `decisao`, `decisão`, `adr` | decisions: one per section (heading + text) |
//! | anything else (memory, notes, context…) | notes: one per section |
//!
//! A folder of decision records (`adr`, `decisions`, `decisoes`…) speaks
//! where the name does not (#597): a file in it whose name says nothing is
//! decisions, and so is a numbered one (`0004-session-tokens.md`, as
//! adr-tools names them) whatever words follow the number, `overview`
//! included: they are the title of the decision. Its `README.md`,
//! `index.md` and `template.md` are none.
//!
//! What the lines of a file become is read in `parser`, and written in
//! `write`: importing a file twice adds nothing new.

use std::fmt::Write as _;
use std::path::Path;

use crate::model::Kind;
use crate::text::cut_chars;

mod parser;
#[cfg(test)]
mod tests;
mod write;

pub use parser::parse;
pub use write::{AsNote, DecisionCheck, ImportReport, LeftOpen};

/// What a file is taken for, by its name (see the table above). `nomd
/// import-md` prints it as `Debug` writes it, `List(Task)`: the names of the
/// variants are output.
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

/// The words of a file name, in lowercase: its runs of letters, and the
/// parts of one written in camel case (`TechDebt`) besides the whole of it
/// (`ToDo`). An acronym ends where the next word starts (`APIBugs`), and
/// the part it is in counts whole too (`TODOs` in `MyTODOs`).
fn name_words(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    for run in name.split(|c: char| !c.is_alphabetic()) {
        words.push(run.to_lowercase());
        let chars: Vec<char> = run.chars().collect();
        // Where the part, and the word in it, being read start.
        let (mut part, mut word) = (0, 0);
        for i in 1..=chars.len() {
            let end = i == chars.len();
            let new_part = end || (chars[i].is_uppercase() && chars[i - 1].is_lowercase());
            let after_acronym = !end
                && chars[i - 1].is_uppercase()
                && chars[i].is_uppercase()
                && chars.get(i + 1).is_some_and(|c| c.is_lowercase());
            if new_part || after_acronym {
                words.push(chars[word..i].iter().collect::<String>().to_lowercase());
                if new_part {
                    words.push(chars[part..i].iter().collect::<String>().to_lowercase());
                    part = i;
                }
                word = i;
            }
        }
    }
    words
}

/// What a markdown file is, from its name and, where the name does not
/// say, the folders it is in. `source` is its path as
/// [`source_path`](crate::file_refs::source_path) gives it.
pub fn classify(source: &str) -> FileClass {
    let n = name(source).to_lowercase();
    let decisions = in_decision_folder(source);
    if decisions && n.starts_with(|c: char| c.is_ascii_digit()) {
        return FileClass::Sections(Kind::Decision);
    }
    let about_folder = ["readme.", "index.", "template."]
        .iter()
        .any(|w| n.starts_with(w));
    let words = name_words(name(source));
    let has = |any: &[&str]| words.iter().any(|w| any.contains(&w.as_str()));
    if has(&["brief", "briefs", "projectbrief", "overview", "overviews"]) {
        FileClass::Brief
    } else if has(&["claude", "agents", "rules", "conventions", "guidelines"]) {
        FileClass::Rules
    } else if has(&[
        "handoff",
        "handoffs",
        "progress",
        "progresso",
        "session",
        "sessions",
        "status",
    ]) {
        FileClass::Handoff
    } else if has(&[
        "debt", "debts", "techdebt", "divida", "dividas", "dívida", "dívidas",
    ]) {
        FileClass::List(Kind::Debt)
    } else if has(&["bug", "bugs", "issue", "issues"]) {
        FileClass::List(Kind::Bug)
    } else if has(&[
        "todo", "todos", "todolist", "task", "tasks", "tasklist", "tarefa", "tarefas", "backlog",
        "backlogs", "roadmap", "roadmaps",
    ]) {
        FileClass::List(Kind::Task)
    } else if has(&[
        "decision",
        "decisions",
        "decisao",
        "decisão",
        "decisoes",
        "decisões",
        "adr",
        "adrs",
    ]) || (decisions && !about_folder)
    {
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
    fn masked(&self) -> Entry {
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

/// The file name of `source`, a path as the import was given it.
fn name(source: &str) -> &str {
    let path = Path::new(source);
    path.file_name().and_then(|n| n.to_str()).unwrap_or(source)
}

/// The file name of `source` without its extension.
fn stem(source: &str) -> &str {
    let path = Path::new(source);
    path.file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or_else(|| name(source))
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
                let _ = writeln!(out, "  rule     always: {}", cut_chars(text, 100));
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
                let short = cut_chars(text, 80).replace('\n', " ");
                let _ = writeln!(out, "  brief    {short}");
            }
        }
    }
    out
}
