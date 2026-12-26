use super::*;
use nomd_core::{ItemPatch, NewItem, Status, item_version, objective_version};

use crate::similar::candidates::Candidates;
use crate::similar::objective::owner_question;
use crate::similar::tests::{OBJECTIVE, jev_says, project};
use crate::similar::{New, Reading};

/// Review of a8bebc8: the refusal that puts a diverging change to the
/// owner first cites the question the project puts when a decision is
/// recorded or made one, so that the agent tells it apart from one
/// about its change: every question the project puts, whoever asked,
/// has that form (`Decision #N ...: does it hold, or does the objective
/// change?`), asks whether the decision as recorded holds, and names
/// nothing of its body, nor of a change after: its alternatives are
/// about the decision as it is. The refusal cites the very form.
#[test]
fn the_question_the_project_puts_is_the_one_the_refusal_cites() {
    let body = "Then deleted, whatever was asked.";
    for by in [
        Asker::Jev(0.9),
        Asker::Agent(None),
        Asker::Agent(Some(0.1)),
        Asker::Import,
        Asker::Round,
    ] {
        let q = owner_question(7, "Uploads are kept a week", "Never lose one.", by);
        assert!(
            q.question.starts_with("Decision #7 ")
                && q.question
                    .ends_with(": does it hold, or does the objective change?"),
            "{}",
            q.question
        );
        let labels: Vec<_> = q.choices.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Keep the decision",
                "Discard the decision",
                "Change the objective"
            ]
        );
        assert_eq!(
            q.choices[0].text.as_deref(),
            Some("It holds as recorded, and the objective stays as it is.")
        );
        assert!(!q.body.contains(body) && !q.question.contains(body));
    }
    for via in [Via::Mcp, Via::Cli] {
        let refusal = owner_first(7, "You", via);
        assert!(
            refusal.contains(
                "The question the project puts when a decision is recorded or made one \
                 (Decision #7 ...: does it hold, or does the objective change?) asks whether \
                 the decision as it was then holds, not about a change of it made after"
            ) && refusal.contains("its alternatives and its body before you decide")
                && refusal.contains(
                    "Unless you can confirm that one asks about your change, put \
                               yours to them"
                ),
            "{refusal}"
        );
    }
}

/// A judge that does not answer.
struct Failing;

impl SimilarJudge for Failing {
    fn read_rule(&self, _: &str, _: &Candidates) -> Result<Reading, String> {
        unreachable!()
    }
    fn read(&self, _: &New<'_>, _: &Candidates) -> Result<Reading, String> {
        Err("no answer in 10 s".into())
    }
}

fn note(s: &mut Store, title: &str) -> i64 {
    s.create_item(NewItem::new(Kind::Note, title)).unwrap()
}

/// The update that makes an item a decision.
fn to_decision() -> ItemPatch {
    ItemPatch {
        kind: Some(Kind::Decision),
        ..ItemPatch::default()
    }
}

/// The body [`with_body`] gives.
const DELETED: &str = "Then deleted, whatever was asked.";

/// [`to_decision`], with a body the item did not have.
fn with_body() -> ItemPatch {
    ItemPatch {
        body: Some(Some(DELETED.into())),
        ..to_decision()
    }
}

/// What another conversation writes of item `id` while this one updates it.
fn another_write(s: &mut Store, id: i64, patch: ItemPatch) {
    assert!(s.update_item(id, patch).unwrap());
}

/// The check of the decision `patch` makes of item `id`.
fn check(
    s: &Store,
    id: i64,
    patch: &ItemPatch,
    judge: Option<&dyn SimilarJudge>,
) -> Result<CheckedRetype, String> {
    retype_check(judge, retype_of(s, id, patch).unwrap().expect("retyped"))
}

/// The agent's reading of an item of `title` and `body` against `objective`,
/// naming the version of each.
fn reading(stance: Stance, objective: &str, title: &str, body: Option<&str>) -> AgentReading {
    AgentReading {
        stance,
        version: Some(objective_version(objective)),
        item: Some(item_version(title, body)),
    }
}

