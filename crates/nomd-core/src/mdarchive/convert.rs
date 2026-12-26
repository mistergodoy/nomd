//! The conversion, by the agent: a file read in parts or skimmed, classified
//! and closed, and what is left to convert.
//!
//! **Conversion, by the agent**: the start of the next session says
//! what is pending ([`Store::md_pending_line`]). The agent reads the
//! inventory first, then works in a fixed order (decision of the owner,
//! 08/12/2026, #136; [`order`](super::order)): the `AGENTS.md` and
//! `CLAUDE.md` files and their variants ([`is_agent_file`]), which set
//! how the project works; then a subagent
//! skims the others ([`Store::md_skim`]: outline and opening, not
//! counted as read) and records what each does and its main subject
//! ([`Store::md_classify`]); then the files of standing rules, of
//! decisions and notes, of work to do, and the others. Each file is read
//! in parts ([`Store::md_part`]), turned into rules, items, the brief or
//! handoffs with the usual tools, and closed with [`Store::md_done`].
//! What each piece becomes is decided by what it says
//! ([`CONVERT_GUIDE`]): the category only orders the work. The order is
//! enforced (decision of the owner, 21/12/2026, #136, #705): a part of a
//! file is refused while a file of an earlier step is open, or, but for
//! the agent files, one is not classified. The skim is free at any step,
//! the files of one step may be read at once, and an empty file or a
//! duplicate holds nothing. `md_done`
//! refuses a file with parts not read, unless forced. A big file may be
//! converted in batches of parts, by several subagents: who read each
//! part is recorded (`md_reads`, #709), one read again by another
//! conversation says so, and a subagent that did not read them all does
//! not close the file, whose note covers it whole. One session at a time
//! converts a file (#422): the first to read a part of it holds it until it
//! ends ([`MdFile::held_by`]), and another is refused its parts and its
//! closing, unless it takes it over ([`Store::md_take_over`]). Files stay
//! archived: one goes back
//! ([`Store::md_restore`]) only when the user asks (decision of the
//! owner, 08/12/2026), and a later scan leaves it where it is.

use std::path::Path;

use rusqlite::params;

use super::order::{MdCategory, Step, is_agent_file, queue, step_label};
use super::parts::{PART_CHARS, is_empty_text, split_parts};
use super::{EMPTY_NOTE, MdFile, MdStatus, meanwhile};
use crate::encoding::{Text, decode};
use crate::markdown::Fences;
use crate::text::sha256_hex;
use crate::{Error, Result, Store, db};

/// How to convert, for the agent: said with the inventory (#136).
pub const CONVERT_GUIDE: &str = "\
How to convert, in this order (the inventory above lists the pending files in it):
1. The AGENTS.md and CLAUDE.md files first: they say how the project works, and the rest is \
judged against them.
2. Then classify the others, without converting them: launch one subagent (in Claude Code, \
the Agent tool) that, for every pending file marked \"not skimmed\", calls `md_read` with \
`skim: true` (its outline and opening, not counted as read) and records with `md_classify` a \
one-line summary of what the file does and its main subject: `rules` (standing instructions \
for the agent), `decisions` (choices with their reasons, findings, notes), `todo` (tasks, \
bugs, debts, next steps) or `other`. A file that also holds standing instructions says so in \
its summary; one that is mostly that is `rules`. Without subagents, skim them yourself.
3. Convert the files of `rules`, then `decisions`, then `todo`, then `other`, in the \
inventory's order.
The order is enforced: a part of a file is refused while a file of an earlier step is open \
(not closed nor put back) or one is not classified. Files of the same step may be read at \
once, by subagents, and a skim is free at any time. So with no brief yet, write a first one \
from the skim of the file that presents the project (a README), and complete it when that \
file's step comes.
Each file: read every part (`md_read` with id and part), judge it by what it says, not by \
its name or category, and put each piece where it belongs, `search` first so nothing is \
duplicated: a standing instruction, a rule (`create_rule`; `always` only for what every \
session needs); what the project is, its stack and where things are, the brief \
(`set_brief`, if it says more than the current one); work to do, task, bug or debt items; a \
choice with its reason, a decision; a finding worth keeping, a note; the next steps of an \
old handoff, tasks. Drop what is done, stale or already in the database. Then close the \
file with `md_done` and a one-line note of what it became.
A big file may go in batches of parts to several subagents. Give each its own range, with no \
part in two of them, and tell it to read no other, not to call `md_done`, and to report what \
its parts became (rules, items) and what it dropped, and why. Once the last batch is back, \
close the file yourself, with one note for the whole file put together from every report, \
what was dropped included.
The first session to read a part of a file holds it until it ends, and another one is refused: \
leave a file that the inventory says another session is converting to it.
Tracked files that name an archived one are listed below the inventory: with it gone, a \
test or a tool that reads it stops, and a citation is dead. Before the removal is committed, \
adapt those that read it and point the citations at the item or rule it became; look too for \
its name without the extension, which the list leaves out. Files outside the repository (your \
harness's global agents, memories, the user's configuration) may cite it as well: never edit \
one without asking the user first, as no commit nor restore undoes that.
The files under ~/.claude/projects/ are Claude Code's auto memory of this project, which it \
no longer loads: mostly the user's working rules and decisions, converted like the others. They \
are copies, and the originals stay as they are: do not edit nor delete them. They may name the \
user's machines and addresses: that goes into the database only, never into a tracked file.
Every file stays archived, a README or a license too: never put one back on your own. When \
a file looks needed where it was (a README, a license, docs a site is built from), say so to \
the user once you are done; they ask for it back if they want it (`md_done` with \
`keep: true`, or `nomd md restore ID`).";

