//! What the project says of itself: the brief, the objective below it (#668),
//! and the base branch.

use rusqlite::{Connection, OptionalExtension};

use super::Store;
use crate::{Error, Result, secrets};

/// The brief is read at the start of every session (~700 tokens at most).
pub const BRIEF_MAX_CHARS: usize = 2000;

/// The objective is read at the start of every session too, below the
/// brief (#668): where the project wants to go, in a few lines (~350
/// tokens at most).
pub const OBJECTIVE_MAX_CHARS: usize = 1000;

/// What opens `objective` below the brief, at the start of a session and
/// in `todo` ([`Store::project_text`]): its version ([`objective_version`]),
/// which the reading of a decision against it names, and what it is for,
/// so an agent with no judge to check a decision knows what to do.
pub fn objective_heading(objective: &str) -> String {
    format!(
        "Objective, version {} (where the project is going; a new decision that diverges from it \
         goes to the owner as a question):",
        objective_version(objective)
    )
}

/// The version of the objective `text` (#668): the first 8 hex digits of
/// its SHA-256. An agent's own reading of a decision against the
/// objective names the version it read, and is refused when the objective
/// is no longer that one: the reading is of another objective (review of
/// fab0c21). Equal texts have one version: an objective changed and then
/// changed back still takes a reading of it.
pub fn objective_version(text: &str) -> String {
    let mut hex = crate::mdarchive::sha256_hex(text.trim().as_bytes());
    hex.truncate(8);
    hex
}

/// The base branch as `conn` reads it now ([`Store::base_branch`] keeps
/// it).
pub(super) fn base_branch_of(conn: &Connection) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT value FROM meta WHERE key = 'base_branch'",
        [],
        |r| r.get(0),
    )
    .optional()
}

impl Store {
    /// The base branch (see [`crate::branch`]) as the store last read it
    /// or set it. Inside [`Store::atomically`], once SQLite undid its whole
    /// transaction by itself, the one the outermost began with, which the
    /// database has again (review of 64b70c2): not one that `f` set before
    /// and SQLite took away, which the store keeps until the transaction
    /// ends. With its transaction still open, a `ROLLBACK` failed (review
    /// of cdc5fd9), the one the connection reads in it.
    pub fn base_branch(&self) -> Option<&str> {
        match &self.atomic {
            Some(outermost) if self.undone_atomically() => outermost.began_with.as_deref(),
            _ => self.base_branch.as_deref(),
        }
    }

    /// Branch whose writes are definitive (see [`crate::branch`]). Set by
    /// `init`; changed by `nomd branch base` or by verify when the base was
    /// renamed (#269). What the new base wrote while it was pending becomes
    /// definitive. The old one is marked resolved (a `branch`/`state` event
    /// to `merged`, the mark a resumed branch counts from): what it wrote
    /// as the base stays definitive if a branch of that name comes back,
    /// instead of counting as that branch's pending work.
    pub fn set_base_branch(&mut self, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::invalid("base branch name is empty"));
        }
        // Not `write`: that would register the branch as pending before it
        // becomes the base.
        self.write_with(false, |w| {
            // Under the lock: another process may have changed it.
            let old = base_branch_of(w.conn)?;
            if old.as_deref() == Some(name) {
                return Ok(());
            }
            w.conn.execute(
                "INSERT INTO meta(key, value) VALUES ('base_branch', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [name],
            )?;
            // The base is never pending.
            w.conn
                .execute("DELETE FROM branches WHERE name = ?1", [name])?;
            w.event(
                "branch",
                name,
                "update",
                Some("base"),
                old.as_deref(),
                Some(name),
            )?;
            match old {
                Some(old) => w.event(
                    "branch",
                    &old,
                    "update",
                    Some("state"),
                    Some("base"),
                    Some("merged"),
                ),
                None => Ok(()),
            }
        })?;
        self.base_branch = Some(name.to_owned());
        Ok(())
    }
}

