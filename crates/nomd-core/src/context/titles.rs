//! The title lines of the start of a session: the rules that are not
//! `always`, the work that is started or waits and what is to do.

use rusqlite::params;

use super::builder::Target;
use super::rules::rule_index_line;
use crate::model::{Item, Status};
use crate::{ItemFilter, Result, Store, TodoView, render};

/// To-do titles at the start of a session, at least (every P0/P1 if more).
const START_TODO_MIN: usize = 5;
/// The title lines of the start of a session get at least this percent of
/// its budget, past it if need be (#98).
pub(super) const START_TITLES_MIN_PERCENT: usize = 25;

/// A title line of the start of a session.
pub(super) enum TitleLine {
    /// One entry's line, recorded as `title_only`.
    Entry(Target, String),
    /// A line about several items (what waits on another item, how many
    /// are outside the focus), and what the closing lines say in its
    /// place when it does not fit: it is no entry of its own (#310).
    Summary(String, &'static str),
}

/// A section of title lines of the start of a session, and where the entries
/// that did not fit are listed (#310): `list_rules` for the rules,
/// `list_items` by status for the work that is started or waits, `todo` for
/// the to-do items. Its closing line reads `- 3 {what}: {list}`.
pub(super) struct TitleSection {
    pub(super) heading: String,
    lines: Vec<TitleLine>,
    /// What its entries are, plural.
    what: &'static str,
    /// Where those that did not fit are listed.
    list: &'static str,
}

impl TitleSection {
    /// Offers each line to `place`, in order, and returns the closing
    /// lines for those it did not take: how many entries and where they
    /// are listed, then each summary line by what it says. With `place`
    /// taking none, the most they can be.
    pub(super) fn place(&self, mut place: impl FnMut(&TitleLine) -> bool) -> Vec<String> {
        let mut entries = 0;
        let mut summaries = Vec::new();
        for line in &self.lines {
            if !place(line) {
                match line {
                    TitleLine::Entry(..) => entries += 1,
                    TitleLine::Summary(_, said) => summaries.push(format!("- {said}")),
                }
            }
        }
        let mut out = Vec::new();
        if entries > 0 {
            out.push(format!("- {entries} {}: {}", self.what, self.list));
        }
        out.extend(summaries);
        out
    }
}

/// The closing lines on the title lines that did not fit (`cut`, from
/// [`TitleSection::place`]); empty when all did.
pub(super) fn titles_cut_note(cut: &[String]) -> String {
    if cut.is_empty() {
        return String::new();
    }
    let mut out = "Title lines that did not fit the budget:\n".to_owned();
    for line in cut {
        out.push_str(line);
        out.push('\n');
    }
    out
}

impl Store {
    /// The to-do items the start of a session lists as titles, and how
    /// many there are in all (#95): the to-do list as `todo` shows it
    /// ([`Store::todo_view`]: the worktree's focus applies, #167), most
    /// urgent first, then oldest, its items cut at `START_TODO_MIN` or
    /// after the last P0/P1 item, whichever is later; the count is of the
    /// items before the cut. What the focus left out (`outside`) comes from
    /// the same read of the list: counted from a second one, which another
    /// session can change in between, it could be fewer than the items the
    /// first one kept (the subtraction overflowed) or name items that are
    /// not there (#417). `nomd web` shows the same (#98).
    pub fn start_todo(&self) -> Result<(TodoView, usize)> {
        let mut view = self.todo_view(&[], false, false)?;
        let total = view.items.len();
        let urgent = view.items.iter().take_while(|i| i.priority <= 1).count();
        view.items.truncate(START_TODO_MIN.max(urgent));
        Ok((view, total))
    }

