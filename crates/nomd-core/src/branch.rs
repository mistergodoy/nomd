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
//!   closed by hand (or took over, before #149) is pending again; the
//!   branch's own chain of handoffs is kept. Unless that would take the
//!   brief and the pending handoffs past
//!   [`START_BUDGET`](crate::context::START_BUDGET) (#345): then the
//!   discard is refused, as `set_brief` and `record_session` are (#172),
//!   naming the pending handoffs to close first, from another branch, the
//!   branch's own among them; or, when the handoffs put back do not fit
//!   even alone, saying that no close makes room.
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
//! go: no claim of a session that is over put back, no conflict.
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
//! - Items are discarded in decreasing id order (children before parents,
//!   as they usually come), then fields are put back, then links. A step
//!   may wait on one after it (#339): a parent created after its child,
//!   one that took an existing task as its child (the child leaves when
//!   its parent goes back), a `blocks` link the branch turned around, a
//!   child reopened under a parent of greater id that the discard reopens
//!   too (fields go back in increasing id order, #469). So the steps that
//!   failed run again while a pass gets any through; only what still fails
//!   is a conflict.
//! - Handoffs (#345): the start of a session reads the brief and the
//!   pending handoffs whole, and every write is held to its budget
//!   (#172), so the handoffs the discard puts back as pending must fit.
//!   When they would take it past, the discard is refused before writing
//!   anything, and the plan says so already: how many tokens, and the
//!   pending handoffs `close_handoff` can close, the branch's own first
//!   (its work is what the discard reverts; in the usual case, closing it
//!   is enough). Nothing is lost: closed, a handoff stays in the history
//!   and the web page, and the one put back stays whole. Only when it is
//!   the discard that goes past: a start already past it (written before
//!   #172) does not stop one. Not cut nor put back closed, as the
//!   automatic handoff is (#286): that one must not fail, and a discard
//!   can wait for someone to choose what to close.
//!   A handoff closed on the branch more than once (closed, written again
//!   by its session, #211, closed again) is put back and counted once.
//!   The handoffs to close are closed from another branch: closed on the
//!   one being discarded, a handoff from elsewhere is one more it puts
//!   back (the plan cannot tell that close from the branch's work), and
//!   the error says so. When the handoffs put back do not fit even alone
//!   ([`OverBudget::never_fits`]), nothing closed or shortened makes room:
//!   the error says the discard cannot be applied and the branch stays
//!   active (`nomd branch merged` keeps its work instead).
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

