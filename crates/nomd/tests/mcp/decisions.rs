//! A decision against what the project already holds: the decisions, notes and
//! rules it contradicts (#494, #515), and the project's objective (#668), read
//! by a judge or by the agent.

use super::*;

/// #494: a new decision that contradicts one already recorded, or a rule,
/// is created, and the answer names the pair with what to do; a task is
/// asked nothing of the kind.
#[test]
fn create_item_points_out_what_a_decision_contradicts() {
    let (_dir, db) = common::new_db();
    {
        let mut s = common::open(&db);
        let mut n = nomd_core::NewItem::new(
            nomd_core::Kind::Decision,
            "Uploads retry 503 errors three times",
        );
        n.body = Some("A 503 from the storage is retried three times, one second apart.".into());
        s.create_item(n).unwrap();
        s.create_rule(
            "project",
            "Every upload that gets 503 errors is retried",
            true,
        )
        .unwrap();
    }
    let (url, got) = serve_always(
        r##"{"answers": {"same": {"type": "choice", "choice": "none",
            "probabilities": {"#1": 0.1, "none": 0.9}},
            "related_1": {"noul": 0.99},
            "conflict_1": {"noul": 0.97},
            "conflict_r1": {"noul": 0.93}}}"##,
    );
    let mut c = Client::spawn_judged(&db, None, &url);
    let out = c.ok(
        "create_item",
        json!({
            "kind": "decision",
            "title": "Uploads never retry 503 errors",
            "body": "A 503 from the storage fails the upload at once: retries hid the outage."
        }),
    );
    assert!(out.starts_with("created #2\n"), "{out}");
    assert!(
        out.contains(
            "note: Jev reads decision #2 as diverging from or contradicting #1 (0.97) decision: \
             Uploads retry 503 errors three times."
        ),
        "{out}"
    );
    assert!(
        out.contains(r#"link {"src": 2, "kind": "supersedes", "dst": 1}"#),
        "{out}"
    );
    assert!(
        out.contains("contradicting rule R1 (0.93): Every upload that gets 503 errors"),
        "{out}"
    );
    // Named as contradicted, #1 is not suggested again as related.
    assert!(!out.contains("may bear on #1"), "{out}");
    // A task on the same subject: no question on what it contradicts.
    let out = c.ok(
        "create_item",
        json!({"title": "Measure the 503 errors of the uploads", "body": "Retry rate per day."}),
    );
    assert!(!out.contains("contradicting"), "{out}");
    c.close();
    let got = got.lock().unwrap();
    let asked: Vec<Value> = got
        .iter()
        .map(|r| serde_json::from_str::<Value>(r).unwrap())
        .filter(|r| r["state"].get("new_item").is_some())
        .collect();
    assert_eq!(asked.len(), 2, "{got:?}");
    assert!(asked[0]["questions"].get("conflict_1").is_some(), "{got:?}");
    assert_eq!(
        asked[0]["state"]["rules"]["R1"],
        "Every upload that gets 503 errors is retried"
    );
    assert!(
        asked[1]["questions"]
            .as_object()
            .unwrap()
            .keys()
            .all(|k| !k.starts_with("conflict_")),
        "{got:?}"
    );
}

/// #515: what an edited decision, a new note and a new rule contradict is
/// asked and told as a new decision's is; an update that leaves a
/// decision's text as it was, or changes another kind, asks nothing, and a
/// rule with a secret does not leave the machine.
#[test]
fn an_edited_decision_a_note_and_a_rule_are_asked_what_they_contradict() {
    let (_dir, db) = common::new_db();
    {
        let mut s = common::open(&db);
        for (kind, title) in [
            (
                nomd_core::Kind::Decision,
                "Uploads retry 503 errors three times",
            ),
            (
                nomd_core::Kind::Decision,
                "Uploads log 503 errors to the console",
            ),
            (nomd_core::Kind::Task, "Measure the 503 errors of uploads"),
        ] {
            s.create_item(nomd_core::NewItem::new(kind, title)).unwrap();
        }
        s.create_rule("project", "Uploads that get 503 errors are retried", true)
            .unwrap();
    }
    let (url, got) = serve_always(
        r##"{"answers": {"same": {"type": "choice", "choice": "none", "probabilities": {"none": 1.0}},
            "related_1": {"noul": 0.1}, "related_2": {"noul": 0.1}, "related_3": {"noul": 0.1},
            "conflict_1": {"noul": 0.97}, "conflict_2": {"noul": 0.2},
            "conflict_r1": {"noul": 0.93}}}"##,
    );
    let mut c = Client::spawn_judged(&db, None, &url);
    let asked = || std::mem::take(&mut *got.lock().unwrap());

    // The decision edited, itself left out, and nothing else asked.
    let out = c.ok(
        "update_item",
        json!({"id": 2, "body": "Uploads that get 503 errors are never retried."}),
    );
    assert!(
        out.starts_with(
            "updated #2\nnote: Jev reads decision #2 as diverging from or contradicting #1 (0.97) \
             decision: Uploads retry 503 errors three times."
        ),
        "{out}"
    );
    assert!(out.contains("contradicting rule R1 (0.93)"), "{out}");
    let reqs = asked();
    assert_eq!(reqs.len(), 1, "{reqs:?}");
    let req: Value = serde_json::from_str(&reqs[0]).unwrap();
    let mut keys: Vec<&String> = req["questions"].as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["conflict_1", "conflict_r1"]);
    assert_eq!(
        req["state"]["new_item"]["body"],
        "Uploads that get 503 errors are never retried."
    );

    // The same text, another field, another kind: nothing asked.
    c.ok(
        "update_item",
        json!({"id": 2, "body": "Uploads that get 503 errors are never retried.\n", "priority": 1}),
    );
    c.ok("update_item", json!({"id": 2, "priority": 3}));
    c.ok(
        "update_item",
        json!({"id": 3, "body": "Uploads that get 503 errors are never retried."}),
    );
    assert!(asked().is_empty());

    // A note, in the request of its creation.
    let out = c.ok(
        "create_item",
        json!({"kind": "note", "title": "Uploads that got 503 errors were not retried"}),
    );
    assert!(
        out.contains("note: Jev reads note #4 as diverging from or contradicting #1 (0.97)"),
        "{out}"
    );
    assert!(out.contains("if #1 no longer holds, correct it"), "{out}");
    assert!(
        asked()
            .iter()
            .any(|r| r.contains("Does the new note diverge from or contradict #1?"))
    );

    // A rule: against decisions and rules.
    let err = c.refused(
        "create_rule",
        json!({"text": "Uploads with 503 errors: password=hunter22"}),
    );
    assert!(!err.contains("hunter22"), "{err}");
    assert!(asked().is_empty());
    // What the write refuses is refused before the text goes out (#809).
    let long = "Uploads never retry 503 errors. ".repeat(80);
    let err = c.refused(
        "create_rule",
        json!({"text": long, "when_command": ["git push*"]}),
    );
    assert!(err.contains("before a command"), "{err}");
    for (field, value, why) in [
        ("priority", json!(9), "out of range"),
        ("add_tags", json!(["nope"]), "'nope' is not a topic"),
        ("parent_id", json!(99), "99"),
    ] {
        let mut args = json!({"id": 2, "body": "Uploads hide 503 errors."});
        args[field] = value;
        let err = c.refused("update_item", args);
        assert!(err.contains(why), "{err}");
    }
    assert!(asked().is_empty());
    let out = c.ok(
        "create_rule",
        json!({"text": "Uploads never retry 503 errors"}),
    );
    assert!(
        out.starts_with(
            "created rule R2\nnote: Jev reads rule R2 as diverging from or contradicting #1 (0.97)"
        ),
        "{out}"
    );
    assert!(
        out.contains("if R2 replaces R1, deactivate R1 (set_rule_active)"),
        "{out}"
    );
    let reqs = asked();
    assert_eq!(reqs.len(), 1, "{reqs:?}");
    let req: Value = serde_json::from_str(&reqs[0]).unwrap();
    assert_eq!(req["state"]["new_rule"], "Uploads never retry 503 errors");
    assert!(
        req["questions"].get("conflict_4").is_none(),
        "a note: {req}"
    );
    c.close();
}

