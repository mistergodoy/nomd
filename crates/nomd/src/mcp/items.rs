//! Writing items: created, changed, moved from one status to another, linked.

use nomd_core::context::Piece;
use nomd_core::file_refs::file_ref;
use nomd_core::{
    Choice, Error, Item, ItemPatch, Kind, LinkKind, NewItem, OwnerAnswer, Status, Store,
};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{schemars, tool, tool_router};
use serde::Deserialize;

use super::{Nomd, ToolResult, flex, parse};
use crate::changes::{self, PlanInput, file_refs, given, period};
use crate::similar::AgentReading;
use crate::via::Via;

/// One alternative for the owner (#554), as the schema shows it.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub(super) struct ChoiceParam {
    /// A short name, one line: what the owner picks.
    label: String,
    /// What it means or implies, one line.
    #[serde(default)]
    text: Option<String>,
    /// It only defers the item (wait, not now; #595): picked, the item is
    /// blocked with it as the reason, out of the to-do list until the owner
    /// releases it (their go-ahead, #664), instead of going back to work.
    #[serde(default)]
    wait: bool,
}

/// The agent's own reading of a decision against the project objective
/// (#668, the owner's answer of 20/12/2026), as `create_item` and
/// `update_item` take it: what a decision with no judge needs, with the
/// version of the objective it is of (review of fab0c21) and, on an update
/// that makes an item a decision, the version of the item's text it read
/// (`item`, review of abed461). Empty values are none given.
fn agent_reading(
    objective: Option<String>,
    version: Option<String>,
    item: Option<String>,
) -> Result<Option<AgentReading>, String> {
    let Some(stance) = given(objective) else {
        return Ok(None);
    };
    Ok(Some(AgentReading {
        stance: stance.parse()?,
        version: given(version),
        item: given(item),
    }))
}

/// What `set_status` awaiting_owner says to do next (#554).
const OWNER_NEXT: &str = "Show the owner the question and the alternatives (in Claude Code, \
AskUserQuestion, with one option per alternative), then record the answer: set_status in_progress \
(or open) with choice, the letter they picked, and answer for what they added; answer alone for \
something else. One marked wait leaves the item blocked until their go-ahead (answer alone). They \
may also answer on nomd web, or with nomd answer.";

/// The refusal of an update_item with no field to change (#379), naming
/// the ones it takes: the CLI's `nomd update` refuses the same call.
const NOTHING_TO_CHANGE: &str = "nothing to change: give title, body, kind, priority, \
    parent_id or clear_parent, permanent, add_tags, remove_tags, add_files, remove_files, \
    due, every or reviewed (the status changes by set_status)";

/// The parameters update_item does not have that agents send it, each with
/// where what it asks goes (#318). `tags` and `files` are not taken as
/// `add_tags` and `add_files`: they may mean the whole new list.
const NOT_IN_UPDATE: [(&str, &str); 5] = [
    ("status", "the status changes by set_status"),
    ("tags", TAGS_IN_UPDATE),
    ("tag", TAGS_IN_UPDATE),
    ("files", FILES_IN_UPDATE),
    ("file", FILES_IN_UPDATE),
];
const TAGS_IN_UPDATE: &str = "add_tags adds topics, remove_tags takes them off";
const FILES_IN_UPDATE: &str = "add_files adds references, remove_files takes them off";

