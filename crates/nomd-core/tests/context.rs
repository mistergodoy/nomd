//! The context a conversation is given: at its start, with each message, with
//! a claim, and what of it is not given twice.

mod common;

#[path = "context/changes.rs"]
mod changes;
#[path = "context/judge.rs"]
mod judge;
#[path = "context/message.rs"]
mod message;
#[path = "context/rules.rs"]
mod rules;
#[path = "context/start.rs"]
mod start;

use common::{add_tag, compact, done, pull, remove_file, remove_tag, resume, store, topic};
use nomd_core::context::{
    CharRatio, DEFAULT_COUNTER, GUIDE, HookLimit, LEFT_OUT_IDS, PROMPT_BUDGET, RelevanceAsk,
    RelevanceJudge, START_BUDGET, START_CHARS, Shell, TokenCounter, utf16_len,
};
use nomd_core::{Actor, ItemPatch, Kind, LinkKind, NewItem, RefKind, Status, Store};

fn item(s: &mut Store, kind: Kind, title: &str, body: Option<&str>, files: &[&str]) -> i64 {
    let mut n = NewItem::new(kind, title);
    n.body = body.map(str::to_owned);
    n.refs = files
        .iter()
        .map(|f| (RefKind::File, (*f).to_owned()))
        .collect();
    s.create_item(n).unwrap()
}

fn prompt(s: &mut Store, text: &str) -> String {
    s.context_prompt(text, &[], PROMPT_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text
}

/// Pretend everything injected so far happened long ago, so that any
/// change made "now" counts as newer (timestamps have 1 s resolution).
fn age_injections(s: &Store) {
    s.connection()
        .execute("UPDATE injections SET at = '2000-01-01T00:00:00Z'", [])
        .unwrap();
}

/// Items the search should not weigh against the ones it ranks: enough of
/// them that the terms of the tests below are rare (BM25 needs it).
fn filler(s: &mut Store) {
    for title in [
        "Write the README",
        "Pick a license",
        "Release notes for the first version",
        "Colors of the web page",
        "Time zone of the start line",
    ] {
        item(s, Kind::Task, title, None, &[]);
    }
}

/// The signals' points recorded with the injection of item `id`.
fn score_and_signals(s: &Store, id: i64) -> (f64, String) {
    s.connection()
        .query_row(
            "SELECT score, signals FROM injections
              WHERE target_type = 'item' AND target_id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

/// What a judge was asked: message, handoff, candidate keys.
type Asked = (String, Option<String>, Vec<String>);

/// Keeps the keys it is given and remembers what it was asked.
struct FakeJudge {
    keep: Vec<String>,
    fail: bool,
    asked: std::cell::RefCell<Vec<Asked>>,
}

impl FakeJudge {
    fn new(keep: &[String], fail: bool) -> Self {
        FakeJudge {
            keep: keep.to_vec(),
            fail,
            asked: Default::default(),
        }
    }
}

impl RelevanceJudge for FakeJudge {
    fn relevant(&self, ask: &RelevanceAsk<'_>) -> Result<Vec<String>, String> {
        self.asked.borrow_mut().push((
            ask.message.to_owned(),
            ask.handoff.map(str::to_owned),
            ask.candidates.iter().map(|c| c.key.clone()).collect(),
        ));
        if self.fail {
            Err("no answer".into())
        } else {
            Ok(self.keep.clone())
        }
    }
}
