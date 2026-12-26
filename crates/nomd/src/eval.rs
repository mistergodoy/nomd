//! `nomd eval` (#220): whether the context selection brings what matters,
//! measured against a synthetic project with an answer key, both frozen in
//! the repository (`crates/nomd/eval/`) and built into the binary.
//!
//! The project is in `project`, the answer key and what a case brings in
//! `answer_key`, the judge a run has in `judges`, and the measures and the
//! verdict in `report`.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use nomd_core::Store;
use nomd_core::context::RelevanceJudge;

use crate::judge::Which;
use crate::output::{out, outln};
use crate::relevance;

mod answer_key;
mod judges;
mod project;
mod report;

use answer_key::{Cases, cases, check, run_case};
use judges::{Judge, Recorded, Recorder, Replay};
use project::{Corpus, actor, build, corpus, write_database};
use report::{
    Report, SignalTally, by_tool, cases_table, regressions, score, signals_table, tools_table,
};

const CORPUS: &str = include_str!("../eval/corpus.json");
const CASES: &str = include_str!("../eval/cases.json");
/// Jev's recorded answers (see the module).
const ANSWERS: &str = include_str!("../eval/jev.json");

/// Runs every case with `judge` over a new database of the project.
/// `all` prints every case, not only those with a miss or noise.
fn measure(
    judge: Option<&dyn RelevanceJudge>,
    mode: Judge,
    corpus: &Corpus,
    cases: &Cases,
    all: bool,
) -> Result<Report> {
    let mut store = Store::open_in_memory(actor())?;
    build(&mut store, corpus)?;
    let mut scored = Vec::new();
    let mut signals: BTreeMap<String, SignalTally> = BTreeMap::new();
    for case in &cases.cases {
        let outcome =
            run_case(&mut store, case, judge).with_context(|| format!("case {}", case.id))?;
        scored.push(score(case, &outcome, &mut signals));
    }
    let tools = by_tool(&scored);
    let thresholds = mode.thresholds();
    let mut failures = regressions(&tools, &cases.thresholds[thresholds]);
    let judge_failed = scored.iter().filter(|s| s.judge_error.is_some()).count();
    if judge_failed > 0 {
        failures.push(format!(
            "the judge failed on {judge_failed} case(s): not a measure of the judge"
        ));
    }
    let verdict = if failures.is_empty() {
        format!("healthy (thresholds: {thresholds})")
    } else {
        format!(
            "regressed (thresholds: {thresholds}): {}",
            failures.join("; ")
        )
    };
    let text = format!(
        "== {}\n{}{}{}\nverdict: {verdict}\n",
        mode.label(),
        cases_table(&scored, all),
        tools_table(&tools),
        signals_table(&signals)
    );
    Ok(Report {
        text,
        failures,
        judge_failed,
    })
}

/// One report for each of `judges`, in order, each over a new database of the
/// project. `record`: where the live judge's answers are written, once it
/// answered every case.
fn evaluate(judges: &[Judge], record: Option<&Path>, all: bool) -> Result<Vec<Report>> {
    let corpus = corpus()?;
    let cases = cases()?;
    check(&corpus, &cases)?;
    let mut reports = Vec::new();
    for &mode in judges {
        let report = match mode {
            Judge::Off => measure(None, mode, &corpus, &cases, all)?,
            Judge::Recorded => {
                let recorded: Recorded =
                    serde_json::from_str(ANSWERS).context("reading eval/jev.json")?;
                measure(Some(&Replay(recorded)), mode, &corpus, &cases, all)?
            }
            Judge::Live(which) => {
                let inner = relevance::named(which).map_err(anyhow::Error::msg)?;
                let recorder = Recorder {
                    inner,
                    answers: RefCell::new(BTreeMap::new()),
                };
                let report = measure(Some(&recorder), mode, &corpus, &cases, all)?;
                if let Some(path) = record {
                    // Partial answers would fail the replay on the cases
                    // left without them: better the recording there was.
                    ensure!(
                        report.judge_failed == 0,
                        "{}\nthe judge failed on {} case(s): {} was left as it was",
                        report.text,
                        report.judge_failed,
                        path.display()
                    );
                    let recorded = Recorded {
                        judge: match which {
                            Which::Jev => "jev",
                            Which::Claude => "claude",
                        }
                        .to_owned(),
                        answers: recorder.answers.into_inner(),
                    };
                    let json = serde_json::to_string_pretty(&recorded)? + "\n";
                    std::fs::write(path, json)
                        .with_context(|| format!("writing {}", path.display()))?;
                }
                report
            }
        };
        reports.push(report);
    }
    Ok(reports)
}