/// What comes after the last part of a file: how to close it, and the
/// next file in the order.
const FILE_DONE: &str = "Put each piece where it belongs (`search` first), \
then `md_done` with a one-line note of what the file became.";

/// [`FILE_DONE`] for a subagent that read only some of the parts (#709).
const BATCH_DONE: &str = "Other conversations read some of them, so do not close the file: put \
each piece of yours where it belongs (`search` first) and report to the agent that started you \
what your parts became and what you dropped. It closes the file, with a note for all of it.";

/// What [`FILE_DONE`] adds when other conversations read some of the
/// parts, for the one that closes the file (#709).
const WHOLE_NOTE: &str = " Other conversations read some of the parts: close it once they are \
done with theirs, and the note covers the whole file, what they dropped included.";

impl Store {
    /// Part `part` (1-based) of archived file `id`, with a header saying
    /// where it is and what comes next, and a warning when its text is not
    /// the file whole ([`decode`]); the part counts as read. The copy must
    /// still match its checksum. An empty file, which has no part, says so
    /// whatever part is asked for (#354). A pending file is refused out of
    /// the order of the conversion (#705): while one of an earlier step is
    /// open, or one is not classified. A part of a pending file that
    /// another conversation already read says so (#709), and a pending file
    /// another session is converting is refused (#422): the first session
    /// to read a part holds it.
    ///
    /// The parts it counts go around the Store's writes: it asks
    /// `Store::check_atomic` before it reads the row (review of 55f359a).
    /// Asked after, the parts read in a transaction left stranded (its
    /// `ROLLBACK` failed) were in what it read, and stayed recorded once
    /// the check undid them.
    pub fn md_part(&mut self, archive_root: &Path, id: i64, part: i64) -> Result<String> {
        self.check_atomic()?;
        let f = self.md_file(id)?;
        let Text { text, lost } = archived_text(archive_root, &f)?;
        let parts = split_parts(&text, PART_CHARS);
        let total = parts.len() as i64;
        if parts.is_empty() {
            // Archived by an older version, left to convert (#354): with no
            // part counted, `md_done` closes it.
            if f.parts != 0 || !f.parts_read.is_empty() {
                self.connection().execute(
                    "UPDATE md_files SET parts = 0, parts_read = '' WHERE id = ?1",
                    [id],
                )?;
            }
            return self.md_empty(&f);
        }
        if f.status == MdStatus::Pending
            && let Some(step) = Step::now(&self.md_files(Some(MdStatus::Pending))?)
        {
            step.admit(&f)?;
        }
        let Some(p) = usize::try_from(part - 1).ok().and_then(|k| parts.get(k)) else {
            return Err(Error::invalid(format!(
                "md #{id} has {total} part(s); ask for 1 to {total}"
            )));
        };
        let others = if f.status == MdStatus::Pending {
            self.md_other_readers(id, part)?
        } else {
            Vec::new()
        };
        // Read again by the same conversation, nothing changes: no write
        // lock is waited for (#745).
        let read = if self.md_counted(&f, part, total)? {
            f.parts_read.clone()
        } else {
            self.atomically(|s| s.md_count_read(id, part, total))?
        };
        let under = if p.under.is_empty() {
            String::new()
        } else {
            format!("; under: {}", p.under.join(" > "))
        };
        let mut out = format!(
            "md #{id} {}, part {part} of {total} (lines {}-{}{under}):\n\n{}",
            f.path,
            p.first_line,
            p.last_line,
            lost_warning(id, lost.as_deref())
        );
        if !others.is_empty() {
            // Only a subagent has a batch to keep to: the main conversation
            // of a later session, told to leave the part, skipped it (#745).
            let what = if self.actor().agent.is_some() {
                "if it is not in the batch you were given, leave it; if it is, `search` before \
                 you record anything from it"
            } else {
                "what it says may be recorded already, or not: `search` before you record \
                 anything from it, and record what is missing"
            };
            out.push_str(&format!(
                "(part {part} was already read by {}: {what}.)\n\n",
                others.join(", ")
            ));
        }
        out.push_str(&p.text);
        if !out.ends_with('\n') {
            out.push('\n');
        }
        let unread: Vec<String> = (1..=total)
            .filter(|k| !read.contains(k))
            .map(|k| k.to_string())
            .collect();
        if unread.is_empty() {
            let next = self.md_next(id)?;
            let batch = !self.md_read_by_others(id, total)?.is_empty();
            let close = match (batch, &self.actor().agent) {
                (false, _) => FILE_DONE.to_owned(),
                (true, Some(_)) => BATCH_DONE.to_owned(),
                (true, None) => format!("{FILE_DONE}{WHOLE_NOTE}"),
            };
            out.push_str(&format!(
                "\n(end of md #{id}: every part read. {close}{next})\n"
            ));
        } else {
            out.push_str(&format!(
                "\n(md #{id}: part(s) {} not read yet)\n",
                unread.join(", ")
            ));
        }
        Ok(out)
    }

