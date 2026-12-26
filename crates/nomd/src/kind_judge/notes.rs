//! The notes the answer to a creation adds, for the agent to decide on.

use nomd_core::Kind;
use nomd_core::topics::MAX_TAGS_PER_ITEM;

use super::asked::holding;
use super::{INSIDE, Opinion, Reading, definition};
use crate::via::Via;

/// Probability from which another kind is suggested. Measured on
/// 10/12/2026 with this project's 233 items, whose kinds are known, each
/// sent whole, in two runs (Jev varies by about 0.05): from 0.75, 4 to 5
/// items get a note, among them the debts #40 and #68 and the task #150,
/// all defects; from 0.8, 2. Read on the whole text, the kind is less sure
/// than on its start (more subjects in it), hence the lower bar.
const KIND_MIN: f64 = 0.75;
/// Probability from which an item is read as holding another one. Measured
/// on 11/12/2026 with this project's 233 items sent whole, in two runs (the
/// answers moved by 0.02 on average), with the question's yes and no
/// spelled out ([`holding`]); share of each kind flagged:
///
/// | item \ holds | task | bug   | debt | decision |
/// |--------------|------|-------|------|----------|
/// | task (96)    | —    | 3%    | 1%   | 23%      |
/// | bug (36)     | 0-2% | —     | 0%   | 19-22%   |
/// | debt (7)     | 0%   | 0%    | —    | 14%      |
/// | decision (66)| 0%   | 0%    | 0%   | —        |
/// | note (28)    | 0%   | 7%    | 0%   | 3%       |
///
/// 39 of the 233 items (17%) get a note, the ones read were real: the notes
/// #151 and #152, reports of a test, hold bugs; the task #44 a bug and a
/// debt. A decision inside work: the owner holds about a third of work as
/// right (#235), the judge exists to split them; the work that did fix a
/// rule came at 0.91-0.97. A note inside an item was asked too and left
/// out: 40% of all items, mostly a decision's own why or a task's context.
const ALSO_MIN: f64 = 0.85;
/// Probability from which the topic the judge reads an item as mainly
/// about is said to be missing from its tags. Measured on 11/12/2026 with
/// this project's 214 live items and 15 topics: from 0.8, 11 tagged items
/// (5%) miss the topic read, and the ones read were right (#43, the README
/// count of tools, without `documentacao`; #132 and #225, the schema,
/// without `banco`); from 0.6, 18, more of them second subjects. An item
/// with no topic is always told, with the judge's pick. Asked in the same
/// request as the kind (11/12/2026, 216 items, two grouped runs against
/// one with each part alone): the answers moved no more than between two
/// runs (topic 0.004 against 0.003 on average; kind and the kinds inside
/// 0.011 and 0.019 both ways), and 205 of 216 items got the same notes,
/// against 204 between the two grouped runs.
const TOPIC_MIN: f64 = 0.8;

/// The lines the answer to the creation of item `id`, a `kind`, adds for what
/// the judge read before it existed ([`alongside`](super::alongside)): empty
/// when there is no judge or it reads the item as the agent did. `tags`: the
/// item's topics, as created; `via`: who reads them, for the calls they name
/// (#378).
pub fn second_opinion(reading: &Reading, id: i64, kind: Kind, tags: &[String], via: Via) -> String {
    match reading {
        None => String::new(),
        Some(Ok(o)) => notes(id, kind, o, tags, via),
        Some(Err(e)) => format!("note: the second opinion on the kind did not run: {e}\n"),
    }
}

/// The notes for one opinion ([`kind_judge`](super) says when each comes).
pub(super) fn notes(id: i64, kind: Kind, o: &Opinion, tags: &[String], via: Via) -> String {
    let mut out = String::new();
    let mut inside: Vec<(Kind, f64)> = o
        .inside
        .iter()
        .copied()
        .filter(|(k, p)| *k != kind && *p >= ALSO_MIN)
        .collect();
    if let Some(sure) = o.p.filter(|p| o.kind != kind && *p >= KIND_MIN) {
        if kind.is_work() && o.kind == Kind::Decision {
            // Work stays work: what the judge saw is the choice inside it.
            match inside.iter_mut().find(|(k, _)| *k == Kind::Decision) {
                Some((_, p)) => *p = p.max(sure),
                None => inside.push((Kind::Decision, sure)),
            }
        } else {
            out.push_str(&format!(
                "note: {} reads #{id} as a {}{}, not a {kind}: {}. If you agree, change it: \
                 {}.\n",
                o.by,
                o.kind,
                o.sure(o.p),
                definition(o.kind),
                via.set_kind(id, o.kind)
            ));
        }
    }
    for k in INSIDE {
        if let Some((_, p)) = inside.iter().find(|(i, _)| *i == k) {
            out.push_str(&inside_note(id, kind, o, (k, *p), via));
        }
    }
    out.push_str(&topic_note(id, o, tags, via));
    out.push_str(&unsaid_note(id, kind, o, tags));
    out
}