    /// The title sections of the start of a session, with their headings and
    /// lines: the rules that are not `always` (#170); the items in progress,
    /// awaiting review, waiting on the owner and waiting on something outside
    /// (#591), each line with how long it has been so (#119); then
    /// `start_todo`, one line on how many items the focus leaves out (#167)
    /// and one on those waiting on another item (#120).
    pub(super) fn start_titles(&self) -> Result<Vec<TitleSection>> {
        let by_status = |status: Status| -> Result<Vec<TitleLine>> {
            self.list_items(&ItemFilter {
                statuses: vec![status],
                ..ItemFilter::default()
            })?
            .iter()
            .map(|i| {
                let line = format!("{}  ({})", render::item_line(i), self.status_since(i)?);
                Ok(TitleLine::Entry(Target::Item(i.id), line))
            })
            .collect()
        };
        let (view, total) = self.start_todo()?;
        let shown = view.items.len();
        let what = if view.focus.is_empty() {
            "todo".to_owned()
        } else {
            format!("todo in this worktree's focus: {}", view.focus.join(", "))
        };
        let heading = if shown == total {
            format!("{what} (titles of all {shown})")
        } else {
            format!(
                "{what} (titles of the {shown}/{total} most relevant: most urgent, then oldest; \
                 call todo for the rest)"
            )
        };
        let mut todo: Vec<TitleLine> = view
            .items
            .iter()
            .map(|i| TitleLine::Entry(Target::Item(i.id), render::item_line(i)))
            .collect();
        if view.outside > 0 {
            let outside = view.outside;
            todo.push(TitleLine::Summary(
                format!("outside the focus: {outside} more (todo with all topics lists them)"),
                "the line of the to-do items outside the focus: todo with all topics lists them",
            ));
        }
        let waiting = render::waiting_line(&self.waiting_on_items()?);
        if !waiting.is_empty() {
            todo.push(TitleLine::Summary(
                waiting.trim_end().to_owned(),
                "the line of the items waiting on another item: todo ends with it",
            ));
        }
        // Rules that are not `always` come whole only when a message points
        // at them, which misses most of the moments they are for (#170): one
        // line each at the start says they exist.
        let rules: Vec<TitleLine> = self
            .list_rules(false)?
            .iter()
            .filter(|r| !r.always)
            .map(|r| TitleLine::Entry(Target::Rule(r.id), rule_index_line(r)))
            .collect();
        Ok(vec![
            TitleSection {
                heading: "other rules (the start of each: list_rules for the whole text; a \
                          message about one brings it)"
                    .into(),
                lines: rules,
                what: "other rule(s)",
                list: "list_rules has them",
            },
            TitleSection {
                heading: "in progress (titles only: call show for an item's details)".into(),
                lines: by_status(Status::InProgress)?,
                what: "item(s) in progress",
                list: "list_items with status in_progress lists them",
            },
            TitleSection {
                heading: "awaiting review (another conversation approves or returns each: \
                          start with review takes one)"
                    .into(),
                lines: by_status(Status::Review)?,
                what: "item(s) awaiting review",
                list: "list_items with status review lists them",
            },
            TitleSection {
                heading: "waiting on the owner (show the question and its alternatives to the \
                          owner, and record the answer)"
                    .into(),
                lines: by_status(Status::AwaitingOwner)?,
                what: "item(s) waiting on the owner",
                list: "list_items with status awaiting_owner lists them",
            },
            TitleSection {
                heading: "waiting on something outside".into(),
                lines: by_status(Status::Blocked)?,
                what: "item(s) waiting on something outside",
                list: "list_items with status blocked lists them",
            },
            TitleSection {
                heading,
                lines: todo,
                what: "to-do item(s)",
                list: "call todo to list them",
            },
        ])
    }