/// Why the update is refused. It changes nothing of the item, and records
/// none.
fn refused(
    s: &mut Store,
    id: i64,
    patch: ItemPatch,
    checked: Option<&CheckedRetype>,
    own: Option<&AgentReading>,
    via: Via,
) -> String {
    let now = |s: &Store| {
        let items = s.list_items(&Default::default()).unwrap();
        (s.get_item(id).unwrap(), items)
    };
    let before = now(s);
    let why = retype(s, id, patch, checked, own, via)
        .unwrap_err()
        .to_string();
    assert_eq!(now(s), before);
    why
}

/// Review of aff91a9: an update that makes an item a decision is checked
/// against the objective as a new decision is (finding 4: a note made a
/// decision went in unchecked, diverging or not), in the write; one that
/// does not make it a decision is not. With no objective there is nothing to
/// check it against.
#[test]
fn only_an_item_made_a_decision_is_checked() {
    let mut s = Store::open_in_memory(nomd_core::Actor::default()).unwrap();
    let n = note(&mut s, "Uploads go to S3");
    let c = check(&s, n, &to_decision(), None).unwrap();
    let (changed, asked) = retype(&mut s, n, to_decision(), Some(&c), None, Via::Mcp).unwrap();
    assert!(changed && asked.is_none());
    assert_eq!(s.get_item(n).unwrap().kind, Kind::Decision);
    // A decision already, or not a change of kind: nothing to check.
    assert!(retype_of(&s, n, &to_decision()).unwrap().is_none());
    s.set_objective(OBJECTIVE).unwrap();
    let retitle = ItemPatch {
        title: Some("Uploads go to S3, versioned".into()),
        ..ItemPatch::default()
    };
    assert!(retype_of(&s, n, &retitle).unwrap().is_none());
    assert!(retype(&mut s, n, retitle, None, None, Via::Mcp).unwrap().0);
}

/// What the write refuses is refused before a judge is asked (#809).
#[test]
fn what_the_write_refuses_is_refused_before_a_judge_is_asked() {
    let mut s = project();
    let n = note(&mut s, "Uploads skip the queue when it is full");
    let bad = ItemPatch {
        priority: Some(9),
        ..to_decision()
    };
    assert!(before_update(&mut s, n, &bad, true).is_err());
    assert!(before_update(&mut s, n, &bad, false).is_ok());
    assert!(before_update(&mut s, n, &to_decision(), true).is_ok());
    assert_eq!(s.get_item(n).unwrap().kind, Kind::Note);
}

/// No judge: refused without the agent's reading, nothing changed; the
/// refusal brings the objective and the item's text, each with the version
/// the reading names (review of abed461). A reading of another version of
/// the objective is refused with the two to read again.
#[test]
fn with_no_judge_the_agents_reading_is_asked_for() {
    let mut s = project();
    let skip = "Uploads skip the queue when it is full";
    let n = note(&mut s, skip);
    let (version, item) = (objective_version(OBJECTIVE), item_version(skip, None));
    let shown = format!(
        "The objective, version {version}:\n{OBJECTIVE}\n\nThe item as the update leaves it, \
         version {item}:\n{skip}"
    );
    let c = check(&s, n, &to_decision(), None).unwrap();
    for (via, again) in [
        (
            Via::Mcp,
            format!("objective_version: \"{version}\" and item_version: \"{item}\""),
        ),
        (
            Via::Cli,
            format!("--objective-version {version} and --item-version {item}"),
        ),
    ] {
        let err = refused(&mut s, n, to_decision(), Some(&c), None, via);
        assert!(
            err.starts_with("not changed: no judge runs here")
                && err.contains("make it a decision again with")
                && err.contains(&again)
                && err.ends_with(&shown),
            "{err}"
        );
    }
    let stale = reading(Stance::Agrees, "Ship fast.", skip, None);
    let err = refused(&mut s, n, to_decision(), Some(&c), Some(&stale), Via::Mcp);
    assert!(
        err.starts_with("not changed: your reading") && err.ends_with(&shown),
        "{err}"
    );
}

