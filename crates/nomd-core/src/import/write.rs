//! The entries of a file written to the database.
//!
//! Every imported item is tagged `imported` and references its file by its
//! path from the root of the worktree, however the command named it
//! ([`crate::file_refs`]).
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
//! is the owner's to settle; [`Store::import_entries`]): `nomd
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

use std::collections::HashSet;

use super::parser::title_and_body;
use super::{Entry, name, stem};
use crate::model::{Kind, NewItem, RefKind, Status};
use crate::store::{session_named, waiting_reason};
use crate::topics::IMPORTED;
use crate::{AskOwner, Error, Kept, Result, Store, db};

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

/// Whether the start of a session had room for what was `written`, a brief
/// or a handoff: what it has none for is kept as a note (#279).
fn fits<T>(written: Result<T>) -> Result<bool> {
    match written {
        Err(Error::PastStartBudget(_)) => Ok(false),
        written => written.map(|_| true),
    }
}

impl Store {
    /// Writes the entries of one file. `source` is recorded as a file
    /// reference of each item. While the project has an objective, each
    /// decision is put through `check` before it is written (#668: one that
    /// diverges from it is the owner's to settle): a judge reading it
    /// against the objective, or one that reads nothing and asks the owner
    /// about every decision.
    ///
    /// A check that does not run, none given while there is an objective,
    /// or an objective that changes while one runs, stops the import there,
    /// an error: what came before stays, and importing the file again goes
    /// on from it.
    pub fn import_entries(
        &mut self,
        source: &str,
        entries: &[Entry],
        check: Option<&mut DecisionCheck<'_>>,
    ) -> Result<ImportReport> {
        let mut import = Import {
            store: self,
            source,
            check,
            taken: HashSet::new(),
            to_close: Vec::new(),
            report: ImportReport::default(),
        };
        // The item of each entry that is one.
        let mut ids: Vec<Option<i64>> = vec![None; entries.len()];
        for (n, entry) in entries.iter().enumerate() {
            // A markdown file may hold a key: it comes in masked (#169), not
            // refused, or one secret would stop the whole import.
            match entry.masked() {
                Entry::Item {
                    kind,
                    title,
                    body,
                    done,
                    parent,
                } => {
                    let mut new = NewItem::new(kind, title);
                    new.body = body;
                    new.parent_id = parent.and_then(|p| ids[p]);
                    ids[n] = Some(import.item(new, done)?);
                }
                Entry::Rule { text } => import.rule(&text)?,
                Entry::Handoff { summary, next_step } => import.handoff(&summary, &next_step)?,
                Entry::Brief { text } => import.brief(text)?,
            }
        }
        import.close_all_checked()?;
        Ok(import.report)
    }
}

/// The import of one file.
struct Import<'a, 'c> {
    store: &'a mut Store,
    /// The file, as its items reference it.
    source: &'a str,
    check: Option<&'a mut DecisionCheck<'c>>,
    /// The items its entries stand for, created or found: one item is never
    /// two entries (#276).
    taken: HashSet<i64>,
    /// Those it checks as done, in its order.
    to_close: Vec<i64>,
    report: ImportReport,
}

impl Import<'_, '_> {
    /// The item an entry stands for: the one an earlier import of the file
    /// wrote, or `new`, written now.
    fn item(&mut self, mut new: NewItem, done: bool) -> Result<i64> {
        if let Some(id) = self.imported_before(&new)? {
            self.taken.insert(id);
            self.report.skipped += 1;
            // Checked, and left open by an import that could not close it
            // then (#278): closed now.
            if done && self.left_open_by_import(id)? {
                self.to_close.push(id);
            }
            return Ok(id);
        }
        // A parent closed in the database refuses open children.
        if let Some(p) = new.parent_id
            && self.store.get_item(p)?.status.is_closed()
        {
            new.parent_id = None;
        }
        self.mark(&mut new);
        let id = if new.kind == Kind::Decision {
            self.decision(new).map_err(|e| self.stopped(e))?
        } else {
            self.store.create_item(new)?
        };
        self.taken.insert(id);
        if done {
            self.to_close.push(id);
        }
        self.report.items += 1;
        Ok(id)
    }

    fn rule(&mut self, text: &str) -> Result<()> {
        let exists: bool = self.store.connection().query_row(
            "SELECT EXISTS (SELECT 1 FROM rules WHERE text = ?1)",
            [text],
            |r| r.get(0),
        )?;
        if exists {
            self.report.skipped += 1;
            return Ok(());
        }
        self.store.create_rule("project", text, true)?;
        self.report.rules += 1;
        Ok(())
    }