    /// When the item got its current status, and how long ago:
    /// `since 2026-12-06, 2 days` (#119). From its last status change not
    /// reverted, else its creation.
    fn status_since(&self, i: &Item) -> Result<String> {
        let at: String = self.connection().query_row(
            "SELECT COALESCE((SELECT at FROM events
                               WHERE target_type = 'item' AND target_id = ?1
                                 AND field = 'status' AND reverted_at IS NULL
                               ORDER BY id DESC LIMIT 1), ?2)",
            params![i.id.to_string(), i.created_at],
            |r| r.get(0),
        )?;
        Ok(format!(
            "since {}, {}",
            &at[..at.len().min(10)],
            self.age(&at)?
        ))
    }

    /// How long ago a stored time was, coarse: `under an hour`, `5 hours`,
    /// `1 day`, `12 days`.
    pub fn age(&self, at: &str) -> Result<String> {
        let hours: f64 = self
            .connection()
            .query_row(
                "SELECT (julianday('now') - julianday(?1)) * 24",
                [at],
                |r| r.get::<_, Option<f64>>(0),
            )?
            .unwrap_or(0.0);
        Ok(match hours {
            h if h < 1.0 => "under an hour".to_owned(),
            h if h < 2.0 => "1 hour".to_owned(),
            h if h < 24.0 => format!("{} hours", h as i64),
            h if h < 48.0 => "1 day".to_owned(),
            h => format!("{} days", (h / 24.0) as i64),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Kind;

    /// Another session changes an item of the focus right after the start
    /// of a session read the to-do list (#417): a trace on its connection
    /// writes from a second one when the statement after that read begins,
    /// so any later read of the list sees the change. What the focus left
    /// out comes from the read the titles come from: counted from a second
    /// read, an item leaving the list made the `usize` subtraction
    /// overflow, and one coming back showed as "outside the focus: 1 more"
    /// with every item in the focus. Data that holds still between the
    /// reads (`tests/focus.rs`) tells neither apart from one read.
    #[test]
    fn start_titles_counts_outside_the_focus_from_the_same_read() {
        use rusqlite::trace::{TraceEvent, TraceEventCodes};
        use std::sync::{Arc, Mutex};

        let actor = crate::Actor {
            worktree: Some("/repo/main".into()),
            ..crate::Actor::default()
        };
        // Whether the item leaves the list (open -> in_progress) or comes
        // back to it (in_progress -> open) between the reads.
        for leaves in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("state.db");
            let mut s = Store::open(&db, actor.clone()).unwrap();
            let seen = s.list_topics().unwrap().0;
            s.create_topic(
                crate::topics::NewTopic {
                    name: "parser".into(),
                    description: "Lexer, parser and syntax errors of the input".into(),
                    seen_version: Some(seen),
                    ..Default::default()
                },
                &crate::topics::NoJudge,
            )
            .unwrap();
            let ids: Vec<i64> = ["Fix the lexer", "Parse the flags", "Report the column"]
                .into_iter()
                .map(|title| {
                    let mut new = crate::NewItem::new(Kind::Task, title);
                    new.tags = vec!["parser".into()];
                    s.create_item(new).unwrap()
                })
                .collect();
            s.set_focus(&["parser".into()]).unwrap();
            let moved = ids[1];
            if !leaves {
                s.set_status(moved, Status::InProgress, None).unwrap();
            }

            // The other session, and what its write gave (once).
            let mut other = Store::open(&db, actor.clone()).unwrap();
            let to = if leaves {
                Status::InProgress
            } else {
                Status::Open
            };
            let wrote: Arc<Mutex<Vec<String>>> = Arc::default();
            let log = Arc::clone(&wrote);
            let mut read = false;
            s.connection_mut()
                .trace_v2(
                    TraceEventCodes::SQLITE_TRACE_STMT,
                    Some(move |event: TraceEvent<'_>| {
                        let TraceEvent::Stmt(_, sql) = event else {
                            return;
                        };
                        let mut log = log.lock().unwrap();
                        if read && log.is_empty() {
                            log.push(format!("{:?}", other.set_status(moved, to, None)));
                        }
                        read |= sql.contains("FROM todo i WHERE i.status = 'open'");
                    }),
                )
                .unwrap();
            let sections = s.start_titles().unwrap();
            s.connection_mut()
                .trace_v2(TraceEventCodes::empty(), None::<fn(TraceEvent<'_>)>)
                .unwrap();
            assert_eq!(*wrote.lock().unwrap(), ["Ok(())"], "leaves: {leaves}");
            assert_eq!(s.get_item(moved).unwrap().status, to, "leaves: {leaves}");

            // The titles are those of the read before the change, and no
            // line says anything is outside the focus.
            let todo = sections.last().unwrap();
            let mut shown = Vec::new();
            let mut summaries = Vec::new();
            for line in &todo.lines {
                match line {
                    TitleLine::Entry(target, _) => shown.push(target.parts()),
                    TitleLine::Summary(text, _) => summaries.push(text.as_str()),
                }
            }
            let before: Vec<i64> = if leaves {
                ids.clone()
            } else {
                vec![ids[0], ids[2]]
            };
            let items: Vec<_> = before.iter().map(|&id| ("item", id)).collect();
            assert_eq!(shown, items, "leaves: {leaves}");
            assert_eq!(
                todo.heading,
                format!(
                    "todo in this worktree's focus: parser (titles of all {})",
                    before.len()
                )
            );
            assert!(summaries.is_empty(), "leaves: {leaves}: {summaries:?}");
        }
    }
}