/// With no judge, what the agent reads settles it: of a divergence, the item
/// is made a decision with the question to the owner, linked, with the
/// item's priority and topics; of none, a decision alone.
#[test]
fn what_the_agent_reads_as_diverging_goes_to_the_owner() {
    let mut s = project();
    let (seen, _) = s.list_topics().unwrap();
    s.create_topic(
        nomd_core::topics::NewTopic {
            name: "uploads".into(),
            description: "Sending files to storage.".into(),
            seen_version: Some(seen),
            ..nomd_core::topics::NewTopic::default()
        },
        &nomd_core::topics::NoJudge,
    )
    .unwrap();
    let skip = "Uploads skip the queue when it is full";
    let mut new = NewItem::new(Kind::Note, skip);
    new.priority = 1;
    new.tags = vec!["uploads".into()];
    let n = s.create_item(new).unwrap();
    let c = check(&s, n, &to_decision(), None).unwrap();
    let diverges = reading(Stance::Diverges, OBJECTIVE, skip, None);
    let (changed, asked) = retype(
        &mut s,
        n,
        to_decision(),
        Some(&c),
        Some(&diverges),
        Via::Cli,
    )
    .unwrap();
    let (task, by) = asked.expect("asked");
    assert!(changed && by == Asker::Agent(None));
    assert_eq!(s.get_item(n).unwrap().kind, Kind::Decision);
    let shown = s.show(task).unwrap();
    assert_eq!(shown.item.status, Status::AwaitingOwner);
    assert_eq!(shown.item.priority, 1);
    assert_eq!(shown.tags, ["uploads"]);
    assert!(
        shown
            .item
            .title
            .starts_with(&format!("Decision #{n} diverges")),
        "{}",
        shown.item.title
    );
    assert!(
        s.show(n).unwrap().links.iter().any(|l| l.other_id == task),
        "the task is linked to the decision"
    );

    let retried = "Uploads are retried three times";
    let n = note(&mut s, retried);
    let c = check(&s, n, &to_decision(), None).unwrap();
    let agrees = reading(Stance::Agrees, OBJECTIVE, retried, None);
    let (changed, asked) =
        retype(&mut s, n, to_decision(), Some(&c), Some(&agrees), Via::Mcp).unwrap();
    assert!(changed && asked.is_none());
}

/// Review of abed461, finding 3: with no judge, another write rewrites the
/// note after the agent read it and before the update reads it. A reading of
/// the text before, or of no text named, is refused, nothing changed, with
/// the text as it is now and its version: what the agent read is not what
/// the decision would be. A reading of the text as it is is taken.
#[test]
fn a_reading_of_another_text_of_the_item_is_refused() {
    let mut s = project();
    let queue = "Uploads wait in a queue";
    let n = note(&mut s, queue);
    let read_then = reading(Stance::Agrees, OBJECTIVE, queue, None);
    let unnamed = AgentReading {
        item: None,
        ..read_then.clone()
    };
    let rewritten = "And are dropped when the queue is full.";
    another_write(
        &mut s,
        n,
        ItemPatch {
            body: Some(Some(rewritten.into())),
            ..ItemPatch::default()
        },
    );
    let then = item_version(queue, None);
    let now = item_version(queue, Some(rewritten));
    let c = check(&s, n, &to_decision(), None).unwrap();
    for (own, via, why, again) in [
        (
            &read_then,
            Via::Mcp,
            format!(
                "your reading is of version {then} of the item's title and body, and as the \
                 update leaves them they are version {now} now: another write changed them \
                 since you read them"
            ),
            format!("item_version: \"{now}\""),
        ),
        (
            &unnamed,
            Via::Cli,
            "your reading does not name the version of the item's title and body you read"
                .to_owned(),
            format!("--item-version {now}"),
        ),
    ] {
        let err = refused(&mut s, n, to_decision(), Some(&c), Some(own), via);
        assert!(
            err.starts_with(&format!("not changed: {why}"))
                && err.contains(&again)
                && err.ends_with(&format!(
                    "The item as the update leaves it, version {now}:\n{queue}\n\n{rewritten}"
                )),
            "{err}"
        );
    }
    // Spaces and capitals pass.
    let read_now = AgentReading {
        item: Some(format!(" {} ", now.to_uppercase())),
        ..reading(Stance::Diverges, OBJECTIVE, queue, None)
    };
    let (changed, asked) = retype(
        &mut s,
        n,
        to_decision(),
        Some(&c),
        Some(&read_now),
        Via::Mcp,
    )
    .unwrap();
    assert!(changed && asked.map(|(_, by)| by) == Some(Asker::Agent(None)));
    assert_eq!(s.get_item(n).unwrap().kind, Kind::Decision);
}

