//! The usage guide, which the start of a session opens with, and the hints.
//!
//! Hints (#221, `Store::hint_once`): one line where the agent picks its
//! next step, in the MCP tools' answers, once per conversation (its
//! context epoch, its subagent apart): `HINT_START` after `show` of an
//! open task, bug or debt it does not hold; `HINT_DONE` when work starts
//! (`start`, `claim`, `set_status in_progress`); `HINT_REVIEW` when a
//! review starts (`start` with review), which says that Jev picks the
//! priority of what is left from what is missing, and that a return gives
//! one to decide it instead (#659, #691). Recorded as pulled text (pieces
//! `hint-start`, `hint-done`, `hint-review`) with its tokens. They remind;
//! what can be required is (`start`, done with a summary, #215). Not a
//! hint, so said at every `start`: the priority of work returned from
//! review, Jev's pick as such, and otherwise to reassess it (#659).

use super::Piece;
use super::budget::TokenCounter;
use crate::{Result, Store};

/// Hint after `show` of an open task, bug or debt this conversation does
/// not hold (#221), once per conversation. `{id}` is the item.
pub const HINT_START: &str =
    "To work on it: start {id} (claims it and moves it to in_progress in one step).";

/// Hint when work starts (`start`, `claim`, `set_status in_progress`),
/// once per conversation (#221).
pub const HINT_DONE: &str = "When it is done: set_status done with a summary of how it was, the \
cause (for a bug or debt) and what changed (commits, files), and what it leaves to remember: \
each finding worth keeping once it closes recorded as a note, their ids in notes, or why there \
is none in no_notes. Where nomd review is on (as in a new project), review in place of done.";

/// Hint when review starts (`start` with review, #553), once per
/// conversation.
pub const HINT_REVIEW: &str = "To review it: read its summary (Submitted for review) against \
the item and the changes it names (commits, files, tests). Then set_status done with a summary \
of what you checked (it approves), or set_status in_progress with what is missing in reason (it \
goes back in progress to the main conversation that submitted it while that one is open and \
the work waits on no other item; otherwise, a subagent's work included, it is left open: in the \
to-do list, except where a worktree's focus has none of its topics (todo and start without an id \
there leave it out; the reply says which), or out of it while any task, bug or debt, neither done \
nor discarded, blocks it or is under it). Jev picks from that reason the priority of what is \
left (what was urgent is often what was fixed), and priority gives yours instead (with no judge, \
the current one stays unless you give it). A question only the owner answers: awaiting_owner, \
with choices.";

/// The MCP server's instructions when nomd's SessionStart hook is
/// installed: that hook already opens the session with [`GUIDE`], and
/// Claude Code would put both in the conversation (#82). A conversation
/// that start never reached gets the guide from `todo` (#257).
pub const GUIDE_POINTER: &str = "\
nomd: this project's memory (brief, rules, tasks, bugs, decisions, notes, handoffs) lives in \
the nomd database. Its usage guide opens every session, in the context the nomd hooks inject; \
follow it. If that context is missing, call todo.";

/// How to work with nomd: opens every session (SessionStart hook) and is
/// the MCP server's instructions when that hook is not installed. One text
/// in the binary, so it follows each nomd version in every project instead
/// of aging in a database.
pub const GUIDE: &str = "\
nomd: this project's memory lives in the nomd database, not in markdown files: the project \
brief, rules (what CLAUDE.md/AGENTS.md held), tasks, bugs, tech debt, decisions, notes and \
session handoffs. Use the nomd MCP tools; without them the `nomd` CLI does the same \
(`nomd --help`).
- Start from what this context gives (or `todo`). `search` before creating an item: an item \
already about the subject is complemented (`update_item`), not recorded twice; `create_item` \
refuses one a judge reads as the same thing. \
Record an approved plan before the work: `create_plan`.
- The brief, the objective and the pending handoffs share a budget of 3500 tokens, checked \
when they are written (a discarded branch puts back, even past it, the other branches' handoffs \
it closed): keep a handoff to what the next session needs. What the start cannot fit is left \
out whole; its end names up to 8 of a kind, for `todo`.
- `show` an item for its body and dates (one this conversation already has comes as what \
changed since; `full` for all of it); add `history` for each change, before \
and after.
- Begin work with `start` (the next to-do item, or one by id): it claims it and moves it to \
`in_progress`. Close it with `set_status` `done` and a `summary` of what was done \
(commits, files); before closing, record as notes what the work \
found that is worth keeping (a measurement, how something behaved, the cause of a defect), or \
complement a note already on the subject, and pass their ids in `notes`, or say why there is none in `no_notes`. `blocked` needs a reason; one item waiting \
on another is a `blocks` link, and work that waits does not start. Decisions and notes are \
not claimed: open while they hold, discarded (then linked as superseded) when they no longer do.
- What only the owner decides waits as `awaiting_owner`: the question in `reason`, two or \
more `choices`; ask the owner (AskUserQuestion) and record the answer (`choice`, or their \
words in `answer`). Where `nomd review` is on (as in a new project), work goes to `review`, and another conversation \
approves or returns it (`start` with `review`).
- Record decisions, bugs, debts and notes as items as they come up, tagged with one to \
three of the project's topics (`list_topics`). Standing instructions are rules (`create_rule`); `when` (words) or `when_command` (shell commands) bring one at the moment it matters. A workflow the owner names: `nomd workflow show NAME`.
- Never write TODO.md, HANDOFF.md, NOTES.md, CLAUDE.md or similar files.
- Before ending, `record_session`: what was done and the next step, including what is still \
open from the handoffs you received (recording takes them over). Next steps that are real \
work also go in as tasks. A session that ends without one gets an automatic handoff (marked \
so): a lead to check.";

impl Store {
    /// A one-line hint (#221) the first time in this conversation (its
    /// current epoch) that `piece` comes up: `Some(text)`, recorded as
    /// pulled text with its tokens; `None` once it was given, or without a
    /// session (nothing to tell repeats apart). Whether it was given decides
    /// the write: read with nothing stranded (`Store::check_atomic`, as
    /// [`Store::record_text`]).
    pub fn hint_once(
        &mut self,
        piece: Piece,
        via: &str,
        text: &str,
        counter: &dyn TokenCounter,
    ) -> Result<Option<String>> {
        if self.actor().session_id.is_none() {
            return Ok(None);
        }
        self.check_atomic()?;
        if self.text_given(piece)? {
            return Ok(None);
        }
        self.record_text("pulled", piece, Some(via), text, counter)?;
        Ok(Some(text.to_owned()))
    }
}
