//! Writing items: created, changed, moved from one status to another, linked.

use nomd_core::context::Piece;
use nomd_core::{ItemPatch, Kind, LinkKind, NewItem, RefKind, ReturnPriority, Status};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{schemars, tool, tool_router};
use serde::Deserialize;

use super::answers::{
    OWNER_NEXT, answered_line, before_text, given, kept, owner_answer, priority_line,
    returned_line, update,
};
use super::{Nomd, ToolResult, flex, parse};
use crate::similar::{Checked, Via};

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
    objective: Option<&str>,
    version: Option<String>,
    item: Option<String>,
) -> Result<Option<crate::similar::AgentReading>, String> {
    let given = |v: Option<String>| v.filter(|v| !v.trim().is_empty());
    Ok(objective
        .filter(|o| !o.trim().is_empty())
        .map(str::parse::<crate::similar::OwnReading>)
        .transpose()?
        .map(|reading| crate::similar::AgentReading {
            reading,
            version: given(version),
            item: given(item),
        }))
}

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
    choices: Vec<nomd_core::Choice>,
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
        let own = agent_reading(p.objective.as_deref(), p.objective_version, None)?;
        let mut new = NewItem::new(kind, p.title);
        new.body = p.body;
        new.priority = p.priority.unwrap_or(2);
        new.parent_id = p.parent_id;
        new.permanent = p.permanent;
        new.tags = p.tags;
        new.due = p.due.filter(|d| !d.trim().is_empty());
        new.every = p.every;
        let (title, body) = (new.title.clone(), new.body.clone());
        // Already recorded? (#237) And a second opinion on the kind and the
        // topic (#231, #238). What they need under the lock, the judges
        // outside it. The item is checked first (#245): the judges get the
        // title and the body, and a secret in them is refused before it
        // leaves the machine, as invalid input is before a call.
        let ask = crate::similar::New {
            kind,
            title: &title,
            body: body.as_deref(),
        };
        let judge = crate::similar::from_env();
        let (candidates, topics) = self.with(false, |s| {
            let root = self.root_for(s);
            new.refs = p
                .files
                .iter()
                .map(|f| (RefKind::File, nomd_core::import::file_ref(&root, None, f)))
                .collect();
            s.check_new_item(&new)?;
            let candidates = judge
                .as_ref()
                .map(|_| crate::similar::candidates(s, &ask, None))
                .transpose()?;
            Ok((candidates, crate::kind_judge::topics(s)?))
        })?;
        let mut read = candidates.as_ref().and_then(|c| c.objective_given(kind));
        // Both judges at once, before the item exists (#314, the owner's
        // answer of 14/12/2026): a call cancelled while they read creates
        // nothing, and the creation waits for the slower, not for both.
        let second = crate::kind_judge::from_env();
        let reading_ask = crate::kind_judge::Ask {
            kind,
            title: &title,
            body: body.as_deref(),
            topics: &topics,
        };
        let judged = |c| {
            judge
                .as_deref()
                .zip(c)
                .map(|(judge, c)| crate::similar::judge(judge, &ask, c))
        };
        let (mut checked, reading) =
            crate::kind_judge::alongside(second.as_deref(), &reading_ask, || judged(candidates));
        let text = format!("{title}\n{}", body.as_deref().unwrap_or(""));
        let mut readings = 1;
        let ((created, tags, cited, rounds), found, warn) = loop {
            let mut warn = String::new();
            let mut found = crate::similar::Found::default();
            match checked {
                Some(Ok(f)) => {
                    if let Some(no) = f.refusal(&p.not_same_as, Via::Mcp) {
                        return Err(no);
                    }
                    found = f;
                }
                // A decision that diverges from the objective is the owner's to
                // settle (#668): one the judge could not read against it is not
                // recorded.
                Some(Err(e)) if matches!(read, Some(Some(_))) => {
                    return Err(crate::similar::objective_not_run(
                        &e,
                        crate::similar::Act::Create,
                    ));
                }
                Some(Err(e)) => warn = crate::similar::not_run(kind, &e),
                None => warn = crate::similar::unknown_judge(kind),
            }
            let written = self.with(true, |s| {
                // A decision that diverges from the objective goes to the
                // owner in the same write (#668).
                let created = match crate::similar::create_checked(
                    s,
                    new.clone(),
                    &found,
                    read.as_ref().map(|r| r.as_deref()),
                    own.as_ref(),
                    Via::Mcp,
                )? {
                    Checked::Created(created) => created,
                    Checked::Missed(items) => return Ok(Err(items)),
                };
                let id = created.id;
                // A subagent while a review round is open (#431): if this is a
                // finding of the round, it belongs there.
                let rounds = if s.actor().agent.is_some() {
                    s.open_rounds()?
                } else {
                    Vec::new()
                };
                Ok(Ok((
                    created,
                    s.show(id)?.tags,
                    s.unlinked_citations(id, &text, "")?,
                    rounds,
                )))
            })?;
            match written {
                Ok(w) => break (w, found, warn),
                Err(items) if readings == crate::similar::READINGS => {
                    return Err(crate::similar::missed_each_time(&items));
                }
                // Recorded while the judge read this one, by another call or
                // another process (#617): read again, with it.
                Err(_) => {
                    let c = self.with(false, |s| crate::similar::candidates(s, &ask, None))?;
                    read = c.objective_given(kind);
                    checked = judged(Some(c));
                    readings += 1;
                }
            }
        };
        let id = created.id;
        let rounds: String = rounds
            .iter()
            .map(|r| {
                format!(
                    "\nReview round {} (for #{}) is open: if #{id} is a finding of that round, \
                     discard it (set_status discarded) and add it to the round instead: `nomd \
                     round add {}`. The round's findings become items only when promoted.",
                    r.id, r.item_id, r.id
                )
            })
            .collect();
        // The question to the owner first (#668), then what a decision
        // contradicts (#494), then what it bears on.
        let links = format!(
            "{}{}{}{}",
            created.objective_note(Via::Mcp),
            found.conflicts(id, Via::Mcp),
            found.links(id, Via::Mcp),
            crate::similar::citation_note(id, &cited, &found.suggested(), Via::Mcp)
        );
        let note = crate::kind_judge::second_opinion(&reading, id, kind, &tags, Via::Mcp);
        Ok(format!("created #{id}\n{warn}{links}{note}{rounds}")
            .trim_end()
            .to_owned())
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
        let own = agent_reading(p.objective.as_deref(), p.objective_version, p.item_version)?;
        let kind = p.kind.as_deref().map(parse::<Kind>).transpose()?;
        let parent_id = match (p.clear_parent, p.parent_id) {
            (true, Some(_)) => return Err("use either parent_id or clear_parent".into()),
            (true, None) => Some(None),
            (false, p) => p.map(Some),
        };
        let mut patch = ItemPatch {
            kind,
            title: p.title,
            body: p.body.map(|b| Some(b).filter(|b| !b.trim().is_empty())),
            priority: p.priority,
            parent_id,
            permanent: p.permanent,
            due: p.due.map(|d| Some(d).filter(|d| !d.trim().is_empty())),
            every: p.every.map(|n| Some(n).filter(|n| *n != 0)),
            // With the other fields, in the same write (#316): what the
            // review found is not dropped.
            reviewed: p.reviewed,
            remove_refs: p
                .remove_files
                .into_iter()
                .map(|f| (RefKind::File, f))
                .collect(),
            add_refs: p
                .add_files
                .into_iter()
                .map(|f| (RefKind::File, f))
                .collect(),
            remove_tags: p.remove_tags,
            add_tags: p.add_tags,
        };
        // A call with nothing to change is a field forgotten, and `nothing
        // changed` would read as the item already being so (#379).
        if patch.is_empty() {
            return Err(NOTHING_TO_CHANGE.into());
        }
        // An item made a decision is checked against the objective as a
        // new one is (#668, review of aff91a9): what the check reads under
        // the lock, the judge outside it.
        // And an edited decision is asked what it contradicts (#515).
        let judge = crate::similar::from_env();
        let (retyped, edited) = self.with(false, |s| {
            s.place_files(p.id, &mut patch, &self.root_for(s), None)?;
            crate::similar::before_update(s, p.id, &patch, judge.is_some())
        })?;
        let check = retyped
            .map(|r| crate::similar::retype_check(judge.as_deref(), r))
            .transpose()?;
        let edit = edited.map(|e| e.read(judge.as_deref()));
        self.with(true, |s| {
            update(
                s,
                p.id,
                patch,
                check.as_ref(),
                edit.as_ref(),
                own.as_ref(),
                Via::Mcp,
            )
        })
    }

    #[tool(
        description = "Move an item to open, in_progress, blocked (with reason), done (a task, bug or debt only from in_progress, with a summary of what was done and what it leaves to remember: the ids of the notes recorded from it in notes, or why there is nothing in no_notes) or discarded (why, in reason). review: done, waiting for another conversation to approve it (required where the project turned review on), with what done takes. Returning work from review (in_progress or open): what is missing in reason; Jev picks from it the priority of what is left, unless priority gives it (the current one stays when no judge runs). awaiting_owner: waits on a choice or go-ahead only the owner gives, the question in reason and the alternatives in choices; show them to the owner (in Claude Code, AskUserQuestion) and record the answer here with choice or answer. in_progress on an item no one holds also claims it for this session, with what claim brings. Refused on an item another session holds: its status is that session's.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn set_status(&self, Parameters(p): Parameters<SetStatus>) -> ToolResult {
        let status = parse::<Status>(&p.status)?;
        let (reason, summary) = (given(p.reason), given(p.summary));
        let no_notes = given(p.no_notes);
        let (choice, answer) = (given(p.choice), given(p.answer));
        // Each option goes with one status, and a refusal names the one
        // out of place (#315): the reason with blocked, awaiting_owner,
        // discarded (#711) or a return from review; the summary, notes and no_notes with done
        // or review; the choices with awaiting_owner; the owner's answer
        // when leaving it.
        if reason.is_some()
            && !matches!(
                status,
                Status::Blocked
                    | Status::AwaitingOwner
                    | Status::Discarded
                    | Status::InProgress
                    | Status::Open
            )
        {
            return Err(format!(
                "reason is only accepted with status blocked, awaiting_owner or discarded (or \
                 in_progress or open, returning work from review), not {status}"
            ));
        }
        if !p.choices.is_empty() && status != Status::AwaitingOwner {
            return Err(format!(
                "choices are only accepted with status awaiting_owner, not {status}"
            ));
        }
        if p.priority.is_some() && !matches!(status, Status::InProgress | Status::Open) {
            return Err(format!(
                "priority is only accepted returning work from review (in_progress or open, with \
                 what is missing in reason), not {status}; to change it otherwise, update_item"
            ));
        }
        if p.priority.is_some() && (choice.is_some() || answer.is_some()) {
            return Err(
                "priority goes with returning work from review, choice and answer with the \
                 owner's answer to an item awaiting_owner: not together"
                    .into(),
            );
        }
        if (choice.is_some() || answer.is_some())
            && !matches!(status, Status::InProgress | Status::Open)
        {
            return Err(format!(
                "choice and answer record the owner's answer to an item awaiting_owner, with \
                 status in_progress (this conversation takes the work) or open, not {status}"
            ));
        }
        let closing = matches!(status, Status::Done | Status::Review);
        if !closing && (summary.is_some() || !p.notes.is_empty() || no_notes.is_some()) {
            return Err(
                "summary, notes and no_notes are only accepted with status done or review".into(),
            );
        }
        // Work returned from review with no priority given: Jev picks that
        // of what is left (#691), the return checked under the lock first
        // (nothing goes to the judge for one the write would refuse), the
        // judge outside it. The write is of the submission checked.
        let judged = match (p.priority, &choice, &answer) {
            (None, None, None) if matches!(status, Status::InProgress | Status::Open) => self
                .with(false, |s| s.return_check(p.id, status, reason.as_deref()))?
                .map(|check| {
                    let how = crate::priority_judge::decide_from_env(
                        check.item.clone(),
                        reason.as_deref().unwrap_or_default(),
                    );
                    (check, how)
                }),
            _ => None,
        };
        let (done, ask) = self.with(true, |s| {
            let before = s.get_item(p.id)?;
            let mut note = String::new();
            let mut done = format!("#{} -> {status}", p.id);
            match status {
                Status::Done | Status::Review => {
                    let kept = kept(p.notes.clone(), no_notes.clone())?;
                    if status == Status::Done {
                        // Done says what was done (#215): required on work.
                        s.finish_item(p.id, summary.as_deref(), kept.as_ref())?;
                        if before.status == Status::Review {
                            done = format!("#{} -> done: approved", p.id);
                        }
                    } else {
                        s.submit_review(p.id, summary.as_deref(), kept.as_ref())?;
                        done = format!(
                            "#{} -> review: another conversation approves it (start with \
                             review; a reviewer subagent counts), or the owner",
                            p.id
                        );
                    }
                    note = crate::similar::citation_note(
                        p.id,
                        &s.unlinked_citations(
                            p.id,
                            summary.as_deref().unwrap_or(""),
                            &before_text(&before),
                        )?,
                        &[],
                        Via::Mcp,
                    );
                }
                Status::AwaitingOwner => {
                    s.ask_owner(p.id, reason.as_deref().unwrap_or(""), &p.choices)?;
                    done = format!("#{} -> awaiting_owner\n{}", p.id, OWNER_NEXT);
                }
                // Only out of review (#659): the store refuses it for an
                // item that is not there, under its write lock. The
                // priority given, or else Jev's pick (#691), of the
                // submission checked.
                _ if p.priority.is_some() || judged.is_some() => {
                    let r = match (p.priority, &judged) {
                        (Some(given), _) => s.return_review(
                            p.id,
                            status,
                            reason.as_deref(),
                            ReturnPriority::Given(given),
                        )?,
                        (None, Some((check, how))) => {
                            s.return_checked(check, status, reason.as_deref(), how.clone())?
                        }
                        (None, None) => unreachable!("guarded: a priority given or Jev's pick"),
                    };
                    done = returned_line(s, p.id, status)?;
                    done.push_str(&priority_line(&r, p.id, Via::Mcp));
                }
                _ if before.status == Status::AwaitingOwner
                    && (choice.is_some() || answer.is_some()) =>
                {
                    let given = owner_answer(choice.as_deref(), answer.clone())?;
                    let r = s.answer_owner(p.id, &given, "chat", status == Status::InProgress)?;
                    done = answered_line(p.id, &given, &r);
                }
                // The owner's go-ahead on what they told to wait (#664): a
                // pick, with nothing left to pick, the store refuses.
                _ if before.waits_for_owner_release() && (choice.is_some() || answer.is_some()) => {
                    let given = match choice {
                        None => nomd_core::OwnerAnswer::Release(answer.clone()),
                        Some(_) => owner_answer(choice.as_deref(), answer.clone())?,
                    };
                    let r = s.answer_owner(p.id, &given, "chat", status == Status::InProgress)?;
                    done = answered_line(p.id, &given, &r);
                }
                _ if choice.is_some() || answer.is_some() => {
                    return Err(nomd_core::Error::Invalid(format!(
                        "#{} is {}: choice and answer record the owner's answer to an item \
                         awaiting_owner; answer alone, their go-ahead on an item they told to \
                         wait",
                        p.id, before.status
                    )));
                }
                // Checked as no return (#691): submitted for review since,
                // it is refused, not returned without Jev.
                _ => {
                    s.set_status_not_returning(p.id, status, reason.as_deref())?;
                    if before.status == Status::Review {
                        done = returned_line(s, p.id, status)?;
                    }
                }
            }
            let done = format!("{done}\n{note}").trim_end().to_owned();
            // Starting work on a free item claims it (the store does, #225),
            // with what a claim brings (#175): work need not go through
            // claim.
            if status != Status::InProgress
                || before.claimed_by.is_some()
                || !before.kind.is_work()
                || before.status == Status::Review
                || s.get_item(p.id)?.status != Status::InProgress
            {
                return Ok((done, None));
            }
            let claimed = if done.contains(", claimed by ") {
                done
            } else {
                format!("{done}, claimed by {}", Self::holder(s))
            };
            Ok((claimed, Some(s.related_ask(p.id))))
        })?;
        let Some(ask) = ask else {
            return Ok(done);
        };
        Ok(self.after_claim(done, ask, |s, done, read| {
            let related = Self::related(s, read, "MCP set_status").text();
            let hint = Self::hint(
                s,
                Piece::HintDone,
                "MCP set_status",
                nomd_core::context::HINT_DONE,
            );
            Ok(Self::with_hint(
                format!("{done}\n{related}").trim_end().to_owned(),
                hint,
            ))
        }))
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