/// Jev reads a divergence: asked, by Jev. It does not answer: refused before
/// the write.
#[test]
fn what_jev_reads_as_diverging_goes_to_the_owner() {
    let mut s = project();
    let n = note(&mut s, "Uploads are dropped when the disk is full");
    let err = check(&s, n, &to_decision(), Some(&Failing)).err().unwrap();
    assert!(
        err.starts_with("not changed: the check of the decision did not run (no answer"),
        "{err}"
    );
    let c = check(&s, n, &to_decision(), Some(&jev_says(0.9))).unwrap();
    let (_, asked) = retype(&mut s, n, to_decision(), Some(&c), None, Via::Mcp).unwrap();
    assert_eq!(asked.map(|(_, by)| by), Some(Asker::Jev(0.9)));
}

/// The objective rewritten while Jev read it: refused, nothing changed, with
/// the objective as it is for the agent's reading, and the text it names.
#[test]
fn an_objective_rewritten_while_jev_read_it_is_refused() {
    let mut s = project();
    let night = "Uploads wait for the night";
    let n = note(&mut s, night);
    let c = check(&s, n, &to_decision(), Some(&jev_says(0.1))).unwrap();
    s.set_objective("Ship fast.").unwrap();
    let agrees = reading(Stance::Agrees, OBJECTIVE, night, None);
    let err = refused(&mut s, n, to_decision(), Some(&c), Some(&agrees), Via::Mcp);
    assert!(
        err.starts_with("not changed: the project objective changed while the decision")
            && err.ends_with(&format!(
                "version {}:\nShip fast.\n\nThe item as the update leaves it, version {}:\n\
                 {night}",
                objective_version("Ship fast."),
                item_version(night, None)
            )),
        "{err}"
    );
}

/// Made a decision after the check found it was not to be one (it was a
/// decision, someone made it a note meanwhile): refused.
#[test]
fn an_item_no_longer_a_decision_is_not_made_one_unchecked() {
    let mut s = project();
    let night = "Uploads wait for the night";
    let n = note(&mut s, night);
    let agrees = reading(Stance::Agrees, OBJECTIVE, night, None);
    let err = refused(&mut s, n, to_decision(), None, Some(&agrees), Via::Mcp);
    assert!(err.contains("changed while it was being updated"), "{err}");
}

/// Review of 39a57ad, finding 1: another write changes the text the update
/// keeps while Jev reads it (here the body; the title alike): refused,
/// nothing changed, the agent's reading included. A text the update itself
/// gives is the one checked: what another write put under it does not
/// matter.
#[test]
fn a_text_rewritten_while_jev_read_it_is_refused() {
    let mut s = project();
    let memory = "Uploads are kept in memory";
    let n = note(&mut s, memory);
    let c = check(&s, n, &to_decision(), Some(&jev_says(0.1))).unwrap();
    another_write(
        &mut s,
        n,
        ItemPatch {
            body: Some(Some("And dropped when the process stops.".into())),
            ..ItemPatch::default()
        },
    );
    let agrees = reading(Stance::Agrees, OBJECTIVE, memory, None);
    let err = refused(&mut s, n, to_decision(), Some(&c), Some(&agrees), Via::Mcp);
    assert!(
        err.starts_with(&format!(
            "not changed: another write changed the title or body of item {n} while it was \
             being checked against the project objective as a decision"
        )),
        "{err}"
    );
    let retitled = || ItemPatch {
        title: Some("Uploads are kept on disk".into()),
        body: Some(None),
        ..to_decision()
    };
    let c = check(&s, n, &retitled(), Some(&jev_says(0.1))).unwrap();
    another_write(
        &mut s,
        n,
        ItemPatch {
            title: Some("Uploads are kept in memory, then lost".into()),
            ..ItemPatch::default()
        },
    );
    let (changed, _) = retype(&mut s, n, retitled(), Some(&c), None, Via::Mcp).unwrap();
    assert!(changed);
    let made = s.get_item(n).unwrap();
    assert_eq!(
        (made.kind, made.title.as_str(), made.body),
        (Kind::Decision, "Uploads are kept on disk", None)
    );
}

