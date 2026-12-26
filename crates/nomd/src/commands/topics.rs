//! `nomd topic`, the project's topics, and `nomd focus`, the ones a worktree
//! keeps to.

use anyhow::Result;
use nomd_core::topics::{NewTopic, TopicPatch};
use nomd_core::{Store, render};

use crate::cli::TopicCommand;
use crate::output::{out, outln};
use crate::topic_judge;

/// `nomd topic`.
pub(super) fn run(store: &mut Store, command: TopicCommand) -> Result<()> {
    match command {
        TopicCommand::Ls => {
            let (version, topics) = store.list_topics()?;
            out!("{}", render::topic_list(version, &topics));
        }
        TopicCommand::Add {
            name,
            description,
            aliases,
            distinct_from,
            seen_version,
        } => {
            let topic = NewTopic {
                name,
                description,
                aliases,
                distinct_from,
                seen_version,
            };
            let created = store.create_topic(topic, topic_judge::from_env().as_ref())?;
            outln!("created topic {}", created.value);
            say_note(created.note);
        }
        TopicCommand::Update {
            name,
            description,
            add_aliases,
            remove_aliases,
            distinct_from,
            seen_version,
        } => {
            let patch = TopicPatch {
                description,
                add_aliases,
                remove_aliases,
                distinct_from,
                seen_version,
            };
            let updated = store.update_topic(&name, patch, topic_judge::from_env().as_ref())?;
            if updated.value {
                outln!("updated topic {name}");
            } else {
                outln!("{name}: nothing changed");
            }
            say_note(updated.note);
        }
        TopicCommand::Merge { from, into } => {
            let n = store.merge_topic(&from, &into)?;
            outln!("merged {from} into {into} ({n} item(s) retagged)");
        }
    }
    Ok(())
}

/// What the check of a topic says besides.
fn say_note(note: Option<String>) {
    if let Some(note) = note {
        outln!("note: {note}");
    }
}

/// `nomd focus`: the topics `todo` keeps to in this worktree set, removed
/// (`clear`) or shown.
pub(super) fn focus(store: &mut Store, topics: &[String], clear: bool) -> Result<()> {
    let focus = if clear || !topics.is_empty() {
        store.set_focus(topics)?
    } else {
        store.focus()?
    };
    if focus.is_empty() {
        outln!("no focus: todo lists every topic");
    } else {
        outln!("focus: {}", focus.join(", "));
    }
    Ok(())
}
