//! `nomd round promote`: items made of the confirmed candidates, with the
//! judge of what is already recorded (`similar`), which no other command of a
//! round calls. A dry run asks no one, and checks each item as its creation
//! would (a secret above all) and how close the candidates are to each other,
//! without writing.

use anyhow::{Result, bail};
use nomd_core::render::one_line;
use nomd_core::rounds::{Candidate, Verdict};
use nomd_core::text::ids;
use nomd_core::{Kind, NewItem, Store};

use super::{WARN_MAX, line};
use crate::output::{out, outln};
use crate::similar::{self, Act, Found, SimilarJudge};
use crate::via::Via;

/// `nomd round promote`: see
/// [`RoundCommand::Promote`](super::RoundCommand::Promote).
pub(super) fn promote(store: &mut Store, round: i64, dry_run: bool) -> Result<()> {
    let r = store.round(round)?;
    if r.closed_at.is_some() {
        bail!(
            "{} {round} is closed: nothing more is promoted from it",
            r.kind.round_name()
        );
    }
    let all = store.candidates(round, None)?;
    // The items the round already made: the judge reading one as the same
    // thing as another of the round is no reason to leave it out (the
    // closeness of siblings is the triage's, before the verdicts).
    let mut siblings: Vec<i64> = all.iter().filter_map(|c| c.item_id).collect();
    let to: Vec<&Candidate> = all.iter().filter(|c| c.is_to_promote()).collect();
    if to.is_empty() {
        outln!(
            "nothing to promote in round {round}: {} promoted already, no confirmed candidate \
             left",
            siblings.len()
        );
        return Ok(());
    }
    let judge = if dry_run { None } else { similar::from_env() };
    if !dry_run {
        out!("{}", similar::unknown_judge(Kind::Task));
    }
    let (mut made, mut left) = (0, 0);
    for c in to {
        let item = store.promotion_item(c)?;
        if let Err(e) = store.check_new_item(&item) {
            outln!("C{} not promoted: {e}", c.id);
            left += 1;
        } else if dry_run {
            say_would_become(store, c, &item)?;
            made += 1;
        } else if let Some(id) = promote_one(store, judge.as_deref(), c, item, &siblings) {
            siblings.push(id);
            made += 1;
        } else {
            left += 1;
        }
    }
    if dry_run {
        outln!(
            "dry run: {made} would be promoted, {left} would not; nothing was written and no \
             judge was asked"
        );
    } else {
        outln!(
            "promoted {made}{}",
            if left > 0 {
                format!(
                    "; {left} not (above): settle them and promote again, what is promoted is \
                     not promoted twice"
                )
            } else {
                String::new()
            }
        );
    }
    Ok(())
}

/// The item a candidate becomes: its kind, its priority, its topics and its
/// title.
fn becomes(item: &NewItem) -> String {
    let topics = if item.tags.is_empty() {
        "no topic".to_owned()
    } else {
        item.tags.join(", ")
    };
    format!(
        "{} P{} [{topics}]: {}",
        item.kind,
        item.priority,
        one_line(&item.title)
    )
}

/// What the promotion of `c` would make, and the candidates close to it that
/// are still to settle.
fn say_would_become(store: &Store, c: &Candidate, item: &NewItem) -> Result<()> {
    let to: Vec<String> = (c.cites.iter().map(|i| format!("#{i}")))
        .chain(c.related.iter().map(|i| format!("C{i}")))
        .collect();
    let under = match item.parent_id {
        Some(parent) => format!(" (under #{parent})"),
        None => String::new(),
    };
    let related = if to.is_empty() {
        String::new()
    } else {
        format!(" (related: {})", to.join(", "))
    };
    outln!("C{} -> {}{under}{related}", c.id, becomes(item));
    for close in store.similar_candidates(c.id, WARN_MAX)? {
        let gone = matches!(
            close.candidate.verdict,
            Some(Verdict::Refuted | Verdict::Duplicate)
        ) || c.related.contains(&close.candidate.id);
        if close.alike && !gone {
            outln!(
                "  close in words to {} (the same finding? nomd round verdict {} \
                 duplicate --of {})",
                line(&close.candidate),
                c.id,
                close.candidate.id
            );
        }
    }
    Ok(())
}

