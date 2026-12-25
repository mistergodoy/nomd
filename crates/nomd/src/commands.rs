//! What each command does on the database.

use std::path::Path;

use anyhow::{Context, Result, bail};
use nomd_core::import::file_ref;
use nomd_core::{
    ItemFilter, ItemPatch, Kind, NewItem, RefKind, Status, Store, git, location, mdarchive, mdrefs,
    render,
};

use super::cli::{
    BranchCommand, Command, MdCommand, ReviewCommand, RuleCommand, TopicCommand, UpdateArgs,
    choice_from_line,
};
use super::output::{out, outln};
use super::similar::{self, Via};
use super::{
    admin, codex, eval, harness, hook, judge, kind_judge, mcp, priority_judge, relevance, round,
    summary, upkeep, watch,
};

/// The alternatives of `nomd status awaiting_owner`, those whose letters
/// `--wait` gives marked as deferring the item (#595).
fn with_waits(
    choices: impl Iterator<Item = nomd_core::Choice>,
    waits: &[String],
) -> Result<Vec<nomd_core::Choice>> {
    let mut choices: Vec<nomd_core::Choice> = choices.collect();
    let last = nomd_core::Choice::letter(choices.len().clamp(1, 26) - 1);
    for w in waits {
        let c = nomd_core::Choice::index(w)
            .and_then(|i| choices.get_mut(i))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "--wait takes the letter of one of the alternatives given with --choice \
                     (a to {last}), not {w:?}"
                )
            })?;
        c.wait = true;
    }
    Ok(choices)
}

/// `nomd answer`: the owner's answer to an item waiting on them (#554),
/// or their go-ahead on one they told to wait (#664); without one, what
/// waits on them. Out of `run`, whose frame is already large.
fn answer_owner(
    store: &mut Store,
    id: Option<i64>,
    choice: Option<String>,
    text: Option<String>,
    release: bool,
    start: bool,
) -> Result<()> {
    let (choice, text) = (mcp::given(choice), mcp::given(text));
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
        out!("{}", owner_question(&store.get_item(id)?));
        return Ok(());
    }
    let given = if release {
        nomd_core::OwnerAnswer::Release(text)
    } else {
        mcp::owner_answer(choice.as_deref(), text)?
    };
    // In an agent's conversation the owner answered in its chat.
    let via = if store.actor().session_id.is_some() {
        "chat"
    } else {
        nomd_core::Event::AT_TERMINAL
    };
    let r = store.answer_owner(id, &given, via, start)?;
    outln!("{}", mcp::answered_line(id, &given, &r));
    Ok(())
}

/// An item waiting on the owner: its line, the question, the
/// alternatives and how to answer; one they told to wait (#664), what it
/// waits on and how to release it.
fn owner_question(i: &nomd_core::Item) -> String {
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

/// `nomd start` (#215): claims the item and moves it to in_progress, then
/// shows it as `nomd show` does: in an agent's session, an item its
/// conversation already got comes as what changed since (#493). Without
/// an id, `tags`, `all_tags` and `all_topics` pick from the list as `todo`
/// reads them (#635); clap refuses them with an id. Out of `run`, whose
/// frame is already large.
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
            Some(id) => store.start_review(Some(id), &holder)?,
            None => store.start_next_review(&holder, tags, all_tags)?,
        };
        let by = store
            .review_submitter(id)?
            .unwrap_or_else(|| "the owner".to_owned());
        outln!("#{id} in review (submitted by {by}), taken by {holder} to review it\n");
        id
    } else {
        let id = match id {
            Some(id) => store.start_item(Some(id), &holder)?,
            None => store.start_next(&holder, tags, all_tags, all_topics)?,
        };
        // Work returned from review: its priority, Jev's pick or to
        // reassess (#659, #691).
        let returned = mcp::returned_start_line(store, id, Via::Cli)?;
        outln!("#{id} -> in_progress, claimed by {holder}\n{returned}");
        id
    };
    let mark = store.event_mark()?;
    let text = store.show_text(id, render::History::from_flags(false, false), false)?;
    out!("{text}");
    store.record_pull_seen(id, "nomd start", &text, mark)?;
    Ok(())
}

/// `nomd update` (#378): the patch the MCP tool update_item would make of
/// the same fields, applied and answered as that tool does
/// ([`mcp::update`]). Out of `run`, whose frame is already large.
fn update(store: &mut Store, a: UpdateArgs, root: &Path, cwd: &Path) -> Result<()> {
    let text = match (a.body, a.body_file) {
        // An empty --body would clear the body by mistake (an empty
        // variable); and Windows PowerShell 5.1 drops an empty argument.
        (Some(t), _) if t.trim().is_empty() => {
            bail!("--body is empty: to remove the body, use --clear-body")
        }
        (Some(t), _) => Some(t),
        (None, Some(path)) => Some(text_file(&path)?),
        (None, None) => None,
    };
    let body = match text {
        // The body read, then written whole, as an agent of the MCP tool
        // does: a body changed in between is replaced (its history keeps
        // it).
        Some(t) if a.append => {
            let cur = store.get_item(a.id)?.body.unwrap_or_default();
            let cur = cur.trim_end();
            let t = t.trim();
            Some(Some(if cur.is_empty() {
                t.to_owned()
            } else {
                format!("{cur}\n\n{t}")
            }))
        }
        Some(t) => Some(Some(t)),
        None if a.clear_body => Some(None),
        None => None,
    };
    let mut patch = ItemPatch {
        kind: a.kind,
        title: a.title,
        body,
        priority: a.priority,
        parent_id: if a.clear_parent {
            Some(None)
        } else {
            a.parent.map(Some)
        },
        permanent: a.permanent,
        due: if a.clear_due {
            Some(None)
        } else {
            a.due.map(Some)
        },
        every: a.every.map(|n| Some(n).filter(|n| *n != 0)),
        reviewed: a.reviewed,
        remove_refs: a
            .remove_files
            .into_iter()
            .map(|f| (RefKind::File, f))
            .collect(),
        add_refs: a
            .add_files
            .into_iter()
            .map(|f| (RefKind::File, f))
            .collect(),
        remove_tags: a.remove_tags,
        add_tags: a.add_tags,
    };
    if patch.is_empty() {
        bail!("give what changes: `nomd update --help` lists the options");
    }
    store.place_files(a.id, &mut patch, root, Some(cwd))?;
    // An item made a decision is checked against the objective as a new
    // one is (#668, review of aff91a9), with the agent's reading.
    let own = a.objective.map(|reading| similar::AgentReading {
        reading,
        version: a.objective_version,
        item: a.item_version,
    });
    let judge = similar::from_env();
    let (retyped, edited) = similar::before_update(store, a.id, &patch, judge.is_some())?;
    let check = retyped
        .map(|r| similar::retype_check(judge.as_deref(), r))
        .transpose()
        .map_err(anyhow::Error::msg)?;
    // An edited decision is asked what it contradicts (#515).
    let edit = edited.map(|e| e.read(judge.as_deref()));
    outln!(
        "{}",
        mcp::update(
            store,
            a.id,
            patch,
            check.as_ref(),
            edit.as_ref(),
            own.as_ref(),
            Via::Cli
        )?
    );
    Ok(())
}

