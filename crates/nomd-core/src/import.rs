//! `nomd import-md`: brings the markdown files nomd replaces into the
//! database. The file name says what a file is:
//!
//! | file name has | becomes |
//! |---|---|
//! | `claude`, `agents`, `rules`, `conventions`, `guidelines` | `always` rules: one per bullet or paragraph |
//! | `todo`, `task`, `backlog`, `roadmap` | tasks: one per bullet; `[x]` or a "done" heading closes them |
//! | `debt`, `divida` | debts, the same way |
//! | `bug`, `issue` | bugs, the same way |
//! | `decision`, `adr`, `decis` | decisions: one per section (heading + text) |
//! | `handoff`, `progress`, `session`, `status` | a past session's handoff (shown by `todo` and at session start) |
//! | anything else (memory, notes, context…) | notes: one per section |
//!
//! Checkboxes (`- [ ]`, `- [x]`) become tasks in any file, nested ones as
//! subtasks. Every imported item is tagged `imported` and references its
//! file. Importing twice adds nothing new: titles (and rule texts) already
//! in the database are skipped.

use std::fmt::Write as _;

use crate::model::{Kind, NewItem, RefKind, Status};
use crate::{Kept, Result, Store};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileClass {
    Rules,
    List(Kind),
    Sections(Kind),
    Handoff,
    /// The project brief (Memory Bank's projectbrief.md).
    Brief,
}

/// What a markdown file is, from its name.
pub fn classify(file_name: &str) -> FileClass {
    let n = file_name.to_lowercase();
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
    } else if has(&["decision", "decis", "adr"]) {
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

/// `text` without the byte order mark an editor may put at its start
/// (U+FEFF: the Notepad of older Windows, `Out-File -Encoding utf8` in
/// PowerShell 5.1). It is not whitespace to `trim`, so left there it
/// hides the first heading or bullet of the file (#275).
pub(crate) fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let t = line.trim_start();
    let level = t.chars().take_while(|&c| c == '#').count();
    (level > 0 && level <= 6 && t[level..].starts_with(' ')).then(|| (level, t[level..].trim()))
}