/// Makes `c` the item `item`, unless the judge or the write refuses it, and
/// says which. The item's id, or `None` for one left out.
fn promote_one(
    store: &mut Store,
    judge: Option<&dyn SimilarJudge>,
    c: &Candidate,
    item: NewItem,
    siblings: &[i64],
) -> Option<i64> {
    let (found, objective) = judged(store, judge, c, &item, siblings)?;
    let (becomes, parent) = (becomes(&item), item.parent_id);
    // The candidate as read when its item was made and judged: changed
    // since (a verdict given again meanwhile), it is refused, and the
    // next promote makes it from what it is then. A decision is checked
    // against the objective in the same write (#668).
    let objective = objective.as_ref().map(|o| o.as_deref());
    match similar::promote(store, c, item, &found, objective) {
        Ok((p, asked)) => {
            let linked = if p.linked.is_empty() {
                String::new()
            } else {
                format!(", related to {}", ids("#", &p.linked))
            };
            outln!("C{} -> #{} {becomes}{linked}", c.id, p.item);
            let asked = similar::Created { id: p.item, asked };
            out!("{}", asked.objective_note(Via::Cli));
            // What a decision or a note contradicts, asked in the same
            // request (#494, #515): the links leave it out.
            out!("{}", found.conflicts(p.item, Via::Cli));
            let tied: Vec<i64> = p.linked.iter().copied().chain(parent).collect();
            out!("{}", found.links(p.item, &tied, Via::Cli));
            Some(p.item)
        }
        Err(e) => {
            // The objective's refusal names itself: not twice.
            let e = e.to_string();
            let why = e.strip_prefix("not promoted: ").unwrap_or(&e);
            outln!("C{} not promoted: {why}", c.id);
            None
        }
    }
}

/// What the judge reads of `item`, the one `c` becomes, and for a decision the
/// objective it was given (#668), which the write compares with the one it
/// reads (review of 39a57ad: not one read again after the judge, which may
/// have been cleared meanwhile and let the decision through unchecked). `None`
/// for a candidate left out, and why is said: it is the same thing as what is
/// already recorded, the items of `siblings` aside, or a decision that no
/// judge could read against the objective.
fn judged(
    store: &Store,
    judge: Option<&dyn SimilarJudge>,
    c: &Candidate,
    item: &NewItem,
    siblings: &[i64],
) -> Option<(Found, Option<Option<String>>)> {
    let Some(judge) = judge else {
        return Some((Found::default(), None));
    };
    let ask = similar::New::of(item);
    // A decision that diverges from the objective is the owner's to settle
    // (#668), a promoted one too: one the judge could not read against it
    // waits, confirmed, for the next promote.
    let waits = |why: &str| {
        outln!(
            "C{} {}",
            c.id,
            similar::objective_not_run(why, Act::Promote)
        );
        None
    };
    let candidates = match similar::candidates(store, &ask, None) {
        Ok(candidates) => candidates,
        // The search that fails is this candidate's check failing, not the
        // promote's (review of abed461). The judge was given no objective: a
        // decision waits while the project has one; with none it goes as
        // another kind does, and the write, which reads the objective again,
        // puts it to the owner if one was set meanwhile (no judge read it).
        Err(e) => {
            let e = e.to_string();
            if item.kind == Kind::Decision {
                match store.objective() {
                    Ok(Some(_)) => return waits(&e),
                    Ok(None) => {}
                    Err(why) => {
                        outln!("C{} not promoted: {why}", c.id);
                        return None;
                    }
                }
            }
            out!("{}", similar::not_run(item.kind, &e));
            return Some((Found::default(), None));
        }
    };
    let objective = candidates.objective_given(item.kind);
    match similar::judge(judge, &ask, candidates) {
        Ok(found) => {
            if says_same(&found, c, siblings) {
                return None;
            }
            Some((found, objective))
        }
        Err(e) if matches!(objective, Some(Some(_))) => waits(&e),
        Err(e) => {
            out!("{}", similar::not_run(item.kind, &e));
            Some((Found::default(), objective))
        }
    }
}

/// Whether the judge reads `c` as the same thing as what is already recorded,
/// not counting what its verdict names (`--not-same-as`) and the items of
/// `siblings`; says so, with what to do.
fn says_same(found: &Found, c: &Candidate, siblings: &[i64]) -> bool {
    let not_same = [&c.not_same_as[..], siblings].concat();
    let Some((first, _)) = found.repeated(&not_same).next() else {
        return false;
    };
    let first = first.id;
    let same: Vec<String> = found
        .repeated(&not_same)
        .flat_map(|(i, p)| {
            similar::recorded(i, *p, Via::Cli)
                .lines()
                .map(|l| format!("  {l}"))
                .collect::<Vec<_>>()
        })
        .collect();
    outln!(
        "C{} not promoted: Jev reads it as the same thing as what is already \
         recorded in\n{}\n  If it is, it belongs there: nomd round verdict {} \
         duplicate --item {first}, and what is new goes into #{first} (nomd \
         update {first} --append --body \"...\"). If it is something else: \
         nomd round verdict {} confirmed --not-same-as {first}, then promote \
         again.",
        c.id,
        same.join("\n"),
        c.id,
        c.id
    );
    true
}