/// The note that item `id`, a `kind`, also holds a `k` of its own, read with
/// `p`.
fn inside_note(id: i64, kind: Kind, o: &Opinion, (k, p): (Kind, f64), via: Via) -> String {
    let (why, what) = match k {
        Kind::Decision => (
            format!(
                "a choice that must keep holding; recorded only inside a {kind}, it does not \
                 reach later work on the subject{}",
                if kind.is_work() {
                    " once this closes"
                } else {
                    ""
                }
            ),
            " (the choice and its why, from the conversation)",
        ),
        Kind::Bug => (
            format!("a defect of its own; inside a {kind} it is not tracked or fixed"),
            "",
        ),
        Kind::Debt => (
            format!("debt of its own; inside a {kind} it is never paid off"),
            "",
        ),
        _ => (
            format!(
                "a separate piece of work; inside a {kind} it is not started or closed on its own"
            ),
            "",
        ),
    };
    format!(
        "note: {} reads #{id} as also holding {}{}: {why}. Write it as its own item if it is \
         one: search first, and if a {k} already covers the subject, complement it ({}); if \
         not, {}{what}. Then {}.\n",
        o.by,
        holding(k).name,
        o.sure(Some(p)),
        via.update(),
        via.create(k),
        via.link(id, "related", format!("<that {k}>"))
    )
}

/// The note of what the judge did not say, if anything: what its answer
/// left out, and the numbers its readings came without (#782), only of a
/// reading other than the item's, the one a note takes.
fn unsaid_note(id: i64, kind: Kind, o: &Opinion, tags: &[String]) -> String {
    let mut unsaid = Vec::new();
    if o.kind != kind && o.p.is_none() {
        unsaid.push(format!("how sure it is that it is a {}", o.kind));
    }
    unsaid.extend(o.unanswered.iter().cloned());
    if let Some((topic, None)) = &o.topic
        && !tags.is_empty()
        && !tags.contains(topic)
    {
        unsaid.push(format!("how sure it is that it is mainly about {topic}"));
    }
    if unsaid.is_empty() {
        return String::new();
    }
    format!(
        "note: {} did not say of #{id}: {}. Look at it yourself.\n",
        o.by,
        unsaid.join("; ")
    )
}

/// The note on the item's topics, if any (see [`TOPIC_MIN`]).
fn topic_note(id: i64, o: &Opinion, tags: &[String], via: Via) -> String {
    let Some((topic, p)) = &o.topic else {
        return String::new();
    };
    if tags.is_empty() {
        let topics = match via {
            Via::Mcp => "list_topics",
            Via::Cli => "nomd topic ls",
        };
        return format!(
            "note: #{id} has no topic, and work on its subject finds items by topic; {} reads \
             it as about {topic}{}. Tag it: {}, or with the topic that fits ({topics}).\n",
            o.by,
            o.sure(*p),
            via.add_tag(id, topic)
        );
    }
    // With no number, [`unsaid_note`] says so.
    if p.is_none_or(|p| p < TOPIC_MIN) || tags.iter().any(|t| t == topic) {
        return String::new();
    }
    let room = if tags.len() >= MAX_TAGS_PER_ITEM {
        let remove = match via {
            Via::Mcp => "remove_tags",
            Via::Cli => "--remove",
        };
        format!(" (it has {MAX_TAGS_PER_ITEM} already: swap the one that fits least with {remove})")
    } else {
        String::new()
    };
    format!(
        "note: {} reads #{id} as mainly about {topic}{}, not among its topics ({}). If it is, \
         tag it: {}{room}.\n",
        o.by,
        o.sure(*p),
        tags.join(", "),
        via.add_tag(id, topic)
    )
}