    /// Refuses pending file `f` when another session is converting it
    /// (#422); `or` is what else the refusal may offer.
    fn md_not_held(&self, f: &MdFile, or: &str) -> Result<()> {
        match f.held_by {
            Some(holder) if self.actor().session_id != Some(holder) => {
                Err(Error::invalid(format!(
                    "md #{} {} is being converted by session-{holder}, which has not ended: \
                     converted twice, its rules and items would go in twice. Leave it to that \
                     session; only if it stopped halfway, take the file over (`md_read` with \
                     `take_over: true`, or `nomd md read {} --take-over`) and `search` before \
                     recording what it may have recorded{or}",
                    f.id, f.path, f.id
                )))
            }
            _ => Ok(()),
        }
    }

    /// This session converts pending file `id` from now on, whichever held
    /// it (#422): one that died without ending, or stopped halfway; and
    /// reads part `part` of it, as [`Store::md_part`]. The parts read stay
    /// read, and each says who read it. A reading refused (the order of the
    /// conversion, a part it does not have) takes nothing over (#781): both
    /// go in one transaction, or the session would hold a file it did not
    /// read, and the one converting it would be refused.
    pub fn md_take_over(&mut self, archive_root: &Path, id: i64, part: i64) -> Result<String> {
        self.atomically(|s| {
            let f = s.md_file(id)?;
            if f.status != MdStatus::Pending {
                return Err(Error::invalid(format!("md #{id} is already {}", f.status)));
            }
            s.md_hold(id)?;
            s.md_part(archive_root, id, part)
        })
    }

    /// The actor's session, or none, holds file `id` from now on.
    fn md_hold(&self, id: i64) -> Result<()> {
        self.connection().execute(
            "UPDATE md_files SET reader_session = ?1 WHERE id = ?2",
            params![self.actor().session_id, id],
        )?;
        Ok(())
    }