/// What a refusal says that sends what `who` read as diverging from the
/// objective to the owner first, as `via` makes the calls, and not to an edit
/// (review of 4455366: the edit wrote it unasked). Review of 1c9799a: the
/// decision shown whole (a show of an item already got brings only what
/// changed since, not its links), and a task waiting on the owner spares the
/// question only when it is about that same change, not whenever one is
/// linked. Review of 1d18ed2: whether it is about that same change is read in
/// its question, each task opened whole (the decision's links show only its
/// title and status, and two with one title may ask opposite things); and the
/// refusal is compared whole, so that another wording offering the edit, or
/// the guidance lost, does not pass. Review of a8bebc8: the task's body is
/// read too, the project's own question (whether the decision as recorded
/// holds) is said not to ask about a change after, and one not confirmed to
/// ask about it does not spare it.
fn owner_first_text(n: i64, who: &str, via: Via) -> String {
    let (edit, show, task_show, create, link, wait) = match via {
        Via::Mcp => (
            "an update without kind".to_owned(),
            format!("show {{\"id\": {n}, \"full\": true}}"),
            "show {\"id\": <that task>, \"full\": true}",
            "create_item with kind task",
            format!("link {{\"src\": {n}, \"kind\": \"related\", \"dst\": <that task>}}"),
            "set_status awaiting_owner, the question in reason and the alternatives in \
             choices",
        ),
        Via::Cli => (
            "nomd update without --kind".to_owned(),
            format!("nomd show {n} --full"),
            "nomd show <that task> --full",
            "nomd add --kind task",
            format!("nomd link {n} related <that task>"),
            "nomd status <that task> awaiting_owner --reason <the question> --choice \
             <each alternative>",
        ),
    };
    format!(
        "{who} read what the update makes of it as diverging from the objective: that is \
         the owner's to settle, and an edit of the decision ({edit}) is neither checked \
         against the objective nor put to them, so do not change it with one. Look at the \
         decision as it is now, whole, with its links ({show}). If it diverges, or would \
         with your change, put it to them before you change it, unless a task linked to \
         it already waits on them about this same change. What such a task asks is in its \
         question, not in the title and status the decision's links show: two tasks with \
         one title may ask opposite things. Open each task linked to it that waits on \
         them whole ({task_show}) and read its question (asks the owner), its alternatives \
         and its body before you decide: such a task asks about your change only if they \
         say that change, what you meant to write. The question the project puts when a \
         decision is recorded or made one (Decision #{n} ...: does it hold, or does the \
         objective change?) asks whether the decision as it was then holds, not about a \
         change of it made after; nor does one about another change, or one not waiting \
         on them, ask about yours. Unless you can confirm that one asks about your change, \
         put yours to them: a task ({create}) that says what diverges and the change you \
         meant, linked to the decision ({link}) and moved to awaiting_owner ({wait}), with \
         the alternatives: keep the decision as it is, change it so, or change the \
         objective. Change the decision as they answer."
    )
}

/// Review of abed461, finding 1: another write makes the note a decision
/// while Jev reads it as becoming one, and the update gives it a body Jev
/// reads as diverging: refused, nothing of the update written (the body
/// included), no question; the decision as the other write left it. Review of
/// 4455366: read as diverging, by Jev or the agent, the refusal sends it to
/// the owner first, not to an edit; read otherwise, it says to look at the
/// decision.
#[test]
fn a_decision_another_write_made_while_jev_read_stays_as_it_is() {
    let mut s = project();
    let week = "Uploads are kept a week";
    let n = note(&mut s, week);
    let c = check(&s, n, &with_body(), Some(&jev_says(0.9))).unwrap();
    let c_low = check(&s, n, &with_body(), Some(&jev_says(0.1))).unwrap();
    another_write(&mut s, n, to_decision());
    let diverges = reading(Stance::Diverges, OBJECTIVE, week, Some(DELETED));
    let agrees = reading(Stance::Agrees, OBJECTIVE, week, Some(DELETED));
    for (c, own, who, via) in [
        (&c, None, Some("Jev (0.90)"), Via::Mcp),
        (&c, Some(&agrees), Some("Jev (0.90)"), Via::Cli),
        (&c, Some(&diverges), Some("You and Jev (0.90)"), Via::Cli),
        (&c_low, Some(&diverges), Some("You"), Via::Mcp),
        (&c_low, Some(&diverges), Some("You"), Via::Cli),
        (&c_low, None, None, Via::Mcp),
        (&c_low, Some(&agrees), None, Via::Cli),
    ] {
        let err = refused(&mut s, n, with_body(), Some(c), own, via);
        let head = format!(
            "not changed: another write made item {n} a decision while this update was \
             checking it against the project objective as one (#668), and what the update \
             gives would be written over that decision with no word of the check."
        );
        // With no reading of its own, the agent is told an edit is not
        // checked, and where a change it reads as diverging goes.
        let look = "Look at the decision as it is now before you change it.";
        let then = match who {
            Some(who) => owner_first_text(n, who, via),
            None if own.is_some() => look.to_owned(),
            None => format!("{look} {EDIT_UNCHECKED}"),
        };
        assert_eq!(err, format!("{head} {then}"));
    }
}