/// #668: the objective is set with set_objective and comes below the
/// brief in todo; a decision Jev reads as diverging from it is created
/// with a question to the owner (a task awaiting_owner, linked to it), and
/// a task is not asked about it.
#[test]
fn a_decision_that_diverges_from_the_objective_goes_to_the_owner() {
    let (_dir, db) = common::new_db();
    let (url, got) = serve_always(r#"{"answers": {"objective": {"noul": 0.91}}}"#);
    let mut c = Client::spawn_judged(&db, None, &url);
    let objective = "A local memory for coding agents, for any harness.";
    assert_eq!(
        c.ok("set_objective", json!({"text": objective})),
        "objective updated"
    );
    assert_eq!(
        c.ok("set_objective", json!({"text": objective})),
        "objective unchanged"
    );
    let todo = c.ok("todo", json!({}));
    assert!(
        todo.starts_with(&format!(
            "project:\n{}\n{objective}\n",
            nomd_core::objective_heading(objective)
        )),
        "{todo}"
    );
    let out = c.ok(
        "create_item",
        json!({
            "kind": "decision",
            "title": "Only Claude Code is supported",
            "body": "The harness layer goes: Codex and OpenCode are refused."
        }),
    );
    assert!(out.starts_with("created #1\n"), "{out}");
    assert!(
        out.contains(
            "note: Jev reads decision #1 as diverging from the project objective (0.91): the \
             owner settles it. Task #2 waits on them (awaiting_owner)"
        ),
        "{out}"
    );
    let shown = c.ok("show", json!({"id": 2}));
    assert!(
        shown.contains("Decision #1 diverges from the project objective")
            && shown.contains("awaiting_owner")
            && shown.contains("Change the objective"),
        "{shown}"
    );
    // A task on the same subject is not asked about the objective.
    let out = c.ok(
        "create_item",
        json!({"title": "Measure the Codex sessions", "body": "How many a week."}),
    );
    assert_eq!(out.lines().next(), Some("created #3"), "{out}");
    assert!(!out.contains("objective"), "{out}");
    c.close();

    let s = common::open(&db);
    let task = s.show(2).unwrap();
    assert_eq!(task.item.status, nomd_core::Status::AwaitingOwner);
    assert!(
        task.links.iter().any(|l| l.outgoing && l.other_id == 1),
        "{:?}",
        task.links
    );
    assert_eq!(s.show(1).unwrap().item.status, nomd_core::Status::Open);
    let got = got.lock().unwrap();
    let asked: Vec<Value> = got
        .iter()
        .map(|r| serde_json::from_str::<Value>(r).unwrap())
        .filter(|r| r["state"].get("new_item").is_some())
        .collect();
    // The task, with nothing close to it in words, asked nothing: the
    // objective alone is asked about for a decision only.
    assert_eq!(asked.len(), 1, "{got:?}");
    assert_eq!(asked[0]["state"]["new_item"]["kind"], "decision");
    assert_eq!(asked[0]["state"]["objective"], objective);
    assert!(asked[0]["questions"].get("objective").is_some(), "{got:?}");
}

/// #668: while the project has an objective, a decision whose check did
/// not run is not created; a task still is.
#[test]
fn a_decision_unchecked_against_the_objective_is_not_created() {
    let (_dir, db) = project();
    // An answer without the objective's reading.
    let (url, _) = serve_always(r#"{"answers": {}}"#);
    let mut c = Client::spawn_judged(&db, None, &url);
    let refused = c.refused(
        "create_item",
        json!({"kind": "decision", "title": "Uploads are never retried"}),
    );
    assert!(
        refused.contains(
            "not created: the check of the decision did not run (Jev's answer has no \
             'objective'), and the project has an objective"
        ),
        "{refused}"
    );
    assert_eq!(c.ok("list_items", json!({})).trim(), "(nothing)");
    let out = c.ok("create_item", json!({"title": "Retry the upload"}));
    assert!(out.starts_with("created #1\n"), "{out}");
    c.close();
}

/// #668 (the owner's answer of 20/12/2026): with no judge, a decision
/// while the project has an objective takes the agent's own reading in
/// `objective`: refused without it, with the objective to read it
/// against; `diverges` creates it with a question to the owner. The
/// reading names the version of the objective it is of
/// (`objective_version`, which todo shows): one of a version the owner
/// rewrote since is refused (review of fab0c21).
#[test]
fn a_decision_no_judge_checked_takes_the_agents_reading() {
    let (_dir, db) = project();
    let version = nomd_core::objective_version(OBJECTIVE);
    let mut c = Client::spawn(&db);
    let todo = c.ok("todo", json!({}));
    assert!(
        todo.contains(&format!("Objective, version {version} (")),
        "{todo}"
    );
    let refused = c.refused(
        "create_item",
        json!({"kind": "decision", "title": "Uploads are never retried"}),
    );
    let again =
        format!("with objective: \"agrees\" or \"diverges\", and objective_version: \"{version}\"");
    assert!(
        refused.contains("not created: no judge runs here")
            && refused.contains(&again)
            && refused.contains(&format!(
                "The objective, version {version}:\nNever lose an upload."
            )),
        "{refused}"
    );
    let wrong = c.refused(
        "create_item",
        json!({"kind": "decision", "title": "Uploads are never retried", "objective": "maybe"}),
    );
    assert!(wrong.contains("agrees or diverges"), "{wrong}");
    // A reading that names no version of the objective: refused.
    let unnamed = c.refused(
        "create_item",
        json!({
            "kind": "decision",
            "title": "Uploads are never retried",
            "objective": "agrees"
        }),
    );
    assert!(
        unnamed.contains("does not name the version of the objective you read")
            && unnamed.contains(&again),
        "{unnamed}"
    );
    assert_eq!(c.ok("list_items", json!({})).trim(), "(nothing)");
    let out = c.ok(
        "create_item",
        json!({
            "kind": "decision",
            "title": "Uploads are never retried",
            "objective": "diverges",
            "objective_version": version
        }),
    );
    assert!(
        out.starts_with(
            "created #1\nnote: you read decision #1 as diverging from the project objective: the \
             owner settles it. Task #2 waits on them (awaiting_owner)"
        ) && out.contains("(set_status with choice)"),
        "{out}"
    );
    let out = c.ok(
        "create_item",
        json!({
            "kind": "decision",
            "title": "Failed uploads are kept",
            "objective": "agrees",
            "objective_version": version
        }),
    );
    assert_eq!(out, "created #3");
    // The owner rewrites the objective after the agent read it: its
    // agreement, of the version before, is not taken (the decision could
    // diverge from the new one), and the refusal brings the new one.
    let rewritten = "Ship fast, whatever is lost.";
    common::open(&db).set_objective(rewritten).unwrap();
    let now = nomd_core::objective_version(rewritten);
    let stale = c.refused(
        "create_item",
        json!({
            "kind": "decision",
            "title": "Uploads are retried forever",
            "objective": "agrees",
            "objective_version": version
        }),
    );
    assert!(
        stale.contains(&format!(
            "is of its version {version}, and the objective is version {now} now: it changed \
             since you read it"
        )) && stale.ends_with(&format!("The objective, version {now}:\n{rewritten}")),
        "{stale}"
    );
    let out = c.ok(
        "create_item",
        json!({
            "kind": "decision",
            "title": "Uploads are retried forever",
            "objective": "diverges",
            "objective_version": now
        }),
    );
    assert!(
        out.starts_with("created #4\nnote: you read decision #4"),
        "{out}"
    );
    c.close();
    let s = common::open(&db);
    let task = s.show(2).unwrap();
    assert_eq!(task.item.status, nomd_core::Status::AwaitingOwner);
    assert!(task.links.iter().any(|l| l.outgoing && l.other_id == 1));
    assert!(
        s.show(5)
            .unwrap()
            .item
            .body
            .unwrap_or_default()
            .contains(&format!("Objective:\n{rewritten}"))
    );
}

/// #668: a decision read against an objective that changed before its
/// write is not created: the reading is of another objective.
#[test]
fn a_decision_read_against_an_objective_changed_since_is_not_created() {
    let (_dir, db) = project();
    let held = HeldJev::answering(r#"{"answers": {"objective": {"noul": 0.1}}}"#);
    let mut c = Client::spawn_judged(&db, None, &held.url);
    // The agent read the objective as it was, and so did Jev.
    let was = nomd_core::objective_version(OBJECTIVE);
    c.send_call(
        900,
        "create_item",
        json!({
            "kind": "decision",
            "title": "Uploads are dropped after one failure",
            "objective": "agrees",
            "objective_version": was
        }),
    );
    held.asked();
    // The owner rewrites the objective while Jev reads the decision.
    let rewritten = "Ship fast, whatever is lost.";
    common::open(&db).set_objective(rewritten).unwrap();
    held.let_go();
    let (err, text) = c.answer(900);
    assert!(err, "{text}");
    // Review of aff91a9: the refusal brings the objective as it is now,
    // read in the write, not the one Jev and the agent read.
    let now = nomd_core::objective_version(rewritten);
    assert!(
        text.contains("the project objective changed")
            && text.contains(&format!("objective_version: \"{now}\""))
            && text.ends_with(&format!("The objective, version {now}:\n{rewritten}"))
            && !text.contains(&format!("objective_version: \"{was}\"")),
        "{text}"
    );
    assert_eq!(c.ok("list_items", json!({})).trim(), "(nothing)");
    c.close();
}

/// Review of aff91a9 (#668): update_item that makes an item a decision is
/// checked against the objective as create_item checks a new one: with no
/// judge, refused without the agent's reading (nothing changed), and with
/// a question to the owner when it reads a divergence.
#[test]
fn an_item_made_a_decision_takes_the_agents_reading() {
    let (_dir, db) = project();
    let version = nomd_core::objective_version(OBJECTIVE);
    let mut c = Client::spawn(&db);
    let out = c.ok(
        "create_item",
        json!({"kind": "note", "title": "Uploads are dropped when the disk is full"}),
    );
    assert!(out.starts_with("created #1"), "{out}");
    let refused = c.refused("update_item", json!({"id": 1, "kind": "decision"}));
    // The reading names the version of the item's text too (review of
    // abed461), which the refusal shows with the text.
    let item = nomd_core::item_version("Uploads are dropped when the disk is full", None);
    assert!(
        refused.starts_with("not changed: no judge runs here")
            && refused.contains(&format!(
                "make it a decision again with objective: \"agrees\" or \"diverges\", \
                 objective_version: \"{version}\" and item_version: \"{item}\""
            ))
            && refused.ends_with(&format!(
                "The objective, version {version}:\n{OBJECTIVE}\n\nThe item as the update \
                 leaves it, version {item}:\nUploads are dropped when the disk is full"
            )),
        "{refused}"
    );
    let out = c.ok("update_item", made_a_decision("diverges", &item));
    assert!(
        out.starts_with(
            "updated #1\nnote: you read decision #1 as diverging from the project objective: the \
             owner settles it. Task #2 waits on them (awaiting_owner)"
        ) && out.contains("(set_status with choice)"),
        "{out}"
    );
    // Another field, or the reading on a patch that makes no decision:
    // nothing is checked.
    let out = c.ok(
        "update_item",
        json!({"id": 1, "priority": 1, "objective": "agrees"}),
    );
    assert_eq!(out, "updated #1");
    c.close();
    let s = common::open(&db);
    assert_eq!(s.get_item(1).unwrap().kind, nomd_core::Kind::Decision);
    let task = s.show(2).unwrap();
    assert_eq!(task.item.status, nomd_core::Status::AwaitingOwner);
    assert!(task.links.iter().any(|l| l.outgoing && l.other_id == 1));
}

/// Review of aff91a9: an item made a decision while the objective changes
/// as Jev reads it is not changed: the reading is of another objective.
#[test]
fn an_item_made_a_decision_against_an_objective_changed_since_is_not_changed() {
    let (_dir, db) = project_with_note("Uploads are dropped after one failure");
    let held = HeldJev::answering(r#"{"answers": {"objective": {"noul": 0.1}}}"#);
    let mut c = Client::spawn_judged(&db, None, &held.url);
    c.send_call(901, "update_item", json!({"id": 1, "kind": "decision"}));
    let asked = held.asked();
    assert!(
        asked.contains("Uploads are dropped after one failure"),
        "{asked}"
    );
    common::open(&db)
        .set_objective("Ship fast, whatever is lost.")
        .unwrap();
    held.let_go();
    let (err, text) = c.answer(901);
    assert!(err, "{text}");
    assert!(
        text.starts_with("not changed: the project objective changed"),
        "{text}"
    );
    c.close();
    let s = common::open(&db);
    assert_eq!(s.get_item(1).unwrap().kind, nomd_core::Kind::Note);
}

/// Review of 39a57ad (#668): another process rewrites the body of an item
/// while Jev reads it as the decision an update_item makes it: not
/// changed (the decision would hold a text Jev did not read), and the next
/// call checks the text as it is.
#[test]
fn an_item_whose_text_changes_while_it_is_checked_is_not_made_a_decision() {
    let (_dir, db) = project_with_note("Uploads are kept in memory");
    let held = HeldJev::answering(r#"{"answers": {"objective": {"noul": 0.1}}}"#);
    let mut c = Client::spawn_judged(&db, None, &held.url);
    c.send_call(902, "update_item", json!({"id": 1, "kind": "decision"}));
    let asked = held.asked();
    assert!(!asked.contains("dropped when the process stops"), "{asked}");
    // Another process adds to the body while Jev reads the item.
    let rewritten = "And dropped when the process stops.";
    assert!(
        common::open(&db)
            .update_item(
                1,
                nomd_core::ItemPatch {
                    body: Some(Some(rewritten.into())),
                    ..Default::default()
                },
            )
            .unwrap()
    );
    held.let_go();
    let (err, text) = c.answer(902);
    assert!(err, "{text}");
    assert!(
        text.starts_with(
            "not changed: another write changed the title or body of item 1 while it was being \
             checked against the project objective as a decision"
        ),
        "{text}"
    );
    // Again: Jev reads the body as it is now, and it is made a decision.
    let out = c.ok("update_item", json!({"id": 1, "kind": "decision"}));
    assert_eq!(out, "updated #1");
    let again = held.asked();
    assert!(again.contains(rewritten), "{again}");
    c.close();
    let s = common::open(&db);
    assert_eq!(s.get_item(1).unwrap().kind, nomd_core::Kind::Decision);
}

/// The objective of [`project`].
const OBJECTIVE: &str = "Never lose an upload.";

/// A project with an objective, [`OBJECTIVE`], and nothing recorded.
fn project() -> (TempDir, PathBuf) {
    let (dir, db) = common::new_db();
    common::open(&db).set_objective(OBJECTIVE).unwrap();
    (dir, db)
}

/// [`project`] with item 1, a note titled `title`.
fn project_with_note(title: &str) -> (TempDir, PathBuf) {
    let (dir, db) = project();
    common::open(&db)
        .create_item(nomd_core::NewItem::new(nomd_core::Kind::Note, title))
        .unwrap();
    (dir, db)
}

/// Item 1 made a decision, with the agent's `reading` of it against
/// [`OBJECTIVE`] ("agrees" or "diverges") and of its text of version
/// `item`.
fn made_a_decision(reading: &str, item: &str) -> Value {
    json!({
        "id": 1,
        "kind": "decision",
        "objective": reading,
        "objective_version": nomd_core::objective_version(OBJECTIVE),
        "item_version": item
    })
}

/// `args` with a new body for the item.
fn with_body(mut args: Value, body: &str) -> Value {
    args["body"] = json!(body);
    args
}

/// What an update_item refusal of item `id` says after its first sentence
/// when `who` read what the update makes of it as diverging from the
/// objective (#668): the change goes to the owner first, with the MCP
/// calls, and the edit is not offered. Review of 4455366, the edit wrote
/// it with no question; review of 1c9799a, the decision shown whole (a
/// show of an item already got brings only what changed since, not its
/// links), and a task waiting on the owner spares the question only when
/// it asks about that same change; review of 1d18ed2, what a linked task
/// asks is read in its question, each one opened whole (the decision's
/// links show only title and status, and two with one title may ask
/// opposite things). The tests compare the refusal whole with it: one
/// that kept these words and added another offering the edit would pass a
/// check of fragments.
fn owner_first_text(id: i64, who: &str) -> String {
    format!(
        "{who} read what the update makes of it as diverging from the objective: that is the \
         owner's to settle, and an edit of the decision (an update without kind) is neither \
         checked against the objective nor put to them, so do not change it with one. Look at \
         the decision as it is now, whole, with its links (show {{\"id\": {id}, \"full\": \
         true}}). If it diverges, or would with your change, put it to them before you change \
         it, unless a task linked to it already waits on them about this same change. What such \
         a task asks is in its question, not in the title and status the decision's links show: \
         two tasks with one title may ask opposite things. Open each task linked to it that \
         waits on them whole (show {{\"id\": <that task>, \"full\": true}}) and read its \
         question (asks the owner), its alternatives and its body before you decide: such a task \
         asks about your change only if they say that change, what you meant to write. The \
         question the project puts when a decision is recorded or made one (Decision #{id} ...: \
         does it hold, or does the objective change?) asks whether the decision as it was then \
         holds, not about a change of it made after; nor does one about another change, or one \
         not waiting on them, ask about yours. Unless you can confirm that one asks about your \
         change, put yours to them: a task (create_item with kind task) that says what diverges \
         and the change you meant, linked to the decision (link {{\"src\": {id}, \"kind\": \
         \"related\", \"dst\": <that task>}}) and moved to awaiting_owner (set_status \
         awaiting_owner, the question in reason and the alternatives in choices), with the \
         alternatives: keep the decision as it is, change it so, or change the objective. Change \
         the decision as they answer."
    )
}

/// The lines a whole show of a task waiting on the owner gives for what it
/// asks (review of a8bebc8, finding 2): the question and each alternative,
/// in order, as `a) label: text`. A test compares this whole block, so
/// that a show that lost the alternatives fails even when the question
/// repeats their words.
fn asks_block(question: &str, choices: &[&str]) -> String {
    let mut out = format!("asks the owner: {question}\n");
    for (n, c) in choices.iter().enumerate() {
        let letter = char::from(b'a' + u8::try_from(n).unwrap());
        out.push_str(&format!("  {letter}) {c}\n"));
    }
    out
}

/// The question the agent puts to the owner on its own change of decision
/// 1, and its alternatives.
const MINE: &str = "Uploads deleted after a week: does decision 1 change so?";

const MY_CHOICES: [&str; 3] = [
    "keep: the decision as it is",
    "change it so: deleted after a week",
    "objective: change the objective",
];

/// Review of abed461 (#668), finding 1: another process makes a note a
/// decision while Jev reads it as the decision an update_item makes it,
/// with a body Jev reads as diverging. The update is refused: its body is
/// not written over that decision with no question to the owner (the
/// transaction saw a decision already and let the patch through
/// unchecked).
///
/// Review of 1c9799a, finding 3: the refusal was checked only for how it
/// begins, so it would pass with the guidance to the owner lost or the
/// edit offered again. It sends what Jev read as diverging to the owner
/// first, and does not offer the edit.
///
/// Review of 1d18ed2, finding 2: the check of fragments would pass a
/// refusal that added another wording offering the edit: compared whole.
#[test]
fn an_item_another_write_makes_a_decision_while_it_is_checked_is_not_overwritten() {
    let (_dir, db) = project_with_note("Uploads are kept a week");
    let held = HeldJev::answering(r#"{"answers": {"objective": {"noul": 0.9}}}"#);
    let mut c = Client::spawn_judged(&db, None, &held.url);
    let diverging = "Then deleted, whatever was asked.";
    c.send_call(
        903,
        "update_item",
        json!({"id": 1, "kind": "decision", "body": diverging}),
    );
    let asked = held.asked();
    assert!(asked.contains(diverging), "{asked}");
    // Another process makes it a decision while Jev reads it.
    assert!(
        common::open(&db)
            .update_item(
                1,
                nomd_core::ItemPatch {
                    kind: Some(nomd_core::Kind::Decision),
                    ..Default::default()
                },
            )
            .unwrap()
    );
    held.let_go();
    let (err, text) = c.answer(903);
    assert!(err, "{text}");
    assert_eq!(
        text,
        format!(
            "not changed: another write made item 1 a decision while this update was checking \
             it against the project objective as one (#668), and what the update gives would \
             be written over that decision with no word of the check. {}",
            owner_first_text(1, "Jev (0.90)")
        )
    );
    c.close();
    let s = common::open(&db);
    let item = s.get_item(1).unwrap();
    assert_eq!((item.kind, item.body), (nomd_core::Kind::Decision, None));
    assert_eq!(s.list_items(&Default::default()).unwrap().len(), 1);
}

/// Review of abed461 (#668), finding 3: with no judge, the agent reads a
/// note against the objective, another process rewrites the note, and the
/// agent makes it a decision with its reading. The reading names the
/// version of the text it read (the refusal showed it), which is no
/// longer the note's: refused, nothing changed, with the text as it is
/// now. A reading of that one makes it a decision.
#[test]
fn a_reading_of_a_note_rewritten_since_does_not_make_it_a_decision() {
    let title = "Uploads wait in a queue";
    let (_dir, db) = project_with_note(title);
    let mut c = Client::spawn(&db);
    // The agent reads it: the refusal brings the text and its version.
    let read = nomd_core::item_version(title, None);
    let refused = c.refused("update_item", json!({"id": 1, "kind": "decision"}));
    assert!(
        refused.ends_with(&format!(
            "The item as the update leaves it, version {read}:\n{title}"
        )),
        "{refused}"
    );
    // Another process rewrites it before the agent's update.
    let rewritten = "And are dropped when the queue is full.";
    assert!(
        common::open(&db)
            .update_item(
                1,
                nomd_core::ItemPatch {
                    body: Some(Some(rewritten.into())),
                    ..Default::default()
                },
            )
            .unwrap()
    );
    let now = nomd_core::item_version(title, Some(rewritten));
    let refused = c.refused("update_item", made_a_decision("agrees", &read));
    assert!(
        refused.starts_with(&format!(
            "not changed: your reading is of version {read} of the item's title and body, and \
             as the update leaves them they are version {now} now: another write changed them \
             since you read them"
        )) && refused.contains(&format!("item_version: \"{now}\""))
            && refused.ends_with(&format!(
                "The item as the update leaves it, version {now}:\n{title}\n\n{rewritten}"
            )),
        "{refused}"
    );
    assert_eq!(
        common::open(&db).get_item(1).unwrap().kind,
        nomd_core::Kind::Note
    );
    // Read again, as it is: it diverges, and goes to the owner.
    let out = c.ok("update_item", made_a_decision("diverges", &now));
    assert!(
        out.starts_with(
            "updated #1\nnote: you read decision #1 as diverging from the project objective"
        ),
        "{out}"
    );
    c.close();
}

/// Review of fc18780 (#668), finding 2: with no objective, a discarded
/// note is not made a decision either, with the agent's reading of an
/// objective cleared since (review of abed461) or without one. Before, it
/// was made a discarded decision with no check, and once the objective was
/// set again the status change that reopened it made it hold with no check
/// nor question. Nothing changed: reopened, it is a note still, which a
/// conversion checks.
#[test]
fn a_discarded_note_is_not_made_a_decision_with_no_objective_either() {
    let title = "Uploads are compressed";
    let (_dir, db) = project_with_note(title);
    {
        let mut s = common::open(&db);
        s.set_status(1, nomd_core::Status::Discarded, None).unwrap();
        // The owner clears the objective after the agent read it.
        s.set_objective("").unwrap();
    }
    let mut c = Client::spawn(&db);
    let read = made_a_decision("agrees", &nomd_core::item_version(title, None));
    for args in [read, json!({"id": 1, "kind": "decision"})] {
        let refused = c.refused("update_item", args);
        assert!(
            refused.starts_with("not changed: item 1 is discarded (#668)")
                && refused
                    .ends_with("Reopen it first, and then make it a decision: it is checked then"),
            "{refused}"
        );
    }
    // The objective set again and the note reopened: a note still, and
    // made a decision it is checked (with no judge, the agent's reading).
    {
        let mut s = common::open(&db);
        s.set_objective(OBJECTIVE).unwrap();
        s.set_status(1, nomd_core::Status::Open, None).unwrap();
        assert_eq!(s.get_item(1).unwrap().kind, nomd_core::Kind::Note);
    }
    let refused = c.refused("update_item", json!({"id": 1, "kind": "decision"}));
    assert!(
        refused.starts_with("not changed: no judge runs here"),
        "{refused}"
    );
    c.close();
    let s = common::open(&db);
    assert_eq!(s.get_item(1).unwrap().kind, nomd_core::Kind::Note);
    assert_eq!(s.list_items(&Default::default()).unwrap().len(), 1);
}

/// Review of fc18780 (#668), finding 1: with no judge, the agent reads a
/// note against the objective, another process makes it a decision before
/// the agent's update reads it, and the agent makes it a decision with a
/// new body and its reading of it as diverging. Refused, nothing changed,
/// no question: before, the update went through as an edit of that
/// decision, the body written over it, the reading's versions not looked
/// at and its divergence not put to the owner.
///
/// Review of 4455366: the refusal told that agent to update without the
/// kind and the reading, an edit, which wrote the diverging body with no
/// question. It no longer does: it says to look at the decision and put
/// the change to the owner first, a task linked to it waiting on them,
/// which the agent can follow. Read as agreeing, the refusal says to edit
/// it, and the edit goes through.
///
/// Review of 1c9799a, findings 1 and 2: the other process also put another
/// change of the decision to the owner (a task linked to it, waiting on
/// them). The refusal told to ask only when no task waiting on the owner
/// was linked, so the agent's change was left with no question of its
/// own; and it said to show the decision, which, already got in this
/// conversation, comes as only what changed since, without the title and
/// status of the task linked. Now a task about another change does not
/// spare the question, and the show is whole: the agent sees the task is
/// about another change and puts its own to the owner, two tasks waiting.
///
/// Review of 1d18ed2, findings 1 and 2: the decision's links show a task
/// by its title and status, and the task the other process linked has the
/// very title the agent's would have, with the opposite question: by the
/// show of the decision alone it would be taken for the question about
/// this change. The refusal says to open each such task whole and read
/// its question; the task's show brings it, the decision's does not, and
/// the agent puts its own change to the owner. The refusal is compared
/// whole.
///
/// Review of a8bebc8, finding 2: the task's show was checked for the
/// question and for words the question has too, so it passed with the
/// alternatives lost: they are in other words now, and the whole block
/// (question and each alternative) is compared.
#[test]
fn a_note_another_write_made_a_decision_before_the_update_is_not_overwritten() {
    let title = "Uploads are kept a week";
    let (_dir, db) = project_with_note(title);
    // A conversation: what it already got comes as what changed since.
    let mut c = Client::spawn_as(&db, "conv-668");
    assert!(c.ok("show", json!({"id": 1})).contains("kind: note"));
    // The agent reads it with the body it gives: the refusal brings the
    // text and its version.
    let diverging = "Then deleted, whatever was asked.";
    let item = nomd_core::item_version(title, Some(diverging));
    let refused = c.refused(
        "update_item",
        json!({"id": 1, "kind": "decision", "body": diverging}),
    );
    assert!(
        refused.starts_with("not changed: no judge runs here")
            && refused.contains(&format!("item_version: \"{item}\"")),
        "{refused}"
    );
    // Another process makes it a decision before the agent's update, and
    // puts another change of it to the owner: a task linked to it, waiting
    // on them, with the title the agent's will have and the opposite
    // question (kept forever, not deleted).
    let same_title = "Decision 1 diverges from the objective";
    let other = "Uploads kept forever: does decision 1 change so?";
    {
        let mut s = common::open(&db);
        assert!(
            s.update_item(
                1,
                nomd_core::ItemPatch {
                    kind: Some(nomd_core::Kind::Decision),
                    ..Default::default()
                },
            )
            .unwrap()
        );
        let task = s
            .create_item(nomd_core::NewItem::new(nomd_core::Kind::Task, same_title))
            .unwrap();
        assert_eq!(task, 2);
        s.link(1, nomd_core::LinkKind::Related, task).unwrap();
        // Alternatives in words the question does not have (review of
        // a8bebc8, finding 2: "kept forever" was in both, so a show that
        // lost the alternatives passed).
        s.ask_owner(
            task,
            other,
            &[
                nomd_core::Choice::new("Keep the decision", Some("a week, as recorded".into())),
                nomd_core::Choice::new("Change it so", Some("no upload is ever removed".into())),
            ],
        )
        .unwrap();
    }
    let refused = c.refused(
        "update_item",
        with_body(made_a_decision("diverges", &item), diverging),
    );
    assert_eq!(
        refused,
        format!(
            "not changed: item 1 is a decision already, and the update says it makes it one \
             (#668): another write may have made it one since you read it, and what the update \
             gives would be written over that decision with no check against the project \
             objective. {}",
            owner_first_text(1, "You")
        )
    );
    {
        let s = common::open(&db);
        let kept = s.get_item(1).unwrap();
        assert_eq!((kept.kind, kept.body), (nomd_core::Kind::Decision, None));
        assert_eq!(s.list_items(&Default::default()).unwrap().len(), 2);
    }
    // A show without full, of an item this conversation already got,
    // brings what changed since: not what the task linked is about nor
    // that it waits on the owner (finding 2 of 1c9799a).
    let changed = c.ok("show", json!({"id": 1}));
    assert!(
        !changed.contains(same_title) && !changed.contains("awaiting_owner"),
        "{changed}"
    );
    // The decision looked at whole: the task linked to it waiting on the
    // owner, by its title and status, the title the agent's would have,
    // and not its question (finding 1 of 1d18ed2).
    let whole = c.ok("show", json!({"id": 1, "full": true}));
    assert!(
        whole.contains("kind: decision")
            && whole.contains(&format!(
                "this related #2 task: {same_title} (awaiting_owner)"
            ))
            && !whole.contains(other),
        "{whole}"
    );
    // The task opened whole, as the refusal says: its question and its
    // alternatives, the whole block (review of a8bebc8, finding 2), are
    // about another change (kept forever), not this one (deleted after a
    // week), so it does not spare the question.
    let task = c.ok("show", json!({"id": 2, "full": true}));
    assert!(
        task.contains(&asks_block(
            other,
            &[
                "Keep the decision: a week, as recorded",
                "Change it so: no upload is ever removed"
            ]
        )) && !task.contains("deleted"),
        "{task}"
    );
    let out = c.ok(
        "create_item",
        json!({
            "kind": "task",
            "title": same_title,
            "body": format!("The change meant: {diverging}")
        }),
    );
    assert!(out.starts_with("created #3"), "{out}");
    c.ok("link", json!({"src": 1, "kind": "related", "dst": 3}));
    c.ok(
        "set_status",
        json!({
            "id": 3,
            "status": "awaiting_owner",
            "reason": MINE,
            "choices": MY_CHOICES
        }),
    );
    {
        let s = common::open(&db);
        for task in [2, 3] {
            assert_eq!(
                s.get_item(task).unwrap().status,
                nomd_core::Status::AwaitingOwner
            );
            assert!(s.show(1).unwrap().links.iter().any(|l| l.other_id == task));
        }
        assert_eq!(s.get_item(1).unwrap().body, None);
    }
    // Two tasks with one title wait on the owner, linked to the decision:
    // its show tells them apart only by number; each one's question, in
    // its own show, says which change it asks about.
    let whole = c.ok("show", json!({"id": 1, "full": true}));
    for task in [2, 3] {
        assert!(
            whole.contains(&format!(
                "this related #{task} task: {same_title} (awaiting_owner)"
            )) && !whole.contains(other)
                && !whole.contains(MINE),
            "{whole}"
        );
    }
    let mut asks = |id: i64| {
        let shown = c.ok("show", json!({"id": id, "full": true}));
        shown
            .lines()
            .find_map(|l| l.strip_prefix("asks the owner: "))
            .map(str::to_owned)
    };
    assert_eq!(
        (asks(2), asks(3)),
        (Some(other.to_owned()), Some(MINE.to_owned()))
    );
    // Read as agreeing, the refusal says to edit it, and the edit goes
    // through, as any other (an edit is not checked, #673).
    let cold = "Then moved to cold storage.";
    let refused = c.refused(
        "update_item",
        with_body(
            made_a_decision("agrees", &nomd_core::item_version(title, Some(cold))),
            cold,
        ),
    );
    assert!(
        refused.contains("here it would count for nothing")
            && refused.ends_with(
                "update it without kind, objective, objective_version and item_version."
            )
            && !refused.contains("awaiting_owner"),
        "{refused}"
    );
    let out = c.ok("update_item", json!({"id": 1, "body": cold}));
    assert_eq!(out, "updated #1");
    c.close();
}

/// Review of a8bebc8 (#668), finding 1: the task linked to the decision
/// and waiting on the owner is the question the project itself put when
/// the agent made the note a decision, read as diverging: it asks whether
/// decision 1 holds, with alternatives about the decision as it was then,
/// and names nothing of a change after. The agent then means a change of
/// its body only, read as diverging too, and its update with the kind is
/// refused (the item is a decision already). The refusal said to read the
/// question and alternatives of each linked task, and the project's, which
/// says only "Decision #1 diverges", passed for one about this change: the
/// edit went in with no question about it. Now the refusal says to read
/// the task's body too, that the project's question asks about the
/// decision as it was, and to put the change to the owner unless one is
/// confirmed to ask about it. The task's show brings its question, its
/// alternatives and its body, none naming the change: the agent puts its
/// own to the owner, and the body is not written.
#[test]
fn the_question_the_project_put_does_not_spare_one_about_a_later_change() {
    let title = "Uploads are kept a week";
    let (_dir, db) = project_with_note(title);
    let mut c = Client::spawn_as(&db, "conv-668-a8bebc8");
    // The agent makes the note a decision, read as diverging: the project
    // puts it to the owner, task #2.
    let out = c.ok(
        "update_item",
        made_a_decision("diverges", &nomd_core::item_version(title, None)),
    );
    assert!(
        out.starts_with(
            "updated #1\nnote: you read decision #1 as diverging from the project objective: \
             the owner settles it. Task #2 waits on them (awaiting_owner)"
        ),
        "{out}"
    );
    // Then a change of its body only, read as diverging, with the kind
    // (as for an item that may have become a decision since): refused.
    let diverging = "Then deleted, whatever was asked.";
    let refused = c.refused(
        "update_item",
        with_body(
            made_a_decision("diverges", &nomd_core::item_version(title, Some(diverging))),
            diverging,
        ),
    );
    assert_eq!(
        refused,
        format!(
            "not changed: item 1 is a decision already, and the update says it makes it one \
             (#668): another write may have made it one since you read it, and what the update \
             gives would be written over that decision with no check against the project \
             objective. {}",
            owner_first_text(1, "You")
        )
    );
    // The decision whole: task #2 linked to it, waiting on the owner.
    let whole = c.ok("show", json!({"id": 1, "full": true}));
    assert!(
        whole.contains(&format!(
            "#2 task related this: Decision #1 diverges from the project objective: {title} \
             (awaiting_owner)"
        )),
        "{whole}"
    );
    // Task #2 opened whole, as the refusal says: the project's question,
    // in the form the refusal cites, its alternatives about the decision
    // as recorded, and its body, which names the decision by its title:
    // nothing of the change of the body.
    let task = c.ok("show", json!({"id": 2, "full": true}));
    assert!(
        task.contains(&asks_block(
            "Decision #1 diverges from the project objective (the agent's reading): does it \
             hold, or does the objective change?",
            &[
                "Keep the decision: It holds as recorded, and the objective stays as it is.",
                "Discard the decision: It goes against where the project is going: #1 is \
                 discarded.",
                "Change the objective: The decision is where the project is going now: the \
                 objective is rewritten to take it in."
            ]
        )) && task.contains(&format!("Decision #1: {title}\n"))
            && task.contains(&format!("Objective:\n{OBJECTIVE}\n"))
            && !task.contains(diverging)
            && !task.contains("deleted"),
        "{task}"
    );
    // Not confirmed to ask about the change: the agent puts it to the
    // owner, a task of its own linked to the decision.
    let out = c.ok(
        "create_item",
        json!({
            "kind": "task",
            "title": "Decision 1: uploads deleted after a week diverges from the objective",
            "body": format!("The change meant, of the body of decision #1: {diverging}")
        }),
    );
    assert!(out.starts_with("created #3"), "{out}");
    c.ok("link", json!({"src": 1, "kind": "related", "dst": 3}));
    c.ok(
        "set_status",
        json!({
            "id": 3,
            "status": "awaiting_owner",
            "reason": MINE,
            "choices": MY_CHOICES
        }),
    );
    let task = c.ok("show", json!({"id": 3, "full": true}));
    assert!(
        task.contains(&asks_block(MINE, &MY_CHOICES)) && task.contains(diverging),
        "{task}"
    );
    c.close();
    let s = common::open(&db);
    for task in [2, 3] {
        assert_eq!(
            s.get_item(task).unwrap().status,
            nomd_core::Status::AwaitingOwner
        );
        assert!(s.show(1).unwrap().links.iter().any(|l| l.other_id == task));
    }
    let decision = s.get_item(1).unwrap();
    assert_eq!(
        (decision.kind, decision.body),
        (nomd_core::Kind::Decision, None)
    );
}

/// Review of 39a57ad (#668): the owner clears the objective after the
/// agent read it. create_item with that reading is refused (it is of an
/// objective there is not), nothing created, and without it the decision
/// is created alone.
#[test]
fn a_reading_of_an_objective_cleared_since_is_refused() {
    let (_dir, db) = project();
    let version = nomd_core::objective_version(OBJECTIVE);
    let mut c = Client::spawn(&db);
    common::open(&db).set_objective("").unwrap();
    let refused = c.refused(
        "create_item",
        json!({
            "kind": "decision",
            "title": "Uploads are dropped after one failure",
            "objective": "agrees",
            "objective_version": version
        }),
    );
    assert!(
        refused.starts_with(&format!(
            "not created: you gave your reading of the decision against the project objective \
             (version {version}), and the project has no objective now"
        )) && refused
            .ends_with("create the decision again without objective and objective_version."),
        "{refused}"
    );
    assert_eq!(c.ok("list_items", json!({})).trim(), "(nothing)");
    let out = c.ok(
        "create_item",
        json!({"kind": "decision", "title": "Uploads are dropped after one failure"}),
    );
    assert_eq!(out, "created #1");
    c.close();
}