/// Why a call to `tool` with `args` is refused before its parameters are
/// read: one of [`NOT_IN_UPDATE`]. Any other unknown parameter is refused
/// as they are read, with the names the tool takes.
pub(super) fn misplaced(tool: &str, args: Option<&rmcp::model::JsonObject>) -> Option<String> {
    let args = args.filter(|_| tool == "update_item")?;
    let why: Vec<String> = NOT_IN_UPDATE
        .iter()
        .filter(|(name, _)| args.contains_key(*name))
        .map(|(name, instead)| format!("update_item has no `{name}`: {instead}"))
        .collect();
    (!why.is_empty()).then(|| format!("{}. Nothing was changed", why.join("; ")))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateItem {
    /// One of: task, debt, decision, note, bug. Default: task.
    #[serde(default)]
    kind: Option<String>,
    /// One line: the details go in the body.
    title: String,
    /// Details: context, acceptance criteria, what was tried, why.
    #[serde(default, alias = "description")]
    body: Option<String>,
    /// 0 (most urgent) to 4. Default: 2.
    #[serde(default)]
    priority: Option<u8>,
    /// Parent item id (for subtasks).
    #[serde(default, deserialize_with = "flex::opt_id")]
    parent_id: Option<i64>,
    /// Repository-relative paths this item is about.
    #[serde(default, alias = "file", deserialize_with = "flex::strings")]
    files: Vec<String>,
    /// Topics of the project (list_topics), one to three.
    #[serde(default, alias = "tag", deserialize_with = "flex::strings")]
    tags: Vec<String>,
    /// Keep the item even if the current branch is discarded (lessons learned).
    #[serde(default)]
    permanent: bool,
    /// Due date, YYYY-MM-DD: the start of a session warns when it is near or past.
    #[serde(default)]
    due: Option<String>,
    /// Recurring: days the due date moves when reviewed (needs due).
    #[serde(default)]
    every: Option<i64>,
    /// Items the judge read as the same thing that, looked at, are not
    /// (the ids its refusal named): create it anyway.
    #[serde(default, deserialize_with = "flex::ids")]
    not_same_as: Vec<i64>,
    /// A decision: your own reading of it against the project objective,
    /// agrees or diverges, with objective_version. Required when no judge
    /// runs and the project has an objective (the refusal says so, with
    /// the objective); diverges creates it with a question to the owner (a
    /// task awaiting_owner), with a judge too.
    #[serde(default)]
    objective: Option<String>,
    /// With objective: the version of the objective you read it against,
    /// as the start of the session, todo or the refusal shows it ("Objective,
    /// version ..."). A reading of another version (the objective changed
    /// since) is refused, with the objective as it is now.
    #[serde(default)]
    objective_version: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct UpdateItem {
    #[serde(alias = "item", alias = "item_id", deserialize_with = "flex::id")]
    id: i64,
    /// New title, one line.
    #[serde(default)]
    title: Option<String>,
    /// New body; an empty string clears it.
    #[serde(default, alias = "description")]
    body: Option<String>,
    /// One of: task, debt, decision, note, bug.
    #[serde(default)]
    kind: Option<String>,
    /// 0 (most urgent) to 4.
    #[serde(default)]
    priority: Option<u8>,
    /// New parent id. Use clear_parent to remove the parent.
    #[serde(default, deserialize_with = "flex::opt_id")]
    parent_id: Option<i64>,
    #[serde(default)]
    clear_parent: bool,
    #[serde(default)]
    permanent: Option<bool>,
    /// Repository-relative paths to add as references.
    #[serde(default)]
    add_files: Vec<String>,
    /// File references to take off (applied before add_files), spelled as
    /// show lists them.
    #[serde(default)]
    remove_files: Vec<String>,
    /// Topics of the project (list_topics); an item has one to three.
    #[serde(default)]
    add_tags: Vec<String>,
    /// Tags to take off (applied before add_tags): to retag an item, or to
    /// drop a tag that is not a topic.
    #[serde(default)]
    remove_tags: Vec<String>,
    /// Due date, YYYY-MM-DD; an empty string clears it (and its period).
    #[serde(default)]
    due: Option<String>,
    /// Recurring: days the due date moves when reviewed; 0 makes it a one-off.
    #[serde(default)]
    every: Option<i64>,
    /// A recurring item was reviewed: its due date moves on by its period
    /// (past today). Not with due or every; the other fields given (the
    /// body with what the review found) go in the same write.
    #[serde(default)]
    reviewed: bool,
    /// Making an item a decision (kind decision): your own reading of it
    /// against the project objective, agrees or diverges, with
    /// objective_version and item_version, as create_item takes it.
    /// Required when no judge runs and the project has an objective (the
    /// refusal says so, with the objective and the item's text); diverges
    /// makes it a decision with a question to the owner (a task
    /// awaiting_owner), with a judge too.
    #[serde(default)]
    objective: Option<String>,
    /// With objective: the version of the objective you read it against.
    #[serde(default)]
    objective_version: Option<String>,
    /// With objective: the version of the item's title and body you read
    /// (as the update leaves them), which the refusal shows with the
    /// text. A reading of a text another write changed since is refused,
    /// with the text as it is now.
    #[serde(default)]
    item_version: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ArchiveItem {
    #[serde(alias = "item", alias = "item_id", deserialize_with = "flex::id")]
    id: i64,
    /// Take it out of the archive; it stays closed (reopening does too).
    #[serde(default)]
    undo: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SetStatus {
    #[serde(alias = "item", alias = "item_id", deserialize_with = "flex::id")]
    id: i64,
    /// One of: open, in_progress, review, awaiting_owner, blocked, done,
    /// discarded.
    status: String,
    /// One line. Required for blocked: what the item waits on outside the
    /// tracker (blocking by another item is a `blocks` link instead). For
    /// awaiting_owner: the question for the owner. Returning work from review
    /// (in_progress or open): what the review found missing. Optional for
    /// discarded: why.
    #[serde(default)]
    reason: Option<String>,
    /// Returning work from review (in_progress or open), 0 (most urgent) to
    /// 4: the priority of what is left, yours. Without it Jev picks it from
    /// what is missing in reason, and with no judge the current one stays.
    /// The urgent part is often fixed and what is missing worth less (or
    /// more). Recorded in the history with the return, and who decided it.
    /// Or, what is left being a piece apart: approve it (done) and record
    /// the rest as a debt with its own priority (create_item, linked).
    #[serde(default)]
    priority: Option<u8>,
    /// Required for done and review on a task, bug or debt: what was done,
    /// fixed or implemented, with commits and files. Kept as the item's
    /// resolution, which show prints under a `Done:` line. Approving work in
    /// review (done): what the review checked.
    #[serde(default)]
    summary: Option<String>,
    /// With done or review on a task, bug or debt, this or no_notes is
    /// required: the notes recorded from this work (create_item with kind
    /// note), each a finding worth keeping once it closes (a measurement, how
    /// something behaved, the cause of a defect, a reference, a limit met).
    /// They are linked to it as related.
    #[serde(
        default,
        alias = "note",
        alias = "note_ids",
        deserialize_with = "flex::ids"
    )]
    notes: Vec<i64>,
    /// With done or review on a task, bug or debt, instead of notes: why
    /// nothing in this work is worth keeping once it closes.
    #[serde(default)]
    no_notes: Option<String>,
    /// Required for awaiting_owner: the alternatives the owner picks from, two
    /// to eight, in order (shown as a, b, ...): each a short label and what it
    /// means. One that only defers the item (wait, not now) is marked wait:
    /// picked, the item is blocked with it as the reason, out of the to-do
    /// list.
    #[serde(default, deserialize_with = "flex::choices")]
    #[schemars(with = "Vec<ChoiceParam>")]
    choices: Vec<Choice>,
    /// Recording the owner's answer to an item awaiting_owner, with status
    /// in_progress (this conversation takes the work) or open (back to the
    /// to-do list): the letter of the alternative they picked (a, b, ...).
    /// One marked wait leaves the item blocked instead, until their go-ahead
    /// (answer alone).
    #[serde(default)]
    choice: Option<String>,
    /// Recording the owner's answer, in their words: with choice, what they
    /// added; alone, what they want instead of the alternatives (the proposal
    /// is made again with it). Alone on an item the owner told to wait
    /// (blocked by an alternative marked wait): their go-ahead, which sends
    /// it back to work.
    #[serde(default)]
    answer: Option<String>,
}

impl SetStatus {
    /// The status asked for, each option checked to go with it: a refusal
    /// names the one out of place (#315). The reason goes with blocked,
    /// awaiting_owner, discarded (#711) or a return from review; the priority
    /// with a return; the summary, notes and no_notes with done or review; the
    /// choices with awaiting_owner; the owner's answer with leaving it. A text
    /// left empty is not given.
    fn check(&mut self) -> Result<Status, String> {
        let to = parse::<Status>(&self.status)?;
        for text in [
            &mut self.reason,
            &mut self.summary,
            &mut self.no_notes,
            &mut self.choice,
            &mut self.answer,
        ] {
            *text = given(text.take());
        }
        let closing = matches!(to, Status::Done | Status::Review);
        let back_to_work = matches!(to, Status::InProgress | Status::Open);
        if self.reason.is_some() && closing {
            return Err(format!(
                "reason is only accepted with status blocked, awaiting_owner or discarded (or \
                 in_progress or open, returning work from review), not {to}"
            ));
        }
        if !self.choices.is_empty() && to != Status::AwaitingOwner {
            return Err(format!(
                "choices are only accepted with status awaiting_owner, not {to}"
            ));
        }
        if self.priority.is_some() && !back_to_work {
            return Err(format!(
                "priority is only accepted returning work from review (in_progress or open, with \
                 what is missing in reason), not {to}; to change it otherwise, update_item"
            ));
        }
        if self.priority.is_some() && self.answers() {
            return Err(
                "priority goes with returning work from review, choice and answer with the \
                 owner's answer to an item awaiting_owner: not together"
                    .into(),
            );
        }
        if self.answers() && !back_to_work {
            return Err(format!(
                "choice and answer record the owner's answer to an item awaiting_owner, with \
                 status in_progress (this conversation takes the work) or open, not {to}"
            ));
        }
        if !closing && (self.summary.is_some() || !self.notes.is_empty() || self.no_notes.is_some())
        {
            return Err(
                "summary, notes and no_notes are only accepted with status done or review".into(),
            );
        }
        Ok(to)
    }

    /// Whether it records the owner's answer.
    fn answers(&self) -> bool {
        self.choice.is_some() || self.answer.is_some()
    }

    /// The owner's answer it records on item `before`: to its question, or,
    /// for one they told to wait (#664), their go-ahead, in words alone (a
    /// pick there, with nothing left to pick, the store refuses).
    fn owner_answer(&self, before: &Item) -> nomd_core::Result<OwnerAnswer> {
        let released = before.waits_for_owner_release();
        match self.choice.as_deref() {
            None if released => Ok(OwnerAnswer::Release(self.answer.clone())),
            choice if released || before.status == Status::AwaitingOwner => {
                changes::owner_answer(choice, self.answer.clone())
            }
            _ => Err(Error::Invalid(format!(
                "#{} is {}: choice and answer record the owner's answer to an item \
                 awaiting_owner; answer alone, their go-ahead on an item they told to wait",
                self.id, before.status
            ))),
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Link {
    /// Source item: `src <kind> dst`.
    #[serde(deserialize_with = "flex::id")]
    src: i64,
    /// One of: blocks, related, supersedes, duplicates.
    kind: String,
    #[serde(deserialize_with = "flex::id")]
    dst: i64,
    /// Remove the link instead of creating it.
    #[serde(default)]
    remove: bool,
}

#[tool_router(router = item_tools, vis = "pub(super)")]
impl Nomd {
    #[tool(
        description = "Create an item: task, debt (tech debt), decision, note or bug. Search first: an item of the same kind already about the subject is complemented (update_item), not recorded twice. A judge checks it: when it reads the item as the same thing as one already recorded, it is not created and the answer shows that one, with the start of its body (not_same_as overrides, after comparing the two). After creating, it may read it otherwise and say so in a note: another kind, another item inside it (a decision in a task, a bug in a note) to record apart, its main topic missing from tags, or items it bears on or cites as #N with no link, with the link to make; a decision or a note also gets the decisions, notes and rules it diverges from or contradicts, with what to do. The agent decides; but a decision read as diverging from the project objective goes to the owner, as a task awaiting_owner. With no judge, a decision while the project has an objective takes your own reading of it in objective (agrees or diverges), with objective_version: the version of the objective you read.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn create_item(&self, Parameters(p): Parameters<CreateItem>) -> ToolResult {
        let kind = match &p.kind {
            Some(k) => parse::<Kind>(k)?,
            None => Kind::Task,
        };
        let own = agent_reading(p.objective, p.objective_version, None)?;
        let mut new = NewItem::new(kind, p.title);
        new.body = p.body;
        new.priority = p.priority.unwrap_or(2);
        new.parent_id = p.parent_id;
        new.permanent = p.permanent;
        new.tags = p.tags;
        new.due = given(p.due);
        new.every = p.every;
        let text = new.text();
        let created = changes::create_item(
            self,
            |s| {
                let root = self.root_for(s);
                new.refs = file_refs(p.files.iter().map(|f| file_ref(&root, None, f)));
                new
            },
            own.as_ref(),
            &p.not_same_as,
            Via::Mcp,
            |s, id| {
                // A subagent while a round is open (#431): if this is a
                // finding of the round, it belongs there.
                let rounds = if s.actor().agent.is_some() {
                    s.open_rounds()?
                } else {
                    Vec::new()
                };
                let tags = s.show(id)?.tags;
                Ok((rounds, tags, s.unlinked_citations(id, &text, "")?))
            },
        )?;
        let id = created.id();
        let (rounds, tags, cited) = &created.read;
        let rounds: String = rounds
            .iter()
            .map(|r| {
                format!(
                    "\n{} {} (for #{}) is open: if #{id} is a finding of that round, \
                     discard it (set_status discarded) and add it to the round instead: `nomd \
                     round add {}`. The round's findings become items only when promoted.",
                    r.kind.round_title(),
                    r.id,
                    r.item_id,
                    r.id
                )
            })
            .collect();
        let notes = created.notes(tags, cited, Via::Mcp);
        Ok(format!("created #{id}\n{notes}{rounds}")
            .trim_end()
            .to_owned())
    }

    #[tool(
        description = "Record a plan before carrying it out, once it is approved: a task with the plan's text in its body and each step a task under it, blocked by the steps it waits on (by default the one before it), all in one write, or nothing if any is refused. Work already recorded is not a new step: search first, then put it under the plan (update_item with parent_id). Afterwards they are items as any other: start takes the next step that waits on nothing, update_item corrects the text, create_item with parent_id adds a step, set_status discarded drops one. The order is the blocks links: link an added step after the one it follows and, dropping one in the middle, link its neighbours. The plan itself comes into the to-do list when no step is left. No judge reads them.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn create_plan(&self, Parameters(p): Parameters<PlanInput>) -> ToolResult {
        let file = |s: &Store, f: &str| file_ref(&self.root_for(s), None, f);
        changes::create_plan(self, p, file, Via::Mcp)
    }

    #[tool(
        description = "Change fields of an item (due date and period included), add or remove file references, add or remove tags; or mark a recurring item reviewed, which moves its due date on (the other fields given, such as the body with what the review found, go in the same write). A title or body that now cites #N with no link gets the link suggested, and a decision whose title or body changes gets the decisions, notes and rules it now diverges from or contradicts, as a new one does. An item made a decision is checked against the project objective as a new decision is: read as diverging, it goes to the owner as a task awaiting_owner; with no judge, it takes your own reading in objective (agrees or diverges), with objective_version and item_version (the version of the item's title and body you read, which the refusal shows).",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn update_item(&self, Parameters(p): Parameters<UpdateItem>) -> ToolResult {
        let own = agent_reading(p.objective, p.objective_version, p.item_version)?;
        let kind = p.kind.as_deref().map(parse::<Kind>).transpose()?;
        let parent_id = match (p.clear_parent, p.parent_id) {
            (true, Some(_)) => return Err("use either parent_id or clear_parent".into()),
            (true, None) => Some(None),
            (false, p) => p.map(Some),
        };
        let mut patch = ItemPatch {
            kind,
            title: p.title,
            body: p.body.map(|b| given(Some(b))),
            priority: p.priority,
            parent_id,
            permanent: p.permanent,
            due: p.due.map(|d| given(Some(d))),
            every: period(p.every),
            // With the other fields, in the same write (#316): what the
            // review found is not dropped.
            reviewed: p.reviewed,
            remove_refs: file_refs(p.remove_files),
            add_refs: file_refs(p.add_files),
            remove_tags: p.remove_tags,
            add_tags: p.add_tags,
        };
        // A call with nothing to change is a field forgotten, and `nothing
        // changed` would read as the item already being so (#379).
        if patch.is_empty() {
            return Err(NOTHING_TO_CHANGE.into());
        }
        let placed = |s: &Store| {
            s.place_files(p.id, &mut patch, &self.root_for(s), None)?;
            Ok(patch)
        };
        changes::update_item(self, p.id, placed, own.as_ref(), Via::Mcp)
    }

    #[tool(
        description = "Move an item to open, in_progress, blocked (with reason), done (a task, bug or debt only from in_progress, or from review where the project turned review on, with a summary of what was done and what it leaves to remember: the ids of the notes recorded from it in notes, or why there is nothing in no_notes) or discarded (why, in reason). review: done, waiting for another conversation to approve it, with what done takes. Returning work from review (in_progress or open): what is missing in reason; Jev picks from it the priority of what is left, unless priority gives it (the current one stays when no judge runs). awaiting_owner: waits on a choice or go-ahead only the owner gives, the question in reason and the alternatives in choices; show them to the owner (in Claude Code, AskUserQuestion) and record the answer here with choice or answer. in_progress on an item no one holds also claims it for this session, with what claim brings. Refused on an item another session holds: its status is that session's.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn set_status(&self, Parameters(mut p): Parameters<SetStatus>) -> ToolResult {
        let to = p.check()?;
        let (id, reason) = (p.id, p.reason.as_deref());
        // The owner's answer returns nothing from review.
        let back = if p.answers() {
            None
        } else {
            changes::return_of(self, id, to, p.priority, reason)?
        };
        let (done, ask) = self.with(true, |s| {
            let before = s.get_item(id)?;
            let done = match to {
                Status::Done | Status::Review => {
                    let kept = changes::kept(p.notes.clone(), p.no_notes.clone())?;
                    let (kept, summary) = (kept.as_ref(), p.summary.as_deref());
                    let (done, note) = changes::close(s, &before, to, summary, kept, Via::Mcp)?;
                    format!("{done}\n{note}").trim_end().to_owned()
                }
                Status::AwaitingOwner => {
                    s.ask_owner(id, reason.unwrap_or(""), &p.choices)?;
                    format!("#{id} -> awaiting_owner\n{OWNER_NEXT}")
                }
                _ if p.answers() => {
                    let given = p.owner_answer(&before)?;
                    changes::answer(s, id, &given, to == Status::InProgress)?
                }
                _ => changes::moved(s, &before, to, reason, back.as_ref(), Via::Mcp)?,
            };
            // Starting work on a free item claims it (the store does, #225),
            // with what a claim brings (#175): work need not go through
            // claim.
            if to != Status::InProgress
                || before.claimed_by.is_some()
                || !before.kind.is_work()
                || before.status == Status::Review
                || s.get_item(id)?.status != Status::InProgress
            {
                return Ok((done, None));
            }
            let claimed = if done.contains(", claimed by ") {
                done
            } else {
                format!("{done}, claimed by {}", Self::holder(s))
            };
            Ok((claimed, Some(s.related_ask(id))))
        })?;
        let Some(ask) = ask else {
            return Ok(done);
        };
        Ok(self.after_claim(done, ask, |s, done, read| {
            let (via, hint) = ("MCP set_status", Piece::HintDone);
            let related = Self::related(s, read, via);
            Ok(Self::end_of_claim(s, done, related, via, hint))
        }))
    }

    #[tool(
        description = "Archive a done or discarded item: out of the lists, still found by search and show.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn archive_item(&self, Parameters(p): Parameters<ArchiveItem>) -> ToolResult {
        self.with(true, |s| changes::archive_item(s, p.id, p.undo))
    }

    #[tool(
        description = "Link two items (src blocks/related/supersedes/duplicates dst), or remove a link.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn link(&self, Parameters(p): Parameters<Link>) -> ToolResult {
        let kind = parse::<LinkKind>(&p.kind)?;
        if p.remove {
            self.with(true, |s| s.unlink(p.src, kind, p.dst))?;
            Ok(format!("removed #{} {kind} #{}", p.src, p.dst))
        } else {
            self.with(true, |s| s.link(p.src, kind, p.dst))?;
            Ok(format!("#{} {kind} #{}", p.src, p.dst))
        }
    }
}