/// `- text`, `* text`, `+ text`, `1. text` → (indent, text).
fn bullet(line: &str) -> Option<(usize, &str)> {
    let indent = line.len() - line.trim_start().len();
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

fn is_done_heading(h: &str) -> bool {
    let h = h.to_lowercase();
    ["done", "feito", "conclu", "finished", "completed", "pronto"]
        .iter()
        .any(|w| h.contains(w))
}

fn is_next_heading(h: &str) -> bool {
    let h = h.to_lowercase();
    ["next", "próximo", "proximo", "pendente", "a fazer", "todo"]
        .iter()
        .any(|w| h.contains(w))
}

/// Long first lines become a short title, with the full text as the body.
fn title_and_body(text: &str) -> (String, Option<String>) {
    let text = text.trim();
    if text.chars().count() <= TITLE_MAX {
        return (text.to_owned(), None);
    }
    let cut: String = text.chars().take(TITLE_MAX - 1).collect();
    let cut = match cut.rfind(' ') {
        Some(i) if i > TITLE_MAX / 2 => cut[..i].to_owned(),
        _ => cut,
    };
    (format!("{cut}…"), Some(text.to_owned()))
}

fn clean_body(lines: &[&str]) -> Option<String> {
    let body = lines.join("\n").trim().to_owned();
    (!body.is_empty()).then_some(body)
}

/// Entries of one file. `stem` is the file name without extension, used as
/// the title of text before the first heading. A byte order mark at the
/// start of `text` is not part of it.
pub fn parse(class: FileClass, stem: &str, text: &str) -> Vec<Entry> {
    let text = strip_bom(text);
    let mut out = Vec::new();
    // Checkboxes are tasks everywhere; nesting by indentation.
    let mut stack: Vec<(usize, usize)> = Vec::new(); // (indent, entry index)
    let mut rest: Vec<&str> = Vec::new(); // lines that are not checkboxes
    let mut section_done = false;
    let list_kind = match class {
        FileClass::List(k) => Some(k),
        _ => None,
    };
    let mut in_fence = false;

    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            rest.push(line);
            continue;
        }
        if in_fence {
            rest.push(line);
            continue;
        }
        if let Some((_, h)) = heading(line) {
            section_done = is_done_heading(h);
            stack.clear();
            rest.push(line);
            continue;
        }
        let b = bullet(line);
        let check = b.and_then(|(indent, t)| checkbox(t).map(|(d, t)| (indent, d, t)));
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
            rest.push(line);
            continue;
        };
        if t.is_empty() {
            continue;
        }
        while stack.last().is_some_and(|&(i, _)| i >= indent) {
            stack.pop();
        }
        let (title, body) = title_and_body(t);
        out.push(Entry::Item {
            kind,
            title,
            body,
            done: done || section_done,
            parent: stack.last().map(|&(_, idx)| idx),
        });
        stack.push((indent, out.len() - 1));
    }

    match class {
        FileClass::List(_) => {}
        // Too long to be read every session: kept as a note instead.
        FileClass::Brief => {
            if let Some(text) = clean_body(&rest) {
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
            let mut fence = false;
            for line in rest {
                if line.trim_start().starts_with("```") {
                    fence = !fence;
                }
                if fence || line.trim_start().starts_with("```") {
                    para.push(line.trim());
                    continue;
                }
                if line.trim().is_empty() || heading(line).is_some() {
                    flush(&mut para, &mut out);
                } else if let Some((_, t)) = bullet(line) {
                    flush(&mut para, &mut out);
                    para.push(t);
                    flush(&mut para, &mut out);
                } else {
                    para.push(line.trim());
                }
            }
            flush(&mut para, &mut out);
        }
        FileClass::Sections(kind) => {
            // One entry per heading of the most used level among 1 and 2.
            let levels: Vec<usize> = rest
                .iter()
                .filter_map(|l| heading(l).map(|h| h.0))
                .collect();
            let level = if levels.iter().filter(|&&l| l == 2).count() > 0 {
                2
            } else {
                1
            };
            let mut title = stem.to_owned();
            let mut lines: Vec<&str> = Vec::new();
            let flush = |title: &str, lines: &[&str], out: &mut Vec<Entry>| {
                if let Some(body) = clean_body(lines) {
                    out.push(Entry::Item {
                        kind,
                        title: title_and_body(title).0,
                        body: Some(body),
                        done: false,
                        parent: None,
                    });
                }
            };
            for line in rest {
                match heading(line) {
                    Some((l, h)) if l <= level => {
                        flush(&title, &lines, &mut out);
                        title = h.to_owned();
                        lines.clear();
                    }
                    _ => lines.push(line),
                }
            }
            flush(&title, &lines, &mut out);
        }
        FileClass::Handoff => {
            let mut next: Vec<&str> = Vec::new();
            let mut summary: Vec<&str> = Vec::new();
            let mut in_next = false;
            for line in rest {
                if let Some((_, h)) = heading(line) {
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
    /// Already in the database.
    pub skipped: usize,
}

impl Store {
    /// Writes the entries of one file. `source` is recorded as a file
    /// reference of each item.
    pub fn import_entries(&mut self, source: &str, entries: &[Entry]) -> Result<ImportReport> {
        // A markdown file may hold a key: it comes in masked (#169), not
        // refused, or one secret would stop the whole import.
        let entries: Vec<Entry> = entries.iter().map(Entry::masked).collect();
        let entries = entries.as_slice();
        let mut report = ImportReport::default();
        let mut ids: Vec<Option<i64>> = vec![None; entries.len()];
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
                    let exists: Option<i64> = self
                        .connection()
                        .query_row(
                            "SELECT id FROM items WHERE kind = ?1 AND lower(title) = lower(?2)",
                            rusqlite::params![kind, title],
                            |r| r.get(0),
                        )
                        .ok();
                    if let Some(id) = exists {
                        ids[n] = Some(id);
                        report.skipped += 1;
                        continue;
                    }
                    let mut new = NewItem::new(*kind, title.clone());
                    new.body = body.clone();
                    new.parent_id = parent.and_then(|p| ids[p]);
                    new.refs = vec![(RefKind::File, source.to_owned())];
                    new.tags = vec![crate::topics::IMPORTED.to_owned()];
                    // A parent closed in the database refuses open children.
                    if let Some(p) = new.parent_id
                        && self.get_item(p)?.status.is_closed()
                    {
                        new.parent_id = None;
                    }
                    let id = self.create_item(new)?;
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
                Entry::Handoff { summary, next_step } => {
                    let external = format!("import:{source}");
                    let exists: bool = self.connection().query_row(
                        "SELECT EXISTS (SELECT 1 FROM sessions WHERE external_id = ?1)",
                        [&external],
                        |r| r.get(0),
                    )?;
                    if exists {
                        report.skipped += 1;
                        continue;
                    }
                    self.record_handoff_apart(Some(&external), summary, next_step)?;
                    report.handoffs += 1;
                }
                // A brief already written is not replaced.
                Entry::Brief { text } => {
                    if self.brief()?.is_some() {
                        report.skipped += 1;
                        continue;
                    }
                    self.set_brief(text)?;
                    report.brief = true;
                }
            }
        }
        // Children first: a parent with open children cannot close.
        for id in to_close.into_iter().rev() {
            if !self.get_item(id)?.status.is_closed() {
                // A checked box says only that it was done (#225); done
                // goes through in_progress (#229).
                let how = format!("checked as done in {source} when it was imported");
                self.set_status(id, Status::InProgress, None)?;
                let kept = Kept::Nothing(format!("imported from {source}: only the check mark"));
                self.finish_item(id, Some(&how), Some(&kept))?;
            }
        }
        Ok(report)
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

    #[test]
    fn long_bullets_get_a_short_title() {
        let long = "palavra ".repeat(40);
        let (t, b) = title_and_body(&long);
        assert!(t.chars().count() <= TITLE_MAX && t.ends_with('…'));
        assert_eq!(b.as_deref(), Some(long.trim()));
    }
}