/// The line the command opens with.
fn heading() -> Result<String> {
    let corpus = corpus()?;
    let cases = cases()?;
    Ok(format!(
        "nomd eval: synthetic project, {} items, {} rules, {} cases",
        corpus.items.len(),
        corpus.rules.len(),
        cases.cases.len()
    ))
}

/// `nomd eval`: the reports, then the verdict as the exit status. `out` only
/// writes the synthetic project's database there.
pub fn run(
    judge: Option<&str>,
    record: Option<&Path>,
    all: bool,
    out: Option<&Path>,
) -> Result<()> {
    if let Some(path) = out {
        write_database(path)?;
        outln!(
            "wrote the synthetic project to {}: nomd --db {} ...",
            path.display(),
            path.display()
        );
        return Ok(());
    }
    let judges = match judge {
        None => vec![Judge::Off, Judge::Recorded],
        Some("off") => vec![Judge::Off],
        Some("recorded") => vec![Judge::Recorded],
        Some("jev") => vec![Judge::Live(Which::Jev)],
        Some("claude") => vec![Judge::Live(Which::Claude)],
        Some(other) => bail!("--judge {other}: off, recorded, jev or claude"),
    };
    if record.is_some() && !matches!(judges[..], [Judge::Live(_)]) {
        bail!("--record writes a live judge's answers: give --judge jev or claude");
    }
    outln!("{}", heading()?);
    let reports = evaluate(&judges, record, all)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use nomd_core::context::RelevanceAsk;

    /// The measure CI runs (#220): the synthetic project, with no judge
    /// and with Jev's recorded answers, passes its thresholds.
    #[test]
    fn the_synthetic_project_is_healthy() {
        let reports = evaluate(&[Judge::Off, Judge::Recorded], None, true).unwrap();
        for r in &reports {
            assert!(r.failures.is_empty(), "{}", r.text);
        }
    }

    #[test]
    fn a_candidate_never_recorded_fails_the_replay() {
        let mut known = BTreeMap::new();
        known.insert("#1".to_owned(), true);
        let mut answers = BTreeMap::new();
        answers.insert("msg".to_owned(), known);
        let replay = Replay(Recorded {
            judge: "jev".into(),
            answers,
        });
        let candidate = |key: &str| nomd_core::context::Candidate {
            key: key.into(),
            kind: "note".into(),
            title: "t".into(),
            text: String::new(),
        };
        let one = [candidate("#1")];
        let ask = |candidates| RelevanceAsk {
            message: "msg",
            handoff: None,
            candidates,
        };
        assert_eq!(replay.relevant(&ask(&one)).unwrap(), vec!["#1".to_owned()]);
        let two = [candidate("#1"), candidate("#2")];
        assert!(replay.relevant(&ask(&two)).unwrap_err().contains("#2"));
    }

    #[test]
    fn the_database_written_has_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("eval.db");
        write_database(&path).unwrap();
        let store = Store::open_read_only(&path).unwrap();
        assert_eq!(
            store.get_item(4).unwrap().title,
            "Remarcar uma sessão deixa o horário antigo ocupado"
        );
        assert!(
            write_database(&path)
                .unwrap_err()
                .to_string()
                .contains("already exists")
        );
    }
}
