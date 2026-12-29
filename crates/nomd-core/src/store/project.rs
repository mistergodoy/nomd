//! What the project says of itself: its name (#902), the brief, the objective
//! below it (#668), and the base branch.

use rusqlite::Connection;

use super::{Store, Writer};
use crate::{Error, Result, db, location, secrets};

/// The keys of `meta` this part writes.
const BASE_BRANCH: &str = "base_branch";
const BRIEF: &str = "brief";
const NAME: &str = "name";
const OBJECTIVE: &str = "objective";

/// The name goes in the title of a browser tab and in the header of every page
/// of `nomd web` (#902): a few words.
pub const NAME_MAX_CHARS: usize = 60;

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
/// changed back still takes a reading of it. So do texts that differ only in
/// CRLF and LF: one recorded with CRLF, as an older nomd kept it, has the
/// version of the same file applied again (#841).
pub fn objective_version(text: &str) -> String {
    version_of(&lf(text.trim()))
}

/// `text` with CRLF as LF.
pub(super) fn lf(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// What a reading of `text` names it by: the first 8 hex digits of its
/// SHA-256.
pub(super) fn version_of(text: &str) -> String {
    let mut hex = crate::text::sha256_hex(text.as_bytes());
    hex.truncate(8);
    hex
}

/// The base branch as `conn` reads it now ([`Store::base_branch`] keeps
/// it).
pub(super) fn base_branch_of(conn: &Connection) -> Result<Option<String>> {
    db::meta(conn, BASE_BRANCH)
}

impl Writer<'_> {
    /// Sets `key` of `meta`, a setting of the project (`None` takes it out),
    /// and records the change under `target`, the setting's name in the
    /// history. Returns `false`, nothing written, when it is `new` already.
    ///
    /// The value before is read here, under the write lock, never given:
    /// another connection may have written it since the caller read it, and
    /// the event says what this write changed (#676, #857: two first writes
    /// are a create and an update, not two creates).
    pub(super) fn set_project(&self, target: &str, key: &str, new: Option<&str>) -> Result<bool> {
        let old = db::meta(self.conn, key)?;
        let old = old.as_deref();
        if old == new {
            return Ok(false);
        }
        db::set_meta(self.conn, key, new)?;
        let action = match (old, new) {
            (None, _) => "create",
            // A brief cleared is an update in the history.
            (Some(_), None) if key != BRIEF => "delete",
            _ => "update",
        };
        self.event("project", target, action, Some(key), old, new)?;
        Ok(true)
    }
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
            db::set_meta(w.conn, BASE_BRANCH, Some(name))?;
            // The base is never pending.
            w.conn
                .execute("DELETE FROM branches WHERE name = ?1", [name])?;
            w.changed("branch", name, "base", old.as_deref(), Some(name))?;
            match old {
                Some(old) => w.changed("branch", &old, "state", Some("base"), Some("merged")),
                None => Ok(()),
            }
        })?;
        self.base_branch = Some(name.to_owned());
        Ok(())
    }
}

/// The name given to the project (#902), the brief and, below it, the
/// objective under [`objective_heading`] (#668), as the start of a session
/// and `todo` show them: one text, the `project` piece. `None` when there is
/// none of them. A project with no name given has no line for it: the agent
/// knows the folder it is in.
pub(crate) fn project_text(conn: &Connection) -> Result<Option<String>> {
    let name = db::meta(conn, NAME)?.map(|n| format!("Project: {n}"));
    let objective = db::meta(conn, OBJECTIVE)?.map(|o| format!("{}\n{o}", objective_heading(&o)));
    let parts: Vec<String> = [name, db::meta(conn, BRIEF)?, objective]
        .into_iter()
        .flatten()
        .collect();
    Ok((!parts.is_empty()).then(|| parts.join("\n\n")))
}

impl Store {
    /// The name given to the project (`nomd name`, #902), if any.
    pub fn name(&self) -> Result<Option<String>> {
        db::meta(&self.conn, NAME)
    }

    /// What the project is called where several are told apart (`nomd web`,
    /// #902): the name given or, without one, that of its folder
    /// ([`location::folder_name`]), with a secret in it masked: no one
    /// refused it, as [`Store::set_name`] does. `None` when neither says, as
    /// for a database in memory.
    pub fn shown_name(&self) -> Result<Option<String>> {
        if let Some(name) = self.name()? {
            return Ok(Some(name));
        }
        let folder = db::file(&self.conn).and_then(location::folder_name);
        Ok(folder.map(|f| secrets::mask(&f).into_owned()))
    }

