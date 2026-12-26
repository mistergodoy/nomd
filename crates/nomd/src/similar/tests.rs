use super::*;
use nomd_core::{Item, Rule};

pub(crate) fn item(id: i64, kind: Kind, title: &str) -> Item {
    Item {
        id,
        kind,
        title: title.to_owned(),
        body: Some("body".into()),
        status: nomd_core::Status::Open,
        blocked_reason: None,
        priority: 2,
        parent_id: None,
        archived: false,
        permanent: false,
        origin_branch: None,
        claimed_by: None,
        claimed_at: None,
        created_at: String::new(),
        updated_at: String::new(),
        closed_at: None,
        due: None,
        every: None,
        resolution: None,
        review_note: None,
        choices: Vec::new(),
        owner_wait: false,
        pending_on: Vec::new(),
        unapproved: false,
    }
}

pub(super) const NEW: New<'static> = New {
    kind: Kind::Task,
    title: "Retry the upload",
    body: Some("on 503"),
};

pub(super) struct Fake(pub(super) Reading);

impl SimilarJudge for Fake {
    fn read_rule(&self, _: &str, _: &Candidates) -> Result<Reading, String> {
        unreachable!()
    }
    fn read(&self, _: &New<'_>, _: &Candidates) -> Result<Reading, String> {
        Ok(self.0.clone())
    }
}

/// A judge that reads a decision as diverging from the objective with
/// probability `p`, and nothing else.
pub(super) fn jev_says(p: f64) -> Fake {
    Fake(Reading {
        objective: Some(p),
        ..Reading::default()
    })
}

/// The objective of [`project`].
pub(super) const OBJECTIVE: &str = "Never lose an upload.";

/// A project with an objective, [`OBJECTIVE`].
pub(super) fn project() -> nomd_core::Store {
    let mut s = nomd_core::Store::open_in_memory(nomd_core::Actor::default()).unwrap();
    s.set_objective(OBJECTIVE).unwrap();
    s
}

pub(super) fn rule(id: i64, text: &str) -> Rule {
    Rule {
        id,
        scope: "project".into(),
        text: text.to_owned(),
        active: true,
        always: true,
        triggers: Vec::new(),
        origin_branch: None,
        updated_at: String::new(),
    }
}

pub(super) const DECISION: New<'static> = New {
    kind: Kind::Decision,
    title: "Uploads are never retried",
    body: Some("a 503 fails the upload"),
};

#[test]
fn a_check_that_did_not_run_says_what_was_not_checked() {
    let task = not_run(Kind::Task, "no answer in 10 s");
    assert_eq!(
        task,
        "note: the check for the same item already recorded did not run: no answer in 10 s\n"
    );
    let decision = not_run(Kind::Decision, "no answer in 10 s");
    assert!(
        decision.contains("and for what the decision diverges from or contradicts, did not run"),
        "{decision}"
    );
}

/// #245: a secret in the new item never goes to the judge, whoever
/// calls it.
#[test]
fn a_new_item_with_a_secret_is_not_sent() {
    struct Never;
    impl SimilarJudge for Never {
        fn read_rule(&self, _: &str, _: &Candidates) -> Result<Reading, String> {
            unreachable!()
        }
        fn read(&self, _: &New<'_>, _: &Candidates) -> Result<Reading, String> {
            panic!("a secret was sent to the judge")
        }
    }
    let candidates = || Candidates {
        same: vec![item(1, Kind::Task, "Deploy the release")],
        ..Candidates::default()
    };
    let token = "ghp_1234567890abcdefghijABCDEFGHIJ123456";
    let body = format!("push with {token}");
    for new in [
        New {
            body: Some(&body),
            ..NEW
        },
        New {
            title: &body,
            ..NEW
        },
    ] {
        let Err(e) = judge(&Never, &new, candidates()) else {
            panic!("judged")
        };
        assert!(e.contains("GitHub token") && !e.contains("ghp_"), "{e}");
    }
}
