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
//!   touched it is a conflict: reported, never overwritten. References and
//!   tags are kept. A handoff from elsewhere that a session of the branch
//!   closed by hand (or took over, before #149) is pending again, every
//!   one of them, even past
//!   [`START_BUDGET`](crate::context::START_BUDGET) (#345, see below); the
//!   branch's own handoffs stay as the branch left them, closed ones
//!   included (see below).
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
//! # How a discard is applied
//!
//! - **Flow fields** (`status`, `blocked_reason`, `claimed_by`, `archived`)
//!   go back on any item, kept ones included: a bug created on the branch
//!   still exists, but the "done" the branch gave it goes back to open.
//!   **Content fields** (title, body, priority, kind, parent, `permanent`)
//!   go back only on non-permanent `task`/`debt` items.
//! - The restored value is the `old_value` of the branch's first event on
//!   that field. Conflict: an event from elsewhere on the same field after
//!   it (not a reverted one, nor another discard's undo), or a current
//!   value different from the last one the branch wrote (compared masked,
//!   as the history holds values, #176).
//!   An item created on the branch and changed outside it is a conflict
//!   too, and is not discarded.
//!   A link follows the same rule, unless it is already as it was before
//!   the branch (one it made that was removed elsewhere since, #803): then
//!   there is nothing to undo, and no conflict.
//! - An `old_value` with a masked secret (`[secret: …]`) is a conflict
//!   too (#344): text from before #169, or that the detector learned to
//!   flag since, is in the history only masked, and the original is
//!   nowhere else. Put back, the item would hold a text it never had,
//!   with no word of it. A text that quotes the mark itself is taken as
//!   masked: a conflict, never a wrong value.
//! - An item's restored fields go in one `UPDATE`, with `closed_at`,
//!   `claimed_at` and the search columns recomputed. Each item, link and
//!   discard runs in a savepoint: what still fails once the others ran
//!   (a trigger, a cycle in `blocks` or in the parents; see the order
//!   below) becomes a conflict and the rest goes on.
//!   The parent put back is checked as `update_item` checks it: a change
//!   on another item, elsewhere, may have made it a child of this one.
//! - What is put back is not moving work (the `restoring` mark lets it
//!   past the rules on starting and finishing), but it must be a state the
//!   write path leaves (#271): a decision or note open or discarded, a
//!   claim only on a task, bug or debt in progress or blocked. The kind is
//!   content, so a task the branch released and made a note stays a note,
//!   and its status and claim do not go back: a conflict, shown by the
//!   plan already, and the item stays as it is. Nor is a task, bug or debt
//!   put back open under a closed parent (#469): a child the branch closed,
//!   whose parent was closed elsewhere since, or one it moved, whose old
//!   parent was. A parent the same discard reopens is no conflict: the
//!   child waits for it (see the order below). The plan shows it when the
//!   branch did not touch the parent; otherwise only applying it can tell.
//!   Nor is an item reopened while another replaces it (`supersedes`,
//!   `duplicates`), or such a link put back over an item open again (#322):
//!   conflicts, unless the same discard undoes the link, or closes the item.
//!   Nor is a link put back beside its mirror (#331), made elsewhere since:
//!   a `related` one is there already, nothing to do; `supersedes` or
//!   `duplicates` the other way round is a conflict.
//! - Items are discarded in decreasing id order (children before parents,
//!   as they usually come), then fields are put back, then links. A step
//!   may wait on one after it (#339): a parent created after its child,
//!   one that took an existing task as its child (the child leaves when
//!   its parent goes back), a `blocks` link the branch turned around, a
//!   child reopened under a parent of greater id that the discard reopens
//!   too (fields go back in increasing id order, #469). So the steps that
//!   failed run again while a pass gets any through; only what still fails
//!   is a conflict.
//! - Handoffs (#345): every handoff the discard puts back is pending
//!   again, whole, even when that takes the brief and the pending
//!   handoffs past [`START_BUDGET`](crate::context::START_BUDGET). The
//!   budget is a guide, held where someone chooses what to write
//!   (`set_brief`, `set_objective`, `record_session`, #172), not on a
//!   discard, which only undoes the closes of work it reverts (the
//!   owner's answer of 20/12/2026, over the refusal #345 had first).
//!   Nothing measures them here: the start of a session reads every
//!   pending handoff whole, and one past the harness's limit is left out
//!   whole and named (the first
//!   [`LEFT_OUT_IDS`](crate::context::LEFT_OUT_IDS), then how many more,
//!   if any), for `todo` to bring ([`context`](crate::context)).
//!   Until enough are closed or taken over, a `record_session` or
//!   `set_brief` that leaves the start past the budget is refused, as
//!   always, and names the pending handoffs to close. A handoff closed on
//!   the branch more than once (closed, written again by its session,
//!   #211, closed again) is put back once, with one event.
//! - The handoffs put back are those from elsewhere (#59, #149), every
//!   one of them: the owner's answer is about how many come back (all,
//!   not only those that fit), not about which. The branch's own, those
//!   of its sessions, stay as it left them, taken over or closed by hand
//!   on it, since they tell of the work the discard reverts and their
//!   next step goes with it: one taken over was carried on by the handoff
//!   of the session that took it (#59: a handoff takes what is left of
//!   those its session received), one closed by hand was a step of the
//!   branch, done or dropped, on work that is gone, and the last one, if
//!   still pending, stays so: what the branch said last (#149). Put back,
//!   they would bring to every start steps on reverted work. A handoff
//!   from elsewhere is a step of a line whose work goes on (the base's,
//!   another branch's): only what the branch did on it is undone.
//! - `nomd branch discard <name>` only shows the plan; `--yes` applies it.
//!
//! # Detection (run by `nomd verify` at the start of every session)
//!
//! | Situation | Action |
//! |---|---|
//! | branch contained in the base | `merged`, automatically |
//! | worktree gone, branch exists | still pending (a PR may be open) |
//! | branch renamed (`git branch -m`), new name merged | `merged`, automatically |
//! | branch renamed, new name not merged | still pending, under the old name |
//! | written with a detached HEAD (`detached@<commit>`) | **asks**: keep (`merged`) or revert (`discard`) |
//! | its work in the base by content (squash or rebase merge, #186) | `merged`, automatically |
//! | branch gone and not contained in the base | **asks** (it may have been a squash merge, and reverting would undo work that landed) |
//! | the base renamed (`git branch -M`) | the new name becomes the base, automatically |
//! | the base gone, no rename known | **says so**; no branch is judged until `nomd branch base NAME` |
//! | the base registered as a branch (#330) | taken out of `branches`, automatically; never judged |
//!
//! - `branches.start_commit` keeps the worktree's HEAD at the branch's first
//!   write. "Contained in the base" only counts if the last known commit
//!   **went past** that point, being neither it nor one of its ancestors
//!   (#413): a branch just created from the base is contained in it and was
//!   not merged, and neither was one left on the base's tip before its
//!   first commit. Not "descends from it": a rebase rewrites the branch,
//!   and its commits need not (#187).
//! - Nor does it count for a branch that holds, between its start and its
//!   tip, no commit made on it, by its reflog (`git::has_own_commits`):
//!   merging the base into a branch with none is a fast-forward that
//!   leaves it inside the base, past its start (#185), and so does a
//!   rebase that drops all of its commits (#187). Commits a rebase rewrote
//!   count as its own, and so do those made on it in another clone (#346):
//!   a commit it moved to without making one (`git pull`, a fast-forward
//!   merge of, a rebase on or a reset to `origin/<branch>`) counts when it
//!   came from its own branch on a remote and the base, by its refs'
//!   reflogs, did not hold it at that moment. Came from it: a fetch (not a
//!   push from here) had brought it to `refs/remotes/*/<branch>` or to the
//!   branch's upstream, unless that follows the base; or a `git pull`
//!   naming no repository moved it, for a branch whose upstream is not the
//!   base (a `fetch --prune` takes the reflog of the remote branch a PR
//!   deleted). What the remote branch got from the base (someone merged
//!   the base into it and pushed) is not its own. Pulled only after the
//!   base already held it (the branch merged on the remote before the
//!   pull), it cannot be told from that, and stays pending until the
//!   branch is deleted.
//! - Last known commit: the branch tip if it exists; otherwise the newer
//!   of the last HEAD the hooks saw on it in the newest session that
//!   started on it (`sessions.branch_commit`) and where HEAD was the last
//!   time this worktree left the branch (its reflog's `checkout: moving
//!   from <branch>`, #183: commits no such session saw), so a merged and
//!   deleted branch is still recognized. Only the newer counts (#413): an
//!   older one may be from before the branch's work, or from work dropped
//!   since. Newer by time when the departure came after the session's
//!   last hook, otherwise the one that contains the other; with neither
//!   containing the other (history rewritten in between) both must be in
//!   the base, by history or by content. With nothing known past the
//!   start, it is gone and verify asks: a branch deleted with nothing
//!   known after its start may have been abandoned, and only a person can
//!   tell.
//! - All of it goes by the name, and a name can be used again (#413): a
//!   branch merged and deleted, a new one of the same name created later.
//!   What was seen under the name counts only from when this branch began
//!   (its first write, or the one that made it active again, #219):
//!   sessions whose last hook came before, departures and renames
//!   (`git::renames`) the reflog dates before. Older ones are another
//!   branch's: inside the base, and maybe past where this one started
//!   (one created from an older commit), they would make it merged.
//! - A session's HEAD counts for its branch only while the worktree is on
//!   that branch (#266). `commit_hash`, which the handoff uses, follows
//!   HEAD anywhere: a session that left its branch for the base and
//!   deleted it unmerged had the base's tip there, inside the base and
//!   past the branch's start, and the branch was taken as merged.
//! - Base: the local branch, `origin/<base>` and the remote branch the
//!   base follows (`<base>@{upstream}`, for a remote not named origin,
//!   #193), those that exist. A merge made on the remote (a PR) counts
//!   once fetched, without a pull; before the fetch it is still pending.
//! - The base renamed after `init` (#269: `git branch -M main` after an
//!   init on `master`): verify follows it by the new branch's reflog, as
//!   for any branch, but by changing the base (`Store::set_base_branch`),
//!   since writes on it are told from pending ones at write time. The new
//!   name's pending writes become definitive; the old name is marked
//!   resolved, so a branch of that name later does not take the old
//!   base's writes as its own. With no rename to read (one made before the
//!   first commit, the reflog expired) or more than one, verify says so
//!   and `nomd branch base NAME` sets it. While no base exists in the
//!   repository, no branch is judged: there is nothing to compare with.
//!   Each write reads the base under the lock, so a long-lived process
//!   (the MCP server) sees the change at once. Before that, one opened
//!   while no base was set kept none, and at its next write on the base
//!   set since registered it as a pending branch (#330): a row that merge
//!   and discard refuse, and that verify takes out
//!   (`Store::unregister_base`).
//! - Commits git no longer has (#195): `gc --prune=now` after a branch was
//!   deleted unmerged, or the whole history rewritten (`filter-branch`,
//!   `filter-repo`). What cannot be read proves nothing: a deleted branch
//!   is still asked about, a live one stays active and pending, and
//!   nothing becomes merged or discarded by itself. Neither touches
//!   `.git/nomd`.
//! - A rename (#182) is read from the new branch's reflog, where `git
//!   branch -m old new` writes "Branch: renamed refs/heads/old to
//!   refs/heads/new" (`git::renames`): the old name's record follows the
//!   new branch's tip, and the new name, at its first write, starts
//!   tracking where the old one started (`branches.start_commit`), not at
//!   its HEAD then. The two records stay apart (events keep the branch
//!   they were written on): merging resolves both, and discarding the new
//!   one leaves the old one to discard by its own name. Without a reflog
//!   (expired or turned off) the old name is gone and verify asks.
//! - A squash merge (local, or GitHub's "Squash and merge") or a rebase
//!   merge leaves no commit of the branch in the base's history. Without
//!   the network, `git::landed_in` looks for its work by content, from
//!   the branch's tip (or last known commit): every commit of it with an
//!   equivalent in the base (`git cherry`), or one commit of the base
//!   (among its last 500 since the branch's start) whose patch id is that
//!   of the branch's whole diff since `start_commit` or, when the base was
//!   merged into the branch (GitHub's "Update branch", #347), since the
//!   last base it took in. An exact match is merged; anything less (a
//!   squash whose conflicts changed the diff) stays a question.
//!   Cherry-picking or `git am` of every commit of the branch, or
//!   `git apply` of its whole diff in one commit, is the same (#188); part
//!   of it leaves the branch pending. Commits that came into the branch by
//!   cherry-pick (its reflog) are not its work: a branch holding only a
//!   fix taken from the base is not merged by it.
//! - A branch reset to the base (`git reset --hard <base>`, #189) is inside
//!   it past its start, but its reflog shows no commit of its own in that
//!   range: still pending.
//! - A merge reverted afterwards (`git revert -m 1`), or the base reset
//!   to before it (#189), leaves the branch merged (#188): the revert is new work on the base, and what the
//!   branch recorded (a bug found, a decision, a task done) is not taken
//!   back. Whoever reverts reopens what needs reopening.
//! - The state of the PR on GitHub is not consulted: verify runs at the
//!   start of every session and must not depend on the network.