/// `nomd similar` of a new rule or an edited decision: what it diverges
/// from or contradicts, as `rule add` and `update` ask (#515); with no
/// judge, what is close to it in words, as for an item (#809).
fn similar_contradicted(
    check: similar::Contradictions,
    judge: Option<&dyn similar::SimilarJudge>,
) -> Result<()> {
    if judge.is_none() {
        let (c, note) = check
            .close()
            .map_err(|e| anyhow::anyhow!("the search did not run: {e}"))?;
        if c.conflict.is_empty() && c.rules.is_empty() {
            outln!("(nothing alike)");
        }
        close_in_words(&c);
        out!("{note}");
        outln!("(no judge: close in words only)");
        return Ok(());
    }
    match check.read(judge).found {
        Ok(found) => {
            if found.conflict.is_empty() && found.rule_conflict.is_empty() {
                outln!("(nothing alike)");
            }
            contradicted(&found);
            if !found.unanswered.is_empty() {
                outln!("not answered: {}", found.unanswered.join(", "));
            }
            Ok(())
        }
        Err(why) => bail!(
            "the check did not run: {}",
            why.unwrap_or_else(|| "no judge".to_owned())
        ),
    }
}

/// The lines of what may be contradicted, with no judge to say, for `nomd
/// similar`.
fn close_in_words(c: &similar::Candidates) {
    for i in &c.conflict {
        outln!("#{} {}: {}", i.id, i.kind, render::one_line(&i.title));
    }
    for r in &c.rules {
        outln!("R{} rule: {}", r.id, similar::rule_start(&r.text));
    }
}

/// The lines of what was read as contradicted, for `nomd similar`.
fn contradicted(found: &similar::Found) {
    let mark = |p: f64| {
        if p >= similar::CONFLICT_MIN {
            "  contradicts"
        } else {
            ""
        }
    };
    for (i, p) in &found.conflict {
        outln!(
            "#{} {p:.2} {}: {}{}",
            i.id,
            i.kind,
            render::one_line(&i.title),
            mark(*p)
        );
    }
    for (r, p) in &found.rule_conflict {
        outln!(
            "R{} {p:.2} rule: {}{}",
            r.id,
            similar::rule_start(&r.text),
            mark(*p)
        );
    }
}

/// The text of a file given for a body (`--body-file`): UTF-8, or UTF-16
/// with its byte order mark, which the `>` of Windows PowerShell 5.1
/// writes; the mark taken off and CRLF read as LF, as a body typed in
/// would come. What does not read whole is refused, never recorded with
/// letters lost (as `import-md` does, #351), and so is a file with no text.
pub(crate) fn text_file(path: &Path) -> Result<String> {
    let raw = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let mdarchive::Text { text, lost } = mdarchive::decode(&raw);
    if let Some(why) = lost {
        bail!("{}: {why}; save it as UTF-8", path.display());
    }
    if text.trim().is_empty() {
        bail!("{} has no text", path.display());
    }
    Ok(text.replace("\r\n", "\n"))
}

/// `nomd eval` (#220, `eval.rs`): the reports, then the verdict as the
/// exit status.
pub(super) fn run_eval(
    judge: Option<&str>,
    record: Option<&Path>,
    all: bool,
    out: Option<&Path>,
) -> Result<()> {
    if let Some(path) = out {
        eval::write_database(path)?;
        outln!(
            "wrote the synthetic project to {}: nomd --db {} ...",
            path.display(),
            path.display()
        );
        return Ok(());
    }
    let judges = match judge {
        None => vec![eval::Judge::Off, eval::Judge::Recorded],
        Some("off") => vec![eval::Judge::Off],
        Some("recorded") => vec![eval::Judge::Recorded],
        Some("jev") => vec![eval::Judge::Live(relevance::Which::Jev)],
        Some("claude") => vec![eval::Judge::Live(relevance::Which::Claude)],
        Some(other) => bail!("--judge {other}: off, recorded, jev or claude"),
    };
    if record.is_some() && !matches!(judges[..], [eval::Judge::Live(_)]) {
        bail!("--record writes a live judge's answers: give --judge jev or claude");
    }
    outln!("{}", eval::heading()?);
    let reports = eval::evaluate(&judges, record, all)?;
    for r in &reports {
        outln!();
        out!("{}", r.text);
    }
    if let Some(path) = record {
        outln!("\nrecorded the judge's answers in {}", path.display());
    }
    if reports.iter().any(|r| !r.failures.is_empty()) {
        bail!("the context selection regressed (see the verdicts above)");
    }
    Ok(())
}

