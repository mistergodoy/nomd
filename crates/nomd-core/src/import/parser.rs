//! The entries of a markdown file: the items its checkboxes and bullets are,
//! then what the other lines say, by what the file is.
//!
//! Checkboxes (`- [ ]`, `- [x]`) become tasks in any file, nested ones as
//! subtasks; the box alone says whether one is done, whatever the heading
//! above it says. A "done" heading closes the plain bullets of a list file
//! under it; `Not done`, `To be done` or `Unfinished` is not one. A bullet
//! wrapped onto the next lines, indented past its marker, is one text: one
//! rule, or the title of one item. What a task has indented under it after a
//! blank line (paragraphs, a code block) is its body. A code block fenced with
//! backticks or tildes, read as CommonMark reads it ([`crate::markdown`]), is
//! code: a checkbox or a heading shown in it is neither a task nor a section
//! (#353). A `#` line indented four columns or more past the margin, or past
//! the text of its list item, is indented code, or text going on with a
//! paragraph, and no heading either (#358); a checkbox or a bullet indented so
//! is one right under a line of text, where a list was likely meant, and none
//! after a blank line, where it is code (#566).
//!
//! A section heading the file repeats (`## Context` in each ADR) is titled
//! with the level-1 heading it falls under (`ADR-002: Use FTS5 > Context`),
//! and so is every section under the level-1 heading of a file that has only
//! one (`1. Use SQLite > Status`: an ADR in a file of its own, as adr-tools
//! writes them). Where the two are too long for a title, the heading above is
//! cut first, and the body opens with the whole title (#613).

use std::collections::HashMap;

use super::{Entry, FileClass, stem};
use crate::markdown::{Fenced, Fences, Line};
use crate::model::Kind;
use crate::render::one_line;
use crate::store::BRIEF_MAX_CHARS;
use crate::text::strip_bom;

pub(super) const TITLE_MAX: usize = 120;
/// What a long section name leaves, in a title, to the heading above it.
const UNDER_MIN: usize = 40;

/// The entries of the file `source`, of content `text`, read as `class`. Its
/// name without the extension is the title of what comes before the first
/// heading, of a brief too long to be one, and what a handoff that says only
/// what is next is told to come from. A byte order mark at the start of `text`
/// is not part of it.
pub fn parse(class: FileClass, source: &str, text: &str) -> Vec<Entry> {
    let mut read = Items {
        list: match class {
            FileClass::List(kind) => Some(kind),
            _ => None,
        },
        ..Items::default()
    };
    for line in strip_bom(text).lines() {
        read.line(line);
    }
    let mut out: Vec<Entry> = read.items.into_iter().map(Draft::entry).collect();
    let stem = stem(source);
    match class {
        FileClass::List(_) => {}
        FileClass::Brief => out.extend(brief(stem, &read.rest)),
        FileClass::Rules => out.extend(rules(&read.rest)),
        FileClass::Sections(kind) => out.extend(sections(kind, stem, &read.rest)),
        FileClass::Handoff => out.extend(handoff(stem, &read.rest)),
    }
    out
}

/// A line that is no item, with what it is: fenced code, a heading (#353,
/// #358).
type Rest<'a> = (&'a str, Line<'a>);

/// The items of a file, read line by line: its checkboxes, tasks in any file,
/// nested by indentation, and the plain bullets of a list file.
#[derive(Default)]
struct Items<'a> {
    /// What the bullets of a list file are.
    list: Option<Kind>,
    items: Vec<Draft<'a>>,
    rest: Vec<Rest<'a>>,
    /// The items the next one may be nested in: where each starts, and its
    /// index in `items`.
    stack: Vec<(usize, usize)>,
    /// Whether the items in `stack` still take the lines indented under them:
    /// not after a line that went to `rest`.
    nested: bool,
    /// The item whose bullet the next line indented past its marker continues:
    /// none after a blank line (#277).
    wrapping: Option<usize>,
    after_blank: bool,
    /// Whether the heading above says that what is under it is done.
    section_done: bool,
    /// Which lines are code in a fence (#353) or headings (#358).
    fences: Fences,
    /// The item the block of code being read is indented under, if any.
    fence_owner: Option<usize>,
}

