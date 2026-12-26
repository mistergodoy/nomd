//! Sessions: who opens and ends one, the texts its start brings, and the
//! handoffs that go from one to the next.

mod common;

#[path = "sessions/budget.rs"]
mod budget;
#[path = "sessions/drafts.rs"]
mod drafts;
#[path = "sessions/handoffs.rs"]
mod handoffs;
#[path = "sessions/life.rs"]
mod life;
#[path = "sessions/texts.rs"]
mod texts;

use common::{done, nothing, open, pull, resume, store, topic};
use nomd_core::draft::Activity;
use nomd_core::{Actor, Error, Kind, NewItem, Store};

/// Start of a session as the SessionStart hook does it: the handoffs shown
/// are recorded as given to that session.
fn start(s: &mut Store, external: &str) -> String {
    use nomd_core::context::{DEFAULT_COUNTER, START_BUDGET};
    s.start_session(Some(external)).unwrap();
    s.context_start(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text
}

fn pending(s: &Store) -> Vec<i64> {
    s.pending_handoffs().unwrap().iter().map(|h| h.id).collect()
}

fn files(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// The last change of item `id`'s claim: (new holder, session that signed
/// it).
fn last_claim_event(s: &Store, id: i64) -> (Option<String>, Option<i64>) {
    let e = s
        .item_events(id)
        .unwrap()
        .into_iter()
        .rfind(|e| e.field.as_deref() == Some("claimed_by"))
        .unwrap();
    (e.new_value, e.session_id)
}

/// What one hook sees, recorded as `Run::note` of the program does
/// (`hook/events.rs`): a hook that can run between turns (`between`: the
/// message, the start, the end) first leaves out what moved while the session
/// was idle.
fn hook(s: &mut Store, between: bool, prompt: Option<&str>, files: &[String], head: &str) {
    let seen = Activity {
        prompt,
        files,
        head: Some(head),
        transcript: Some("/tmp/t.jsonl"),
        ..Activity::default()
    };
    if between {
        s.note_idle(&seen).unwrap();
    }
    s.note_activity(&seen).unwrap();
}

/// Tokens the start reads whole from what was recorded: the brief and the
/// pending handoffs (#172).
fn start_tokens(s: &Store) -> usize {
    use nomd_core::context::{DEFAULT_COUNTER, TokenCounter};
    let brief = s
        .brief()
        .unwrap()
        .map_or(0, |b| DEFAULT_COUNTER.tokens(&format!("{b}\n")));
    brief
        + s.pending_handoffs()
            .unwrap()
            .iter()
            .map(|h| DEFAULT_COUNTER.tokens(&nomd_core::render::handoff(h)))
            .sum::<usize>()
}
