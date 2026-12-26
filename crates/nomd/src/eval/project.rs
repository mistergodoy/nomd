//! The synthetic project the measure runs on, and how it is built.
//!
//! `corpus.json` is a fictional clinic's booking system, written for this
//! (the owner's choice: synthetic data, no personal data, versioned with
//! the code): the brief, the topics, a dozen rules (`always`, path-scoped,
//! with words and command triggers) and about a hundred items of every kind
//! and status, with file references, tags, links, a parent and a pending
//! handoff. It is built through the store, as an agent would write it, into
//! a database in memory; each item and rule gets the id the file gives it,
//! or the build fails. `nomd eval --out FILE` writes that database to a
//! file, to look at it with `nomd --db FILE`.

use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use nomd_core::topics::{NewTopic, NoJudge};
use nomd_core::{Actor, Kept, Kind, LinkKind, NewItem, RuleTrigger, Status, Store};
use serde::Deserialize;

use super::CORPUS;
use crate::changes::file_refs;

/// What a done task of the corpus leaves to remember.
const NOTHING_KEPT: &str = "synthetic item of the evaluation corpus";

// ------------------------------------------------------------- the files

#[derive(Deserialize)]
pub(super) struct Corpus {
    brief: String,
    topics: Vec<TopicDef>,
    pub(super) rules: Vec<RuleDef>,
    pub(super) items: Vec<ItemDef>,
    handoff: HandoffDef,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TopicDef {
    name: String,
    description: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RuleDef {
    pub(super) id: i64,
    scope: String,
    #[serde(default)]
    always: bool,
    text: String,
    #[serde(default)]
    words: Vec<String>,
    #[serde(default)]
    commands: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ItemDef {
    pub(super) id: i64,
    kind: String,
    #[serde(default = "open")]
    status: String,
    #[serde(default = "two")]
    priority: u8,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    parent: Option<i64>,
    /// `[kind, dst]`: this item `kind` dst.
    #[serde(default)]
    links: Vec<(String, i64)>,
    title: String,
    #[serde(default)]
    body: Option<String>,
    /// What a done item was closed with.
    #[serde(default)]
    resolution: Option<String>,
    /// What a blocked item waits on.
    #[serde(default)]
    reason: Option<String>,
}

fn open() -> String {
    "open".to_owned()
}

pub(super) fn two() -> u8 {
    2
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HandoffDef {
    summary: String,
    next: String,
}

// ------------------------------------------------------------- the build

pub(super) fn actor() -> Actor {
    // No worktree: nothing reads git (the files of unpushed commits).
    Actor {
        session_id: None,
        agent: None,
        branch: Some("main".into()),
        worktree: None,
    }
}

pub(super) fn corpus() -> Result<Corpus> {
    serde_json::from_str(CORPUS).context("reading eval/corpus.json")
}

/// Writes the synthetic project into `store`, a database just created.
pub(super) fn build(store: &mut Store, corpus: &Corpus) -> Result<()> {
    store.start_session(Some("eval-build"))?;
    for t in &corpus.topics {
        let (version, _) = store.list_topics()?;
        store
            .create_topic(
                NewTopic {
                    name: t.name.clone(),
                    description: t.description.clone(),
                    aliases: Vec::new(),
                    distinct_from: Vec::new(),
                    seen_version: Some(version),
                },
                &NoJudge,
            )
            .with_context(|| format!("topic {}", t.name))?;
    }
    store.set_brief(&corpus.brief)?;
    for r in &corpus.rules {
        let triggers = RuleTrigger::list(&r.words, &r.commands);
        let id = store
            .create_rule_with(&r.scope, &r.text, r.always, &triggers)
            .with_context(|| format!("rule R{}", r.id))?;
        ensure!(
            id == r.id,
            "rule R{} was created as R{id}: list the rules in order",
            r.id
        );
    }
    for i in &corpus.items {
        let mut new = NewItem::new(i.kind.parse::<Kind>()?, &i.title);
        new.body = i.body.clone();
        new.priority = i.priority;
        new.parent_id = i.parent;
        new.tags = i.tags.clone();
        new.refs = file_refs(i.files.iter().cloned());
        let id = store
            .create_item(new)
            .with_context(|| format!("item #{}", i.id))?;
        ensure!(
            id == i.id,
            "item #{} was created as #{id}: list the items in order",
            i.id
        );
    }
    for i in &corpus.items {
        for (kind, dst) in &i.links {
            store
                .link(i.id, kind.parse::<LinkKind>()?, *dst)
                .with_context(|| format!("link #{} {kind} #{dst}", i.id))?;
        }
    }
    for i in &corpus.items {
        let status: Status = i.status.parse()?;
        let set = |store: &mut Store, s: Status, reason: Option<&str>| {
            store
                .set_status(i.id, s, reason)
                .with_context(|| format!("#{} to {s}", i.id))
        };
        match status {
            Status::Open => {}
            Status::InProgress => set(store, status, None)?,
            Status::Blocked => set(store, status, i.reason.as_deref())?,
            Status::Discarded => set(store, status, None)?,
            Status::Done => {
                set(store, Status::InProgress, None)?;
                store
                    .finish_item(
                        i.id,
                        i.resolution.as_deref(),
                        Some(&Kept::Nothing(NOTHING_KEPT.into())),
                    )
                    .with_context(|| format!("#{} to done", i.id))?;
            }
            other => bail!("item #{}: the corpus has no {other} items", i.id),
        }
    }
    store.record_session(&corpus.handoff.summary, &corpus.handoff.next)?;
    store.end_session(None)?;
    Ok(())
}

/// The synthetic project, in a database at `path` (which must not exist).
pub(super) fn write_database(path: &Path) -> Result<()> {
    ensure!(
        !path.exists(),
        "{} already exists: give a new file",
        path.display()
    );
    let mut store = Store::open(path, actor())?;
    build(&mut store, &corpus()?)
}