    /// Read whole at the start of every session: one that does not fit there
    /// is kept as a note, not refused (#279), or the import would stop
    /// halfway.
    fn handoff(&mut self, summary: &str, next_step: &str) -> Result<()> {
        let external = format!("import:{}", self.source);
        let exists = session_named(self.store.connection(), &external, false)?.is_some();
        let title = title_and_body(&format!("Handoff imported from {}", name(self.source))).0;
        if exists || self.is_kept(&title)? {
            self.report.skipped += 1;
            return Ok(());
        }
        let written = self
            .store
            .record_handoff_apart(Some(&external), summary, next_step);
        if fits(written)? {
            self.report.handoffs += 1;
            return Ok(());
        }
        self.keep_as_note("handoff", title, format!("{summary}\n\n{next_step}"))
    }

    /// Read whole at the start of every session too. One already written is
    /// not replaced.
    fn brief(&mut self, text: String) -> Result<()> {
        // Titled as a brief too long for any session is.
        let title = title_and_body(stem(self.source)).0;
        if self.store.brief()?.is_some() || self.is_kept(&title)? {
            self.report.skipped += 1;
            return Ok(());
        }
        if fits(self.store.set_brief(&text))? {
            self.report.brief = true;
            return Ok(());
        }
        self.keep_as_note("brief", title, text)
    }

