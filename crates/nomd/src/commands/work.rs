//! Work taken, and what waits on another conversation or on the owner.

use anyhow::Result;
use nomd_core::{Item, ItemFilter, Kind, OwnerAnswer, Status, Store, render};

use crate::changes::{self, given};
use crate::cli::ReviewCommand;
use crate::output::{out, outln};
use crate::via::Via;

/// `nomd start` (#215): claims the item and moves it to in_progress, then
/// shows it as `nomd show` does: in an agent's session, an item its
/// conversation already got comes as what changed since (#493). Without
/// an id, `tags`, `all_tags` and `all_topics` pick from the list as `todo`
/// reads them (#635); clap refuses them with an id. With `review`, takes
/// work in review to review it.
pub(super) fn start(
    store: &mut Store,
    id: Option<i64>,
    review: bool,
    tags: &[String],
    all_tags: bool,
    all_topics: bool,
) -> Result<()> {
    let holder = store.actor().holder();
    let id = if review {
        let id = match id {
            Some(id) => store.start_review(id, &holder)?,
            None => store.start_next_review(&holder, tags, all_tags)?,
        };
        outln!("{}\n", changes::review_taken_line(store, id)?);
        id
    } else {
        let id = match id {
            Some(id) => store.start_item(id, &holder)?,
            None => store.start_next(&holder, tags, all_tags, all_topics)?,
        };
        outln!("{}", changes::started_line(store, id, Via::Cli)?);
        id
    };
    let mark = store.event_mark()?;
    let text = store.show_text(id, render::History::from_flags(false, false), false)?;
    out!("{text}");
    store.record_pull(id, "nomd start", &text, mark)?;
    Ok(())
}

/// `nomd answer`: the owner's answer to an item waiting on them (#554),
/// or their go-ahead on one they told to wait (#664); without one, what
/// waits on them. An answer given blank is refused: showing the question
/// instead would look like it was recorded (#837).
pub(super) fn answer(
    store: &mut Store,
    id: Option<i64>,
    choice: Option<String>,
    text: Option<String>,
    release: bool,
    start: bool,
) -> Result<()> {
    let answered = choice.is_some() || text.is_some();
    let (choice, text) = (given(choice), given(text));
    let Some(id) = id else {
        let waiting = store.awaiting_owner()?;
        let told = store.owner_waits()?;
        if waiting.is_empty() && told.is_empty() {
            outln!("nothing waits on the owner");
        }
        for i in waiting.iter().chain(&told) {
            out!("{}", owner_question(i));
        }
        return Ok(());
    };
    if !release && choice.is_none() && text.is_none() {
        if answered {
            anyhow::bail!("the answer is empty: nothing was recorded on #{id}");
        }
        out!("{}", owner_question(&store.get_item(id)?));
        return Ok(());
    }
    let given = if release {
        OwnerAnswer::Release(text)
    } else {
        changes::owner_answer(choice.as_deref(), text)?
    };
    outln!("{}", changes::answer(store, id, &given, start)?);
    Ok(())
}

/// An item waiting on the owner: its line, the question, the
/// alternatives and how to answer; one they told to wait (#664), what it
/// waits on and how to release it.
fn owner_question(i: &Item) -> String {
    let mut out = format!(
        "#{} {}\n  {}\n",
        i.id,
        i.title,
        i.blocked_reason.as_deref().unwrap_or("")
    );
    if i.waits_for_owner_release() {
        out.push_str(&format!(
            "  release: nomd answer {} --release [--text \"...\"]\n",
            i.id
        ));
        return out;
    }
    for (n, c) in i.choices.iter().enumerate() {
        out.push_str(&format!("    {}\n", nomd_core::choice_line(n, c)));
    }
    out.push_str(&format!(
        "  answer: nomd answer {} LETTER [--text \"...\"], or nomd answer {} --text \"...\"\n",
        i.id, i.id
    ));
    out
}

/// `nomd review`: shows or sets the kinds that need review (#553).
pub(super) fn review(store: &mut Store, action: Option<ReviewCommand>) -> Result<()> {
    let kinds = match action {
        None => store.review_kinds()?,
        Some(ReviewCommand::Off) => store.set_review_kinds(&[])?,
        Some(ReviewCommand::On { kinds }) if kinds.is_empty() => {
            store.set_review_kinds(&[Kind::Task, Kind::Bug, Kind::Debt])?
        }
        Some(ReviewCommand::On { kinds }) => store.set_review_kinds(&kinds)?,
    };
    if kinds.is_empty() {
        outln!("review: off (work is done from in progress)");
    } else {
        let names: Vec<&str> = kinds.iter().map(|k| k.as_str()).collect();
        outln!(
            "review: required for {} (done only out of review, approved by another \
             conversation or the owner)",
            names.join(", ")
        );
    }
    let waiting = store.list_items(&ItemFilter {
        statuses: vec![Status::Review],
        ..ItemFilter::default()
    })?;
    if !waiting.is_empty() {
        outln!("in review:");
        out!("{}", render::item_list(&waiting));
    }
    Ok(())
}