    /// Whether part `part` of `f`, split in `total` now, is counted as read
    /// by this conversation, and the file, pending, held by its session:
    /// [`Store::md_count_read`] would write nothing.
    fn md_counted(&self, f: &MdFile, part: i64, total: i64) -> Result<bool> {
        let who = self.actor();
        if f.parts != total
            || !f.parts_read.contains(&part)
            || f.parts_read.iter().any(|k| *k > total)
            || (f.status == MdStatus::Pending && f.held_by != who.session_id)
        {
            return Ok(false);
        }
        Ok(self.connection().query_row(
            "SELECT EXISTS (SELECT 1 FROM md_reads
                             WHERE md_id = ?1 AND part = ?2
                               AND session_id IS ?3 AND agent IS ?4)",
            params![f.id, part, who.session_id, who.agent],
            |r| r.get(0),
        )?)
    }

    /// Counts part `part` of file `id`, split in `total` now, as read, and
    /// by whom (#709); the parts read so far. The row is read here, in the
    /// caller's transaction, so that parts read at once by several
    /// processes all count.
    fn md_count_read(&mut self, id: i64, part: i64, total: i64) -> Result<Vec<i64>> {
        let f = self.md_file(id)?;
        self.md_not_held(&f, "")?;
        // Read here, in the transaction that writes it: of two sessions that
        // read the file at once, one holds it and the other is refused.
        let session = self.actor().session_id;
        if f.status == MdStatus::Pending && session.is_some() && f.held_by.is_none() {
            self.md_hold(id)?;
        }
        // The parts as split now: a file archived by an older version may
        // have been split otherwise (#349), and `md_done` counts the parts
        // recorded, so the count follows the split.
        let mut read: Vec<i64> = f
            .parts_read
            .iter()
            .copied()
            .filter(|k| *k <= total)
            .collect();
        if !read.contains(&part) {
            read.push(part);
            read.sort_unstable();
        }
        if read != f.parts_read || total != f.parts {
            let list = read
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            self.connection().execute(
                "UPDATE md_files SET parts = ?1, parts_read = ?2 WHERE id = ?3",
                params![total, list, id],
            )?;
        }
        let who = self.actor();
        self.connection().execute(
            "INSERT INTO md_reads(md_id, part, session_id, agent)
             SELECT ?1, ?2, ?3, ?4
              WHERE NOT EXISTS (SELECT 1 FROM md_reads
                                 WHERE md_id = ?1 AND part = ?2
                                   AND session_id IS ?3 AND agent IS ?4)",
            params![id, part, who.session_id, who.agent],
        )?;
        Ok(read)
    }

    /// The conversations other than this one that read part `part` of file
    /// `id` (#709), as the reader of the part is told.
    fn md_other_readers(&self, id: i64, part: i64) -> Result<Vec<String>> {
        let who = self.actor();
        let mut stmt = self.connection().prepare(
            "SELECT session_id, agent FROM md_reads
              WHERE md_id = ?1 AND part = ?2 AND NOT (session_id IS ?3 AND agent IS ?4)
              ORDER BY id",
        )?;
        let rows = stmt.query_map(params![id, part, who.session_id, who.agent], |r| {
            Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<String>>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (session, agent) = row?;
            let of = match session {
                Some(_) if session == who.session_id => "this session".to_owned(),
                Some(n) => format!("session-{n}"),
                None => "no session (the CLI)".to_owned(),
            };
            out.push(match agent {
                Some(a) => format!("subagent {a} of {of}"),
                None if session.is_some() => format!("the main conversation of {of}"),
                None => of,
            });
        }
        Ok(out)
    }

    /// The parts of file `id`, up to `total`, that other conversations read
    /// and this one did not (#709). One read before the readers were
    /// recorded is not among them.
    fn md_read_by_others(&self, id: i64, total: i64) -> Result<Vec<i64>> {
        let who = self.actor();
        db::rows(
            self.connection(),
            "SELECT part FROM md_reads WHERE md_id = ?1 AND part <= ?2
              GROUP BY part HAVING NOT max(session_id IS ?3 AND agent IS ?4)
              ORDER BY part",
            params![id, total, who.session_id, who.agent],
            |r| r.get(0),
        )
    }

    /// What follows file `id` in the order of the conversion, for the
    /// end of a file: the next pending file, or that none is left, and the
    /// step the conversion is at (#705).
    fn md_next(&self, id: i64) -> Result<String> {
        let pending = self.md_files(Some(MdStatus::Pending))?;
        let Some(next) = queue(&pending).into_iter().find(|n| n.id != id) else {
            return Ok(" It is the last file to convert.".to_owned());
        };
        let next = if !is_agent_file(&next.path)
            && pending.iter().any(|f| {
                f.id != id && f.parts > 0 && !is_agent_file(&f.path) && f.category.is_none()
            }) {
            " Next in the order: classify the files not classified yet.".to_owned()
        } else {
            format!(" Next in the order: md #{} {}.", next.id, next.path)
        };
        let step = Step::now(&pending).map_or_else(String::new, |s| format!(" {}", s.line()));
        Ok(next + &step)
    }

    /// What reading or skimming empty file `f` says (#354): nothing to
    /// read and, left to convert by an older version, how to close it.
    fn md_empty(&self, f: &MdFile) -> Result<String> {
        let close = if f.status == MdStatus::Pending {
            format!(
                " Close it with `md_done` and the note \"{EMPTY_NOTE}\".{}",
                self.md_next(f.id)?
            )
        } else {
            String::new()
        };
        Ok(format!(
            "md #{} {} is empty (nothing but blank space): no part to read, nothing to \
             convert.{close}\n",
            f.id, f.path
        ))
    }

    /// A skim of archived file `id`, to classify it before converting
    /// (#136): its size, the outline of its headings and its opening.
    /// Nothing counts as read. An empty file says so instead (#354): there
    /// is nothing to classify.
    pub fn md_skim(&self, archive_root: &Path, id: i64) -> Result<String> {
        let f = self.md_file(id)?;
        let Text { text, lost } = archived_text(archive_root, &f)?;
        if is_empty_text(&text) {
            return self.md_empty(&f);
        }
        let mut out = format!(
            "md #{id} {} (skim: {} lines, {} part(s){}):\n",
            f.path,
            f.lines,
            f.parts,
            f.category
                .map(|c| format!(", classified {c}"))
                .unwrap_or_default()
        );
        if lost.is_some() {
            out.push('\n');
            out.push_str(lost_warning(id, lost.as_deref()).trim_end());
            out.push('\n');
        }
        let heads = outline(&text);
        if heads.is_empty() {
            out.push_str("\noutline: no headings\n");
        } else {
            out.push_str("\noutline:\n");
            for (line, h) in heads.iter().take(SKIM_HEADINGS) {
                out.push_str(&format!("  {line:>5}  {h}\n"));
            }
            if heads.len() > SKIM_HEADINGS {
                out.push_str(&format!("  ... {} more\n", heads.len() - SKIM_HEADINGS));
            }
        }
        let opening = split_parts(&text, SKIM_CHARS)
            .into_iter()
            .next()
            .map(|p| p.text)
            .unwrap_or_default();
        out.push_str("\nopening:\n\n");
        out.push_str(&opening);
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&format!(
            "\n(skim only, not counted as read. Record it: `md_classify` id {id}, a category \
             ({}) and a one-line summary of what the file does.)\n",
            MdCategory::all_named()
        ));
        Ok(out)
    }

    /// Records what the skim of pending file `id` found: its main
    /// subject, one of [`MdCategory`] whatever its case, and a one-line
    /// summary. Classifying again replaces both. Returns the subject
    /// recorded. A write around the Store's: it asks
    /// `Store::check_atomic` before it reads the row, as
    /// [`Store::md_part`] does.
    pub fn md_classify(&mut self, id: i64, category: &str, summary: &str) -> Result<MdCategory> {
        self.check_atomic()?;
        let f = self.md_file(id)?;
        if f.status != MdStatus::Pending {
            return Err(Error::invalid(format!("md #{id} is already {}", f.status)));
        }
        let given = category.trim().to_lowercase();
        let category: MdCategory = given.parse().map_err(|_| {
            Error::invalid(format!(
                "category {given:?}: one of {}",
                MdCategory::all_named()
            ))
        })?;
        let summary = crate::text::flat(summary);
        if summary.is_empty() {
            return Err(Error::invalid("say in a line what the file does"));
        }
        crate::secrets::refuse("the summary", &summary)?;
        self.connection().execute(
            "UPDATE md_files SET category = ?1, summary = ?2 WHERE id = ?3",
            params![category, summary, id],
        )?;
        Ok(category)
    }

    /// File `id` was converted: closed with `note` (what it became).
    /// Refused while some part is unread, unless `force`; and so to a
    /// subagent when other conversations read parts it did not (#709): its
    /// note would cover its batch alone, and the agent that started it
    /// closes the file; and to a session while another converts it (#422),
    /// unless `force`. The row is read and written in one transaction
    /// (#732): a put back by another process ([`Store::md_restore`])
    /// between the two left a file back in its worktree recorded as
    /// converted. It is [`Store::atomically`]'s, which undoes one left
    /// stranded before anything is read (review of 55f359a): the last part
    /// read in it let this close the file without `force`.
    pub fn md_done(&mut self, id: i64, note: &str, force: bool) -> Result<()> {
        self.atomically(|s| s.md_convert(id, note, force))
    }

    /// [`Store::md_done`], in its transaction.
    fn md_convert(&mut self, id: i64, note: &str, force: bool) -> Result<()> {
        let f = self.md_file(id)?;
        if f.status != MdStatus::Pending {
            return Err(Error::invalid(format!("md #{id} is already {}", f.status)));
        }
        if !force {
            self.md_not_held(&f, ", or force")?;
        }
        let unread: Vec<String> = (1..=f.parts)
            .filter(|k| !f.parts_read.contains(k))
            .map(|k| k.to_string())
            .collect();
        if !unread.is_empty() && !force {
            // A subagent with a batch, before the others read theirs, was
            // told to read them or force, and closed the file with a note
            // for its batch alone (#745).
            let how = if self.actor().agent.is_some() {
                ". If you were given only some of the parts, do not close the file: report what \
                 yours became and what you dropped to the agent that started you, which closes \
                 it. If the whole file is yours, read them"
            } else {
                "; read them, or force"
            };
            return Err(Error::invalid(format!(
                "md #{id}: part(s) {} not read{how}",
                unread.join(", ")
            )));
        }
        if self.actor().agent.is_some() && !force {
            let others = self.md_read_by_others(id, f.parts)?;
            if !others.is_empty() {
                let others: Vec<String> = others.iter().map(i64::to_string).collect();
                return Err(Error::invalid(format!(
                    "md #{id}: part(s) {} were read by other conversations, not by you: report \
                     what your parts became and what you dropped to the agent that started you, \
                     which closes the file with one note for all of it. If the whole file is yours \
                     to finish (a conversion that another conversation stopped halfway), read \
                     those parts too, `search` before recording from them, and close it; with \
                     every batch's report in hand, force",
                    others.join(", ")
                )));
            }
        }
        let note = note.trim();
        if note.is_empty() {
            return Err(Error::invalid("say in a line what the file became"));
        }
        crate::secrets::refuse("the note", note)?;
        meanwhile("converting");
        self.connection().execute(
            "UPDATE md_files SET status = 'converted', note = ?1, session_id = ?2,
                    done_at = strftime('%Y-%m-%dT%H:%M:%SZ','now')
              WHERE id = ?3",
            params![note, self.actor().session_id, id],
        )?;
        Ok(())
    }

    /// For the start of a session: the archived files still to convert,
    /// in the order they are converted (#136), in one line, or `None`.
    pub fn md_pending_line(&self) -> Result<Option<String>> {
        let pending = self.md_files(Some(MdStatus::Pending))?;
        if pending.is_empty() {
            return Ok(None);
        }
        let q = queue(&pending);
        const LISTED: usize = 6;
        let mut names: Vec<String> = q
            .iter()
            .take(LISTED)
            .map(|f| {
                let parts = match f.parts {
                    // Archived by an older version (#354).
                    0 => "empty".to_owned(),
                    1 => "1 part".to_owned(),
                    n => format!("{n} parts"),
                };
                format!("md #{} {} ({parts}{})", f.id, f.path, converting_by(f))
            })
            .collect();
        if q.len() > LISTED {
            names.push(format!("{} more", q.len() - LISTED));
        }
        let unskimmed = q
            .iter()
            .filter(|f| !is_agent_file(&f.path) && f.category.is_none())
            .count();
        let unskimmed = if unskimmed == 0 {
            String::new()
        } else {
            format!(" {unskimmed} not classified yet.")
        };
        let step = Step::now(&pending).map_or_else(String::new, |s| format!(" {}", s.line()));
        let memory = match q.iter().filter(|f| f.is_memory()).count() {
            0 => String::new(),
            n => format!(" ({n} copied from Claude Code's auto memory)"),
        };
        Ok(Some(format!(
            "{} markdown file(s) archived from the worktree{memory} wait to be converted into the \
             database: {}.{unskimmed}{step} Start with `md_read` without an id: the inventory and \
             the order (AGENTS.md and CLAUDE.md first, then a subagent classifies the rest); \
             then read each file with `md_read` (id and part) and close it with `md_done`. \
             The inventory also lists the tracked files that cite or read them: fix those \
             before committing the removal.\n",
            q.len(),
            names.join(", ")
        )))
    }
}