/// Review of fc18780, finding 1: another write makes the note a decision
/// before the update reads it (no check: a decision already), and the update,
/// with a body and the agent's reading of it as diverging, says it makes it
/// one: refused, with or without the reading, nothing written and no question
/// (it went through as an edit, the body over the decision and the reading
/// taken by nothing). Without the kind, an edit, not checked (#673). Review of
/// 4455366: so the refusal does not send there what the agent read as
/// diverging, but to the owner first; read as agreeing, or with no reading, it
/// does.
#[test]
fn a_decision_made_before_the_update_read_it_stays_as_it_is() {
    let mut s = project();
    let month = "Uploads are kept a month";
    let n = note(&mut s, month);
    another_write(&mut s, n, to_decision());
    assert!(retype_of(&s, n, &with_body()).unwrap().is_none());
    let diverges = reading(Stance::Diverges, OBJECTIVE, month, Some(DELETED));
    let agrees = reading(Stance::Agrees, OBJECTIVE, month, Some(DELETED));
    for (via, own, without) in [
        (Via::Mcp, Some(&diverges), None),
        (Via::Cli, Some(&diverges), None),
        (
            Via::Mcp,
            Some(&agrees),
            Some("update it without kind, objective, objective_version and item_version."),
        ),
        (
            Via::Cli,
            Some(&agrees),
            Some(
                "update it without --kind, --objective, --objective-version and \
                 --item-version.",
            ),
        ),
        (Via::Mcp, None, Some("update it without kind.")),
        (Via::Cli, None, Some("update it without --kind.")),
    ] {
        let err = refused(&mut s, n, with_body(), None, own, via);
        assert!(
            err.starts_with(&format!(
                "not changed: item {n} is a decision already, and the update says it makes \
                 it one (#668)"
            )),
            "{err}"
        );
        // With no reading, the agent is told an edit is not checked,
        // and where a change it reads as diverging goes.
        match without {
            Some(without) if own.is_some() => assert!(
                err.ends_with(without) && err.contains("here it would count for nothing"),
                "{err}"
            ),
            Some(without) => assert!(
                err.ends_with(&format!("{without} {EDIT_UNCHECKED}"))
                    && !err.contains("here it would count for nothing"),
                "{err}"
            ),
            None => assert_eq!(
                err,
                format!(
                    "not changed: item {n} is a decision already, and the update says it \
                     makes it one (#668): another write may have made it one since you read \
                     it, and what the update gives would be written over that decision with \
                     no check against the project objective. {}",
                    owner_first_text(n, "You", via)
                )
            ),
        }
    }
    let edit = ItemPatch {
        kind: None,
        ..with_body()
    };
    assert!(retype_of(&s, n, &edit).unwrap().is_none());
    let (changed, asked) = retype(&mut s, n, edit, None, None, Via::Mcp).unwrap();
    assert!(changed && asked.is_none());
}