use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::model::{Choice, Item, Kind, LinkKind, Status};
use crate::search::{search_body, search_text};
use crate::store::{
    NOW, Writer, blocks_cycle, check_reparent, closed_at_after, flag, get_item, link_exists,
    link_id, mirrored, refuse_mirrored, refuse_open_replaced, refuse_reopening_replaced,
    replaced_by_link, replacing_links,
};
use crate::{Actor, Error, Result, Store, db, git, secrets};

/// Prefix of the name a discard's own writes are recorded on:
/// `discard:<branch>` (#270, see the module docs). Git refuses a `:` in a
/// branch name (`git check-ref-format`), so no branch's writes take it.
pub const DISCARD: &str = "discard:";

/// A non-base branch known to the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchInfo {
    pub name: String,
    pub worktree: Option<String>,
    /// `active`, `merged` or `discarded`.
    pub state: String,
    /// HEAD at its first write; `None` when there was no commit yet (#343)
    /// or git did not give one.
    pub start_commit: Option<String>,
    pub created_at: String,
    pub resolved_at: Option<String>,
    /// Events written on the branch and not reverted.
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
    /// Handoffs of sessions on other branches that a session of this one
    /// took over or closed: pending again (#149), each once, all of them
    /// even past the start's budget (#345). The branch's own stay as it
    /// left them (module docs).
    pub handoffs: Vec<i64>,
    handoff_events: Vec<i64>,
    /// Events each action reverts, to mark when it is applied.
    item_events: BTreeMap<i64, Vec<i64>>,
    link_events: Vec<(LinkChange, Vec<i64>)>,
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