/// Who is converting `f`, for the lists of pending files (#422).
fn converting_by(f: &MdFile) -> String {
    f.held_by
        .map(|s| format!(", session-{s} is converting it"))
        .unwrap_or_default()
}

/// The inventory as text, for `md_read` without an id and `nomd md ls`:
/// the pending files in the order they are converted (#136), after the step
/// the conversion is at (#705), then the others.
pub fn inventory_text(files: &[MdFile]) -> String {
    if files.is_empty() {
        return "(no markdown file archived: `nomd md scan` makes the inventory)\n".to_owned();
    }
    let mut out = String::new();
    let pending = queue(files);
    if !pending.is_empty() {
        out.push_str("to convert, in this order:\n");
    }
    if let Some(step) = Step::now(files) {
        out.push_str(&format!("{}\n", step.line()));
    }
    for (n, f) in pending.iter().enumerate() {
        out.push_str(&format!(
            "{:>3}. md #{:<3} {:<11} {}  ({} lines, {} part(s), read {}/{}, sha256 {}{})\n",
            n + 1,
            f.id,
            step_label(f),
            f.path,
            f.lines,
            f.parts,
            f.parts_read.len(),
            f.parts,
            &f.sha256[..12],
            converting_by(f)
        ));
        if let Some(s) = &f.summary {
            out.push_str(&format!("                     {s}\n"));
        }
    }
    let rest: Vec<&MdFile> = files
        .iter()
        .filter(|f| f.status != MdStatus::Pending)
        .collect();
    if !rest.is_empty() {
        if !pending.is_empty() {
            out.push('\n');
        }
        out.push_str("done:\n");
    }
    for f in rest {
        out.push_str(&format!(
            "     md #{:<3} {:<11} {}  ({} lines, {} part(s), sha256 {})",
            f.id,
            f.status,
            f.path,
            f.lines,
            f.parts,
            &f.sha256[..12]
        ));
        if let Some(n) = &f.note {
            out.push_str(&format!("  {n}"));
        }
        out.push('\n');
    }
    out
}

