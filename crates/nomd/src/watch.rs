//! `nomd watch` (#497): waits for another conversation's work and says when
//! it is there, for an agent to leave running in the background.
//!
//! A session that is idle gets no hook, so nothing nomd injects reaches it;
//! what wakes it is a background command of its harness: one that ends
//! (Claude Code's Bash with `run_in_background`), or one that prints a line
//! (its Monitor, which runs 30 minutes at most and then has to be opened
//! again). `--item` is the first: it prints how the item ended and exits.
//! `--topic` is the second: a line per item that enters the topic, each
//! with the event to go on from (`--since`), so nothing is lost between a
//! Monitor and the next.
//!
//! Nothing is recorded for it: it reads the item, or the events after the
//! last one seen, and ends with the process. The wake-up brings only what
//! is printed here (the message hook gives nothing to a task notification,
//! #147), so the conclusion is printed whole. What is not news goes to
//! stderr, which wakes no one.

use std::time::Duration;

use anyhow::Result;
use nomd_core::{Item, Store, render};

use crate::output::{out, outln};

/// Between two looks at the database: one read of the last event's id,
/// unless something was written.
const POLL: Duration = Duration::from_secs(1);

/// Waits until item `id` is done or discarded, at once if it already is,
/// and prints how it ended. Work in review is not done yet.
pub fn item(store: &Store, id: i64) -> Result<()> {
    let mut item = store.get_item(id)?;
    if !item.status.is_closed() {
        eprintln!("nomd: waiting for #{id} to be done or discarded");
        let mut seen = None;
        while !item.status.is_closed() {
            // The mark before the read: what is written in between is seen
            // in the next look.
            let mark = next_mark(store, seen)?;
            item = store.get_item(id)?;
            seen = Some(mark);
        }
    }
    out!("{}", conclusion(&item));
    Ok(())
}

/// Prints a line for each item that enters one of `topics` after event
/// `since` (default: from now on), until it is stopped.
pub fn topics(store: &Store, topics: &[String], since: Option<i64>) -> Result<()> {
    // A word that is no topic is refused before the wait.
    let names = resolved(store, topics)?;
    let mut seen = match since {
        Some(event) => event,
        None => store.event_mark()?,
    };
    let flags: String = names.iter().map(|n| format!(" --topic {n}")).collect();
    eprintln!(
        "nomd: waiting for items in {}; to go on from here later: nomd watch{flags} --since {seen}",
        names.join(", ")
    );
    let mut looked = None;
    loop {
        let mark = next_mark(store, looked)?;
        // Read again each time: a topic may be merged into another.
        for (event, item) in store.entered_topics(&resolved(store, topics)?, seen, mark)? {
            outln!("{}  (--since {event})", render::item_line(&item));
        }
        seen = seen.max(mark);
        looked = Some(mark);
    }
}

fn resolved(store: &Store, topics: &[String]) -> Result<Vec<String>> {
    let mut names: Vec<String> = Vec::new();
    for t in topics {
        let name = store.filter_tag(t)?;
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names)
}

/// The last event, once there is one other than `seen`. Fails if a newer
/// nomd migrated the database meanwhile.
fn next_mark(store: &Store, seen: Option<i64>) -> Result<i64> {
    loop {
        store.check_version()?;
        let mark = store.event_mark()?;
        if Some(mark) != seen {
            return Ok(mark);
        }
        std::thread::sleep(POLL);
    }
}

/// How an item ended: its line, then what was done or why it was discarded.
fn conclusion(i: &Item) -> String {
    let mut text = format!("#{} {}: {}\n", i.id, i.status, render::one_line(&i.title));
    if let Some(r) = &i.resolution {
        text.push_str(&format!("{}{r}\n", render::resolution_label(i)));
    }
    if let Some(n) = &i.review_note {
        text.push_str(&format!("{}: {n}\n", render::note_label(i)));
    }
    text.push_str(&format!(
        "(nomd show {}: the whole item, its notes)\n",
        i.id
    ));
    text
}