/// The value of `key` in `meta`, if any.
fn meta_value(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

/// The brief and, below it, the objective under [`objective_heading`]
/// (#668), as the start of a session and `todo` show them: one text, the
/// `project` piece. `None` when there is neither.
pub(crate) fn project_text(conn: &Connection) -> Result<Option<String>> {
    let brief = meta_value(conn, "brief")?;
    let Some(objective) = meta_value(conn, "objective")? else {
        return Ok(brief);
    };
    let above = brief.map(|b| format!("{b}\n\n")).unwrap_or_default();
    let heading = objective_heading(&objective);
    Ok(Some(format!("{above}{heading}\n{objective}")))
}

impl Store {
    /// The project brief: what the project is, shown first at the start of
    /// every session.
    pub fn brief(&self) -> Result<Option<String>> {
        meta_value(&self.conn, "brief")
    }

    /// The project's objective (#668): where it wants to go, its mission.
    /// Shown below the brief at the start of every session
    /// ([`Store::project_text`]); a new decision read as diverging from it
    /// (by the judge of a creation, in the binary, or by the agent with no
    /// judge) goes to the owner as a question
    /// ([`Store::create_item_asking_owner`]).
    pub fn objective(&self) -> Result<Option<String>> {
        meta_value(&self.conn, "objective")
    }

    /// The brief and the objective as the start of a session shows them:
    /// the brief, then the objective under [`objective_heading`]. `None`
    /// when there is neither.
    pub fn project_text(&self) -> Result<Option<String>> {
        project_text(&self.conn)
    }

    /// Replaces the objective (an empty text clears it). Returns `false`
    /// when nothing changed. Refused past [`OBJECTIVE_MAX_CHARS`], with a
    /// secret, or if it, the brief and the pending handoffs would go past
    /// [`START_BUDGET`](crate::context::START_BUDGET) (#172): the start of
    /// every session reads it whole.
    pub fn set_objective(&mut self, text: &str) -> Result<bool> {
        let text = text.trim();
        secrets::refuse("the objective", text)?;
        let chars = text.chars().count();
        if chars > OBJECTIVE_MAX_CHARS {
            return Err(Error::invalid(format!(
                "the objective has {chars} characters, more than {OBJECTIVE_MAX_CHARS}: it is \
                 read at the start of every session. Keep where the project wants to go, its \
                 mission; what the project is goes in the brief, the rest in decisions"
            )));
        }
        let new = (!text.is_empty()).then_some(text);
        if self.objective()?.as_deref() == new {
            return Ok(false);
        }
        self.write(|w| {
            // Read again under the lock: another connection may have
            // written it since, and the event says what this write changed
            // (two first writes are a create and an update, not two creates).
            let old = meta_value(w.conn, "objective")?;
            if old.as_deref() == new {
                return Ok(false);
            }
            match new {
                Some(t) => w.conn.execute(
                    "INSERT INTO meta(key, value) VALUES ('objective', ?1)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    [t],
                )?,
                None => w
                    .conn
                    .execute("DELETE FROM meta WHERE key = 'objective'", [])?,
            };
            if new.is_some() {
                w.within_start_budget("the objective", None)?;
            }
            let action = match (&old, new) {
                (None, _) => "create",
                (Some(_), None) => "delete",
                (Some(_), Some(_)) => "update",
            };
            w.event(
                "project",
                "objective",
                action,
                Some("objective"),
                old.as_deref(),
                new,
            )?;
            Ok(true)
        })
    }

    /// Replaces the brief (an empty text clears it). Returns `false` when
    /// nothing changed. Refused if it and the pending handoffs would go
    /// past [`START_BUDGET`](crate::context::START_BUDGET) (#172).
    pub fn set_brief(&mut self, text: &str) -> Result<bool> {
        self.put_brief(text, &mut false)
    }

    /// [`Store::set_brief`] for a brief an import takes from a file: one
    /// that would take the start of a session past
    /// [`START_BUDGET`](crate::context::START_BUDGET) is not refused but
    /// left out, nothing written, and `None` comes back (the import keeps
    /// it as a note, #279).
    pub(crate) fn set_brief_if_fits(&mut self, text: &str) -> Result<Option<bool>> {
        let mut over = false;
        match self.put_brief(text, &mut over) {
            Err(_) if over => Ok(None),
            written => written.map(Some),
        }
    }

    /// [`Store::set_brief`]; on an error, `over` says whether it was the
    /// start budget's refusal.
    fn put_brief(&mut self, text: &str, over: &mut bool) -> Result<bool> {
        use crate::context::START_BUDGET;
        let text = text.trim();
        secrets::refuse("the brief", text)?;
        let chars = text.chars().count();
        if chars > BRIEF_MAX_CHARS {
            return Err(Error::invalid(format!(
                "the brief has {chars} characters, more than {BRIEF_MAX_CHARS}: it is read at the \
                 start of every session. Keep what the project is, its stack and where things \
                 are; move details into notes, decisions or rules"
            )));
        }
        let new = (!text.is_empty()).then_some(text);
        if self.brief()?.as_deref() == new {
            return Ok(false);
        }
        self.write(|w| {
            // Read again under the lock, as the objective is.
            let old = meta_value(w.conn, "brief")?;
            if old.as_deref() == new {
                return Ok(false);
            }
            match new {
                Some(t) => w.conn.execute(
                    "INSERT INTO meta(key, value) VALUES ('brief', ?1)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    [t],
                )?,
                None => w.conn.execute("DELETE FROM meta WHERE key = 'brief'", [])?,
            };
            if new.is_some() {
                *over = w.start_budget_used(None)? > START_BUDGET;
                w.within_start_budget("the brief", None)?;
            }
            let action = if old.is_none() { "create" } else { "update" };
            w.event(
                "project",
                "brief",
                action,
                Some("brief"),
                old.as_deref(),
                new,
            )?;
            Ok(true)
        })
    }
}