use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::model::{Choice, Item, Kind, LinkKind, Status};
use crate::search::{search_body, search_text};
use crate::store::{
    NOW, SESSION_COLUMNS, Writer, blocks_cycle, check_reparent, get_item, handoff_tokens,
    pending_sessions, session_from_row, start_budget_used,
};
use crate::{Actor, Error, Result, Store, git, secrets};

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
    /// took over or closed: pending again (#149).
    pub handoffs: Vec<i64>,
    /// Putting `handoffs` back takes the start of a session past its
    /// budget: the discard is refused (#345, [`DiscardPlan::refusal`]).
    pub over_budget: Option<OverBudget>,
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

    /// Why applying the plan is refused, naming what to close first: the
    /// handoffs it puts back as pending would take the start of a session
    /// past its budget (#345). `None` when it is not.
    pub fn refusal(&self) -> Option<String> {
        use crate::context::START_BUDGET;
        let o = self.over_budget.as_ref()?;
        let branch = &self.branch;
        let over = o.after.saturating_sub(START_BUDGET);
        let ids: Vec<String> = self.handoffs.iter().map(|id| id.to_string()).collect();
        let back = match ids.as_slice() {
            [one] => format!("the handoff of session {one}"),
            many => format!("the handoffs of sessions {}", many.join(", ")),
        };
        let head = format!(
            "discarding {branch} would put back as pending {back} (taken over or closed on \
             {branch}), and the brief and the pending handoffs would go from {} to {} tokens, \
             past the {START_BUDGET} the start of every session reads whole",
            o.now, o.after
        );
        if o.never_fits() {
            // Nothing the other way says makes room: they are closed, and
            // the brief may be empty already.
            return Some(format!(
                "{head}. They take {} tokens by themselves: no handoff closed nor brief \
                 shortened makes room, so this discard cannot be applied, and {branch} stays \
                 active (`nomd branch merged {branch}` keeps its work instead of reverting it)",
                o.back
            ));
        }
        let list: Vec<String> = o
            .pending
            .iter()
            .map(|h| {
                let on = h
                    .branch
                    .as_deref()
                    .map(|b| format!(" on {b}"))
                    .unwrap_or_default();
                let own = if h.branch.as_deref() == Some(branch) {
                    ", whose work this discard reverts"
                } else {
                    ""
                };
                format!("session {}{on}, {} tokens{own}", h.session, h.tokens)
            })
            .collect();
        let closable: usize = o.pending.iter().map(|h| h.tokens).sum();
        let close = "close with close_handoff (`nomd handoff --close SESSION`)";
        // Closed on the branch, a handoff from elsewhere is one more this
        // discard puts back: `plan` cannot tell that close from the
        // branch's work.
        let elsewhere = format!(
            ", from a branch other than {branch} (closed on {branch}, a handoff from \
             elsewhere is put back too)"
        );
        let way = if list.is_empty() {
            format!("shorten the brief by about {over} tokens")
        } else if closable < over {
            format!(
                "{close} the pending handoffs ({}){elsewhere}, and shorten the brief by about {} \
                 tokens",
                list.join("; "),
                over - closable
            )
        } else {
            format!(
                "{close} pending handoffs whose next step is done or dropped, {over} tokens or \
                 more of them ({}){elsewhere}",
                list.join("; ")
            )
        };
        Some(format!("{head}: {way}; then discard again"))
    }
}

/// The start of a session past its budget if a discard went on (#345):
/// see [`DiscardPlan::refusal`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverBudget {
    /// Tokens the brief and the pending handoffs take now.
    pub now: usize,
    /// And with the handoffs the discard puts back.
    pub after: usize,
    /// Tokens the handoffs the discard puts back take by themselves.
    pub back: usize,
    /// The handoffs pending now, which `close_handoff` can close: the
    /// discarded branch's own first, whose work the discard reverts, then
    /// the others, oldest first.
    pub pending: Vec<PendingHandoff>,
}

impl OverBudget {
    /// The handoffs the discard puts back do not fit even alone: no
    /// handoff closed nor brief shortened makes room (#345), so the discard
    /// is refused for as long as they stand closed as the branch left them.
    pub fn never_fits(&self) -> bool {
        self.back > crate::context::START_BUDGET
    }
}

/// A pending handoff, as [`OverBudget`] lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingHandoff {
    pub session: i64,
    /// The branch its session was on.
    pub branch: Option<String>,
    /// Tokens it takes at the start of a session.
    pub tokens: usize,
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

fn flag(b: bool) -> String {
    if b { "1" } else { "0" }.to_owned()
}

/// Current value of an item field, encoded as events encode it.
fn field_value(i: &Item, field: &str) -> Option<String> {
    match field {
        "kind" => Some(i.kind.as_str().to_owned()),
        "title" => Some(i.title.clone()),
        "body" => i.body.clone(),
        "priority" => Some(i.priority.to_string()),
        "parent_id" => i.parent_id.map(|p| p.to_string()),
        "permanent" => Some(flag(i.permanent)),
        "status" => Some(i.status.as_str().to_owned()),
        "blocked_reason" => i.blocked_reason.clone(),
        "claimed_by" => i.claimed_by.clone(),
        "archived" => Some(flag(i.archived)),
        "due" => i.due.clone(),
        "every" => i.every.map(|n| n.to_string()),
        "resolution" => i.resolution.clone(),
        "review_note" => i.review_note.clone(),
        "choices" => Choice::stored(&i.choices),
        "owner_wait" => Some(flag(i.owner_wait)),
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

fn link_exists(conn: &Connection, l: &LinkChange) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM links WHERE src_id = ?1 AND dst_id = ?2 AND kind = ?3)",
        params![l.src, l.dst, l.kind],
        |r| r.get(0),
    )?)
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