/// What the repository says about an active branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Its last known commit moved past where tracking started and is
    /// contained in the base: merged.
    Merged { commit: String },
    /// The branch exists and is not merged: still pending (maybe an open PR).
    Pending,
    /// Not in the base's history, but its work is, by content (#186): a
    /// commit of the base holds the branch's whole diff (a squash merge,
    /// local or on GitHub), or every commit of it has an equivalent there
    /// (a rebase merge). Resolved as merged.
    Landed { commit: String },
    /// The branch was renamed (`git branch -m`, #182): its writes stay
    /// pending under the old name, following the branch it became, which
    /// exists and is not merged.
    Renamed { to: String },
    /// The branch is gone and not contained in the base. Maybe a squash
    /// merge, maybe abandoned: only a person can tell.
    Gone { last_commit: Option<String> },
}

#[derive(Debug, Clone)]
struct Ev {
    id: i64,
    target_type: String,
    target_id: String,
    action: String,
    field: Option<String>,
    old: Option<String>,
    new: Option<String>,
}

/// Status, blocking reason, claim and archiving: workflow, reverted on any
/// item. The other fields are content, reverted only on task/debt.
fn is_workflow(field: &str) -> bool {
    matches!(
        field,
        "status"
            | "blocked_reason"
            | "claimed_by"
            | "archived"
            | "review_note"
            | "choices"
            | "owner_wait"
    )
}

fn is_work(item: &Item) -> bool {
    matches!(item.kind, Kind::Task | Kind::Debt) && !item.permanent
}

/// Current value of an item field, encoded as events encode it.
fn field_value(i: &Item, field: &str) -> Option<String> {
    match field {
        "kind" => Some(i.kind.as_str().to_owned()),
        "title" => Some(i.title.clone()),
        "body" => i.body.clone(),
        "priority" => Some(i.priority.to_string()),
        "parent_id" => i.parent_id.map(|p| p.to_string()),
        "permanent" => Some(flag(i.permanent).to_owned()),
        "status" => Some(i.status.as_str().to_owned()),
        "blocked_reason" => i.blocked_reason.clone(),
        "claimed_by" => i.claimed_by.clone(),
        "archived" => Some(flag(i.archived).to_owned()),
        "due" => i.due.clone(),
        "every" => i.every.map(|n| n.to_string()),
        "resolution" => i.resolution.clone(),
        "review_note" => i.review_note.clone(),
        "choices" => Choice::stored(&i.choices),
        "owner_wait" => Some(flag(i.owner_wait).to_owned()),
        _ => None,
    }
}

fn parse_link(id: &str) -> Option<(i64, i64, LinkKind)> {
    let mut parts = id.splitn(3, ':');
    let src = parts.next()?.parse().ok()?;
    let dst = parts.next()?.parse().ok()?;
    let kind = parts.next()?.parse().ok()?;
    Some((src, dst, kind))
}

/// Is there an unreverted event on the same target (and field) after
/// `after`, written somewhere other than `branch`? Another discard's undo
/// does not count (#270): the events it undid are reverted, and with them
/// it leaves the field as it was.
fn touched_elsewhere(
    conn: &Connection,
    branch: &str,
    target_type: &str,
    target_id: &str,
    field: Option<&str>,
    after: i64,
) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM events
                         WHERE target_type = ?1 AND target_id = ?2
                           AND (?3 IS NULL OR field IS ?3)
                           AND id > ?4 AND reverted_at IS NULL
                           AND branch IS NOT ?5
                           AND coalesce(branch, '') NOT GLOB ?6)",
        params![
            target_type,
            target_id,
            field,
            after,
            branch,
            format!("{DISCARD}*")
        ],
        |r| r.get(0),
    )?)
}

/// What discarding `branch` does now.
fn plan(conn: &Connection, branch: &str) -> Result<DiscardPlan> {
    let events = written(conn, branch)?;
    let mut by_item: BTreeMap<i64, Vec<&Ev>> = BTreeMap::new();
    let mut by_link: BTreeMap<&str, Vec<&Ev>> = BTreeMap::new();
    for e in &events {
        match e.target_type.as_str() {
            "item" => {
                if let Ok(id) = e.target_id.parse() {
                    by_item.entry(id).or_default().push(e);
                }
            }
            "link" => by_link.entry(&e.target_id).or_default().push(e),
            _ => {}
        }
    }
    let mut planner = Planner {
        conn,
        branch,
        events: &events,
        by_item: &by_item,
        plan: DiscardPlan {
            branch: branch.to_owned(),
            ..DiscardPlan::default()
        },
    };
    for (&id, evs) in &by_item {
        planner.item(id, evs)?;
    }
    // Children before parents, as they usually come: closing a parent with
    // open children fails. Not always (#339): `apply` runs again what had
    // to wait.
    planner
        .plan
        .discard
        .sort_by_key(|i| std::cmp::Reverse(i.id));
    for (lid, evs) in by_link {
        planner.link(lid, &evs)?;
    }
    planner.rules();
    planner.handoffs()?;
    Ok(planner.plan)
}

/// The events `branch` wrote since it was last resolved (#219), not reverted.
fn written(conn: &Connection, branch: &str) -> Result<Vec<Ev>> {
    db::rows(
        conn,
        &format!(
            "SELECT id, target_type, target_id, action, field, old_value, new_value
           FROM events WHERE branch = ?1 AND reverted_at IS NULL AND id > {}
          ORDER BY id",
            resolved_mark("?1")
        ),
        [branch],
        |r| {
            Ok(Ev {
                id: r.get(0)?,
                target_type: r.get(1)?,
                target_id: r.get(2)?,
                action: r.get(3)?,
                field: r.get(4)?,
                old: r.get(5)?,
                new: r.get(6)?,
            })
        },
    )
}

/// The ids of `evs`.
fn ids(evs: &[&Ev]) -> Vec<i64> {
    evs.iter().map(|e| e.id).collect()
}

/// A [`DiscardPlan`] being made, one thing the branch changed at a time.
struct Planner<'a> {
    conn: &'a Connection,
    branch: &'a str,
    /// What the branch wrote ([`written`]).
    events: &'a [Ev],
    /// Its events on items, by item.
    by_item: &'a BTreeMap<i64, Vec<&'a Ev>>,
    plan: DiscardPlan,
}

/// What becomes of a field the branch changed.
enum Field {
    Back(FieldChange),
    /// Kept as it is now: a conflict.
    Held,
    /// Already as it was before the branch.
    Same,
}