/// The command line after `nomd`, as the session's log keeps it.
pub(super) fn command_line() -> String {
    std::env::args()
        .skip(1)
        .map(|a| {
            if a.is_empty() || a.contains(char::is_whitespace) {
                format!("\"{a}\"")
            } else {
                a
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Runs a command other than init, hook, web, mcp, eval and calibrate, on the
/// database at `path`. Git and the project's files are read in `dir`, the
/// worktree the database was found from ([`hook::locate`], #455), or given
/// with `--db` (`explicit`); the paths the command line gives are from
/// `cwd`, and recorded from the project's root ([`location::root`]).
pub(super) fn dispatch(
    command: Command,
    store: &mut Store,
    path: &Path,
    explicit: bool,
    dir: &Path,
    cwd: &Path,
) -> Result<()> {
    // Asked only by the commands that need it: it runs git.
    let root = || location::root(dir, (!explicit).then_some(path));
    match command {
        Command::Init { .. }
        | Command::Hook { .. }
        | Command::Web { .. }
        | Command::Mcp { .. }
        | Command::Eval { .. }
        | Command::Calibrate { .. } => {
            unreachable!()
        }
        Command::SummarizeSession { id } => outln!("{}", summary::run(store, path, id)?),
        Command::Upkeep { repo } => {
            upkeep::run(store, &repo, true)?;
            summary::spawn(path, &store.sessions_to_summarize()?);
        }
        Command::Context {
            prompt,
            claim,
            budget,
            judge,
        } => {
            use nomd_core::context::{DEFAULT_COUNTER, PROMPT_BUDGET, START_BUDGET};
            // Clap only sees that --judge has --prompt or --claim: a
            // requirement on a value is waived when the argument it asks
            // for conflicts with one given, as --prompt with --claim.
            if claim.is_some() && judge.as_deref() == Some("compare") {
                bail!(
                    "--judge compare works with --prompt only; with --claim, use jev, claude or off"
                );
            }
            // A judge asked for by name runs or the command fails: the
            // mechanical selection in its place would read as the judge
            // keeping everything (#377).
            let pick = |judge: Option<&str>| -> Result<_> {
                let Some(name) = judge else {
                    return Ok(relevance::from_env());
                };
                let which = match name {
                    "jev" => relevance::Which::Jev,
                    "claude" => relevance::Which::Claude,
                    _ => return Ok(None),
                };
                match relevance::named(which) {
                    Ok(judge) => Ok(Some(judge)),
                    Err(e) => bail!("--judge {name}: {e}"),
                }
            };
            if let Some(id) = claim {
                let judge = pick(judge.as_deref())?;
                let ctx = store.context_claim(id, &DEFAULT_COUNTER, judge.as_deref())?;
                if let Some(e) = &ctx.judge_error {
                    eprintln!("nomd: the relevance judge failed, nothing was left out: {e}");
                } else if !ctx.dropped.is_empty() {
                    eprintln!(
                        "nomd: left out by the relevance judge: {}",
                        ctx.dropped.join(" ")
                    );
                }
                if ctx.text.is_empty() {
                    outln!("(no related decision or note)");
                } else {
                    out!("{}", ctx.text);
                }
                return Ok(());
            }
            let ctx = match prompt {
                Some(p) if judge.as_deref() == Some("compare") => {
                    return compare_judges(store, &p, dir, budget.unwrap_or(PROMPT_BUDGET));
                }
                Some(p) => {
                    let judge = pick(judge.as_deref())?;
                    let ctx = store.context_prompt_with(
                        &p,
                        &git::changed_files(dir),
                        budget.unwrap_or(PROMPT_BUDGET),
                        &DEFAULT_COUNTER,
                        judge.as_deref(),
                    )?;
                    if let Some(e) = &ctx.judge_error {
                        eprintln!("nomd: the relevance judge failed, nothing was left out: {e}");
                    } else if !ctx.dropped.is_empty() {
                        eprintln!(
                            "nomd: left out by the relevance judge: {}",
                            ctx.dropped.join(" ")
                        );
                    }
                    ctx
                }
                None => store.context_start(budget.unwrap_or(START_BUDGET), &DEFAULT_COUNTER)?,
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
        }
        Command::Add {
            title,
            kind,
            priority,
            body,
            body_file,
            parent,
            files,
            tags,
            permanent,
            due,
            every,
            not_same_as,
            objective,
            objective_version,
        } => {
            // The agent's reading against the objective (#668), with the
            // version of the objective it is of (review of fab0c21).
            let own = objective.map(|reading| similar::AgentReading {
                reading,
                version: objective_version,
                item: None,
            });
            let mut new = NewItem::new(kind, title);
            new.due = due;
            new.every = every;
            new.priority = priority;
            new.body = match body_file {
                Some(path) => Some(text_file(&path)?),
                None => body,
            };
            new.parent_id = parent;
            new.permanent = permanent;
            let root = root();
            new.refs = files
                .iter()
                .map(|f| (RefKind::File, file_ref(&root, Some(cwd), f)))
                .collect();
            new.tags = tags;
            // Checked before the judges get the title and the body (#245):
            // a secret is refused before it leaves the machine.
            store.check_new_item(&new)?;
            let (title, body) = (new.title.clone(), new.body.clone());
            // Already recorded? (#237) And a second opinion on the kind and
            // the topic (#231, #238): both judges at once, before the item
            // exists, as `create_item` asks them (#314).
            let ask = similar::New {
                kind,
                title: &title,
                body: body.as_deref(),
            };
            let topics = kind_judge::topics(store)?;
            let reading_ask = kind_judge::Ask {
                kind,
                title: &title,
                body: body.as_deref(),
                topics: &topics,
            };
            let second = kind_judge::from_env();
            let same = similar::from_env();
            let candidates = same
                .as_ref()
                .map(|_| similar::candidates(&*store, &ask, None))
                .transpose()?;
            let mut read = candidates.as_ref().and_then(|c| c.objective_given(kind));
            let judged = |c| {
                same.as_deref()
                    .zip(c)
                    .map(|(judge, c)| similar::judge(judge, &ask, c))
            };
            let (mut checked, reading) =
                kind_judge::alongside(second.as_deref(), &reading_ask, || judged(candidates));
            let text = format!("{title}\n{}", body.as_deref().unwrap_or(""));
            let mut readings = 1;
            let (created, found, warn) = loop {
                let mut warn = String::new();
                let mut found = similar::Found::default();
                match checked {
                    Some(Ok(f)) => {
                        if let Some(no) = f.refusal(&not_same_as, Via::Cli) {
                            anyhow::bail!("{no}");
                        }
                        found = f;
                    }
                    // A decision that diverges from the objective is the
                    // owner's to settle (#668): one the judge could not read
                    // against it is not recorded.
                    Some(Err(e)) if matches!(read, Some(Some(_))) => {
                        anyhow::bail!("{}", similar::objective_not_run(&e, similar::Act::Create));
                    }
                    Some(Err(e)) => warn = similar::not_run(kind, &e),
                    None => warn = similar::unknown_judge(kind),
                }
                // A decision that diverges from the objective goes to the owner
                // in the same write (#668); with no judge, the agent's reading
                // decides.
                let written = similar::create_checked(
                    store,
                    new.clone(),
                    &found,
                    read.as_ref().map(|r| r.as_deref()),
                    own.as_ref(),
                    Via::Cli,
                )?;
                match written {
                    similar::Checked::Created(created) => break (created, found, warn),
                    similar::Checked::Missed(items) if readings == similar::READINGS => {
                        anyhow::bail!("{}", similar::missed_each_time(&items));
                    }
                    // Recorded by another process while the judge read this
                    // one (#617): read again, with it.
                    similar::Checked::Missed(_) => {
                        let c = similar::candidates(&*store, &ask, None)?;
                        read = c.objective_given(kind);
                        checked = judged(Some(c));
                        readings += 1;
                    }
                }
            };
            let id = created.id;
            outln!("created #{id}");
            let cited = store.unlinked_citations(id, &text, "")?;
            let tags = store.show(id)?.tags;
            // The question to the owner first (#668), then what a decision
            // contradicts (#494), then what it bears on, then what the
            // second opinion read.
            out!(
                "{warn}{}{}{}{}{}",
                created.objective_note(Via::Cli),
                found.conflicts(id, Via::Cli),
                found.links(id, Via::Cli),
                similar::citation_note(id, &cited, &found.suggested(), Via::Cli),
                kind_judge::second_opinion(&reading, id, kind, &tags, Via::Cli)
            );
        }
        Command::Citations { id, limit } => {
            let found = store.citations_without_links(id)?;
            if found.is_empty() {
                outln!("(every citation has a link)");
            }
            let total: usize = found.iter().map(|(_, c)| c.len()).sum();
            // 0 is the whole list, as in `todo` (#380), not none of it.
            let shown = limit
                .filter(|&n| n > 0)
                .unwrap_or(found.len())
                .min(found.len());
            for (item, cited) in &found[..shown] {
                outln!(
                    "#{} {}/{}: {}",
                    item.id,
                    item.kind,
                    item.status,
                    render::one_line(&item.title)
                );
                for c in cited {
                    outln!(
                        "  cites #{} {}/{}: {}",
                        c.id,
                        c.kind,
                        c.status,
                        render::one_line(&c.title)
                    );
                }
            }
            if shown < found.len() {
                outln!("... and {} more item(s)", found.len() - shown);
            }
            if let Some((item, cited)) = found.first() {
                outln!(
                    "{total} citation(s) with no link in {} item(s). A suggestion: link the ones \
                     that bear on each other (nomd link {} related {}); a passing mention needs \
                     nothing.",
                    found.len(),
                    item.id,
                    cited[0].id
                );
            }
        }
        Command::Similar {
            id,
            kind,
            title,
            body,
            rule,
        } => {
            if let Some(text) = rule {
                store.check_new_rule("project", &text, false, &[])?;
                let judge = similar::from_env();
                return similar_contradicted(
                    similar::new_rule(store, &text, true),
                    judge.as_deref(),
                );
            }
            if let (Some(id), true) = (id, title.is_some() || body.is_some()) {
                let patch = ItemPatch {
                    title,
                    body: body.map(Some),
                    ..Default::default()
                };
                let Some(check) = similar::edited(store, id, &patch, true)? else {
                    bail!(
                        "an id takes --title or --body only for a live decision, with a text \
                         other than the one it has"
                    );
                };
                let judge = similar::from_env();
                if judge.is_some() {
                    store.check_update(id, &patch)?;
                }
                return similar_contradicted(check, judge.as_deref());
            }
            let (kind, title, body) = match id {
                Some(id) => {
                    let i = store.get_item(id)?;
                    (i.kind, i.title, i.body)
                }
                None => (kind, title.unwrap_or_default(), body),
            };
            let new = similar::New {
                kind,
                title: &title,
                body: body.as_deref(),
            };
            match similar::from_env() {
                Some(judge) => {
                    let found = similar::check(store, judge.as_ref(), &new, id)
                        .map_err(|e| anyhow::anyhow!("the check did not run: {e}"))?;
                    if found.judged.is_empty()
                        && found.related.is_empty()
                        && found.conflict.is_empty()
                        && found.rule_conflict.is_empty()
                        && found.objective.is_none()
                    {
                        outln!("(nothing alike)");
                    }
                    for (i, p) in &found.judged {
                        let mark = if *p >= similar::SAME_MIN {
                            "  same"
                        } else {
                            ""
                        };
                        outln!("#{} {p:.2} {}{mark}", i.id, render::one_line(&i.title));
                    }
                    if !found.related.is_empty() {
                        outln!("bearing on it, any kind:");
                    }
                    for (i, p) in &found.related {
                        let mark = if *p >= similar::RELATED_MIN {
                            "  related"
                        } else {
                            ""
                        };
                        outln!(
                            "#{} {p:.2} {}: {}{mark}",
                            i.id,
                            i.kind,
                            render::one_line(&i.title)
                        );
                    }
                    if !found.conflict.is_empty() || !found.rule_conflict.is_empty() {
                        outln!(
                            "diverging from it (a decision or a note), decisions, notes and rules:"
                        );
                    }
                    contradicted(&found);
                    if let Some((_, p)) = &found.objective {
                        let mark = if *p >= similar::OBJECTIVE_MIN {
                            "  diverges: a question to the owner"
                        } else {
                            ""
                        };
                        outln!("the project objective {p:.2}{mark}");
                    }
                    if !found.unanswered.is_empty() {
                        outln!("not answered: {}", found.unanswered.join(", "));
                    }
                }
                None => {
                    let c = similar::candidates(store, &new, id)?;
                    if c.same.is_empty()
                        && c.related.is_empty()
                        && c.conflict.is_empty()
                        && c.rules.is_empty()
                        && c.objective.is_none()
                    {
                        outln!("(nothing alike)");
                    }
                    for i in &c.same {
                        outln!("#{} {}", i.id, render::one_line(&i.title));
                    }
                    if !c.related.is_empty() {
                        outln!("bearing on it, any kind:");
                    }
                    for i in &c.related {
                        outln!("#{} {}: {}", i.id, i.kind, render::one_line(&i.title));
                    }
                    if !c.conflict.is_empty() || !c.rules.is_empty() {
                        outln!(
                            "diverging from it (a decision or a note), decisions, notes and rules:"
                        );
                    }
                    close_in_words(&c);
                    if c.objective.is_some() {
                        outln!("the project objective");
                    }
                    out!("{}", similar::unknown_judge(kind));
                    outln!("(no judge: close in words only)");
                }
            }
        }
        Command::Due {
            id,
            date,
            every,
            clear,
            reviewed,
        } => {
            if reviewed {
                let next = store.recurring_reviewed(id)?;
                outln!("#{id}: reviewed, next due {next}");
            } else {
                if !clear && date.is_none() && every.is_none() {
                    anyhow::bail!("give a date, --every, --clear or --reviewed");
                }
                let patch = ItemPatch {
                    due: if clear { Some(None) } else { date.map(Some) },
                    every: every.map(|n| Some(n).filter(|n| *n != 0)),
                    ..Default::default()
                };
                if store.update_item(id, patch)? {
                    let i = store.get_item(id)?;
                    match &i.due {
                        Some(d) => outln!(
                            "#{id}: due {d}{}",
                            i.every
                                .map_or(String::new(), |n| format!(", every {n} days"))
                        ),
                        None => outln!("#{id}: no due date"),
                    }
                } else {
                    outln!("#{id}: nothing changed");
                }
            }
        }
        Command::Ls {
            status,
            kind,
            tags,
            all_tags,
            all,
        } => {
            let filter = ItemFilter {
                statuses: if all { Status::ALL.to_vec() } else { status },
                kinds: kind,
                tags,
                all_tags,
                include_archived: all,
            };
            out!("{}", render::item_list(&store.list_items(&filter)?));
        }
        Command::Todo {
            count,
            limit,
            tags,
            all_tags,
            all_topics,
        } => {
            // What is started or waits comes first (#591); the to-do list
            // has a heading when something came before it.
            let sections = render::work_sections(&store.work_sections(&tags, all_tags)?);
            let heading = if sections.is_empty() { "" } else { "todo:\n" };
            out!(
                "{sections}{heading}{}{}",
                render::todo_view(
                    &store.todo_view(&tags, all_tags, all_topics)?,
                    count.or(limit)
                ),
                render::waiting_line(&store.waiting_on_items()?)
            )
        }
        Command::Focus { topics, clear } => {
            let focus = if clear || !topics.is_empty() {
                store.set_focus(&topics)?
            } else {
                store.focus()?
            };
            if focus.is_empty() {
                outln!("no focus: todo lists every topic");
            } else {
                outln!("focus: {}", focus.join(", "));
            }
        }
        Command::Watch {
            item,
            topics,
            since,
        } => match item {
            Some(id) => watch::item(store, id)?,
            None => watch::topics(store, &topics, since)?,
        },
        Command::Show {
            id,
            history,
            full_history,
            full,
        } => {
            let mark = store.event_mark()?;
            let text =
                store.show_text(id, render::History::from_flags(history, full_history), full)?;
            out!("{text}");
            // Counts as a pull for the metrics, inside a session; not in
            // Codex's sandbox, where the database is read-only (#663): what
            // was shown stays shown.
            if let Err(e) = store.record_pull_seen(id, "nomd show", &text, mark)
                && !codex::sandboxed(&e)
            {
                return Err(e.into());
            }
        }
        Command::Update(args) => update(store, args, &root(), cwd)?,
        Command::Tag { id, add, remove } => {
            // One write (#253): a tag refused keeps the ones --remove named.
            let patch = ItemPatch {
                remove_tags: remove,
                add_tags: add,
                ..Default::default()
            };
            if store.update_item(id, patch)? {
                outln!("updated #{id}");
            } else {
                outln!("#{id}: nothing changed");
            }
        }
        Command::File { id, add, remove } => {
            let mut patch = ItemPatch {
                remove_refs: remove.into_iter().map(|f| (RefKind::File, f)).collect(),
                add_refs: add.into_iter().map(|f| (RefKind::File, f)).collect(),
                ..Default::default()
            };
            store.place_files(id, &mut patch, &root(), Some(cwd))?;
            if store.update_item(id, patch)? {
                outln!("updated #{id}");
            } else {
                outln!("#{id}: nothing changed");
            }
        }
        Command::Status {
            id,
            status,
            reason,
            priority,
            summary,
            notes,
            no_notes,
            choices,
            waits,
        } => {
            // An option left empty is not given, and one given with a
            // status it does not go with is refused by name (#315).
            let (reason, summary) = (mcp::given(reason), mcp::given(summary));
            let no_notes = mcp::given(no_notes);
            if reason.is_some()
                && !matches!(
                    status,
                    Status::Blocked
                        | Status::AwaitingOwner
                        | Status::Discarded
                        | Status::InProgress
                        | Status::Open
                )
            {
                anyhow::bail!(
                    "--reason is only accepted with blocked, awaiting_owner or discarded (or \
                     in_progress or open, returning work from review), not {status}"
                );
            }
            if !choices.is_empty() && status != Status::AwaitingOwner {
                anyhow::bail!("--choice is only accepted with awaiting_owner, not {status}");
            }
            if !waits.is_empty() && status != Status::AwaitingOwner {
                anyhow::bail!("--wait is only accepted with awaiting_owner, not {status}");
            }
            if priority.is_some() && !matches!(status, Status::InProgress | Status::Open) {
                anyhow::bail!(
                    "--priority is only accepted returning work from review (in_progress or open, \
                     with --reason), not {status}; to change it otherwise, nomd update {id} \
                     --priority N"
                );
            }
            // Whoever closes a piece of work says what was done (#215);
            // the database refuses it without that since v18 (#225). And
            // what it leaves to remember (#236).
            let mut note = String::new();
            let before = store.get_item(id)?;
            let mut done = format!("#{id} -> {status}");
            if matches!(status, Status::Done | Status::Review) {
                let kept = mcp::kept(notes, no_notes)?;
                if status == Status::Done {
                    store.finish_item(id, summary.as_deref(), kept.as_ref())?;
                    if before.status == Status::Review {
                        done = format!("#{id} -> done: approved");
                        if store.actor().session_id.is_none() {
                            done.push_str(" by the owner (");
                            done.push_str(nomd_core::Event::AT_TERMINAL);
                            done.push(')');
                        }
                    }
                } else {
                    store.submit_review(id, summary.as_deref(), kept.as_ref())?;
                    done = format!(
                        "#{id} -> review: another conversation approves it (nomd start --review), \
                         or the owner"
                    );
                }
                let cited = store.unlinked_citations(
                    id,
                    summary.as_deref().unwrap_or(""),
                    &mcp::before_text(&before),
                )?;
                note = similar::citation_note(id, &cited, &[], Via::Cli);
            } else if summary.is_some() || !notes.is_empty() || no_notes.is_some() {
                anyhow::bail!(
                    "--summary, --note and --no-notes are only accepted with done or review"
                );
            } else if status == Status::AwaitingOwner {
                let choices = with_waits(choices.iter().map(|c| choice_from_line(c)), &waits)?;
                store.ask_owner(id, reason.as_deref().unwrap_or(""), &choices)?;
            } else if let Some(given) = priority {
                // Only out of review (#659): the store refuses it for an
                // item that is not there.
                let how = nomd_core::ReturnPriority::Given(given);
                let r = store.return_review(id, status, reason.as_deref(), how)?;
                done = mcp::returned_line(store, id, status)?;
                done.push_str(&mcp::priority_line(&r, id, Via::Cli));
            } else if let Some(check) = store.return_check(id, status, reason.as_deref())? {
                // Work returned from review with no priority given: Jev
                // picks that of what is left (#691), the return checked
                // first (nothing goes to the judge for one the write would
                // refuse), and written for the submission checked.
                let missing = reason.as_deref().unwrap_or_default();
                let how = priority_judge::decide_from_env(check.item.clone(), missing);
                let r = store.return_checked(&check, status, reason.as_deref(), how)?;
                done = mcp::returned_line(store, id, status)?;
                done.push_str(&mcp::priority_line(&r, id, Via::Cli));
            } else {
                // Checked as no return (#691): submitted for review since,
                // it is refused, not returned without Jev.
                store.set_status_not_returning(id, status, reason.as_deref())?;
                if before.status == Status::Review {
                    done = mcp::returned_line(store, id, status)?;
                }
            }
            outln!("{done}");
            out!("{note}");
        }
        Command::Start {
            id,
            review,
            tags,
            all_tags,
            all_topics,
        } => start(store, id, review, &tags, all_tags, all_topics)?,
        Command::Answer {
            id,
            choice,
            text,
            release,
            start,
        } => answer_owner(store, id, choice, text, release, start)?,
        Command::Review { action } => review(store, action)?,
        Command::Round { command } => round::run(store, command, root)?,
        Command::Link { src, kind, dst } => {
            store.link(src, kind, dst)?;
            outln!("#{src} {kind} #{dst}");
        }
        Command::Unlink { src, kind, dst } => {
            store.unlink(src, kind, dst)?;
            outln!("removed #{src} {kind} #{dst}");
        }
        Command::Reindex => {
            store.reindex()?;
            outln!("search index rebuilt");
        }
        Command::Search {
            query,
            limit,
            tags,
            all_tags,
        } => {
            let (query, phrases) = search_query(&query);
            let hits = store.search_tagged(&query, &tags, all_tags, limit)?;
            if hits.is_empty() {
                outln!("(no matches)");
                if let Some(hint) = phrase_hint(&phrases) {
                    outln!("{hint}");
                }
            }
            for h in hits {
                outln!("{}", render::item_line(&h.item));
            }
        }
        Command::Md { command } => {
            let root = root();
            let archive = store.md_archive_dir()?;
            match command {
                MdCommand::Scan { apply, exclude } => {
                    admin::md_scan(store, &root, &archive, &exclude, apply)?;
                }
                MdCommand::Ls => {
                    let files = store.md_files(None)?;
                    out!("{}", mdarchive::inventory_text(&files));
                    if !files.is_empty() {
                        let refs = mdrefs::of_inventory(&root, &files);
                        out!("{}", mdrefs::text(refs.as_ref()));
                    }
                }
                MdCommand::Read {
                    id,
                    part,
                    skim,
                    take_over,
                } => {
                    if skim {
                        out!("{}", store.md_skim(&archive, id)?);
                    } else if take_over {
                        out!("{}", store.md_take_over(&archive, id, part)?);
                    } else {
                        out!("{}", store.md_part(&archive, id, part)?);
                    }
                }
                MdCommand::Classify {
                    id,
                    category,
                    summary,
                } => {
                    store.md_classify(id, &category, &summary)?;
                    outln!("md #{id}: {}", category.trim().to_lowercase());
                }
                MdCommand::Done { id, note, force } => {
                    store.md_done(id, &note, force)?;
                    outln!("md #{id}: converted");
                }
                MdCommand::Restore { id, note } => {
                    let path = store.md_restore(&root, &archive, id, note.as_deref())?;
                    outln!("md #{id}: put back at {path}");
                }
            }
        }
        Command::Rule { command } => match command {
            RuleCommand::Add {
                text,
                scope,
                always,
                when,
                when_cmd,
            } => {
                let triggers = rule_triggers(&when, &when_cmd);
                // Asked what it contradicts before it is written (#515), its
                // text checked first (#245).
                store.check_new_rule(&scope, &text, always, &triggers)?;
                let judge = similar::from_env();
                let read = similar::new_rule(store, &text, judge.is_some()).read(judge.as_deref());
                let id = store.create_rule_with(&scope, &text, always, &triggers)?;
                outln!("created rule R{id}");
                out!("{}", read.notes(id, (&text, None), Via::Cli));
                unused_words_note(store, id)?;
                ensure_shell_hook(&root(), path, &triggers);
            }
            RuleCommand::Edit {
                id,
                text,
                scope,
                always,
            } => {
                let patch = nomd_core::RulePatch {
                    text,
                    scope,
                    always,
                    ..Default::default()
                };
                if patch.is_empty() {
                    bail!("give what changes: `nomd rule edit --help` lists the options");
                }
                if store.update_rule(id, patch)? {
                    outln!("updated R{id}");
                } else {
                    outln!("R{id}: nothing changed");
                }
                if always == Some(true) {
                    unused_words_note(store, id)?;
                }
            }
            RuleCommand::When {
                id,
                words,
                commands,
            } => {
                let triggers = rule_triggers(&words, &commands);
                store.set_rule_triggers(id, &triggers)?;
                if triggers.is_empty() {
                    outln!("R{id}: no triggers, it comes by search only");
                } else {
                    let list: Vec<String> = triggers.iter().map(ToString::to_string).collect();
                    outln!("R{id} comes with: {}", list.join(", "));
                }
                unused_words_note(store, id)?;
                ensure_shell_hook(&root(), path, &store.active_triggers(id)?);
            }
            RuleCommand::Ls { all } => out!("{}", render::rule_list(&store.list_rules(all)?)),
            RuleCommand::Off { id } => {
                store.set_rule_active(id, false)?;
                outln!("R{id} deactivated");
            }
            RuleCommand::On { id } => {
                store.set_rule_active(id, true)?;
                outln!("R{id} activated");
                ensure_shell_hook(&root(), path, &store.active_triggers(id)?);
            }
        },
        Command::Topic { command } => match command {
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
                let judge = judge::from_env();
                let created = store.create_topic(
                    nomd_core::topics::NewTopic {
                        name,
                        description,
                        aliases,
                        distinct_from,
                        seen_version,
                    },
                    judge.as_ref(),
                )?;
                outln!("created topic {}", created.value);
                if let Some(note) = created.note {
                    outln!("note: {note}");
                }
            }
            TopicCommand::Update {
                name,
                description,
                add_aliases,
                remove_aliases,
                distinct_from,
                seen_version,
            } => {
                let patch = nomd_core::topics::TopicPatch {
                    description,
                    add_aliases,
                    remove_aliases,
                    distinct_from,
                    seen_version,
                };
                let judge = judge::from_env();
                let updated = store.update_topic(&name, patch, judge.as_ref())?;
                if updated.value {
                    outln!("updated topic {name}");
                } else {
                    outln!("{name}: nothing changed");
                }
                if let Some(note) = updated.note {
                    outln!("note: {note}");
                }
            }
            TopicCommand::Merge { from, into } => {
                let n = store.merge_topic(&from, &into)?;
                outln!("merged {from} into {into} ({n} item(s) retagged)");
            }
        },
        Command::Release { id } => {
            store.release(id, None)?;
            outln!("#{id} released");
        }
        Command::Attach { id, file } => {
            let name = store.attach_image(id, &file)?;
            outln!("#{id}: image {name}");
            let alt = file.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
            outln!("in the body: ![{alt}]({name})");
        }
        Command::Verify { fix, quick } => admin::verify(store, dir, fix, quick)?,
        Command::Branch { command } => match command {
            BranchCommand::Ls => admin::branches(store, dir)?,
            BranchCommand::Merged { name } => {
                store.merge_branch(&name)?;
                outln!("{name}: merged; its writes are definitive");
            }
            BranchCommand::Discard { name, yes } => admin::discard(store, &name, yes)?,
            BranchCommand::Base { name } => admin::base(store, dir, name.as_deref())?,
        },
        Command::Backup { list, keep } => admin::backup(store, list, keep)?,
        Command::Export { out } => {
            let text = nomd_core::export::export(store)?;
            match out {
                Some(path) => {
                    std::fs::write(&path, text)
                        .with_context(|| format!("writing {}", path.display()))?;
                    outln!("exported to {}", path.display());
                }
                None => out!("{text}"),
            }
        }
        Command::Stats { limit, baseline } => admin::stats(store, limit, &baseline)?,
        Command::ImportMd { paths, apply } => admin::import_md(store, &root(), cwd, &paths, apply)?,
        Command::Handoff {
            summary: Some(summary),
            next: Some(next),
            ..
        } => {
            // The agent of a Claude Code session records its session's
            // handoff (joined above). Whoever else runs it, a person at a
            // terminal above all, is not the agent of the session open in
            // this worktree, and its handoff must not take the place of
            // that session's (#260): it goes into a session of its own.
            let ext = harness::session_from_env();
            // A session the hooks opened, of whichever harness: the
            // variable does not say which (ZCode sets Claude Code's). Not
            // one an MCP server opened for a conversation of its own (#644).
            // DeepSeek Harness has no hooks (#656): none open is its.
            let guess = match (&ext, store.actor().session_id) {
                (Some(_), None) if !harness::in_dsh() => store.newest_open_session(None)?,
                _ => None,
            };
            if store.actor().session_id.is_some() {
                let id = store.record_session(&summary, &next)?;
                outln!("session {id} recorded");
            } else if let (Some(ext), Some(open)) = (ext, guess) {
                // Run by Claude Code, but its session is not open here (it
                // ended, or no hook opened it): the newest open session
                // of the worktree is a guess, said as one (#61).
                store.set_session(Some(open));
                let id = store.record_session(&summary, &next)?;
                outln!("session {id} recorded");
                eprintln!(
                    "nomd: Claude Code session {ext} is not open in this database: the handoff \
                     went to session {id}, the newest open one in this worktree"
                );
            } else {
                let id = store.record_handoff_apart(None, &summary, &next)?;
                outln!(
                    "session {id} recorded, a session of its own, already ended: \
                     not run by an open Claude Code session"
                );
            }
        }
        Command::Handoff {
            close: Some(id), ..
        } => {
            store.close_handoff(id)?;
            outln!("handoff of session {id} closed");
        }
        Command::Handoff { .. } => {
            // Taken before the read: a rewrite after it is not in it (#252).
            let mark = store.event_mark()?;
            let pending = store.pending_handoffs()?;
            if pending.is_empty() {
                outln!("(no pending handoff)");
            }
            for (n, s) in pending.iter().enumerate() {
                if n > 0 {
                    outln!();
                }
                out!("{}", render::handoff(s));
            }
            // Those that ended after the oldest pending one, with no room
            // left at the start by them (#489): the start only names them.
            let left: Vec<String> = store
                .handoffs_crowded_out()?
                .iter()
                .map(ToString::to_string)
                .collect();
            if !left.is_empty() {
                outln!(
                    "\nleft out of the start, with no room for them beside the ones above: \
                     session(s) {} (the Handoff page of `nomd web` has them; closing the \
                     ones above already done, `nomd handoff --close N`, makes room for the \
                     next)",
                    left.join(", ")
                );
            }
            // Inside a session: recording its own takes these over. Not in
            // Codex's sandbox, where the database is read-only (#663, review
            // of b8ff3e4): what was shown stays shown, as `show`'s.
            if let Err(e) = store.record_handoffs_read(&pending, "nomd handoff", mark)
                && !codex::sandboxed(&e)
            {
                return Err(e.into());
            }
            let open = store.open_sessions()?;
            if !open.is_empty() {
                outln!("\nother open sessions (no handoff yet):");
                for o in &open {
                    outln!("{}", render::open_session(o, &store.draft(o.id)?));
                }
            }
        }
        Command::Brief { set, file, clear } => {
            let text = match (set, file) {
                (Some(t), _) => Some(t),
                (None, Some(f)) => {
                    let text = std::fs::read_to_string(&f)
                        .with_context(|| format!("reading {}", f.display()))?;
                    // Not whitespace to the trim of what it becomes (#475).
                    Some(nomd_core::import::strip_bom(&text).to_owned())
                }
                (None, None) if clear => Some(String::new()),
                (None, None) => None,
            };
            match text {
                Some(t) => {
                    let what = if t.trim().is_empty() {
                        "cleared"
                    } else {
                        "updated"
                    };
                    if store.set_brief(&t)? {
                        outln!("brief {what}");
                    } else {
                        outln!("brief unchanged");
                    }
                }
                None => match store.brief()? {
                    Some(b) => outln!("{b}"),
                    None => outln!("(no brief yet: nomd brief --set TEXT or --file PATH)"),
                },
            }
        }
        Command::Objective { set, file, clear } => {
            let text = match (set, file) {
                (Some(t), _) => Some(t),
                (None, Some(f)) => {
                    let text = std::fs::read_to_string(&f)
                        .with_context(|| format!("reading {}", f.display()))?;
                    // Not whitespace to the trim of what it becomes (#475).
                    Some(nomd_core::import::strip_bom(&text).to_owned())
                }
                (None, None) if clear => Some(String::new()),
                (None, None) => None,
            };
            match text {
                Some(t) => {
                    let what = if t.trim().is_empty() {
                        "cleared"
                    } else {
                        "updated"
                    };
                    if store.set_objective(&t)? {
                        outln!("objective {what}");
                    } else {
                        outln!("objective unchanged");
                    }
                }
                None => match store.objective()? {
                    // With its version, which a reading of a decision
                    // against it names (`add --objective-version`, #668).
                    Some(o) => outln!("{o}\n(version {})", nomd_core::objective_version(&o)),
                    None => outln!(
                        "(no objective yet: nomd objective --set TEXT or --file PATH; where the \
                         project wants to go; a new decision that diverges from it goes to the \
                         owner as a question)"
                    ),
                },
            }
        }
    }
    Ok(())
}

/// The query `nomd search` runs, from its arguments, and the arguments it
/// made phrases (#365). The shell takes the quotes off (bash, PowerShell
/// and cmd alike), so `"relevance judge"` arrives as one argument with a
/// space and no quotes: only quotes put the space there, and the query
/// syntax reads quotes as a phrase. One with its own `"` keeps its syntax
/// (the whole query in one argument, as the MCP tool takes it); one with a
/// `*` stays words, since a phrase holds no prefix.
fn search_query(args: &[String]) -> (String, Vec<&str>) {
    let mut phrases = Vec::new();
    let query: Vec<String> = args
        .iter()
        .map(|a| {
            let t = a.trim();
            if t.contains(char::is_whitespace) && !t.contains(['"', '*']) {
                phrases.push(t);
                format!("\"{t}\"")
            } else {
                a.clone()
            }
        })
        .collect();
    (query.join(" "), phrases)
}

/// Under `(no matches)`, when arguments became phrases: how to search for
/// any of their words instead, the reading of `nomd search "a b c"` that
/// an agent used to quoting may have meant.
fn phrase_hint(phrases: &[&str]) -> Option<String> {
    let quoted: Vec<String> = phrases.iter().map(|p| format!("\"{p}\"")).collect();
    let (what, verb) = match quoted.len() {
        0 => return None,
        1 => ("a phrase", "was"),
        _ => ("phrases", "were"),
    };
    Some(format!(
        "{} {verb} searched as {what}: an argument with spaces is one, its words in that \
         order. For any of the words, pass them as separate arguments, without quotes.",
        quoted.join(", ")
    ))
}

/// The triggers of `--when` (words) and `--when-cmd` (commands) (#202).
fn rule_triggers(words: &[String], commands: &[String]) -> Vec<nomd_core::RuleTrigger> {
    use nomd_core::RuleTrigger;
    words
        .iter()
        .map(|w| RuleTrigger::Words(w.trim().to_owned()))
        .chain(
            commands
                .iter()
                .map(|c| RuleTrigger::Command(c.trim().to_owned())),
        )
        .collect()
}

/// Says that the words of `always` rule `id` change nothing (#604).
fn unused_words_note(store: &Store, id: i64) -> Result<()> {
    if let Some(note) = store.unused_words_note(id)? {
        outln!("{note}");
    }
    Ok(())
}

/// A command trigger needs the hook on shell commands: added where nomd's
/// hooks are, and the note about it ([`hook::ensure_shell_hook`]).
fn ensure_shell_hook(root: &Path, db: &Path, triggers: &[nomd_core::RuleTrigger]) {
    if let Some(note) = hook::ensure_shell_hook(root, db, triggers) {
        outln!("{note}");
    }
}

/// `nomd context --prompt ... --judge compare`: the mechanical selection,
/// then what each judge keeps of the entries sent to it, and its time.
fn compare_judges(store: &mut Store, prompt: &str, cwd: &Path, budget: usize) -> Result<()> {
    use nomd_core::context::DEFAULT_COUNTER;
    use std::time::Instant;
    let changed = git::changed_files(cwd);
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
        ("jev", relevance::named(relevance::Which::Jev)),
        ("haiku", relevance::named(relevance::Which::Claude)),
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
        if ctx.judged.is_empty() {
            outln!("judged: (nothing: no entry came only from weak signals)");
            return Ok(());
        }
        // Both judges get the same entries: listed once, before the first
        // that ran (Haiku's when Jev is unavailable).
        if !judged_shown {
            outln!("judged: {}", ctx.judged.join(" "));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_argument_with_spaces_is_a_phrase() {
        let q = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
            let (query, phrases) = search_query(&args);
            let phrases: Vec<String> = phrases.into_iter().map(str::to_owned).collect();
            (query, phrases)
        };
        let none: Vec<String> = Vec::new();
        // Separate arguments: words, as before.
        assert_eq!(
            q(&["relevance", "judge"]),
            ("relevance judge".into(), none.clone())
        );
        // What the shell leaves of `"relevance judge"` (#365).
        assert_eq!(
            q(&["relevance judge"]),
            (
                "\"relevance judge\"".into(),
                vec!["relevance judge".to_owned()]
            )
        );
        assert_eq!(
            q(&[" banco de\tdados ", "lento"]),
            (
                "\"banco de\tdados\" lento".into(),
                vec!["banco de\tdados".to_owned()]
            )
        );
        // Spaces only around one word: still a word.
        assert_eq!(q(&[" parser "]), (" parser ".into(), none.clone()));
        // Its own quotes: the query syntax, whole, as the MCP tool takes it.
        assert_eq!(
            q(&["\"banco de dados\" lento"]),
            ("\"banco de dados\" lento".into(), none.clone())
        );
        // A prefix: words, since a phrase holds none.
        assert_eq!(q(&["config* parser"]), ("config* parser".into(), none));
    }

    #[test]
    fn the_hint_names_the_phrases() {
        assert_eq!(phrase_hint(&[]), None);
        let one = phrase_hint(&["relevance judge"]).unwrap();
        assert!(
            one.starts_with("\"relevance judge\" was searched as a phrase:"),
            "{one}"
        );
        let two = phrase_hint(&["a b", "c d"]).unwrap();
        assert!(
            two.starts_with("\"a b\", \"c d\" were searched as phrases:"),
            "{two}"
        );
        assert!(two.contains("separate arguments, without quotes"), "{two}");
    }
}
