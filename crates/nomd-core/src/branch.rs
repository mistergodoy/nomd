//! Resolving branches.
//!
//! Every write records the branch it was made on, read at write time (not
//! when the session started), so switching branches in one folder works
//! too. Writes on the base branch (`meta.base_branch`, set by `init`) are
//! definitive. Other branches are registered in `branches` (`active` →
//! `merged` | `discarded`); while active, what they changed shows up for
//! everyone marked with the branch, and claims keep another session off the
//! same item. Writes on a branch other than the base are pending until the
//! branch is resolved:
//! - **merged**: they become definitive; nothing else changes;
//! - **discarded**: the work is reverted. Items created on the branch as
//!   `task`/`debt` become `discarded`; status, claims and archiving go back
//!   to what they were before the branch touched them, on every item; the
//!   other fields go back on `task`/`debt` items; links are undone. What is
//!   knowledge (notes, decisions, bugs, rules, `permanent` items) is kept
//!   and listed for review. A field changed elsewhere after the branch
//!   touched it is a conflict: reported, never overwritten (unless it is
//!   already as it was before the branch). References and tags are kept. A handoff from elsewhere that a session of the branch
//!   closed by hand (or took over, before #149) is pending again, every
//!   one of them, even past
//!   [`START_BUDGET`](crate::context::START_BUDGET) (#345); the branch's
//!   own handoffs stay as the branch left them, closed ones included.
//!
//! A session on a branch other than the base takes over only that
//! branch's handoffs (`Store::record_session`, #149).
//!
//! A branch already merged or discarded that gets new work (an item, a
//! link, a tag, a rule: not a session's bookkeeping) is active again
//! (#219, `resume_if_resolved`), tracked from HEAD at that write, with a
//! `branch`/`state` event. Only what it wrote after its last resolution
//! counts as pending or is reverted by a discard (`resolved_mark`): what
//! came before stays as that resolution left it.
//!
//! Nor is a claim nomd releases on its own (at the end of a session or
//! subagent, or when verify finds its session over) the work of the branch
//! the command runs on (#338, `Writer::release_claim`): the release is
//! recorded on the branch whose pending work the claim is, if it still is,
//! and on the base otherwise, where the claim, and its release, are
//! definitive. A session that ends on a branch merged meanwhile leaves it
//! merged; one that ends on an active branch leaves no pending work there,
//! and the discard of the branch where it claimed sees the claim come and
//! go: no claim of a session that is over put back, no conflict. The same
//! goes for a `related` link verify removes because the items have it the
//! other way round too (#780, `Store::unlink_twin_for_upkeep`).
//!
//! With a detached HEAD (#184, `git::write_branch`) a write goes to the
//! branch a rebase in progress is rewriting, or the one a bisect started
//! from, since both come back to it. A plain checkout of a commit writes
//! on `detached@<commit>`: a branch no ref will ever have, so its writes
//! stay pending and verify asks whether to keep or revert them.
//!
//! Reverting never deletes: the undo writes its own events, and the
//! branch's events get `reverted_at`.
//!
//! The undo's events, and the one that marks the branch discarded, are
//! written on `discard:<name>` ([`DISCARD`]), a name git refuses for a
//! branch, not on the branch of whoever runs the command (#270). Run from a
//! worktree of another branch, they would be that branch's pending work,
//! and discarding it later would undo the undo. Nor do they count as a
//! change elsewhere when another branch is discarded: with the events they
//! undo marked reverted, they leave each field as it was before those, so
//! a second branch that changed the same field is not a conflict.
//!
//! `nomd branch discard <name>` only shows the plan; `--yes` applies it. What
//! goes back, what is kept and what is a conflict are decided in `plan`, and
//! put back in `undo`. What the repository says of each branch, by which `nomd
//! verify` resolves the merged ones, is told in `review`.

use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::model::{Item, LinkKind};
use crate::store::{NOW, Writer};
use crate::{Actor, Error, Result, Store, db, git};

mod plan;
mod review;
mod undo;

pub use review::Verdict;

/// Prefix of the name a discard's own writes are recorded on:
/// `discard:<branch>` (#270, see the module docs). Git refuses a `:` in a
/// branch name (`git check-ref-format`), so no branch's writes take it.
pub const DISCARD: &str = "discard:";

/// A non-base branch known to the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchInfo {
    pub name: String,
    /// `active`, `merged` or `discarded`.
    pub state: String,
    /// HEAD at its first write; `None` when there was no commit yet (#343)
    /// or git did not give one.
    pub start_commit: Option<String>,
    /// Where the base was then (#821); `None` when it had no local branch, or
    /// on a branch from before this was kept.
    pub base_commit: Option<String>,
    pub resolved_at: Option<String>,
    /// Events written on the branch and not reverted: on an active one,
    /// those since it was last resolved (#219).
    pub events: i64,
}