impl Planner<'_> {
    fn conflict(&mut self, why: String) {
        self.plan.conflicts.push(why);
    }

    fn touched_elsewhere(
        &self,
        target_type: &str,
        target_id: &str,
        field: Option<&str>,
        after: i64,
    ) -> Result<bool> {
        touched_elsewhere(self.conn, self.branch, target_type, target_id, field, after)
    }

    /// Whether the branch made or removed the link of id `lid`.
    fn touched_link(&self, lid: &str) -> bool {
        self.events
            .iter()
            .any(|e| e.target_type == "link" && e.target_id == lid)
    }

    /// Item `id`, on which the branch wrote `evs`.
    fn item(&mut self, id: i64, evs: &[&Ev]) -> Result<()> {
        let item = get_item(self.conn, id)?;
        if let Some(created) = evs.iter().find(|e| e.action == "create") {
            if is_work(&item) {
                return self.created_work(item, created, evs);
            }
            self.plan.kept_items.push(item.clone());
        }
        let (changes, reverts): (Vec<FieldChange>, Vec<Vec<i64>>) =
            self.fields(&item, evs)?.into_iter().unzip();
        if changes.is_empty() {
            return Ok(());
        }
        match self.fits(&item, &changes) {
            Ok(()) => {
                self.plan.restore.extend(changes);
                let events = self.plan.item_events.entry(id).or_default();
                events.extend(reverts.into_iter().flatten());
            }
            Err(e) => self.conflict(format!("#{id}: not restored: {e}")),
        }
        Ok(())
    }

    /// A task or debt the branch created: discarded, unless it was changed
    /// elsewhere since.
    fn created_work(&mut self, item: Item, created: &Ev, evs: &[&Ev]) -> Result<()> {
        if self.touched_elsewhere("item", &created.target_id, None, created.id)? {
            self.conflict(format!(
                "#{} \"{}\" was created on {} and then changed elsewhere: not discarded",
                item.id, item.title, self.branch
            ));
        } else if item.status == Status::Discarded {
            self.plan.noop_events.extend(ids(evs));
        } else {
            self.plan.item_events.insert(item.id, ids(evs));
            self.plan.discard.push(item);
        }
        Ok(())
    }

    /// The fields of `item` that go back, each with the events that reverts.
    fn fields(&mut self, item: &Item, evs: &[&Ev]) -> Result<Vec<(FieldChange, Vec<i64>)>> {
        let mut fields: BTreeMap<&str, Vec<&Ev>> = BTreeMap::new();
        for e in evs.iter().filter(|e| e.action == "update") {
            if let Some(f) = e.field.as_deref() {
                fields.entry(f).or_default().push(e);
            }
        }
        let mut changes: Vec<(FieldChange, Vec<i64>)> = Vec::new();
        let mut held: Vec<&str> = Vec::new();
        for (field, evs) in fields {
            if !is_workflow(field) && !is_work(item) {
                continue; // knowledge: kept
            }
            match self.field(item, field, &evs)? {
                Field::Back(change) => changes.push((change, ids(&evs))),
                Field::Held => held.push(field),
                Field::Same => self.plan.noop_events.extend(ids(&evs)),
            }
        }
        // The mark of the owner's wait goes back only with the wait it
        // marked (#664): the status and its reason as the branch found
        // them. One changed elsewhere since the branch took the mark off
        // (main blocked the item on a supplier after the branch's release)
        // keeps it off: put back alone, it would let the owner release a
        // wait from outside.
        let mark = changes
            .iter()
            .position(|(c, _)| c.field == "owner_wait" && c.to.as_deref() == Some("1"));
        if let Some(mark) = mark {
            let id = item.id.to_string();
            let since = changes[mark].1[0];
            let changed = held
                .iter()
                .any(|f| matches!(*f, "status" | "blocked_reason"))
                || self.touched_elsewhere("item", &id, Some("status"), since)?
                || self.touched_elsewhere("item", &id, Some("blocked_reason"), since)?;
            if changed {
                changes.remove(mark);
                self.conflict(format!(
                    "#{id} owner_wait: the wait it marked was changed elsewhere after {}; kept \
                     off (the mark goes back only with the owner's wait)",
                    self.branch
                ));
            }
        }
        Ok(changes)
    }

    /// `field` of `item`, which the branch changed by `evs`.
    fn field(&mut self, item: &Item, field: &str, evs: &[&Ev]) -> Result<Field> {
        let (id, branch) = (item.id, self.branch);
        let first = evs[0];
        let last = evs[evs.len() - 1];
        let current = field_value(item, field);
        // The history holds values masked (#176): the current one is
        // compared, and shown, as the history would hold it.
        let masked = secrets::mask_opt(current.as_deref());
        if self.touched_elsewhere("item", &first.target_id, Some(field), first.id)?
            || masked.as_deref() != last.new.as_deref()
        {
            self.conflict(format!(
                "#{id} {field}: changed elsewhere after {branch} (now {}); kept",
                masked.as_deref().unwrap_or("-")
            ));
            return Ok(Field::Held);
        }
        if first.old == current {
            return Ok(Field::Same);
        }
        // A secret in the value before the branch (text from before #169, or
        // one the detector learned since) is in the history only masked
        // (#344): that is not the value the item had, and the original is
        // nowhere else.
        if first
            .old
            .as_deref()
            .is_some_and(|v| v.contains(secrets::MASK_PREFIX))
        {
            self.conflict(format!(
                "#{id} {field}: its value before {branch} is in the history only with a secret \
                 masked, not as it was; kept (to put it back by hand: show --full-history)"
            ));
            return Ok(Field::Held);
        }
        Ok(Field::Back(FieldChange {
            item: id,
            field: field.to_owned(),
            from: masked.map(std::borrow::Cow::into_owned),
            to: first.old.clone(),
        }))
    }

    /// Whether `item` may stand with `changes` put back. An item the write path
    /// would not leave so (#271) is a conflict the plan already shows, as
    /// applying it would find. Open under a closed parent too (#469), when the
    /// branch did not touch the parent: nothing in this discard changes it
    /// then. One it touched may be reopened by it, and [`apply`] checks the
    /// child once that ran. So is one reopened while another replaces it
    /// (#322), by a link the branch did not touch.
    fn fits(&self, item: &Item, changes: &[FieldChange]) -> Result<()> {
        let next = put_back(item, changes)?;
        if let Some(parent) = next.parent_id
            && !self.by_item.contains_key(&parent)
        {
            under_closed_parent(self.conn, &next, changes)?;
        }
        reopened_while_replaced(self.conn, item, &next, |lid| !self.touched_link(lid))
    }

    /// The link of id `lid`, which the branch made or removed by `evs`.
    fn link(&mut self, lid: &str, evs: &[&Ev]) -> Result<()> {
        let Some((src, dst, kind)) = parse_link(lid) else {
            return Ok(());
        };
        let change = LinkChange {
            src,
            kind,
            dst,
            recreate: evs[0].action == "delete",
        };
        // As it was before the branch already: nothing to keep or undo,
        // whoever else changed it since (#803).
        if link_exists(self.conn, src, kind, dst)? == change.recreate {
            self.plan.noop_events.extend(ids(evs));
            return Ok(());
        }
        if self.touched_elsewhere("link", lid, None, evs[0].id)? {
            self.conflict(format!(
                "link #{src} {kind} #{dst}: changed elsewhere after {}; kept",
                self.branch
            ));
            return Ok(());
        }
        // Made the other way round elsewhere since (#331); one the branch
        // made itself goes with this discard, and `apply` waits for it.
        if change.recreate
            && kind != LinkKind::Blocks
            && mirrored(self.conn, src, kind, dst)?
            && !self.touched_link(&link_id(dst, kind, src))
        {
            if kind == LinkKind::Related {
                self.plan.noop_events.extend(ids(evs));
                return Ok(());
            }
            if let Err(e) = refuse_mirrored(self.conn, src, kind, dst) {
                self.conflict(change.not_restored(&e));
                return Ok(());
            }
        }
        // Over an item reopened elsewhere since (#322): `apply` finds it
        // too, and is the one to tell when the branch touched the item.
        if change.recreate
            && replaced_by_link(src, kind, dst).is_some_and(|r| !self.by_item.contains_key(&r))
            && let Err(e) = refuse_open_replaced(self.conn, src, kind, dst)
        {
            self.conflict(change.not_restored(&e));
            return Ok(());
        }
        self.plan.links.push(change.clone());
        self.plan.link_events.push((change, ids(evs)));
        Ok(())
    }

    /// The rules the branch created: knowledge, kept.
    fn rules(&mut self) {
        for e in self.events {
            if e.target_type == "rule"
                && e.action == "create"
                && let Ok(id) = e.target_id.parse()
            {
                let text = e.new.clone().unwrap_or_default();
                self.plan.kept_rules.push((id, text));
            }
        }
    }

    /// The handoffs from elsewhere this branch took over or closed: the work
    /// that carried them on is undone, so they are pending again. Only while
    /// they still stand as this branch left them; the branch's own handoffs,
    /// taken over or closed here, stay as they are: their next step was on the
    /// work the discard reverts (module docs, #149). A handoff closed here,
    /// written again by its session (#211) and closed here again has one event
    /// each time, all reverted, but is put back once (#345). All of them, with
    /// no measure of the start's budget (#345, module docs).
    fn handoffs(&mut self) -> Result<()> {
        for e in self
            .events
            .iter()
            .filter(|e| e.target_type == "session" && e.field.as_deref() == Some("taken_over"))
        {
            let Ok(id) = e.target_id.parse::<i64>() else {
                continue;
            };
            let still: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM sessions
                                 WHERE id = ?1 AND branch IS NOT ?2 AND taken_over_at IS NOT NULL
                                   AND coalesce(CAST(taken_over_by AS TEXT), 'closed') IS ?3)",
                params![id, self.branch, e.new],
                |r| r.get(0),
            )?;
            if still {
                if !self.plan.handoffs.contains(&id) {
                    self.plan.handoffs.push(id);
                }
                self.plan.handoff_events.push(e.id);
            }
        }
        Ok(())
    }
}

