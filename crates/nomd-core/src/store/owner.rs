//! What only the owner decides (#554): the questions put to them, on their own
//! or with the write that raises them, and the answers.

use rusqlite::params;

use super::items::{clean_opt, clean_title, get_item};
use super::links::link_id;
use super::status::{ClaimTo, StatusChange};
use super::{Store, Writer};
use crate::model::{
    Choice, Item, ItemFilter, ItemPatch, Kind, LinkKind, NewItem, OwnerAnswer, Status,
};
use crate::{Error, Result, secrets};

/// A question put to the owner about an item being created, in the same
/// write ([`Store::create_item_asking_owner`], #668).
#[derive(Debug, Clone)]
pub struct OwnerQuestion {
    /// The title of the task that carries it, one line.
    pub title: String,
    /// Its body: what was found, and what to do after each answer.
    pub body: String,
    /// The question, one line: the task's reason.
    pub question: String,
    /// The alternatives, two to [`Choice::MAX`].
    pub choices: Vec<Choice>,
}

/// What makes the [`OwnerQuestion`] about an item once it exists, given its
/// id ([`Store::create_checked_decision`]).
pub type AskOwner<'a> = Box<dyn FnOnce(i64) -> OwnerQuestion + 'a>;

impl Store {
    /// [`Store::create_item`], and in the same write the question `ask`
    /// makes of it, given its id, put to the owner (#668): a task that
    /// waits on them (`awaiting_owner`, its reason the question, its
    /// alternatives the choices), with the item's priority and topics,
    /// linked to it as related. A refusal of either creates neither.
    /// Returns the item's id and the task's.
    pub fn create_item_asking_owner(
        &mut self,
        new: NewItem,
        ask: impl FnOnce(i64) -> OwnerQuestion,
    ) -> Result<(i64, i64)> {
        let mut task = 0;
        let (priority, tags) = (new.priority, new.tags.clone());
        let id = self.create_item_with(new, |w, id| {
            task = w.put_owner_question(id, priority, tags, ask(id))?;
            Ok(())
        })?;
        Ok((id, task))
    }

    /// [`Store::create_item`] for a decision a judge checked against the
    /// project objective (#668), `read` being the objective it was given
    /// (`None`: there was none). In one transaction: refused, nothing
    /// created, when the objective is no longer that one (it changed while
    /// the judge read the decision, and the reading is of another
    /// objective); with `ask` (the judge read it as diverging), created
    /// with that question to the owner, as
    /// [`Store::create_item_asking_owner`] does. Returns the item's id and
    /// the question's task, if any.
    pub fn create_checked_decision(
        &mut self,
        new: NewItem,
        read: Option<&str>,
        ask: Option<AskOwner<'_>>,
    ) -> Result<(i64, Option<i64>)> {
        self.create_decision_with(new, |now| {
            if now != read {
                return Err(Error::invalid(
                    "the project objective changed while the decision was being checked against \
                     it: nothing was created. Try again: it is checked against the objective as \
                     it is now",
                ));
            }
            Ok(ask)
        })
    }