impl<'a> Items<'a> {
    fn line(&mut self, line: &'a str) {
        let read = self.fences.read(line);
        if read.fenced.is_code() {
            self.code(line, read);
        } else if let Some((_, heading)) = read.heading {
            self.section_done = is_done_heading(heading);
            self.stack.clear();
            self.wrapping = None;
            self.after_blank = false;
            self.rest.push((line, read));
        } else if line.trim().is_empty() {
            self.wrapping = None;
            self.after_blank = true;
            // One is enough between what is left once the items took their
            // lines.
            if !self.rest.last().is_some_and(|l| l.0.trim().is_empty()) {
                self.rest.push((line, read));
            }
        } else {
            let after_blank = std::mem::take(&mut self.after_blank);
            // One in indented code is an example (#566).
            match bullet(line).filter(|_| !read.indented_code) {
                Some((indent, text)) => self.item(line, read, indent, text),
                None => self.text(line, read, after_blank),
            }
        }
    }

    /// A line of a fenced block, which goes whole to the item it is under.
    fn code(&mut self, line: &'a str, read: Line<'a>) {
        let opens = read.fenced == Fenced::Open;
        if opens {
            self.wrapping = None;
            self.fence_owner = self.deepest_under(indentation(line));
            self.nested &= self.fence_owner.is_some();
        }
        match self.fence_owner {
            Some(owner) if opens => self.items[owner].take(line, self.after_blank),
            Some(owner) => self.items[owner].under.push(line),
            None => self.rest.push((line, read)),
        }
        self.after_blank = false;
    }

    /// A bullet, `text` after its marker: an item with a box, or in a list
    /// file.
    fn item(&mut self, line: &'a str, read: Line<'a>, indent: usize, text: &str) {
        // A box says itself whether it is done: an empty one under a "done"
        // heading is not (review of 508816d), nor is one under a decision
        // titled with the word. The heading decides for a plain bullet of a
        // list file only.
        let (done, text) = match (checkbox(text), self.list) {
            (Some(checked), _) => checked,
            (None, Some(_)) => (self.section_done, text),
            (None, None) => return self.leave(line, read),
        };
        if text.is_empty() {
            self.wrapping = None;
            self.nested = false;
            return;
        }
        while self.stack.last().is_some_and(|&(i, _)| i >= indent) {
            self.stack.pop();
        }
        let item = self.items.len();
        self.items.push(Draft {
            kind: self.list.unwrap_or(Kind::Task),
            indent,
            text: text.to_owned(),
            under: Vec::new(),
            done,
            parent: self.stack.last().map(|&(_, parent)| parent),
        });
        self.stack.push((indent, item));
        self.wrapping = Some(item);
        self.nested = true;
    }

    /// A line of text: the rest of a wrapped bullet, or what an item has
    /// indented under it.
    fn text(&mut self, line: &'a str, read: Line<'a>, after_blank: bool) {
        let indent = indentation(line);
        match (self.wrapping, self.deepest_under(indent)) {
            (Some(item), _) if indent > self.items[item].indent => {
                let text = &mut self.items[item].text;
                text.push(' ');
                text.push_str(line.trim());
            }
            (None, Some(owner)) => self.items[owner].take(line, after_blank),
            _ => self.leave(line, read),
        }
    }

    /// A line that is no item's: nor is what comes indented after it.
    fn leave(&mut self, line: &'a str, read: Line<'a>) {
        self.wrapping = None;
        self.nested = false;
        self.rest.push((line, read));
    }