/// The text of the archived copy of `f`, checked against its checksum
/// ([`decode`]): without a byte order mark at its start (#275), which
/// would hide the first heading from the outline and from what the parts
/// fall under, and UTF-16 read as such (#351).
fn archived_text(archive_root: &Path, f: &MdFile) -> Result<Text> {
    let raw = std::fs::read(archive_root.join(&f.archive_path)).map_err(|e| {
        Error::invalid(format!(
            "md #{}: cannot read its archived copy {}: {e}",
            f.id, f.archive_path
        ))
    })?;
    if sha256_hex(&raw) != f.sha256 {
        return Err(Error::invalid(format!(
            "md #{}: the archived copy changed since it was archived (checksum)",
            f.id
        )));
    }
    Ok(decode(&raw))
}

/// What a part or a skim of file `id` says first when its text is not
/// the file whole (#351): only a file archived before the scan kept such
/// files where they are.
fn lost_warning(id: i64, lost: Option<&str>) -> String {
    lost.map_or_else(String::new, |why| {
        format!(
            "(warning: md #{id}: {why}. What is not text in it reads as U+FFFD or NUL here; \
             the archived copy keeps the bytes. Before converting it, tell the user: put back \
             (`nomd md restore {id}`), saved as UTF-8 and scanned again, it reads whole.)\n\n"
        )
    })
}

/// How many headings a skim lists, and about how many characters of the
/// opening it shows.
const SKIM_HEADINGS: usize = 40;
const SKIM_CHARS: usize = 1500;

/// The headings of a markdown text, as [`Fences`] reads them (none in a
/// code block), with their line numbers (1-based).
fn outline(text: &str) -> Vec<(usize, String)> {
    let mut fences = Fences::default();
    let mut heads = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if fences.read(line).heading.is_some() {
            heads.push((n + 1, line.trim().to_owned()));
        }
    }
    heads
}