/// One field going back to its value before the branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldChange {
    pub item: i64,
    pub field: String,
    pub from: Option<String>,
    pub to: Option<String>,
}

/// A link put back as it was: removed if the branch created it, created
/// again if the branch removed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkChange {
    pub src: i64,
    pub kind: LinkKind,
    pub dst: i64,
    pub recreate: bool,
    /// The events of the branch on it, to mark reverted once it is put back.
    events: Vec<i64>,
}

impl LinkChange {
    /// The conflict of a link that cannot be put back, by `why`.
    fn not_restored(&self, why: &Error) -> String {
        format!(
            "link #{} {} #{}: not restored: {why}",
            self.src, self.kind, self.dst
        )
    }
}

/// The conflict of item `id`, whose fields cannot be put back, by `why`.
fn not_restored(id: i64, why: &Error) -> String {
    format!("#{id}: not restored: {why}")
}

/// What discarding a branch does. `nomd branch discard` shows it before
/// applying.
#[derive(Debug, Clone, Default)]
pub struct DiscardPlan {
    pub branch: String,
    /// Created on the branch as task/debt: become `discarded`.
    pub discard: Vec<Item>,
    pub restore: Vec<FieldChange>,
    pub links: Vec<LinkChange>,
    /// Created on the branch, kept: notes, decisions, bugs, `permanent`.
    pub kept_items: Vec<Item>,
    /// Rules created on the branch, kept: `(id, text)`.
    pub kept_rules: Vec<(i64, String)>,
    /// What cannot be reverted without overwriting someone else's change.
    pub conflicts: Vec<String>,
    /// Handoffs of sessions on other branches that a session of this one took
    /// over or closed: pending again (#149), each once, all of them even past
    /// the start's budget (#345). The branch's own stay as it left them
    /// (`plan`).
    pub handoffs: Vec<i64>,
    handoff_events: Vec<i64>,
    /// Events each item's action reverts, to mark when it is applied.
    item_events: BTreeMap<i64, Vec<i64>>,
    /// The conflict of an archive changed elsewhere, by the item that leaves
    /// it as it reopens: no conflict once the item is put back, but one if it
    /// cannot be, since the archive is kept then (#868).
    archive_held: BTreeMap<i64, String>,
    /// Events already at their pre-branch value (nothing to do).
    noop_events: Vec<i64>,
}

impl DiscardPlan {
    pub fn is_empty(&self) -> bool {
        self.discard.is_empty()
            && self.restore.is_empty()
            && self.links.is_empty()
            && self.kept_items.is_empty()
            && self.kept_rules.is_empty()
            && self.conflicts.is_empty()
            && self.handoffs.is_empty()
    }
}

/// The name and state of the row of `branches` that is the base (#330):
/// none, as long as nothing registered it.
const BASE_ROW: &str = "SELECT b.name, b.state FROM branches b
                          JOIN meta m ON m.key = 'base_branch' AND m.value = b.name";

/// The state of branch `name`; none when nothing was written on it.
fn state_of(conn: &Connection, name: &str) -> Result<Option<String>> {
    let sql = "SELECT state FROM branches WHERE name = ?1";
    Ok(conn.query_row(sql, [name], |r| r.get(0)).optional()?)
}

fn resolve(w: &Writer<'_>, name: &str, state: &str) -> Result<()> {
    w.conn.execute(
        &format!("UPDATE branches SET state = ?1, resolved_at = {NOW} WHERE name = ?2"),
        params![state, name],
    )?;
    w.changed("branch", name, "state", Some("active"), Some(state))
}

/// The events of branch `name` that count: those after it was last
/// resolved (#219). SQL for the id they must be past; `name` is an SQL
/// expression (a column or a parameter).
pub(crate) fn resolved_mark(name: &str) -> String {
    format!(
        "coalesce((SELECT max(x.id) FROM events x
                    WHERE x.target_type = 'branch' AND x.target_id = {name}
                      AND x.field = 'state' AND x.new_value <> 'active'), 0)"
    )
}