/// `cur` with `changes` put back: the item [`restore_item`] writes.
///
/// The `restoring` mark lets the whole `UPDATE` past the triggers of
/// migration 0018, the rules on moving work (in progress with a claim, done
/// with a resolution, done from in progress, waiting work) and the rules on
/// the state an item stands in alike. Putting back is not moving work, but
/// the state put back must be one the write path leaves (#271, #464):
/// `set_status` and `update_item` keep a decision or note open or
/// discarded, `claim` and `set_status` hold a claim only on a task, bug or
/// debt in progress or waiting, or in review (#553). A branch that made a task in progress a
/// note (released, then `kind`) would otherwise get back its status and
/// claim: the kind is content, kept on what is knowledge now. Checked, as
/// the triggers do, when the changes touch the fields of the rule, so a
/// claim left on an open item before v18 (#295) does not stop a title from
/// going back. The rule that reads another item, the parent, is
/// [`under_closed_parent`] (#469).
fn put_back<C: std::borrow::Borrow<FieldChange>>(cur: &Item, changes: &[C]) -> Result<Item> {
    let id = cur.id;
    let mut next = cur.clone();
    for c in changes {
        let c = c.borrow();
        let to = c.to.as_deref();
        let bad = || Error::invalid(format!("#{id} {}: cannot restore {to:?}", c.field));
        match c.field.as_str() {
            "kind" => next.kind = to.ok_or_else(bad)?.parse()?,
            "title" => next.title = to.ok_or_else(bad)?.to_owned(),
            "body" => next.body = to.map(str::to_owned),
            "priority" => next.priority = to.ok_or_else(bad)?.parse().map_err(|_| bad())?,
            "parent_id" => {
                next.parent_id = to.map(str::parse).transpose().map_err(|_| bad())?;
            }
            "permanent" => next.permanent = to == Some("1"),
            "status" => next.status = to.ok_or_else(bad)?.parse()?,
            "blocked_reason" => next.blocked_reason = to.map(str::to_owned),
            "claimed_by" => next.claimed_by = to.map(str::to_owned),
            "archived" => next.archived = to == Some("1"),
            "due" => next.due = to.map(str::to_owned),
            "every" => next.every = to.map(str::parse).transpose().map_err(|_| bad())?,
            "resolution" => next.resolution = to.map(str::to_owned),
            "review_note" => next.review_note = to.map(str::to_owned),
            "choices" => next.choices = Choice::parse(to),
            "owner_wait" => next.owner_wait = to == Some("1"),
            _ => return Err(bad()),
        }
    }
    // The mark of the owner's wait (#664) holds only on the wait: a status
    // put back other than blocked takes it off, as the write path does,
    // even when no event of the mark is there to put it back (the schema
    // holds the mark to blocked).
    if next.status != Status::Blocked {
        next.owner_wait = false;
    }
    let (kind, status) = (next.kind, next.status);
    if touches(changes, &["status", "kind"])
        && !kind.is_work()
        && !matches!(status, Status::Open | Status::Discarded)
    {
        return Err(Error::invalid(format!(
            "it would be a {kind} {status}: a decision or note is open while it holds and \
             discarded when it no longer does"
        )));
    }
    if let Some(holder) = &next.claimed_by
        && touches(changes, &["claimed_by", "status", "kind"])
        && !(kind.is_work() && status.holds_claim())
    {
        return Err(Error::invalid(format!(
            "it would be a {kind} {status} claimed by {holder}: a claim is held only on a \
             task, bug or debt in progress or blocked, in review or waiting on the owner"
        )));
    }
    Ok(next)
}

/// Do `changes` touch any of the fields of `rule`? The rules on the state
/// put back are checked only then, as the triggers that hold them fire on
/// an `UPDATE OF` those fields.
fn touches<C: std::borrow::Borrow<FieldChange>>(changes: &[C], rule: &[&str]) -> bool {
    changes
        .iter()
        .any(|c| rule.contains(&c.borrow().field.as_str()))
}

/// `next`, the item [`put_back`] makes, must not be work still open under
/// a closed parent (#469). The write path never leaves it so (the trigger
/// `items_open_under_closed_parent`, rule of #230), but the trigger steps
/// aside under the `restoring` mark of migration 0018, which is published
/// and stays as it is: the rule is held here. The change that closed the
/// parent is on another item, so the field's own history shows no
/// conflict: a child the branch closed goes back to open under a parent
/// closed elsewhere in the meantime, or one the branch moved goes back
/// under its old parent, closed since. Checked, as the trigger is, when
/// the changes touch its fields (status, parent, kind), against the
/// parent as it stands: one that the same discard reopens, with a greater
/// id and so put back after, lets the child through on the next pass of
/// [`apply`].
fn under_closed_parent<C: std::borrow::Borrow<FieldChange>>(
    conn: &Connection,
    next: &Item,
    changes: &[C],
) -> Result<()> {
    let Some(parent) = next.parent_id else {
        return Ok(());
    };
    if !touches(changes, &["status", "parent_id", "kind"])
        || !next.kind.is_work()
        || next.status.is_closed()
    {
        return Ok(());
    }
    let status: Option<Status> = conn
        .query_row("SELECT status FROM items WHERE id = ?1", [parent], |r| {
            r.get(0)
        })
        .optional()?;
    match status {
        Some(s) if s.is_closed() => Err(Error::invalid(format!(
            "it would be a {} {} under #{parent}, which is {s}: a task, bug or debt is not \
             left open under a closed parent",
            next.kind, next.status
        ))),
        _ => Ok(()),
    }
}

