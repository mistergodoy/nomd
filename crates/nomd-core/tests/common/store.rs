//! What several tests ask of the store in the same words.

use std::path::{Path, PathBuf};

use nomd_core::context::{DEFAULT_COUNTER, HookLimit, START_BUDGET, START_CHARS};
use nomd_core::topics::{NewTopic, NoJudge};
use nomd_core::{Actor, Compaction, ItemPatch, Kept, RefKind, Result, Status, Store};
use tempfile::TempDir;

/// The database at `path`, with no agent nor session.
pub fn open(path: &Path) -> Store {
    Store::open(path, Actor::default()).unwrap()
}

/// A folder with a new database in it, and the database's path.
pub fn new_db() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    drop(open(&db));
    (dir, db)
}

/// Closes work as the rules ask (#229): through in_progress, with a
/// summary.
pub fn done(s: &mut Store, id: i64) -> Result<()> {
    let i = s.get_item(id)?;
    if i.kind.is_work() && i.status != Status::InProgress {
        s.set_status(id, Status::InProgress, None)?;
    }
    let nothing = Kept::Nothing("nothing to keep in a test".into());
    s.finish_item(id, Some("done in a test"), Some(&nothing))
}

/// Creates topic `name`, the list read just before, with no judge.
pub fn topic(s: &mut Store, name: &str, description: &str) {
    let new = NewTopic {
        name: name.into(),
        description: description.into(),
        seen_version: Some(s.list_topics().unwrap().0),
        ..NewTopic::default()
    };
    s.create_topic(new, &NoJudge).unwrap();
}

/// Puts topic `tag` on item `id`; whether it was not there.
pub fn add_tag(s: &mut Store, id: i64, tag: &str) -> Result<bool> {
    let patch = ItemPatch {
        add_tags: vec![tag.to_owned()],
        ..ItemPatch::default()
    };
    s.update_item(id, patch)
}

/// Takes `tag` off item `id`; whether it was there.
pub fn remove_tag(s: &mut Store, id: i64, tag: &str) -> Result<bool> {
    let patch = ItemPatch {
        remove_tags: vec![tag.to_owned()],
        ..ItemPatch::default()
    };
    s.update_item(id, patch)
}

/// Takes the reference to `file` off item `id`; whether it was there.
pub fn remove_file(s: &mut Store, id: i64, file: &str) -> Result<bool> {
    let patch = ItemPatch {
        remove_refs: vec![(RefKind::File, file.to_owned())],
        ..ItemPatch::default()
    };
    s.update_item(id, patch)
}

/// The conversation reads item `id` itself through `via` (`MCP show`), and
/// gets `text`.
pub fn pull(s: &mut Store, id: i64, via: &str, text: &str) {
    let mark = s.event_mark().unwrap();
    s.record_pull(id, via, text, mark).unwrap();
}

/// The conversation is compacted: it lost what it was given, and goes on in
/// a new context window.
pub fn compact(s: &mut Store) {
    let id = s.actor().session_id.unwrap();
    let session = s.get_session(id).unwrap().unwrap();
    let token = format!("compaction {}", s.context_epoch().unwrap());
    let taken = s.take_compaction(&session.external_id.unwrap(), &token);
    assert!(matches!(taken, Ok(Compaction::Opened)), "{taken:?}");
}

/// What the conversation gets when its session starts again in the same
/// context window (a resume).
pub fn resume(s: &mut Store) -> String {
    let (chars, limit) = (START_CHARS, HookLimit::ClaudeCode);
    s.context_start_within(true, START_BUDGET, chars, limit, &DEFAULT_COUNTER)
        .unwrap()
        .text
}