    /// Whether an import of the file wrote a note titled `title`: a handoff
    /// or a brief kept as one, which importing the file again does not write
    /// twice in any form.
    fn is_kept(&self, title: &str) -> Result<bool> {
        Ok(self.store.connection().query_row(
            "SELECT EXISTS (
               SELECT 1 FROM items i
                WHERE i.kind = 'note' AND lower(i.title) = lower(?1)
                  AND EXISTS (SELECT 1 FROM refs r
                               WHERE r.item_id = i.id AND r.kind = 'file' AND r.value = ?2))",
            rusqlite::params![title, self.source.trim()],
            |r| r.get(0),
        )?)
    }

    /// Writes `body`, a `handoff` or a `brief` that the start of a session
    /// cannot hold, as a note titled `title` (#279).
    fn keep_as_note(&mut self, what: &'static str, title: String, body: String) -> Result<()> {
        let mut new = NewItem::new(Kind::Note, title);
        new.body = Some(body);
        self.mark(&mut new);
        let id = self.store.create_item(new)?;
        self.taken.insert(id);
        self.report.items += 1;
        self.report.as_notes.push(AsNote { id, what });
        Ok(())
    }

    /// `new` as an imported item: the file it is from, and its topic.
    fn mark(&self, new: &mut NewItem) {
        new.refs = vec![(RefKind::File, self.source.to_owned())];
        new.tags = vec![IMPORTED.to_owned()];
    }

    /// The item the entry `new` already is: one of its kind and title (case
    /// aside) that an import of the file wrote, with it as a file
    /// reference, and that no other entry of this import stands for, the
    /// one under the same parent first. One made by hand, or from another
    /// file, with the title is another item (#478): the `## Context` of the
    /// second ADR is not that of the first. What this import created is in
    /// `taken`, so a title the file repeats (a `Testes` subtask under two
    /// tasks) is not "already there" because of the first one (#276).
    fn imported_before(&self, new: &NewItem) -> Result<Option<i64>> {
        let found: Vec<(i64, Option<i64>)> = db::rows(
            self.store.connection(),
            "SELECT i.id, i.parent_id FROM items i
              WHERE i.kind = ?1 AND lower(i.title) = lower(?2)
                AND EXISTS (SELECT 1 FROM refs r
                             WHERE r.item_id = i.id AND r.kind = 'file' AND r.value = ?3)
              ORDER BY i.id",
            rusqlite::params![new.kind, new.title, self.source.trim()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let free: Vec<&(i64, Option<i64>)> = found
            .iter()
            .filter(|(id, _)| !self.taken.contains(id))
            .collect();
        let same_parent = free.iter().find(|(_, p)| *p == new.parent_id);
        Ok(same_parent.or(free.first()).map(|(id, _)| *id))
    }

    /// Whether item `id`, found already there for an entry the file
    /// checks, is one an earlier import of it left open (#278): open work
    /// with the file as a reference, never closed. One closed and reopened
    /// since was reopened on purpose, and work that someone started or
    /// blocked is theirs: the check mark does not close them.
    fn left_open_by_import(&self, id: i64) -> Result<bool> {
        Ok(self.store.connection().query_row(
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
            rusqlite::params![id, self.source.trim(), id.to_string()],
            |r| r.get(0),
        )?)
    }

    /// Writes the decision `new` (#668). While the project has an
    /// objective, it is checked against it first, as the creation of a
    /// decision is, and written in one transaction with its question to the
    /// owner when the check asks one ([`Store::create_checked_decision`]);
    /// a check that did not run, none given, or an objective changed
    /// meanwhile (set while there was none included: the write reads it
    /// again) stops the import there, an error: what came before stays, and
    /// importing the file again goes on from it. No decision comes in
    /// unchecked while there is an objective (the owner's answer of
    /// 20/12/2026: `nomd import-md` with no judge gives a check that puts
    /// each one to the owner).
    fn decision(&mut self, new: NewItem) -> Result<i64> {
        // Read before the check, which may wait on the network: the write
        // refuses it if it changed meanwhile.
        let objective = self.store.objective()?;
        let (source, title) = (self.source, new.title.clone());
        let stop = |why: &str| {
            Error::invalid(format!(
                "{source}: the decision \"{title}\" was not imported, nor what follows it: {why}. \
                 What came before it is imported: import the file again to go on"
            ))
        };
        let ask = match (&objective, &mut self.check) {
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
            .store
            .create_checked_decision(new, objective.as_deref(), ask)
            .map_err(|e| match e {
                Error::Invalid(why) => stop(&why),
                e => e,
            })?;
        if let Some(task) = task {
            self.report.asked.push((id, task));
        }
        Ok(id)
    }

    /// Closes the items written or found, in the file's order, that it
    /// checks as done. Children first: a parent closes after what is under
    /// it. Then, while a round closes something, again what waited in it: a
    /// checked item may wait on one the file checks after it (B blocks A, a
    /// link made since an earlier import, and the file checks B, then A),
    /// which closes later in the round (review of 508816d). One that still
    /// waits (a checked task over an unchecked subtask) stays open and is
    /// told in the report, with what it waits on once the rest closed, and
    /// the rest closes (#278): the items are all written by now, so stopping
    /// at one would leave the checked ones before it open.
    fn close_all_checked(&mut self) -> Result<()> {
        let to_close = std::mem::take(&mut self.to_close);
        let mut round: Vec<i64> = to_close.into_iter().rev().collect();
        loop {
            let mut waiting: Vec<LeftOpen> = Vec::new();
            let mut closed = false;
            for id in round {
                let item = self.store.get_item(id)?;
                if item.status.is_closed() {
                    continue;
                }
                match self.close_checked(id)? {
                    None => {
                        self.report.closed += 1;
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
                self.report.left_open.extend(waiting.into_iter().rev());
                return Ok(());
            }
            round = waiting.into_iter().map(|l| l.id).collect();
        }
    }

    /// Closes item `id`, which the file checks as done. A checked box says
    /// only that it was done (#225); done goes through in_progress (#229),
    /// and work waiting on another item does not start: then it stays open,
    /// and what it waits on comes back.
    fn close_checked(&mut self, id: i64) -> Result<Option<String>> {
        if let Some(why) = waiting_reason(self.store.connection(), id)? {
            return Ok(Some(why));
        }
        let source = self.source;
        let how = format!("checked as done in {source} when it was imported");
        self.store.set_status(id, Status::InProgress, None)?;
        let kept = Kept::Nothing(format!("imported from {source}: only the check mark"));
        // Done before it was imported: no review to wait for (#553).
        self.store.finish(id, Some(&how), Some(&kept), true)?;
        Ok(None)
    }

    /// What an import that stops at a decision (`e`: its check did not run,
    /// or the objective changed while it ran) returns, once the items it
    /// wrote or found before it that the file checks are closed, as they
    /// would be at the end (review of 64f7f76): what came before the
    /// decision is imported, and importing the file again would stop at the
    /// decision again, leaving them open for as long as its check fails.
    /// Every checkbox of a file is an entry before its sections, so none of
    /// them waits on what the stop left out. The refusal says what came of
    /// what was before it, which the report would have said; another error
    /// (the database's) goes on as it is, with nothing closed.
    fn stopped(&mut self, e: Error) -> Error {
        let why = match e {
            Error::Invalid(why) => why,
            e => return e,
        };
        if let Err(closing) = self.close_all_checked() {
            return Error::invalid(format!(
                "{why}. Closing what it checks before the decision failed too: {closing}"
            ));
        }
        let report = &self.report;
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