/// `next`, the item [`put_back`] makes of `cur`, must not be reopened while
/// a link says another item replaces it (#322), as `set_status` refuses and
/// the trigger `items_replaced_stays_closed` holds. Only the links whose id
/// `counts` accepts: the plan leaves out those the branch touched, which
/// the same discard may take off; [`apply`] then runs the reopening again.
fn reopened_while_replaced(
    conn: &Connection,
    cur: &Item,
    next: &Item,
    counts: impl Fn(&str) -> bool,
) -> Result<()> {
    if !cur.status.is_closed() || next.status.is_closed() {
        return Ok(());
    }
    let mut links = replacing_links(conn, cur.id)?;
    links.retain(|&(src, kind, dst)| counts(&crate::store::link_id(src, kind, dst)));
    refuse_reopening_replaced(cur.id, &links)
}

/// Writes the restored fields of one item in a single UPDATE, keeping
/// the derived columns (closed_at, claimed_at, search_*) consistent.
fn restore_item(w: &Writer<'_>, id: i64, changes: &[&FieldChange]) -> Result<()> {
    let cur = get_item(w.conn, id)?;
    let next = put_back(&cur, changes)?;
    // The parent put back closes a cycle if a change elsewhere, on another
    // item, has made it a child of this one since (#268).
    if let Some(parent) = next.parent_id
        && next.parent_id != cur.parent_id
    {
        check_reparent(w.conn, id, parent)?;
    }
    under_closed_parent(w.conn, &next, changes)?;
    reopened_while_replaced(w.conn, &cur, &next, |_| true)?;
    let closed_at = closed_at_after(cur.status, next.status);
    let claimed_at = match (&cur.claimed_by, &next.claimed_by) {
        (_, None) => "NULL",
        (Some(a), Some(b)) if a == b => "claimed_at",
        _ => NOW,
    };
    // Putting back an earlier status is not starting or finishing work:
    // the rules of migration 0018 (in progress claimed, done with a
    // resolution, #225) step aside while `restoring` is in meta, and
    // `put_back` holds the ones on the state the item stands in (#271).
    // The savepoint around this function takes the mark back with a
    // failure.
    db::set_meta(w.conn, "restoring", Some("1"))?;
    w.conn.execute(
        &format!(
            "UPDATE items SET kind = ?1, title = ?2, body = ?3, priority = ?4, parent_id = ?5,
                    permanent = ?6, status = ?7, blocked_reason = ?8, claimed_by = ?9,
                    archived = ?10, search_title = ?11, search_body = ?12,
                    due = ?14, every = ?15, resolution = ?16, review_note = ?17,
                    choices = ?18, owner_wait = ?19, closed_at = {closed_at},
                    claimed_at = {claimed_at}, updated_at = {NOW}
              WHERE id = ?13"
        ),
        params![
            next.kind,
            next.title,
            next.body,
            next.priority,
            next.parent_id,
            next.permanent,
            next.status,
            next.blocked_reason,
            next.claimed_by,
            next.archived,
            search_text(&next.title),
            search_body(next.body.as_deref(), next.resolution.as_deref()),
            id,
            next.due,
            next.every,
            next.resolution,
            next.review_note,
            Choice::stored(&next.choices),
            next.owner_wait
        ],
    )?;
    db::set_meta(w.conn, "restoring", None)?;
    // The mark of the owner's wait is recorded as it was written: `put_back`
    // may take it off with the status.
    for c in changes.iter().filter(|c| c.field != "owner_wait") {
        w.changed("item", id, &c.field, c.from.as_deref(), c.to.as_deref())?;
    }
    if next.owner_wait != cur.owner_wait {
        w.changed(
            "item",
            id,
            "owner_wait",
            Some(flag(cur.owner_wait)),
            Some(flag(next.owner_wait)),
        )?;
    }
    Ok(())
}

fn discard_item(w: &Writer<'_>, item: &Item) -> Result<()> {
    let closed_at = closed_at_after(item.status, Status::Discarded);
    w.conn.execute(
        &format!(
            "UPDATE items SET status = 'discarded', blocked_reason = NULL, claimed_by = NULL,
                    claimed_at = NULL, choices = NULL, review_note = NULL, owner_wait = 0,
                    closed_at = {closed_at}, updated_at = {NOW}
              WHERE id = ?1"
        ),
        [item.id],
    )?;
    let id = item.id;
    w.changed(
        "item",
        id,
        "status",
        Some(item.status.as_str()),
        Some("discarded"),
    )?;
    if let Some(r) = &item.blocked_reason {
        w.changed("item", id, "blocked_reason", Some(r), None)?;
    }
    if let Some(c) = Choice::stored(&item.choices) {
        w.changed("item", id, "choices", Some(&c), None)?;
    }
    if item.owner_wait {
        w.changed("item", id, "owner_wait", Some("1"), Some("0"))?;
    }
    if let Some(c) = &item.claimed_by {
        w.changed("item", id, "claimed_by", Some(c), None)?;
    }
    if let Some(n) = &item.review_note {
        w.changed("item", id, "review_note", Some(n), None)?;
    }
    Ok(())
}

fn restore_link(w: &Writer<'_>, l: &LinkChange) -> Result<()> {
    let lid = crate::store::link_id(l.src, l.kind, l.dst);
    if l.recreate {
        if l.kind == LinkKind::Blocks && blocks_cycle(w.conn, l.src, l.dst)? {
            return Err(Error::invalid("would close a blocks cycle"));
        }
        refuse_mirrored(w.conn, l.src, l.kind, l.dst)?;
        // The replaced item may have been reopened since, once the branch
        // took the link off (#322).
        refuse_open_replaced(w.conn, l.src, l.kind, l.dst)?;
        w.conn.execute(
            "INSERT INTO links(src_id, dst_id, kind) VALUES (?1, ?2, ?3)",
            params![l.src, l.dst, l.kind],
        )?;
        w.event("link", &lid, "create", None, None, None)
    } else {
        w.conn.execute(
            "DELETE FROM links WHERE src_id = ?1 AND dst_id = ?2 AND kind = ?3",
            params![l.src, l.dst, l.kind],
        )?;
        w.event("link", &lid, "delete", None, None, None)
    }
}

/// Runs `f` inside a savepoint: on error its writes are undone and the
/// error is returned, the transaction goes on.
fn savepoint(w: &Writer<'_>, f: impl FnOnce() -> Result<()>) -> Result<()> {
    w.conn.execute_batch("SAVEPOINT nomd_step")?;
    match f() {
        Ok(()) => {
            w.conn.execute_batch("RELEASE nomd_step")?;
            Ok(())
        }
        Err(e) => {
            w.conn
                .execute_batch("ROLLBACK TO nomd_step; RELEASE nomd_step")?;
            Err(e)
        }
    }
}