    /// Names the project (an empty text takes the name out, back to the
    /// folder's). Returns `false` when nothing changed. Refused past
    /// [`NAME_MAX_CHARS`], on more than one line, with a secret, or if it
    /// would take the start of a session, which reads it above the brief,
    /// past [`START_BUDGET`](crate::context::START_BUDGET).
    pub fn set_name(&mut self, name: &str) -> Result<bool> {
        if name.trim().chars().any(char::is_control) {
            return Err(Error::invalid(
                "the name is one line, with no control characters",
            ));
        }
        self.set_start_text(
            NAME,
            name,
            NAME_MAX_CHARS,
            "a few words; what the project is goes in the brief",
        )
    }

    /// The project brief: what the project is, shown first at the start of
    /// every session.
    pub fn brief(&self) -> Result<Option<String>> {
        db::meta(&self.conn, BRIEF)
    }

    /// The project's objective (#668): where it wants to go, its mission.
    /// Shown below the brief at the start of every session
    /// ([`Store::project_text`]); a new decision read as diverging from it
    /// (by the judge of a creation, in the binary, or by the agent with no
    /// judge) goes to the owner as a question
    /// ([`Store::create_decision_with`], [`Store::update_decision_with`]).
    pub fn objective(&self) -> Result<Option<String>> {
        db::meta(&self.conn, OBJECTIVE)
    }

    /// The name given, the brief and the objective as the start of a session
    /// shows them: `Project: NAME`, the brief, then the objective under
    /// [`objective_heading`]. `None` when there is none of them.
    pub fn project_text(&self) -> Result<Option<String>> {
        project_text(&self.conn)
    }

    /// Replaces the objective (an empty text clears it). Returns `false`
    /// when nothing changed. Refused past [`OBJECTIVE_MAX_CHARS`], with a
    /// secret, or if it, the brief and the pending handoffs would go past
    /// [`START_BUDGET`](crate::context::START_BUDGET) (#172): the start of
    /// every session reads it whole.
    pub fn set_objective(&mut self, text: &str) -> Result<bool> {
        self.set_start_text(
            OBJECTIVE,
            text,
            OBJECTIVE_MAX_CHARS,
            "where the project wants to go, its mission; what the project is goes in the brief, \
             the rest in decisions",
        )
    }

    /// Replaces the brief (an empty text clears it). Returns `false` when
    /// nothing changed. Refused past [`BRIEF_MAX_CHARS`], with a secret, or
    /// if it, the objective and the pending handoffs would go past
    /// [`START_BUDGET`](crate::context::START_BUDGET) (#172).
    pub fn set_brief(&mut self, text: &str) -> Result<bool> {
        self.set_start_text(
            BRIEF,
            text,
            BRIEF_MAX_CHARS,
            "what the project is, its stack and where things are; move details into notes, \
             decisions or rules",
        )
    }

    /// Sets `key`, the name, the brief or the objective, to `text`, of `max`
    /// characters at most; `keep` is what one longer is told to keep. CRLF
    /// is recorded as LF, and is no change by itself. Only an empty text
    /// clears it: one of spaces alone is refused (#841).
    fn set_start_text(&mut self, key: &str, text: &str, max: usize, keep: &str) -> Result<bool> {
        let what = format!("the {key}");
        if !text.is_empty() && text.trim().is_empty() {
            return Err(Error::invalid(format!(
                "{what} given has only spaces: an empty text clears it"
            )));
        }
        let text = lf(text.trim());
        let text = text.as_str();
        secrets::refuse(&what, text)?;
        let chars = text.chars().count();
        if chars > max {
            return Err(Error::invalid(format!(
                "{what} has {chars} characters, more than {max}: it is read at the start of \
                 every session. Keep {keep}"
            )));
        }
        let new = (!text.is_empty()).then_some(text);
        if db::meta(&self.conn, key)?.map(|old| lf(&old)).as_deref() == new {
            return Ok(false);
        }
        self.write(|w| {
            if !w.set_project(key, key, new)? {
                return Ok(false);
            }
            if new.is_some() {
                w.within_start_budget(&what, None)?;
            }
            Ok(true)
        })
    }
}
