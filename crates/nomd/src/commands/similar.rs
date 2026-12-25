//! `nomd similar`: what the checks of a change would find, with how sure the
//! judge is of each; with no judge, what is close in words.

use anyhow::{Result, anyhow, bail};
use nomd_core::render::one_line;
use nomd_core::{ItemPatch, Kind, Store};

use crate::output::{out, outln};
use crate::similar::{
    CONFLICT_MIN, Candidates, Contradictions, Found, New, OBJECTIVE_MIN, RELATED_MIN, SAME_MIN,
    SimilarJudge, candidates, check, edited, from_env, new_rule, rule_start, unknown_judge,
};

/// Heads the items that bear on the one asked about (#238).
const BEARING: &str = "bearing on it, any kind:";

/// Heads what the one asked about may diverge from (#494, #515).
const DIVERGING: &str = "diverging from it (a decision or a note), decisions, notes and rules:";

/// `nomd similar`: of item `id`; of it with `title` or `body` as its new text,
/// for a decision; of a new item of `kind`; or of a new `rule`.
pub(super) fn run(
    store: &mut Store,
    id: Option<i64>,
    kind: Kind,
    title: Option<String>,
    body: Option<String>,
    rule: Option<String>,
) -> Result<()> {
    if let Some(text) = rule {
        store.check_new_rule("project", &text, false, &[])?;
        let judge = from_env();
        return contradicted(new_rule(store, &text, true), judge.as_deref());
    }
    let (kind, title, body) = match id {
        Some(id) if title.is_some() || body.is_some() => {
            return of_edit(store, id, title, body);
        }
        Some(id) => {
            let i = store.get_item(id)?;
            (i.kind, i.title, i.body)
        }
        None => (kind, title.unwrap_or_default(), body),
    };
    let new = New {
        kind,
        title: &title,
        body: body.as_deref(),
    };
    match from_env() {
        Some(judge) => {
            let found = check(store, judge.as_ref(), &new, id)
                .map_err(|e| anyhow!("the check did not run: {e}"))?;
            say_found(&found);
        }
        None => {
            say_close(&candidates(store, &new, id)?);
            out!("{}", unknown_judge(kind));
            outln!("(no judge: close in words only)");
        }
    }
    Ok(())
}

/// Of decision `id` with a new `title` or `body`: what it would contradict.
fn of_edit(store: &mut Store, id: i64, title: Option<String>, body: Option<String>) -> Result<()> {
    let patch = ItemPatch {
        title,
        body: body.map(Some),
        ..Default::default()
    };
    let Some(check) = edited(store, id, &patch, true)? else {
        bail!(
            "an id takes --title or --body only for a live decision, with a text other than the \
             one it has"
        );
    };
    let judge = from_env();
    if judge.is_some() {
        store.check_update(id, &patch)?;
    }
    contradicted(check, judge.as_deref())
}

/// Of a new rule or an edited decision: what it diverges from or contradicts, as
/// `rule add` and `update` ask (#515); with no judge, what is close to it in
/// words, as for an item (#809).
fn contradicted(check: Contradictions, judge: Option<&dyn SimilarJudge>) -> Result<()> {
    if judge.is_none() {
        let (c, note) = check
            .close()
            .map_err(|e| anyhow!("the search did not run: {e}"))?;
        if c.conflict.is_empty() && c.rules.is_empty() {
            outln!("(nothing alike)");
        }
        say_close_conflicts(&c);
        out!("{note}");
        outln!("(no judge: close in words only)");
        return Ok(());
    }
    match check.read(judge).found {
        Ok(found) => {
            if found.conflict.is_empty() && found.rule_conflict.is_empty() {
                outln!("(nothing alike)");
            }
            say_conflicts(&found);
            say_unanswered(&found);
            Ok(())
        }
        Err(why) => bail!(
            "the check did not run: {}",
            why.unwrap_or_else(|| "no judge".to_owned())
        ),
    }
}

/// What is said of an entry the judge is `p` sure of: `what`, from `min` on.
fn mark(p: f64, min: f64, what: &'static str) -> &'static str {
    if p >= min { what } else { "" }
}

/// What the judge read, with how sure it is of each.
fn say_found(found: &Found) {
    let diverging = !found.conflict.is_empty() || !found.rule_conflict.is_empty();
    if found.judged.is_empty()
        && found.related.is_empty()
        && !diverging
        && found.objective.is_none()
    {
        outln!("(nothing alike)");
    }
    for (i, p) in &found.judged {
        let same = mark(*p, SAME_MIN, "  same");
        outln!("#{} {p:.2} {}{same}", i.id, one_line(&i.title));
    }
    if !found.related.is_empty() {
        outln!("{BEARING}");
    }
    for (i, p) in &found.related {
        let related = mark(*p, RELATED_MIN, "  related");
        outln!(
            "#{} {p:.2} {}: {}{related}",
            i.id,
            i.kind,
            one_line(&i.title)
        );
    }
    if diverging {
        outln!("{DIVERGING}");
    }
    say_conflicts(found);
    if let Some((_, p)) = &found.objective {
        let diverges = mark(*p, OBJECTIVE_MIN, "  diverges: a question to the owner");
        outln!("the project objective {p:.2}{diverges}");
    }
    say_unanswered(found);
}

/// The lines of what was read as contradicted.
fn say_conflicts(found: &Found) {
    for (i, p) in &found.conflict {
        let contradicts = mark(*p, CONFLICT_MIN, "  contradicts");
        outln!(
            "#{} {p:.2} {}: {}{contradicts}",
            i.id,
            i.kind,
            one_line(&i.title)
        );
    }
    for (r, p) in &found.rule_conflict {
        let contradicts = mark(*p, CONFLICT_MIN, "  contradicts");
        outln!(
            "R{} {p:.2} rule: {}{contradicts}",
            r.id,
            rule_start(&r.text)
        );
    }
}

/// What the judge gave no answer on.
fn say_unanswered(found: &Found) {
    if !found.unanswered.is_empty() {
        outln!("not answered: {}", found.unanswered.join(", "));
    }
}

/// What is close in words, with no judge to say more.
fn say_close(c: &Candidates) {
    let diverging = !c.conflict.is_empty() || !c.rules.is_empty();
    if c.same.is_empty() && c.related.is_empty() && !diverging && c.objective.is_none() {
        outln!("(nothing alike)");
    }
    for i in &c.same {
        outln!("#{} {}", i.id, one_line(&i.title));
    }
    if !c.related.is_empty() {
        outln!("{BEARING}");
    }
    for i in &c.related {
        outln!("#{} {}: {}", i.id, i.kind, one_line(&i.title));
    }
    if diverging {
        outln!("{DIVERGING}");
    }
    say_close_conflicts(c);
    if c.objective.is_some() {
        outln!("the project objective");
    }
}

/// The lines of what may be contradicted.
fn say_close_conflicts(c: &Candidates) {
    for i in &c.conflict {
        outln!("#{} {}: {}", i.id, i.kind, one_line(&i.title));
    }
    for r in &c.rules {
        outln!("R{} rule: {}", r.id, rule_start(&r.text));
    }
}