/// Review of 39a57ad, finding 2: a discarded note made a decision would not
/// hold, and reopened would hold unchecked: refused (no judge asked: one that
/// fails refuses nothing here), and checked once reopened; reopened while the
/// update ran, refused (it was not asked about).
#[test]
fn a_discarded_item_is_made_a_decision_only_once_reopened() {
    let mut s = project();
    let mirrored = "Uploads are mirrored to a second disk";
    let n = note(&mut s, mirrored);
    s.set_status(n, Status::Discarded, None).unwrap();
    let c = check(&s, n, &to_decision(), Some(&Failing)).unwrap();
    assert!(c.retype.discarded && c.given.is_none());
    let agrees = reading(Stance::Agrees, OBJECTIVE, mirrored, None);
    let err = refused(&mut s, n, to_decision(), Some(&c), Some(&agrees), Via::Mcp);
    assert!(
        err.starts_with(&format!("not changed: item {n} is discarded (#668)"))
            && err.ends_with("Reopen it first, and then make it a decision: it is checked then"),
        "{err}"
    );
    s.set_status(n, Status::Open, None).unwrap();
    let err = refused(&mut s, n, to_decision(), Some(&c), None, Via::Mcp);
    assert!(
        err.contains(&format!("item {n} was reopened while it was being updated")),
        "{err}"
    );
    let c = check(&s, n, &to_decision(), None).unwrap();
    let diverges = reading(Stance::Diverges, OBJECTIVE, mirrored, None);
    let (_, asked) = retype(
        &mut s,
        n,
        to_decision(),
        Some(&c),
        Some(&diverges),
        Via::Mcp,
    )
    .unwrap();
    assert_eq!(asked.map(|(_, by)| by), Some(Asker::Agent(None)));
    assert_eq!(s.get_item(n).unwrap().kind, Kind::Decision);
}

/// Review of fc18780, finding 2: a discarded note is not made a decision with
/// no objective either, with the agent's reading or without (made one, the
/// objective set again and the decision reopened, it held with no check);
/// nothing changed, and reopened it is a note still, which a conversion
/// checks.
#[test]
fn with_no_objective_a_discarded_item_is_not_made_a_decision_either() {
    let mut s = Store::open_in_memory(nomd_core::Actor::default()).unwrap();
    let compressed = "Uploads are compressed";
    let n = note(&mut s, compressed);
    s.set_status(n, Status::Discarded, None).unwrap();
    let agrees = reading(Stance::Agrees, OBJECTIVE, compressed, None);
    let c = check(&s, n, &to_decision(), None).unwrap();
    for own in [Some(&agrees), None] {
        let err = refused(&mut s, n, to_decision(), Some(&c), own, Via::Mcp);
        assert!(
            err.starts_with(&format!("not changed: item {n} is discarded (#668)")),
            "{err}"
        );
    }
    s.set_objective(OBJECTIVE).unwrap();
    s.set_status(n, Status::Open, None).unwrap();
    assert_eq!(s.get_item(n).unwrap().kind, Kind::Note);
    let c = check(&s, n, &to_decision(), None).unwrap();
    let err = refused(&mut s, n, to_decision(), Some(&c), None, Via::Mcp);
    assert!(err.starts_with("not changed: no judge runs here"), "{err}");
}

/// Review of abed461, finding 2: the agent's reading of the objective it read
/// before the owner cleared it is refused, nothing changed; without the
/// reading, made a decision (an open note).
#[test]
fn a_reading_of_an_objective_cleared_since_is_refused() {
    let mut s = project();
    let compressed = "Uploads are compressed";
    let n = note(&mut s, compressed);
    let agrees = reading(Stance::Agrees, OBJECTIVE, compressed, None);
    s.set_objective("").unwrap();
    let c = check(&s, n, &to_decision(), None).unwrap();
    let version = objective_version(OBJECTIVE);
    for (via, without) in [
        (
            Via::Mcp,
            "make it a decision again without objective, objective_version and item_version.",
        ),
        (
            Via::Cli,
            "make it a decision again without --objective, --objective-version and \
             --item-version.",
        ),
    ] {
        let err = refused(&mut s, n, to_decision(), Some(&c), Some(&agrees), via);
        assert!(
            err.starts_with(&format!(
                "not changed: you gave your reading of the decision against the project \
                 objective (version {version}), and the project has no objective now"
            )) && err.ends_with(without),
            "{err}"
        );
    }
    let (changed, asked) = retype(&mut s, n, to_decision(), Some(&c), None, Via::Mcp).unwrap();
    assert!(changed && asked.is_none());
    assert_eq!(s.get_item(n).unwrap().kind, Kind::Decision);
}