    /// The deepest item that takes a line indented by `indent`.
    fn deepest_under(&self, indent: usize) -> Option<usize> {
        self.stack
            .iter()
            .rev()
            .find(|&&(i, _)| i < indent)
            .filter(|_| self.nested)
            .map(|&(_, item)| item)
    }
}

/// The brief; a note when it is too long to be read every session.
fn brief(stem: &str, rest: &[Rest<'_>]) -> Option<Entry> {
    let lines: Vec<&str> = rest.iter().map(|l| l.0).collect();
    let text = clean_body(&lines)?;
    if text.chars().count() <= BRIEF_MAX_CHARS {
        return Some(Entry::Brief { text });
    }
    Some(Entry::Item {
        kind: Kind::Note,
        title: title_and_body(stem).0,
        body: Some(text),
        done: false,
        parent: None,
    })
}

/// A rule per bullet or paragraph.
fn rules(rest: &[Rest<'_>]) -> Vec<Entry> {
    let mut rules: Vec<Entry> = Vec::new();
    let mut para: Vec<&str> = Vec::new();
    let mut flush = |para: &mut Vec<&str>| {
        let text = para.join(" ").trim().to_owned();
        if !text.is_empty() {
            rules.push(Entry::Rule { text });
        }
        para.clear();
    };
    // Where the marker of the bullet in `para` starts: the lines indented
    // past it, up to a blank line, are its text (#277).
    let mut bullet_at: Option<usize> = None;
    for &(line, read) in rest {
        if read.fenced == Fenced::Open && bullet_at.take().is_some() {
            flush(&mut para);
        }
        if read.fenced.is_code() || read.indented_code {
            para.push(line.trim());
        } else if line.trim().is_empty() || read.heading.is_some() {
            flush(&mut para);
            bullet_at = None;
        } else if let Some((at, text)) = bullet(line) {
            flush(&mut para);
            para.push(text);
            bullet_at = Some(at);
        } else {
            if bullet_at.is_some_and(|at| indentation(line) <= at) {
                flush(&mut para);
                bullet_at = None;
            }
            para.push(line.trim());
        }
    }
    flush(&mut para);
    rules
}

/// An item of `kind` per section with text: per heading of level 2 when the
/// file has any, of level 1 otherwise.
fn sections(kind: Kind, stem: &str, rest: &[Rest<'_>]) -> Vec<Entry> {
    let levels: Vec<usize> = rest
        .iter()
        .filter_map(|(_, read)| read.heading.map(|h| h.0))
        .collect();
    let level = if levels.contains(&2) { 2 } else { 1 };
    // Each with the level-1 heading it falls under, its title and its lines.
    let mut sections: Vec<(Option<&str>, &str, Vec<&str>)> = vec![(None, stem, Vec::new())];
    let mut under: Option<&str> = None;
    for &(line, read) in rest {
        match read.heading {
            Some((l, heading)) if l < level => {
                under = Some(heading);
                sections.push((None, heading, Vec::new()));
            }
            Some((l, heading)) if l == level => sections.push((under, heading, Vec::new())),
            _ => {
                if let Some((.., lines)) = sections.last_mut() {
                    lines.push(line);
                }
            }
        }
    }
    let sections: Vec<(Option<&str>, &str, String)> = sections
        .into_iter()
        .filter_map(|(under, title, lines)| Some((under, title, clean_body(&lines)?)))
        .collect();
    // A file with one level-1 heading over its sections (an ADR of adr-tools,
    // one per file: `# 1. Use SQLite`, then Status, Context and Decision)
    // names every section with it: the next file repeats the headings, and
    // only its title tells its sections apart from these (#478).
    let one_title = levels.iter().filter(|&&l| l == 1).count() == 1;
    // A heading repeated in the file (Context, Decision and Consequences in
    // each ADR, Done and Next in each day of a log) is named with the heading
    // it falls under, which tells the sections apart and keeps the ADR's own
    // title (#276).
    let mut count: HashMap<String, usize> = HashMap::new();
    for (_, title, _) in &sections {
        *count.entry(title.to_lowercase()).or_default() += 1;
    }
    sections
        .into_iter()
        .map(|(under, title, body)| {
            let (title, full) = match under {
                Some(under) if one_title || count[&title.to_lowercase()] > 1 => {
                    section_title(under, title)
                }
                _ => title_and_body(title),
            };
            // A title that was cut is whole in the body, as that of a long
            // bullet is.
            let body = match full {
                Some(full) => format!("{full}\n\n{body}"),
                None => body,
            };
            Entry::Item {
                kind,
                title,
                body: Some(body),
                done: false,
                parent: None,
            }
        })
        .collect()
}

/// The handoff: what comes under a heading that says what is next is its next
/// step.
fn handoff(stem: &str, rest: &[Rest<'_>]) -> Option<Entry> {
    let mut summary: Vec<&str> = Vec::new();
    let mut next: Vec<&str> = Vec::new();
    let mut in_next = false;
    for &(line, read) in rest {
        if let Some((_, heading)) = read.heading {
            in_next = is_next_heading(heading);
        }
        if in_next {
            next.push(line);
        } else {
            summary.push(line);
        }
    }
    let (summary, next) = (clean_body(&summary), clean_body(&next));
    if summary.is_none() && next.is_none() {
        return None;
    }
    Some(Entry::Handoff {
        summary: summary.unwrap_or_else(|| format!("(imported from {stem})")),
        next_step: next.unwrap_or_else(|| "see the imported summary".to_owned()),
    })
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

/// `[ ] text` / `[x] text` → (done, text). What follows the box is set
/// apart from it: `[x](url)` is a link (#854).
fn checkbox(text: &str) -> Option<(bool, &str)> {
    let rest = text.strip_prefix('[')?;
    let mut chars = rest.chars();
    let mark = chars.next()?;
    let rest = chars.as_str().strip_prefix(']')?;
    if rest.starts_with(|c: char| !c.is_whitespace()) {
        return None;
    }
    match mark {
        ' ' => Some((false, rest.trim())),
        'x' | 'X' => Some((true, rest.trim())),
        _ => None,
    }
}

/// Whether heading `h` says that what is under it is done (`## Done`,
/// `## Concluídas`). Closing open work is the worse mistake, so where the
/// heading leaves a doubt it does not say it. Only a whole word says it, so
/// `Undone`, `Unfinished` and `Abandoned` do not, and:
///
/// - a question says nothing: only what comes after the last `?` counts
///   (`Pronto para desenvolver? Pronto.` says it, `Done?` does not);
/// - a word that denies it or holds it back does so wherever it is (`Not yet
///   done`, `Pronto: não`, `Quase pronto`), and one that puts it ahead, up to
///   two words before it (`To be done`, `A ser feito`): review of 508816d,
///   where `## Not done` closed the tasks under it;
/// - `Pronto` is also "ready", so it says it only where the heading ends or
///   has punctuation after it, and nowhere in a heading that says what
///   something is ready for (`Pronto? Não, pronto para desenvolver`): #854.
pub(super) fn is_done_heading(h: &str) -> bool {
    const DONE: [&str; 5] = ["done", "feito", "feitos", "finished", "completed"];
    const READY: [&str; 2] = ["pronto", "prontos"];
    // `t` is what is left of `isn't`; a definition of done closes nothing.
    const DENIED: [&str; 19] = [
        "not",
        "t",
        "cannot",
        "never",
        "nothing",
        "none",
        "almost",
        "definition",
        "não",
        "nao",
        "nunca",
        "nada",
        "nenhum",
        "nenhuma",
        "quase",
        "falta",
        "faltam",
        "definição",
        "definicao",
    ];
    const AHEAD: [&str; 6] = ["be", "being", "ser", "sendo", "sem", "no"];
    const FOR: [&str; 3] = ["para", "pra", "p"];
    let h = h.to_lowercase();
    let answer = h.rsplit(['?', '？']).next().unwrap_or_default();
    // The words between two punctuation marks, together.
    let runs: Vec<Vec<&str>> = answer
        .split(|c: char| !c.is_alphanumeric() && !c.is_whitespace())
        .map(|run| run.split_whitespace().collect())
        .collect();
    // `no` alone is the English answer (`Done: no`); in a run it may be the
    // Portuguese "in the" (`Feito no servidor`).
    if runs.iter().any(|run| run[..] == ["no"]) {
        return false;
    }
    // Each word, and whether another one comes after it with only space in
    // between.
    let words: Vec<(&str, bool)> = runs
        .iter()
        .flat_map(|run| run.iter().enumerate().map(|(i, &w)| (w, i + 1 < run.len())))
        .collect();
    if words.iter().any(|(w, _)| DENIED.contains(w)) {
        return false;
    }
    let ready_for = words
        .windows(2)
        .any(|w| READY.contains(&w[0].0) && FOR.contains(&w[1].0));
    words.iter().enumerate().any(|(i, (w, runs_on))| {
        let says = DONE.contains(w)
            || w.starts_with("concluíd")
            || w.starts_with("concluid")
            || (READY.contains(w) && !runs_on && !ready_for);
        says && !words[i.saturating_sub(2)..i]
            .iter()
            .any(|(p, _)| AHEAD.contains(p))
    })
}

/// Whether heading `h` says that what is under it is what comes next. Only
/// whole words say it (#854): not `Metodologia`, `Independentes` or
/// `Next.js`, where the dot joins the word.
///
/// `Para fazer` is also "in order to do", so it says it only where nothing
/// comes after it or what does tells when or where (`O que falta para fazer
/// hoje`), not what is done (`Ferramentas usadas para fazer a migração`). So
/// does `a fazer`, but where it opens the heading what follows is the work
/// itself (`A fazer o deploy`).
pub(super) fn is_next_heading(h: &str) -> bool {
    const NEXT: [&str; 9] = [
        "next",
        "próximo",
        "próximos",
        "proximo",
        "proximos",
        "pendente",
        "pendentes",
        "todo",
        "todos",
    ];
    // What may come after `a fazer` without being what is done.
    const WHEN: [&str; 26] = [
        "hoje",
        "amanhã",
        "amanha",
        "agora",
        "ainda",
        "já",
        "logo",
        "antes",
        "depois",
        "até",
        "ate",
        "em",
        "no",
        "na",
        "nos",
        "nas",
        "neste",
        "nesta",
        "nesse",
        "nessa",
        "e",
        "ou",
        "primeiro",
        "futuramente",
        "quando",
        "se",
    ];
    let h = h.to_lowercase();
    if h.split(|c: char| !c.is_alphanumeric() && c != '.')
        .any(|w| NEXT.contains(&w.trim_matches('.')))
    {
        return true;
    }
    // The words between two punctuation marks, together.
    h.split(|c: char| !c.is_alphanumeric() && !c.is_whitespace())
        .any(|run| {
            let run: Vec<&str> = run.split_whitespace().collect();
            run.windows(2).enumerate().any(|(i, w)| {
                matches!(w, ["a" | "para" | "pra", "fazer"])
                    && ((i == 0 && w[0] == "a")
                        || run.get(i + 2).is_none_or(|after| WHEN.contains(after)))
            })
        })
}

/// Long first lines become a short title, with the full text as the body.
/// The title is one line, as the store asks (#363): a line break in the
/// text (a file name that has one) becomes a space, not a refusal that
/// would stop the whole import.
pub(super) fn title_and_body(text: &str) -> (String, Option<String>) {
    let text = one_line(text.trim());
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
pub(super) fn section_title(under: &str, section: &str) -> (String, Option<String>) {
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