/// After a write on `branch` (events past `mark`): if the branch was
/// already merged or discarded and the write is work or knowledge (not a
/// session's bookkeeping), it is active again (#219), tracked from HEAD
/// now and from where `base`, the base branch, is (#821), and these writes
/// are pending like any branch's. What it wrote before being resolved stays
/// as the resolution left it.
pub(crate) fn resume_if_resolved(
    w: &Writer<'_>,
    branch: &str,
    mark: i64,
    base: Option<&str>,
) -> Result<()> {
    let Some(state) = state_of(w.conn, branch)?.filter(|s| s != "active") else {
        return Ok(());
    };
    let wrote: bool = w.conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM events
                         WHERE id > ?1 AND branch = ?2
                           AND target_type NOT IN ('session', 'branch'))",
        params![mark, branch],
        |r| r.get(0),
    )?;
    if !wrote {
        return Ok(());
    }
    let dir = w.actor.worktree.as_deref().map(Path::new);
    let head = dir.and_then(git::head_commit);
    let base_commit = dir
        .zip(base)
        .and_then(|(dir, base)| git::branch_tip(dir, base));
    w.conn.execute(
        "UPDATE branches SET state = 'active', resolved_at = NULL,
                start_commit = ?2, base_commit = ?3, worktree = coalesce(?4, worktree)
          WHERE name = ?1",
        params![branch, head, base_commit, w.actor.worktree],
    )?;
    w.changed("branch", branch, "state", Some(&state), Some("active"))
}

impl Store {
    pub fn list_branches(&self) -> Result<Vec<BranchInfo>> {
        db::rows(
            self.connection(),
            &format!(
                "SELECT b.name, b.state, b.start_commit, b.base_commit, b.resolved_at,
                    (SELECT count(*) FROM events e
                      WHERE e.branch = b.name AND e.reverted_at IS NULL
                        AND (b.state <> 'active' OR e.id > {}))
               FROM branches b ORDER BY b.state = 'active' DESC, b.created_at, b.name",
                resolved_mark("b.name")
            ),
            [],
            |r| {
                Ok(BranchInfo {
                    name: r.get(0)?,
                    state: r.get(1)?,
                    start_commit: r.get(2)?,
                    base_commit: r.get(3)?,
                    resolved_at: r.get(4)?,
                    events: r.get(5)?,
                })
            },
        )
    }

    fn active_branch(&self, name: &str) -> Result<()> {
        if self.base_branch() == Some(name) {
            return Err(Error::invalid(format!("{name} is the base branch")));
        }
        match state_of(self.connection(), name)?.as_deref() {
            None => Err(Error::invalid(format!(
                "branch {name} has no writes in the database"
            ))),
            Some("active") => Ok(()),
            Some(s) => Err(Error::invalid(format!("branch {name} is already {s}"))),
        }
    }

    /// The branch was merged: its writes become definitive.
    pub fn merge_branch(&mut self, name: &str) -> Result<()> {
        self.active_branch(name)?;
        self.write_with(false, |w| resolve(w, name, "merged"))
    }

    /// What discarding `name` would do (nothing is written).
    pub fn discard_plan(&self, name: &str) -> Result<DiscardPlan> {
        self.active_branch(name)?;
        plan::of(self.connection(), name)
    }

    /// Discards the branch: reverts its work (see the module docs). Returns
    /// what it did: the plan, with each step that failed in `conflicts` and no
    /// longer among what was discarded or put back (#849). The handoffs it puts back are pending again even past the start's budget
    /// (#345).
    pub fn discard_branch(&mut self, name: &str) -> Result<DiscardPlan> {
        self.active_branch(name)?;
        self.write_with(false, |w| {
            // Its writes go on `discard:<name>`, not on the branch of
            // whoever runs it (#270, module docs).
            let actor = &Actor {
                branch: Some(format!("{DISCARD}{name}")),
                ..w.actor.clone()
            };
            let w = &Writer {
                conn: w.conn,
                actor,
            };
            let mut plan = plan::of(w.conn, name)?;
            undo::apply(w, &mut plan)?;
            resolve(w, name, "discarded")?;
            Ok(plan)
        })
    }

    /// The base, when `branches` holds a row of it (#330). The base is
    /// never pending, and [`Store::set_base_branch`] takes its row out, but
    /// a process opened before any base was set, on a binary from before
    /// #269 (which kept the base read at the open), registered the base as
    /// a branch at its next write on it, and nothing took that row out:
    /// merging or discarding it is refused, and the review judged the base
    /// against itself on every run.
    pub(crate) fn registered_base(&self) -> Result<Option<String>> {
        Ok(self
            .connection()
            .query_row(BASE_ROW, [], |r| r.get(0))
            .optional()?)
    }

    /// Takes the base's row out of `branches` (#330, see
    /// [`Store::registered_base`]), with a `branch`/`state` event to
    /// `base`. What the base wrote was definitive all along
    /// (`ITEM_COLUMNS` leaves it out by `meta`): nothing else changes.
    pub(crate) fn unregister_base(&mut self) -> Result<()> {
        self.write_with(false, |w| {
            // Under the lock: another process may have taken it out.
            let Some((name, state)) = w
                .conn
                .query_row(BASE_ROW, [], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .optional()?
            else {
                return Ok(());
            };
            w.conn
                .execute("DELETE FROM branches WHERE name = ?1", [&name])?;
            w.changed("branch", &name, "state", Some(&state), Some("base"))
        })
    }
}