fn plan(conn: &Connection, branch: &str) -> Result<DiscardPlan> {
    // Only what it wrote since it was last resolved (#219).
    let mut stmt = conn.prepare(&format!(
        "SELECT id, target_type, target_id, action, field, old_value, new_value
           FROM events WHERE branch = ?1 AND reverted_at IS NULL AND id > {}
          ORDER BY id",
        resolved_mark("?1")
    ))?;
    let events = stmt
        .query_map([branch], |r| {
            Ok(Ev {
                id: r.get(0)?,
                target_type: r.get(1)?,
                target_id: r.get(2)?,
                action: r.get(3)?,
                field: r.get(4)?,
                old: r.get(5)?,
                new: r.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut p = DiscardPlan {
        branch: branch.to_owned(),
        ..DiscardPlan::default()
    };

    // ---- items
    let mut by_item: BTreeMap<i64, Vec<&Ev>> = BTreeMap::new();
    for e in events.iter().filter(|e| e.target_type == "item") {
        if let Ok(id) = e.target_id.parse() {
            by_item.entry(id).or_default().push(e);
        }
    }
    for (&id, evs) in &by_item {
        let item = get_item(conn, id)?;
        let created = evs.iter().find(|e| e.action == "create");

        if let Some(c) = created {
            if is_work(&item) {
                if touched_elsewhere(conn, branch, "item", &c.target_id, None, c.id)? {
                    p.conflicts.push(format!(
                        "#{id} \"{}\" was created on {branch} and then changed elsewhere: \
                         not discarded",
                        item.title
                    ));
                } else if item.status == Status::Discarded {
                    p.noop_events.extend(evs.iter().map(|e| e.id));
                } else {
                    p.item_events.insert(id, evs.iter().map(|e| e.id).collect());
                    p.discard.push(item);
                }
                continue;
            }
            p.kept_items.push(item.clone());
        }

        let mut fields: BTreeMap<&str, Vec<&Ev>> = BTreeMap::new();
        for e in evs.iter().filter(|e| e.action == "update") {
            if let Some(f) = e.field.as_deref() {
                fields.entry(f).or_default().push(e);
            }
        }
        let mut changes: Vec<FieldChange> = Vec::new();
        let mut reverts: Vec<i64> = Vec::new();
        // The fields kept as changed elsewhere, and the events of the mark
        // of the owner's wait put back (#664), checked once all are read.
        let mut held: Vec<&str> = Vec::new();
        let mut marked: Option<(i64, Vec<i64>)> = None;
        for (field, fevs) in fields {
            if !is_workflow(field) && !is_work(&item) {
                continue; // knowledge: kept
            }
            let first = fevs[0];
            let last = fevs[fevs.len() - 1];
            let current = field_value(&item, field);
            // The history holds values masked (#176): the current one is
            // compared, and shown, as the history would hold it.
            let masked = secrets::mask_opt(current.as_deref());
            let ids: Vec<i64> = fevs.iter().map(|e| e.id).collect();
            if touched_elsewhere(
                conn,
                branch,
                "item",
                &first.target_id,
                Some(field),
                first.id,
            )? || masked.as_deref() != last.new.as_deref()
            {
                p.conflicts.push(format!(
                    "#{id} {field}: changed elsewhere after {branch} (now {}); kept",
                    masked.as_deref().unwrap_or("-")
                ));
                held.push(field);
                continue;
            }
            if first.old == current {
                p.noop_events.extend(ids);
                continue;
            }
            // A secret in the value before the branch (text from before
            // #169, or one the detector learned since) is in the history
            // only masked (#344): that is not the value the item had, and
            // the original is nowhere else.
            if first
                .old
                .as_deref()
                .is_some_and(|v| v.contains(secrets::MASK_PREFIX))
            {
                p.conflicts.push(format!(
                    "#{id} {field}: its value before {branch} is in the history only with a \
                     secret masked, not as it was; kept (to put it back by hand: show \
                     --full-history)"
                ));
                held.push(field);
                continue;
            }
            if field == "owner_wait" && first.old.as_deref() == Some("1") {
                marked = Some((first.id, ids.clone()));
            }
            changes.push(FieldChange {
                item: id,
                field: field.to_owned(),
                from: masked.map(std::borrow::Cow::into_owned),
                to: first.old.clone(),
            });
            reverts.extend(ids);
        }
        // The mark of the owner's wait goes back only with the wait it
        // marked (#664): the status and its reason as the branch found
        // them. One changed elsewhere since the branch took the mark off
        // (main blocked the item on a supplier after the branch's release)
        // keeps it off: put back alone, it would let the owner release a
        // wait from outside.
        if let Some((since, ids)) = marked {
            let sid = id.to_string();
            let changed = held
                .iter()
                .any(|f| matches!(*f, "status" | "blocked_reason"))
                || touched_elsewhere(conn, branch, "item", &sid, Some("status"), since)?
                || touched_elsewhere(conn, branch, "item", &sid, Some("blocked_reason"), since)?;
            if changed {
                changes.retain(|c| c.field != "owner_wait");
                reverts.retain(|e| !ids.contains(e));
                p.conflicts.push(format!(
                    "#{id} owner_wait: the wait it marked was changed elsewhere after \
                     {branch}; kept off (the mark goes back only with the owner's wait)"
                ));
            }
        }
        if changes.is_empty() {
            continue;
        }
        // An item the write path would not leave so (#271) is a conflict
        // the plan already shows, as applying it would find. Open under a
        // closed parent too (#469), when the branch did not touch the
        // parent: nothing in this discard changes it then. One it touched
        // may be reopened by it, and `apply` checks the child once that
        // ran.
        let fits = put_back(&item, &changes).and_then(|next| match next.parent_id {
            Some(parent) if !by_item.contains_key(&parent) => {
                under_closed_parent(conn, &next, &changes)
            }
            _ => Ok(()),
        });
        match fits {
            Ok(()) => {
                p.restore.extend(changes);
                p.item_events.entry(id).or_default().extend(reverts);
            }
            Err(e) => p.conflicts.push(format!("#{id}: not restored: {e}")),
        }
    }
    // Children before parents, as they usually come: closing a parent with
    // open children fails. Not always (#339): `apply` runs again what had
    // to wait.
    p.discard.sort_by_key(|i| std::cmp::Reverse(i.id));

    // ---- links
    let mut by_link: BTreeMap<&str, Vec<&Ev>> = BTreeMap::new();
    for e in events.iter().filter(|e| e.target_type == "link") {
        by_link.entry(&e.target_id).or_default().push(e);
    }
    for (lid, levs) in by_link {
        let Some((src, dst, kind)) = parse_link(lid) else {
            continue;
        };
        let change = LinkChange {
            src,
            kind,
            dst,
            recreate: levs[0].action == "delete",
        };
        let ids: Vec<i64> = levs.iter().map(|e| e.id).collect();
        if touched_elsewhere(conn, branch, "link", lid, None, levs[0].id)? {
            p.conflicts.push(format!(
                "link #{src} {kind} #{dst}: changed elsewhere after {branch}; kept"
            ));
            continue;
        }
        if link_exists(conn, &change)? == change.recreate {
            p.noop_events.extend(ids);
            continue;
        }
        p.links.push(change.clone());
        p.link_events.push((change, ids));
    }

    // ---- rules: knowledge, kept
    for e in events
        .iter()
        .filter(|e| e.target_type == "rule" && e.action == "create")
    {
        if let Ok(id) = e.target_id.parse() {
            p.kept_rules.push((id, e.new.clone().unwrap_or_default()));
        }
    }

    // ---- handoffs from elsewhere this branch took over or closed: the
    // work that carried them on is undone, so they are pending again. Only
    // while they still stand as this branch left them; the branch's own
    // chain of handoffs stays as it is. A handoff closed here, written
    // again by its session (#211) and closed here again has one event each
    // time, all reverted, but is put back, and counted, once (#345).
    for e in events
        .iter()
        .filter(|e| e.target_type == "session" && e.field.as_deref() == Some("taken_over"))
    {
        let Ok(id) = e.target_id.parse::<i64>() else {
            continue;
        };
        let still: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sessions
                             WHERE id = ?1 AND branch IS NOT ?2 AND taken_over_at IS NOT NULL
                               AND coalesce(CAST(taken_over_by AS TEXT), 'closed') IS ?3)",
            params![id, branch, e.new],
            |r| r.get(0),
        )?;
        if still {
            if !p.handoffs.contains(&id) {
                p.handoffs.push(id);
            }
            p.handoff_events.push(e.id);
        }
    }
    p.over_budget = over_budget(conn, branch, &p.handoffs)?;
    Ok(p)
}

/// [`OverBudget`] when putting the handoffs of sessions `back` as pending
/// takes the start of a session past
/// [`START_BUDGET`](crate::context::START_BUDGET) (#345): held to it as
/// `set_brief` and `record_session` are (#172). Only when it is the
/// discard that goes past: a start already past it (written before #172,
/// or counted otherwise since) does not stop one.
fn over_budget(conn: &Connection, branch: &str, back: &[i64]) -> Result<Option<OverBudget>> {
    use crate::context::START_BUDGET;
    if back.is_empty() {
        return Ok(None);
    }
    let now = start_budget_used(conn, None)?;
    let mut tokens = 0;
    for id in back {
        let s = conn.query_row(
            &format!("SELECT {SESSION_COLUMNS} FROM sessions WHERE id = ?1"),
            [id],
            session_from_row,
        )?;
        if s.summary.is_some() {
            tokens += handoff_tokens(&s);
        }
    }
    let after = now + tokens;
    if now > START_BUDGET || after <= START_BUDGET {
        return Ok(None);
    }
    let mut pending: Vec<PendingHandoff> = pending_sessions(conn, None)?
        .iter()
        .map(|s| PendingHandoff {
            session: s.id,
            branch: s.branch.clone(),
            tokens: handoff_tokens(s),
        })
        .collect();
    // Stable: oldest first within each group.
    pending.sort_by_key(|h| h.branch.as_deref() != Some(branch));
    Ok(Some(OverBudget {
        now,
        after,
        back: tokens,
        pending,
    }))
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
    let closed_at = match (cur.status.is_closed(), next.status.is_closed()) {
        (true, true) => "closed_at",
        (false, true) => NOW,
        (_, false) => "NULL",
    };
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
    w.conn.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES ('restoring', '1')",
        [],
    )?;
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
    w.conn
        .execute("DELETE FROM meta WHERE key = 'restoring'", [])?;
    // The mark of the owner's wait is recorded as it was written: `put_back`
    // may take it off with the status.
    for c in changes.iter().filter(|c| c.field != "owner_wait") {
        w.event(
            "item",
            &id.to_string(),
            "update",
            Some(&c.field),
            c.from.as_deref(),
            c.to.as_deref(),
        )?;
    }
    if next.owner_wait != cur.owner_wait {
        w.event(
            "item",
            &id.to_string(),
            "update",
            Some("owner_wait"),
            Some(flag(cur.owner_wait).as_str()),
            Some(flag(next.owner_wait).as_str()),
        )?;
    }
    Ok(())
}

fn discard_item(w: &Writer<'_>, item: &Item) -> Result<()> {
    let closed_at = if item.status.is_closed() {
        "closed_at"
    } else {
        NOW
    };
    w.conn.execute(
        &format!(
            "UPDATE items SET status = 'discarded', blocked_reason = NULL, claimed_by = NULL,
                    claimed_at = NULL, choices = NULL, review_note = NULL, owner_wait = 0,
                    closed_at = {closed_at}, updated_at = {NOW}
              WHERE id = ?1"
        ),
        [item.id],
    )?;
    let sid = item.id.to_string();
    w.event(
        "item",
        &sid,
        "update",
        Some("status"),
        Some(item.status.as_str()),
        Some("discarded"),
    )?;
    if let Some(r) = &item.blocked_reason {
        w.event(
            "item",
            &sid,
            "update",
            Some("blocked_reason"),
            Some(r),
            None,
        )?;
    }
    if let Some(c) = Choice::stored(&item.choices) {
        w.event("item", &sid, "update", Some("choices"), Some(&c), None)?;
    }
    if item.owner_wait {
        w.event(
            "item",
            &sid,
            "update",
            Some("owner_wait"),
            Some("1"),
            Some("0"),
        )?;
    }
    if let Some(c) = &item.claimed_by {
        w.event("item", &sid, "update", Some("claimed_by"), Some(c), None)?;
    }
    if let Some(n) = &item.review_note {
        w.event("item", &sid, "update", Some("review_note"), Some(n), None)?;
    }
    Ok(())
}

fn restore_link(w: &Writer<'_>, l: &LinkChange) -> Result<()> {
    let lid = crate::store::link_id(l.src, l.kind, l.dst);
    if l.recreate {
        if l.kind == LinkKind::Blocks && blocks_cycle(w.conn, l.src, l.dst)? {
            return Err(Error::invalid("would close a blocks cycle"));
        }
        // Putting a link back is not making it (#228): the replaced item
        // may be open again by now.
        w.conn.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('restoring', '1')",
            [],
        )?;
        w.conn.execute(
            "INSERT INTO links(src_id, dst_id, kind) VALUES (?1, ?2, ?3)",
            params![l.src, l.dst, l.kind],
        )?;
        w.conn
            .execute("DELETE FROM meta WHERE key = 'restoring'", [])?;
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
            Step::Link(l) => format!("link #{} {} #{}: not restored: {e}", l.src, l.kind, l.dst),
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
/// parent to be reopened too (#469). So the steps that failed run again,
/// as long as a pass gets one through; what still fails is returned, one
/// conflict each.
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

fn resolve(w: &Writer<'_>, name: &str, state: &str) -> Result<()> {
    w.conn.execute(
        &format!("UPDATE branches SET state = ?1, resolved_at = {NOW} WHERE name = ?2"),
        params![state, name],
    )?;
    w.event(
        "branch",
        name,
        "update",
        Some("state"),
        Some("active"),
        Some(state),
    )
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
    let state: Option<String> = w
        .conn
        .query_row(
            "SELECT state FROM branches WHERE name = ?1",
            [branch],
            |r| r.get(0),
        )
        .optional()?;
    let Some(state) = state.filter(|s| s != "active") else {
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
    w.event(
        "branch",
        branch,
        "update",
        Some("state"),
        Some(&state),
        Some("active"),
    )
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
        let mut stmt = self.connection().prepare(&format!(
            "SELECT b.name, b.worktree, b.state, b.start_commit, b.created_at, b.resolved_at,
                    (SELECT count(*) FROM events e
                      WHERE e.branch = b.name AND e.reverted_at IS NULL
                        AND (b.state <> 'active' OR e.id > {}))
               FROM branches b ORDER BY b.state = 'active' DESC, b.created_at, b.name",
            resolved_mark("b.name")
        ))?;
        let rows = stmt.query_map([], |r| {
            Ok(BranchInfo {
                name: r.get(0)?,
                worktree: r.get(1)?,
                state: r.get(2)?,
                start_commit: r.get(3)?,
                created_at: r.get(4)?,
                resolved_at: r.get(5)?,
                events: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn active_branch(&self, name: &str) -> Result<()> {
        if self.base_branch() == Some(name) {
            return Err(Error::invalid(format!("{name} is the base branch")));
        }
        let state: Option<String> = self
            .connection()
            .query_row("SELECT state FROM branches WHERE name = ?1", [name], |r| {
                r.get(0)
            })
            .optional()?;
        match state.as_deref() {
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
    /// what was done; steps that failed are added to `conflicts`. Refused,
    /// with nothing written, when the handoffs it puts back as pending
    /// would take the start of a session past its budget
    /// ([`DiscardPlan::refusal`], #345).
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
            // Before anything is written (#345).
            if let Some(why) = p.refusal() {
                return Err(Error::invalid(why));
            }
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
                w.conn.execute(
                    "UPDATE sessions SET taken_over_at = NULL, taken_over_by = NULL WHERE id = ?1",
                    [id],
                )?;
                w.event(
                    "session",
                    &id.to_string(),
                    "update",
                    Some("taken_over"),
                    None,
                    Some("pending"),
                )?;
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
            w.event(
                "branch",
                &name,
                "update",
                Some("state"),
                Some(&state),
                Some("base"),
            )
        })
    }

    /// The commits the base is at in the repository in `dir`: the local
    /// branch, origin's, and the one it follows on a remote with another
    /// name (#193), those that exist. Empty without a base, or when none
    /// of them exists (a base renamed or deleted, #269).
    pub fn base_commits(&self, dir: &Path) -> Vec<String> {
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
        let base_refs = self.base_refs(dir);
        let bases = commits_of(dir, &base_refs);
        let Some(base) = self.base_branch().filter(|_| !bases.is_empty()) else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        // Read once, and only if some branch is gone.
        let mut renames: Option<Vec<git::Rename>> = None;
        for b in self
            .list_branches()?
            .into_iter()
            .filter(|b| b.state == "active" && b.name != base)
        {
            let mut tip = git::commit_of(dir, &format!("refs/heads/{}", b.name));
            // Gone: what was seen under its name counts only from when
            // this branch began (#413); before, the name may have been
            // another branch's.
            let since = match tip {
                None => self.tracked_since(&b.name)?,
                Some(_) => None,
            };
            let since_at = since.as_ref().and_then(|(_, at)| *at);
            // Gone under its name, maybe renamed: it is the branch it
            // became, and asking whether to discard it would revert live
            // work.
            let mut renamed = None;
            if tip.is_none() {
                let renames = renames.get_or_insert_with(|| git::renames(dir));
                if let Some(r) = renames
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
                None => self.last_reached(dir, &b, since.as_ref())?,
            };
            // A branch holding no commit of its own is inside the base
            // after the base is merged into it (#185) or after a rebase
            // dropped its commits (#187), and not merged. Commits made on
            // it in another clone and pulled are its own (#346).
            let ref_name = renamed.as_deref().unwrap_or(&b.name);
            let own = match (exists, last.first(), &b.start_commit) {
                (true, Some(tip), Some(start)) => {
                    git::has_own_commits(dir, ref_name, start, tip, base, &base_refs) != Some(false)
                }
                _ => true,
            };
            let start = b.start_commit.as_deref();
            // Merged: what it last reached went past its start and is in
            // the base (each, when which came last is unknown).
            let in_history: Vec<bool> = last
                .iter()
                .map(|c| {
                    bases.iter().any(|base| git::is_ancestor(dir, c, base))
                        && went_past(dir, c, start)
                })
                .collect();
            let merged =
                (own && !last.is_empty() && in_history.iter().all(|m| *m)).then(|| last[0].clone());
            // Not merged by history: maybe by content (#186), each one
            // that is not in the base's history.
            let mut landed = None;
            if merged.is_none() && own {
                for (c, _) in last.iter().zip(&in_history).filter(|(_, m)| !**m) {
                    let found = bases.iter().find_map(|base| {
                        let start = b
                            .start_commit
                            .clone()
                            .or_else(|| git::merge_base(dir, c, base))?;
                        git::landed_in(dir, exists.then_some(ref_name), &start, c, base)
                    });
                    match found {
                        Some(at) => {
                            landed.get_or_insert(at);
                        }
                        None => {
                            landed = None;
                            break;
                        }
                    }
                }
            }
            let verdict = match (merged, landed, exists) {
                (Some(commit), ..) => Verdict::Merged { commit },
                (None, Some(commit), _) => Verdict::Landed { commit },
                (None, None, true) => match renamed {
                    Some(to) => Verdict::Renamed { to },
                    None => Verdict::Pending,
                },
                (None, None, false) => Verdict::Gone {
                    last_commit: last.into_iter().next(),
                },
            };
            out.push((b, verdict));
        }
        Ok(out)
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
