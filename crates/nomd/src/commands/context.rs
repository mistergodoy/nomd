//! `nomd context`: what the hooks would inject, and what the relevance judge
//! leaves out of it.

use std::path::Path;
use std::time::Instant;

use anyhow::{Result, bail};
use nomd_core::context::{Context, DEFAULT_COUNTER, PROMPT_BUDGET, RelevanceJudge, START_BUDGET};
use nomd_core::{Store, git};

use crate::judge::Which;
use crate::output::{out, outln};
use crate::relevance;

/// The judge `--judge` names, or the environment's. One asked for by name
/// runs or the command fails: the mechanical selection in its place would
/// read as the judge keeping everything (#377).
fn judge_named(name: Option<&str>) -> Result<Option<Box<dyn RelevanceJudge>>> {
    let Some(name) = name else {
        return Ok(relevance::from_env());
    };
    let which = match name {
        "jev" => Which::Jev,
        "claude" => Which::Claude,
        _ => return Ok(None),
    };
    match relevance::named(which) {
        Ok(judge) => Ok(Some(judge)),
        Err(e) => bail!("--judge {name}: {e}"),
    }
}

/// `nomd context --claim`: what the MCP tool `claim` would list for item
/// `id`, which is not claimed.
pub(super) fn of_claim(store: &mut Store, id: i64, judge: Option<&str>) -> Result<()> {
    // Clap only sees that --judge has --prompt or --claim: a requirement
    // on a value is waived when the argument it asks for conflicts with
    // one given, as --prompt with --claim.
    if judge == Some("compare") {
        bail!("--judge compare works with --prompt only; with --claim, use jev, claude or off");
    }
    let judge = judge_named(judge)?;
    let ctx = store.context_related(id, "MCP claim", &DEFAULT_COUNTER, judge.as_deref())?;
    say_left_out(&ctx);
    if ctx.text.is_empty() {
        outln!("(no related decision or note)");
    } else {
        out!("{}", ctx.text);
    }
    Ok(())
}

/// `nomd context`: that of the message `prompt`, sent in `dir`; without one,
/// that of the start of a session.
pub(super) fn of_message(
    store: &mut Store,
    prompt: Option<&str>,
    budget: Option<usize>,
    judge: Option<&str>,
    dir: &Path,
) -> Result<()> {
    let ctx = match prompt {
        None => store.context_start(budget.unwrap_or(START_BUDGET), &DEFAULT_COUNTER)?,
        Some(prompt) => {
            let budget = budget.unwrap_or(PROMPT_BUDGET);
            if judge == Some("compare") {
                return compare_judges(store, prompt, dir, budget);
            }
            let judge = judge_named(judge)?;
            let changed = git::changed_files(dir);
            let ctx = store.context_prompt_with(
                prompt,
                &changed,
                budget,
                &DEFAULT_COUNTER,
                judge.as_deref(),
            )?;
            say_left_out(&ctx);
            ctx
        }
    };
    if ctx.text.is_empty() {
        outln!("(nothing to inject)");
    } else {
        out!("{}", ctx.text);
        outln!(
            "-- ~{} tokens, {} in full, {} as titles",
            ctx.tokens,
            ctx.injected,
            ctx.indexed
        );
    }
    Ok(())
}

/// Says on stderr what the relevance judge left out of `ctx`, or that it
/// failed.
fn say_left_out(ctx: &Context) {
    if let Some(e) = &ctx.judge_error {
        eprintln!("nomd: the relevance judge failed, nothing was left out: {e}");
    } else if !ctx.dropped.is_empty() {
        eprintln!(
            "nomd: left out by the relevance judge: {}",
            ctx.dropped.join(" ")
        );
    }
}

/// `nomd context --prompt ... --judge compare`: the mechanical selection,
/// then what each judge keeps of the entries sent to it, and its time.
fn compare_judges(store: &mut Store, prompt: &str, dir: &Path, budget: usize) -> Result<()> {
    let changed = git::changed_files(dir);
    let plain = store.context_prompt(prompt, &changed, budget, &DEFAULT_COUNTER)?;
    outln!(
        "off    {:>7}  ~{} tokens injected, {} in full, {} as titles",
        "",
        plain.tokens,
        plain.injected,
        plain.indexed
    );
    // Each with the model the hook would give it (#377).
    let judges = [
        ("jev", relevance::named(Which::Jev)),
        ("haiku", relevance::named(Which::Claude)),
    ];
    let mut judged_shown = false;
    for (name, judge) in &judges {
        let judge = match judge {
            Ok(judge) => judge,
            Err(e) => {
                outln!("{name:<6} unavailable: {e}");
                continue;
            }
        };
        let start = Instant::now();
        let ctx = store.context_prompt_with(
            prompt,
            &changed,
            budget,
            &DEFAULT_COUNTER,
            Some(judge.as_ref()),
        )?;
        let secs = start.elapsed().as_secs_f64();
        if ctx.asked.is_empty() {
            outln!("judged: (nothing: no entry came only from weak signals)");
            return Ok(());
        }
        // Both judges get the same entries: listed once, before the first
        // that ran (Haiku's when Jev is unavailable).
        if !judged_shown {
            outln!("judged: {}", ctx.asked.join(" "));
            judged_shown = true;
        }
        match &ctx.judge_error {
            Some(e) => outln!("{name:<6} {secs:>5.1} s  failed: {e}"),
            None => {
                outln!(
                    "{name:<6} {secs:>5.1} s  keeps: {}  (~{} tokens injected)",
                    if ctx.kept.is_empty() {
                        "-".to_owned()
                    } else {
                        ctx.kept.join(" ")
                    },
                    ctx.tokens
                );
            }
        }
    }
    Ok(())
}
