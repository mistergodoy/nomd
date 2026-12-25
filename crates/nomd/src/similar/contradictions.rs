//! What an edited decision, or a new rule, diverges from or contradicts.
//!
//! For a decision, the same request also asks which of the live decisions
//! and notes close in words ([`Store::conflict_items`]) and of the active
//! rules close in words ([`Store::conflict_rules`]) the new decision
//! diverges from or contradicts (#494, the owner's request of 12/12/2026:
//! what is recorded is checked against what is already there). The
//! decision is created all the same (the judge points out, the agent
//! decides, as in #238): the answer names each one read so from
//! [`CONFLICT_MIN`](super::found::CONFLICT_MIN), first, with what to do: discard the old one and link
//! `supersedes`, correct one of them, or leave both. An item named there
//! is not suggested again as related.
//!
//! The same is asked, and told the same way, of ([`Subject`], #515, the
//! owner's answer of 24/12/2026):
//! - a new note, in the request of its creation, against the same items
//!   and rules;
//! - a new rule (`create_rule`, `nomd rule add`: [`new_rule`]), against the
//!   live decisions and the active rules close to it, in a request of its
//!   own;
//! - a live decision whose title or body an update changes ([`edited`]),
//!   itself left out, in a request of its own.
//!
//! The judge reads before the write, as on creation (#314), and a check
//! that fails is a note: the write is made all the same. Not checked: an
//! edited note or rule, an item made a decision (against the objective
//! only, below), an edit on the web page (the owner's), and what `nomd
//! import-md` brings.

use nomd_core::{Kind, Store};

use super::candidates::{Candidates, contradicted};
use super::found::Found;
use super::via::Via;
use super::{New, SimilarJudge, Subject, judge, judge_with};
use crate::kind_judge::picked_from_env;

/// A check of what a decision an update edits, or a new rule, contradicts
/// (#515): read before the write, outside the lock, and only told of after
/// it. The write never waits on what it finds nor is refused by it.
pub struct Contradictions {
    subject: Subject,
    /// The text read: a decision's title and body as the update leaves
    /// them, or a rule's text.
    title: String,
    body: Option<String>,
    /// What it is asked about, or why the search failed: a check that did
    /// not run, which stops no write (#809). `None`: not searched for,
    /// there being no judge to ask.
    candidates: Option<Result<Candidates, String>>,
}

/// The check of the text `patch` leaves decision `id` with; `None` when the
/// update is no edit of a live decision's title or body (an item it makes a
/// decision is [`retyped`](super::retype::retyped)'s). What it may contradict is looked for only
/// with `search`: a write with no judge has no use for it (#809).
pub fn edited(
    store: &Store,
    id: i64,
    patch: &nomd_core::ItemPatch,
    search: bool,
) -> nomd_core::Result<Option<Contradictions>> {
    if patch.kind.is_some() || (patch.title.is_none() && patch.body.is_none()) {
        return Ok(None);
    }
    let cur = store.get_item(id)?;
    if cur.kind != Kind::Decision || cur.status == nomd_core::Status::Discarded {
        return Ok(None);
    }
    let before = nomd_core::item_version(&cur.title, cur.body.as_deref());
    let title = patch.title.clone().unwrap_or(cur.title);
    let body = patch.body.clone().unwrap_or(cur.body);
    if nomd_core::item_version(&title, body.as_deref()) == before {
        return Ok(None);
    }
    let candidates = search.then(|| {
        contradicted(store, Subject::Decision, &title, body.as_deref(), Some(id))
            .map_err(|e| e.to_string())
    });
    Ok(Some(Contradictions {
        subject: Subject::Decision,
        title,
        body,
        candidates,
    }))
}

/// The check of a new rule, `text`, that [`Store::check_new_rule`] took;
/// `search` as in [`edited`].
pub fn new_rule(store: &Store, text: &str, search: bool) -> Contradictions {
    Contradictions {
        subject: Subject::Rule,
        title: text.trim().to_owned(),
        body: None,
        candidates: search.then(|| {
            contradicted(store, Subject::Rule, text, None, None).map_err(|e| e.to_string())
        }),
    }
}

/// The note that the check of what `subject` contradicts did not run.
fn contradictions_not_run(subject: Subject, why: &str) -> String {
    format!(
        "note: the check for what the {} diverges from or contradicts did not run: {why}\n",
        subject.as_str()
    )
}

/// What [`Contradictions::read`] made of a check.
pub struct Contradicted {
    subject: Subject,
    /// The version of the text read ([`nomd_core::item_version`]).
    version: String,
    /// What the judge found, or why it did not run (`None`: there is no
    /// judge, by choice).
    pub found: Result<Found, Option<String>>,
}

impl Contradictions {
    /// What is close to it in words, for `nomd similar` with no judge, with
    /// the note that there is none because `NOMD_KIND_JUDGE` has an unknown
    /// value, or an empty one.
    pub fn close(self) -> Result<(Candidates, String), String> {
        let note = picked_from_env()
            .err()
            .map(|why| contradictions_not_run(self.subject, &why))
            .unwrap_or_default();
        Ok((self.candidates.unwrap_or(Ok(Candidates::default()))?, note))
    }

    /// Asks the judge, if there is one and anything to ask about.
    pub fn read(self, judge: Option<&dyn SimilarJudge>) -> Contradicted {
        let Contradictions {
            subject,
            title,
            body,
            candidates,
        } = self;
        let body = body.as_deref();
        let found = match (judge, candidates) {
            (None, _) => Err(picked_from_env().err()),
            (Some(_), None) => Err(Some("nothing was looked for to ask about".to_owned())),
            (Some(_), Some(Err(why))) => Err(Some(why)),
            (Some(judge), Some(Ok(candidates))) if subject == Subject::Rule => {
                self::judge_with(&title, None, candidates, |c| judge.read_rule(&title, c))
                    .map_err(Some)
            }
            (Some(judge), Some(Ok(candidates))) => {
                let new = New {
                    kind: Kind::Decision,
                    title: &title,
                    body,
                };
                self::judge(judge, &new, candidates).map_err(Some)
            }
        };
        Contradicted {
            subject,
            version: nomd_core::item_version(&title, body),
            found,
        }
    }
}

impl Contradicted {
    /// What the answer to the write of `id` says of it: what it
    /// contradicts, or that the check did not run. `now` is the text the
    /// write left, title and body: another one than the check read (another
    /// write changed it meanwhile) was not checked.
    pub fn notes(&self, id: i64, now: (&str, Option<&str>), via: Via) -> String {
        let not_run = |why: &str| contradictions_not_run(self.subject, why);
        match &self.found {
            Err(None) => String::new(),
            Err(Some(why)) => not_run(why),
            Ok(_) if nomd_core::item_version(now.0, now.1) != self.version => {
                not_run("another write changed the text while it was read")
            }
            Ok(found) => found.conflicts(id, via),
        }
    }

    /// The items [`Contradicted::notes`] names.
    pub fn named(&self) -> Vec<i64> {
        self.found
            .as_ref()
            .map(Found::suggested)
            .unwrap_or_default()
    }
}