    /// [`Store::create_item`] for a decision, with what `decide` makes of
    /// the project objective (#668), read in the transaction that writes
    /// it (`None`: there is none): an error refuses the decision, nothing
    /// created; `None` writes it alone; a question writes it with that
    /// question to the owner, as [`Store::create_item_asking_owner`] does.
    /// Read and written in one transaction (review of 64f7f76): an
    /// objective another connection sets or clears just before or just
    /// after the write is not the one `decide` was given. What a decision
    /// no judge checked takes: the agent's own reading of it against the
    /// objective (the owner's answer of 20/12/2026). Returns the item's id
    /// and the question's task, if any.
    pub fn create_decision_with<'a>(
        &mut self,
        new: NewItem,
        decide: impl FnOnce(Option<&str>) -> Result<Option<AskOwner<'a>>>,
    ) -> Result<(i64, Option<i64>)> {
        self.atomically(|s| {
            let objective = s.objective()?;
            match decide(objective.as_deref())? {
                Some(ask) => s
                    .create_item_asking_owner(new, ask)
                    .map(|(id, task)| (id, Some(task))),
                None => s.create_item(new).map(|id| (id, None)),
            }
        })
    }

    /// [`Store::update_item`], with what `decide` makes of the project
    /// objective when `patch` sets item `id`'s kind to decision (#668,
    /// review of aff91a9: an item made a decision is a new decision, and is
    /// checked as one created is). The objective is read in the
    /// transaction that writes, as [`Store::create_decision_with`] reads
    /// it, and `decide` is given it with the item as that transaction
    /// reads it, before the patch (review of 39a57ad: what was checked may
    /// have been rewritten since by another write): an error refuses the
    /// whole patch, nothing changed; a question is put to the owner in the
    /// same write, a task waiting on them linked to the item, with its
    /// priority and topics. `decide` is not called for a patch that does
    /// not set the kind to decision.
    ///
    /// `decide` is called for an item that is a decision already too
    /// (review of abed461: one another write made a decision while the
    /// caller checked it as becoming one was patched with no word of the
    /// check, its text included; review of fc18780: one another write made
    /// a decision before the caller read it was patched as an edit, the
    /// agent's reading of it as becoming one taken by nothing): the item it
    /// is given says so, and the caller, which knows what it checked and
    /// what the patch says, tells whether the patch holds.
    ///
    /// A discarded item is not made a decision (review of 39a57ad, and of
    /// fc18780 with no objective too): discarded, the decision would not
    /// hold, and nothing would check it when a status change reopens it, so
    /// it would come to hold unchecked, against the objective as it is then
    /// (one set after the change, when there was none, included). Reopened
    /// first, it is made a decision as any other item is, checked.
    ///
    /// The web's edit form does not come here: its edits are the owner's,
    /// who would answer the question. Returns whether anything changed and
    /// the question's task, if any.
    pub fn update_decision_with<'a>(
        &mut self,
        id: i64,
        patch: ItemPatch,
        decide: impl FnOnce(&Item, Option<&str>) -> Result<Option<AskOwner<'a>>>,
    ) -> Result<(bool, Option<i64>)> {
        self.atomically(|s| {
            let cur = s.get_item(id)?;
            let ask = if patch.kind == Some(Kind::Decision) {
                let objective = s.objective()?;
                if cur.kind != Kind::Decision && cur.status == Status::Discarded {
                    return Err(Error::invalid(format!(
                        "not changed: item {id} is discarded (#668): a decision made of it would \
                         not hold, and reopened it would hold with no check against the project \
                         objective as it is then. Reopen it first, and then make it a decision: \
                         it is checked then"
                    )));
                }
                decide(&cur, objective.as_deref())?
            } else {
                None
            };
            let changed = s.update_item(id, patch)?;
            let Some(ask) = ask else {
                return Ok((changed, None));
            };
            let task = s.write(|w| {
                let item = get_item(w.conn, id)?;
                let tags: Vec<String> = w
                    .conn
                    .prepare("SELECT name FROM tags WHERE item_id = ?1 ORDER BY name")?
                    .query_map([id], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                w.put_owner_question(id, item.priority, tags, ask(id))
            })?;
            Ok((changed, Some(task)))
        })
    }

    /// Puts a question to the owner (#554): the item waits on them in
    /// `awaiting_owner`, `question` (one line) as its reason and `choices`
    /// as the alternatives, at least two (a go-ahead is yes and no), each
    /// with a label of one line and what it means. The claim stays, as a
    /// wait from outside keeps it. The owner answers with
    /// [`Store::answer_owner`]: on the web page, in the CLI, or in chat
    /// through the agent.
    pub fn ask_owner(&mut self, id: i64, question: &str, choices: &[Choice]) -> Result<()> {
        check_choices(choices)?;
        self.apply_status(
            id,
            Status::AwaitingOwner,
            StatusChange {
                reason: Some(question),
                choices: Choice::stored(choices),
                ..StatusChange::default()
            },
        )
        .map(drop)
    }

    /// Records the owner's answer to an item waiting on them (#554), in
    /// its body with the question (`via`: where it was given, as `web`,
    /// `chat` or [`Event::AT_TERMINAL`](crate::model::Event::AT_TERMINAL)), and sends the item back to work:
    /// open, in the to-do list, or, with `start`, in progress for the actor. An alternative is what
    /// to do; another answer ([`OwnerAnswer::Other`]) asks for the
    /// proposal to be made again with it. The owner's answer is theirs to
    /// give in any conversation: a claim on the item does not stop it.
    ///
    /// An alternative that defers the item ([`Choice::wait`], #595) does
    /// not send it back to work, `start` or not: it is left blocked, the
    /// alternative picked as its reason, and no one holds it, so it stays
    /// out of the to-do list until the owner releases it.
    ///
    /// That item waits for the owner's go-ahead (#664,
    /// [`Item::waits_for_owner_release`]): [`OwnerAnswer::Release`] sends
    /// it back to work as an answer does, the release and what the owner
    /// adds in its body. It is the only answer such an item takes, and no
    /// other item takes it.
    ///
    /// All in one write: the item is read, checked and changed under its
    /// lock, so an answer never lands on a state another process left in
    /// the meantime (a wait from outside put in place of the owner's, a
    /// question asked again).
    pub fn answer_owner(
        &mut self,
        id: i64,
        answer: &OwnerAnswer,
        via: &str,
        start: bool,
    ) -> Result<Answered> {
        self.write(|w| {
            let cur = get_item(w.conn, id)?;
            let releasing = matches!(answer, OwnerAnswer::Release(_));
            if releasing && cur.status == Status::AwaitingOwner {
                return Err(Error::invalid(format!(
                    "item {id} waits on the owner's answer to a question, not for a go-ahead: \
                     pick an alternative, or say what the owner wants instead"
                )));
            }
            if releasing && !cur.waits_for_owner_release() {
                return Err(Error::invalid(format!(
                    "item {id} is {}: only an item the owner told to wait (blocked by an \
                     alternative that keeps it waiting) is released",
                    cur.status
                )));
            }
            if !releasing && cur.waits_for_owner_release() {
                return Err(Error::invalid(format!(
                    "item {id} waits because the owner told it to: it has no alternatives left; \
                     the owner's go-ahead releases it (nomd answer {id} --release, Release on \
                     nomd web, or set_status open with answer alone)"
                )));
            }
            if !releasing && cur.status != Status::AwaitingOwner {
                return Err(Error::invalid(format!(
                    "item {id} is {}: it is not waiting on the owner",
                    cur.status
                )));
            }
            let question = cur.blocked_reason.clone().unwrap_or_default();
            let today: String = w
                .conn
                .query_row("SELECT strftime('%Y-%m-%d','now')", [], |r| r.get(0))?;
            // The wait an alternative that defers the item leaves (#595):
            // what was picked, and what the owner added when it fits on the
            // line.
            let mut wait = None;
            let section = match answer {
                // The go-ahead on what waited (#664): what it waited on,
                // which the release clears, stays in the body with it.
                OwnerAnswer::Release(more) => {
                    let more = clean_opt(more.as_deref());
                    secrets::refuse_opt("the answer", more)?;
                    let mut s = format!("Released by the owner ({today}, {via}) from: {question}");
                    if let Some(more) = more {
                        s.push_str(&format!("\n{more}"));
                    }
                    s
                }
                _ => format!(
                    "Owner's answer ({today}, {via}) to: {question}\n{}",
                    owner_said(&cur, answer, &today, &mut wait)?
                ),
            };
            let body = match cur.body.as_deref().map(str::trim_end) {
                Some(b) if !b.is_empty() => format!("{b}\n\n{section}"),
                _ => section,
            };
            let (to, claim) = match (&wait, start) {
                (Some(_), _) => (Status::Blocked, ClaimTo::Release),
                (None, true) => (Status::InProgress, ClaimTo::To(w.actor.holder())),
                (None, false) => (Status::Open, ClaimTo::Release),
            };
            let (status, _) = w.change_status(
                id,
                to,
                StatusChange {
                    reason: wait.as_deref(),
                    body: Some(body),
                    claim,
                    over_claim: true,
                    owner_wait: wait.is_some(),
                    ..StatusChange::default()
                },
            )?;
            let waiting: Vec<i64> = w
                .conn
                .prepare(
                    "SELECT l.dst_id FROM links l JOIN items d ON d.id = l.dst_id
                      WHERE l.src_id = ?1 AND l.kind = 'blocks'
                        AND d.status NOT IN ('done','discarded')
                      ORDER BY l.dst_id",
                )?
                .query_map([id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(Answered { status, waiting })
        })
    }

    /// Items waiting on the owner (#554), most urgent first: for the web
    /// page and the lists that show them.
    pub fn awaiting_owner(&self) -> Result<Vec<Item>> {
        self.list_items(&ItemFilter {
            statuses: vec![Status::AwaitingOwner],
            ..ItemFilter::default()
        })
    }

    /// Items the owner told to wait (#595), each waiting for their
    /// go-ahead (#664, [`Item::waits_for_owner_release`]), most urgent
    /// first: for the web page and `nomd answer`, which release them.
    pub fn owner_waits(&self) -> Result<Vec<Item>> {
        Ok(self
            .list_items(&ItemFilter {
                statuses: vec![Status::Blocked],
                ..ItemFilter::default()
            })?
            .into_iter()
            .filter(Item::waits_for_owner_release)
            .collect())
    }

    /// The items the actor's session left waiting on the owner since its
    /// last Stop hook (#554, decision #591), still waiting: the Stop hook
    /// names them to the owner, so a question asked in a turn is not lost
    /// in the conversation's scroll. A subagent's count (it shares the
    /// session). None without a session.
    pub fn asked_since_stop(&self) -> Result<Vec<Item>> {
        let Some(session) = self.actor.session_id else {
            return Ok(Vec::new());
        };
        let ids: Vec<i64> = self
            .conn
            .prepare(
                "SELECT DISTINCT CAST(e.target_id AS INTEGER) FROM events e
                  WHERE e.target_type = 'item' AND e.field = 'status'
                    AND e.new_value = 'awaiting_owner' AND e.reverted_at IS NULL
                    AND e.session_id = ?1
                    AND e.id > COALESCE((SELECT MAX(c.seen_event) FROM calls c
                                          WHERE c.session_id = ?1 AND c.via = 'hook'
                                            AND c.name = 'Stop'), 0)
                  ORDER BY 1",
            )?
            .query_map([session], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut asked = Vec::new();
        for id in ids {
            let item = get_item(&self.conn, id)?;
            if item.status == Status::AwaitingOwner {
                asked.push(item);
            }
        }
        Ok(asked)
    }
}

impl Writer<'_> {
    /// Puts question `q` about item `id` to the owner (#668): a task that
    /// waits on them (`awaiting_owner`, its reason the question, its
    /// alternatives the choices), with `priority` and `tags`, linked to the
    /// item as related. Returns the task's id.
    pub(crate) fn put_owner_question(
        &self,
        id: i64,
        priority: u8,
        tags: Vec<String>,
        q: OwnerQuestion,
    ) -> Result<i64> {
        check_choices(&q.choices)?;
        let title = clean_title(&q.title)?;
        let body = clean_opt(Some(&q.body));
        secrets::refuse("the title", title)?;
        secrets::refuse_opt("the body", body)?;
        let mut asking = NewItem::new(Kind::Task, title);
        asking.priority = priority;
        asking.tags = tags;
        let task = self.insert_item(&asking, title, body, None)?;
        self.conn.execute(
            "INSERT INTO links(src_id, dst_id, kind) VALUES (?1, ?2, ?3)",
            params![task, id, LinkKind::Related],
        )?;
        self.event(
            "link",
            &link_id(task, LinkKind::Related, id),
            "create",
            None,
            None,
            None,
        )?;
        self.change_status(
            task,
            Status::AwaitingOwner,
            StatusChange {
                reason: Some(&q.question),
                choices: Choice::stored(&q.choices),
                ..StatusChange::default()
            },
        )?;
        Ok(task)
    }
}

/// What [`Store::answer_owner`] left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answered {
    /// Open, or in progress for whoever recorded the answer; blocked when
    /// the owner picked an alternative that defers it (#595).
    pub status: Status,
    /// Open work the item blocks: it starts when the item is done.
    pub waiting: Vec<i64>,
}

/// `a) label: text`, as an alternative is shown and recorded; one that
/// defers the item says so ([`WAIT_MARK`], #595).
pub fn choice_line(index: usize, c: &Choice) -> String {
    format!("{}) {}", Choice::letter(index), choice_said(c))
}

/// How an alternative that defers the item is marked where it is shown
/// (#595): picked, the item waits, out of the to-do list.
pub const WAIT_MARK: &str = "[keeps it waiting]";

/// `label: text`, and the mark of one that defers the item.
fn choice_said(c: &Choice) -> String {
    let mut said = match &c.text {
        Some(t) => format!("{}: {t}", c.label),
        None => c.label.clone(),
    };
    if c.wait {
        said.push(' ');
        said.push_str(WAIT_MARK);
    }
    said
}

/// What the owner said to the question of `cur`, as its body keeps it
/// ([`Store::answer_owner`]): the alternative picked and what they added,
/// or what they want instead. One that defers the item leaves in `wait`
/// the reason it waits with (#595). A release (#664) answers no question.
fn owner_said(
    cur: &Item,
    answer: &OwnerAnswer,
    today: &str,
    wait: &mut Option<String>,
) -> Result<String> {
    let id = cur.id;
    let options = |cs: &[Choice]| -> String {
        cs.iter()
            .enumerate()
            .map(|(i, c)| choice_line(i, c))
            .collect::<Vec<_>>()
            .join("; ")
    };
    Ok(match answer {
        OwnerAnswer::Choice(i, comment) => {
            let Some(c) = cur.choices.get(*i) else {
                return Err(Error::invalid(format!(
                    "#{id} has no alternative {}: it offers {}",
                    Choice::letter((*i).min(25)),
                    options(&cur.choices)
                )));
            };
            let comment = clean_opt(comment.as_deref());
            secrets::refuse_opt("the answer", comment)?;
            if c.wait {
                let picked = Choice {
                    wait: false,
                    ..c.clone()
                };
                let mut why = format!("{}{today}): {}", Item::OWNER_WAIT, choice_said(&picked));
                if let Some(more) = comment.filter(|m| !m.contains(crate::render::is_line_break)) {
                    why.push_str(&format!("; {more}"));
                }
                // An alternative asked before #614 may read as a secret
                // with its label joined to its text: masked, so that the
                // owner's answer is never refused for it.
                *wait = Some(secrets::mask(&why).into_owned());
            }
            match comment {
                Some(more) => format!("{}\n{more}", choice_line(*i, c)),
                None => choice_line(*i, c),
            }
        }
        OwnerAnswer::Other(text) => {
            let Some(text) = clean_opt(Some(text)) else {
                return Err(Error::invalid(
                    "the answer is empty: pick an alternative, or say what the owner wants \
                     instead",
                ));
            };
            secrets::refuse("the answer", text)?;
            format!(
                "None of the alternatives offered ({}). Instead: {text}",
                options(&cur.choices)
            )
        }
        OwnerAnswer::Release(_) => {
            return Err(Error::invalid(format!(
                "#{id} waits on the owner's answer to a question, not for a go-ahead"
            )));
        }
    })
}

/// Refuses alternatives for the owner that cannot be shown or picked
/// apart: fewer than two or more than [`Choice::MAX`], a blank or long
/// label, a line break or tab, two with one label, a secret (also in the
/// label and the text joined, as the answer keeps them, #614).
fn check_choices(choices: &[Choice]) -> Result<()> {
    if choices.len() < 2 {
        return Err(Error::invalid(
            "awaiting_owner needs the alternatives the owner picks from, at least two, each \
             with a short label and what it means (a go-ahead is yes and no); the owner may \
             still answer something else",
        ));
    }
    if choices.len() > Choice::MAX {
        return Err(Error::invalid(format!(
            "{} alternatives: at most {}, a) to {})",
            choices.len(),
            Choice::MAX,
            Choice::letter(Choice::MAX - 1)
        )));
    }
    let mut seen: Vec<String> = Vec::new();
    for c in choices {
        let label = c.label.trim();
        if label.is_empty() {
            return Err(Error::invalid("an alternative has an empty label"));
        }
        if label.chars().count() > Choice::LABEL_MAX {
            return Err(Error::invalid(format!(
                "the label {label:?} is longer than {} characters: what it means goes in its \
                 text",
                Choice::LABEL_MAX
            )));
        }
        for part in std::iter::once(label).chain(c.text.as_deref()) {
            if part.contains(crate::render::is_line_break) || part.contains('\t') {
                return Err(Error::invalid(format!(
                    "the alternative {label:?} has a line break or a tab: each is one line, \
                     its label and what it means"
                )));
            }
            secrets::refuse("an alternative", part)?;
        }
        // Label and text are kept joined once one is picked, which may
        // read as a secret when neither does (`token`, `release-2026`):
        // refused now, while it can be reworded, not when the owner
        // answers (#614).
        let joined = Choice::new(label, c.text.as_deref().map(|t| t.trim().to_owned()));
        secrets::refuse(
            &format!("the alternative {label:?}, joined to its text as \"label: text\","),
            &choice_said(&joined),
        )?;
        let key = label.to_lowercase();
        if seen.contains(&key) {
            return Err(Error::invalid(format!(
                "two alternatives are labeled {label:?}"
            )));
        }
        seen.push(key);
    }
    // Every answer deferring it is no question (#595).
    if choices.iter().all(|c| c.wait) {
        return Err(Error::invalid(
            "every alternative is marked wait: at least one is to go ahead with the work (to \
             only defer the item, set it blocked with the reason)",
        ));
    }
    Ok(())
}