/// One action of a discard: an item discarded, an item's fields put back,
/// a link put back.
enum Step<'p> {
    Discard(&'p Item),
    Restore(i64, Vec<&'p FieldChange>),
    Link(&'p LinkChange),
}

impl Step<'_> {
    fn run(&self, w: &Writer<'_>) -> Result<()> {
        match self {
            Step::Discard(item) => discard_item(w, item),
            Step::Restore(id, changes) => restore_item(w, *id, changes),
            Step::Link(l) => restore_link(w, l),
        }
    }

    fn failure(&self, e: &Error) -> String {
        match self {
            Step::Discard(item) => {
                format!("#{} \"{}\": not discarded: {e}", item.id, item.title)
            }
            Step::Restore(id, _) => format!("#{id}: not restored: {e}"),
            Step::Link(l) => l.not_restored(e),
        }
    }
}

/// Runs each step in its savepoint and marks the events it reverts once it
/// went through. A step may have to wait for one that comes after it
/// (#339): a parent created after its child is discarded first in
/// decreasing id order; one that took an existing task as its child keeps
/// it until the child's parent goes back, a restore; a `blocks` link put
/// back closes a cycle until the one the branch made the other way round
/// is undone; a child reopened under a parent of greater id waits for the
/// parent to be reopened too (#469); an item the branch closed and linked as
/// replaced is reopened once the link is off (#322); a link the branch turned
/// around goes back once its mirror is off (#331). So the steps that failed
/// run again, as long as a pass gets one through; what still fails is
/// returned, one conflict each.
fn apply(w: &Writer<'_>, mut pending: Vec<(Step<'_>, &[i64])>) -> Result<Vec<String>> {
    loop {
        let before = pending.len();
        let mut failed = Vec::new();
        let mut errors = Vec::new();
        for (step, events) in pending {
            match savepoint(w, || step.run(w)) {
                Ok(()) => mark_reverted(w, events)?,
                Err(e) => {
                    errors.push(step.failure(&e));
                    failed.push((step, events));
                }
            }
        }
        if failed.is_empty() || failed.len() == before {
            return Ok(errors);
        }
        pending = failed;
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
/// now, and these writes are pending like any branch's. What it wrote
/// before being resolved stays as the resolution left it.
pub(crate) fn resume_if_resolved(w: &Writer<'_>, branch: &str, mark: i64) -> Result<()> {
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
    let head = w
        .actor
        .worktree
        .as_deref()
        .and_then(|d| git::head_commit(Path::new(d)));
    w.conn.execute(
        "UPDATE branches SET state = 'active', resolved_at = NULL,
                start_commit = ?2, worktree = coalesce(?3, worktree)
          WHERE name = ?1",
        params![branch, head, w.actor.worktree],
    )?;
    w.changed("branch", branch, "state", Some(&state), Some("active"))
}

fn mark_reverted(w: &Writer<'_>, ids: &[i64]) -> Result<()> {
    let mut stmt = w.conn.prepare(&format!(
        "UPDATE events SET reverted_at = {NOW} WHERE id = ?1 AND reverted_at IS NULL"
    ))?;
    for id in ids {
        stmt.execute([id])?;
    }
    Ok(())
}

impl Store {
    pub fn list_branches(&self) -> Result<Vec<BranchInfo>> {
        // An active branch counts what it wrote since it was resumed
        // (#219); a resolved one, everything.
        db::rows(
            self.connection(),
            &format!(
                "SELECT b.name, b.worktree, b.state, b.start_commit, b.created_at, b.resolved_at,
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
                    worktree: r.get(1)?,
                    state: r.get(2)?,
                    start_commit: r.get(3)?,
                    created_at: r.get(4)?,
                    resolved_at: r.get(5)?,
                    events: r.get(6)?,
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
        plan(self.connection(), name)
    }

    /// Discards the branch: reverts its work (see the module docs). Returns
    /// what was done; steps that failed are added to `conflicts`. The
    /// handoffs it puts back are pending again even past the start's
    /// budget (#345).
    pub fn discard_branch(&mut self, name: &str) -> Result<DiscardPlan> {
        self.active_branch(name)?;
        self.write_with(false, |w| {
            // Its writes go on `discard:<name>`, not on the branch of
            // whoever runs it (#270, module docs).
            let undo = Actor {
                branch: Some(format!("{DISCARD}{name}")),
                ..w.actor.clone()
            };
            let w = &Writer {
                conn: w.conn,
                actor: &undo,
            };
            let mut p = plan(w.conn, name)?;
            let failed = {
                // An item is either discarded or restored, never both:
                // `plan` restores nothing of an item it discards.
                let events = |id: i64| p.item_events.get(&id).map_or(&[][..], Vec::as_slice);
                let mut by_item: BTreeMap<i64, Vec<&FieldChange>> = BTreeMap::new();
                for c in &p.restore {
                    by_item.entry(c.item).or_default().push(c);
                }
                let steps = p
                    .discard
                    .iter()
                    .map(|i| (Step::Discard(i), events(i.id)))
                    .chain(
                        by_item
                            .into_iter()
                            .map(|(id, changes)| (Step::Restore(id, changes), events(id))),
                    )
                    .chain(
                        p.link_events
                            .iter()
                            .map(|(l, ids)| (Step::Link(l), ids.as_slice())),
                    )
                    .collect();
                apply(w, steps)?
            };
            p.conflicts.extend(failed);
            mark_reverted(w, &p.noop_events)?;
            for id in &p.handoffs {
                w.pending_again(*id, None)?;
            }
            mark_reverted(w, &p.handoff_events)?;

            resolve(w, name, "discarded")?;
            Ok(p)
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

    /// The commits the base is at in the repository in `dir`: the local
    /// branch, origin's, and the one it follows on a remote with another
    /// name (#193), those that exist. Empty without a base, or when none
    /// of them exists (a base renamed or deleted, #269).
    pub(crate) fn base_commits(&self, dir: &Path) -> Vec<String> {
        commits_of(dir, &self.base_refs(dir))
    }

    /// The refs [`Store::base_commits`] reads, whether they exist or not.
    /// Full refs: a tag with the base's name would win over the branch in
    /// a short one (#198).
    fn base_refs(&self, dir: &Path) -> Vec<String> {
        let Some(base) = self.base_branch() else {
            return Vec::new();
        };
        let mut names = vec![
            format!("refs/heads/{base}"),
            format!("refs/remotes/origin/{base}"),
        ];
        if let Some(up) = git::upstream_of(dir, base)
            && !names.contains(&up)
        {
            names.push(up);
        }
        names
    }

    /// Looks at the repository in `dir` for each active branch. Nothing
    /// when the base is not in it (#269): with nothing to compare to, no
    /// branch can be told merged, and asking about each one gone would
    /// lead to discarding work that landed. Verify says why. Never the
    /// base (#330): a row of it is not a branch to resolve, and judged
    /// against itself it would be merged on every run, by a merge that is
    /// refused; verify takes the row out.
    pub fn review_branches(&self, dir: &Path) -> Result<Vec<(BranchInfo, Verdict)>> {
        let refs = self.base_refs(dir);
        let commits = commits_of(dir, &refs);
        let Some(name) = self.base_branch().filter(|_| !commits.is_empty()) else {
            return Ok(Vec::new());
        };
        let base = Base {
            name,
            refs,
            commits,
        };
        // Read once, and only if some branch is gone.
        let renames = OnceCell::new();
        self.list_branches()?
            .into_iter()
            .filter(|b| b.state == "active" && b.name != name)
            .map(|b| {
                let verdict = self.verdict(dir, &b, &base, &renames)?;
                Ok((b, verdict))
            })
            .collect()
    }

    /// What the repository in `dir` says about branch `b`. `renames`: the
    /// branches renamed there, once read.
    fn verdict(
        &self,
        dir: &Path,
        b: &BranchInfo,
        base: &Base<'_>,
        renames: &OnceCell<Vec<git::Rename>>,
    ) -> Result<Verdict> {
        let mut tip = git::commit_of(dir, &format!("refs/heads/{}", b.name));
        // Gone: what was seen under its name counts only from when
        // this branch began (#413); before, the name may have been
        // another branch's.
        let since = match tip {
            None => self.tracked_since(&b.name)?,
            Some(_) => None,
        };
        // Gone under its name, maybe renamed: it is the branch it
        // became, and asking whether to discard it would revert live
        // work.
        let mut renamed = None;
        if tip.is_none() {
            let since_at = since.as_ref().and_then(|(_, at)| *at);
            if let Some(r) = renames
                .get_or_init(|| git::renames(dir))
                .iter()
                .find(|r| r.from == b.name && since_at.is_none_or(|s| r.at >= s))
            {
                tip = git::commit_of(dir, &format!("refs/heads/{}", r.to));
                renamed = Some(r.to.clone());
            }
        }
        let exists = tip.is_some();
        // What the branch last reached: its tip; once it is gone,
        // what was last seen of it (`last_reached`).
        let last: Vec<String> = match tip {
            Some(t) => vec![t],
            None => self.last_reached(dir, b, since.as_ref())?,
        };
        // A branch holding no commit of its own is inside the base
        // after the base is merged into it (#185) or after a rebase
        // dropped its commits (#187), and not merged. Commits made on
        // it in another clone and pulled are its own (#346).
        let ref_name = renamed.as_deref().unwrap_or(&b.name);
        let start = b.start_commit.as_deref();
        let own = match (exists, last.first(), start) {
            (true, Some(tip), Some(start)) => {
                git::has_own_commits(dir, ref_name, start, tip, base.name, &base.refs)
                    != Some(false)
            }
            _ => true,
        };
        if own {
            // Merged: what it last reached went past its start and is in
            // the base (each, when which came last is unknown).
            let outside: Vec<&String> = last
                .iter()
                .filter(|c| !(base.holds(dir, c) && went_past(dir, c, start)))
                .collect();
            if let (Some(commit), true) = (last.first(), outside.is_empty()) {
                return Ok(Verdict::Merged {
                    commit: commit.clone(),
                });
            }
            // Not merged by history: maybe by content (#186), each one
            // that is not in the base's history.
            let landed: Option<Vec<String>> = outside
                .into_iter()
                .map(|c| base.landed(dir, exists.then_some(ref_name), start, c))
                .collect();
            if let Some(commit) = landed.and_then(|at| at.into_iter().next()) {
                return Ok(Verdict::Landed { commit });
            }
        }
        Ok(match (exists, renamed) {
            (true, Some(to)) => Verdict::Renamed { to },
            (true, None) => Verdict::Pending,
            (false, _) => Verdict::Gone {
                last_commit: last.into_iter().next(),
            },
        })
    }

    /// When branch `name` began (#413): its first write, or the one that
    /// made it active again after it was resolved (#219). As stored, and
    /// in seconds since the epoch.
    fn tracked_since(&self, name: &str) -> Result<Option<(String, Option<i64>)>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT t, CAST(strftime('%s', t) AS INTEGER) FROM (
                   SELECT max(b.created_at,
                              coalesce((SELECT max(e.at) FROM events e
                                         WHERE e.target_type = 'branch'
                                           AND e.target_id = b.name
                                           AND e.field = 'state'
                                           AND e.new_value = 'active'), '')) AS t
                     FROM branches b WHERE b.name = ?1)",
                [name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// What branch `b`, gone from the repository, last reached, by what
    /// was seen of it since it began (`since`, [`Store::tracked_since`]):
    /// the last HEAD the hooks saw on it in the newest session that
    /// started on it (only while HEAD was on it, #266: one that went on
    /// to the base would give the base's tip), and where HEAD was the
    /// last time this worktree left it (#183: commits no such session
    /// saw, made by a person or by a session that started on another
    /// branch). Only the newer of the two (#413): an older one may be from
    /// before the branch's work, or from work dropped since. Newer by time
    /// when the departure came after the session's last hook, otherwise
    /// the one that contains the other; when neither does (history
    /// rewritten in between), both, less one that did not go past the
    /// start.
    fn last_reached(
        &self,
        dir: &Path,
        b: &BranchInfo,
        since: Option<&(String, Option<i64>)>,
    ) -> Result<Vec<String>> {
        let session: Option<(String, Option<i64>)> = self
            .connection()
            .query_row(
                "SELECT branch_commit, CAST(strftime('%s', seen) AS INTEGER) FROM (
                   SELECT id, branch_commit,
                          max(started_at, coalesce(activity_at, ''),
                              coalesce(ended_at, '')) AS seen
                     FROM sessions
                    WHERE branch = ?1 AND branch_commit IS NOT NULL)
                  WHERE ?2 IS NULL OR seen >= ?2
                  ORDER BY id DESC LIMIT 1",
                params![b.name, since.map(|(t, _)| t)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let since_at = since.and_then(|(_, at)| *at);
        let left = git::left_commits(dir, &b.name)
            .into_iter()
            .find(|(_, at)| since_at.is_none_or(|s| *at >= s));
        Ok(match (session, left) {
            (Some((s, seen)), Some((l, at))) => {
                if s == l || seen.is_some_and(|seen| at > seen) || git::is_ancestor(dir, &s, &l) {
                    vec![l]
                } else if git::is_ancestor(dir, &l, &s) {
                    vec![s]
                } else {
                    let start = b.start_commit.as_deref();
                    [s, l]
                        .into_iter()
                        .filter(|c| went_past(dir, c, start))
                        .collect()
                }
            }
            (s, l) => s
                .map(|(c, _)| c)
                .or(l.map(|(c, _)| c))
                .into_iter()
                .collect(),
        })
    }
}

/// The base branch in a repository.
struct Base<'a> {
    name: &'a str,
    /// The refs it goes by ([`Store::base_refs`]), and the commits they are at.
    refs: Vec<String>,
    commits: Vec<String>,
}

impl Base<'_> {
    /// Whether commit `c` is in its history.
    fn holds(&self, dir: &Path, c: &str) -> bool {
        self.commits
            .iter()
            .any(|base| git::is_ancestor(dir, c, base))
    }

    /// The commit of its history that holds, by content, the work of a branch
    /// from `start` to `c` ([`git::landed_in`]); `branch`, its name, while it
    /// exists.
    fn landed(
        &self,
        dir: &Path,
        branch: Option<&str>,
        start: Option<&str>,
        c: &str,
    ) -> Option<String> {
        self.commits.iter().find_map(|base| {
            let start = start
                .map(str::to_owned)
                .or_else(|| git::merge_base(dir, c, base))?;
            git::landed_in(dir, branch, &start, c, base)
        })
    }
}

/// Whether commit `c` went past `start`, where tracking a branch began
/// (#413): it is neither `start` nor one of its ancestors. A branch left
/// on the base before its work (a round trip before its first commit) was
/// at an ancestor of its start, inside the base and different from it.
/// Not "descends from it": a rebase rewrites the branch, and its commits
/// need not (#187).
fn went_past(dir: &Path, c: &str, start: Option<&str>) -> bool {
    start.is_none_or(|start| c != start && !git::is_ancestor(dir, c, start))
}

/// The commits `refs` point to, those that exist, each once.
fn commits_of(dir: &Path, refs: &[String]) -> Vec<String> {
    let mut commits: Vec<String> = Vec::new();
    for c in refs.iter().filter_map(|r| git::commit_of(dir, r)) {
        if !commits.contains(&c) {
            commits.push(c);
        }
    }
    commits
}
