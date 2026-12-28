//! What a message brings: the items its words, paths and files point at, over
//! the threshold and within the budget.

use super::*;

/// Why each entry came, as recorded: what it is, and its signals.
fn recorded_signals(s: &Store) -> Vec<(String, String)> {
    s.connection()
        .prepare(
            "SELECT target_type, signals FROM injections
              WHERE target_type <> 'text' ORDER BY target_type",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn prompt_selects_by_citation_path_and_text() {
    let mut s = store();
    let cited = item(&mut s, Kind::Task, "Old finished task", None, &[]);
    done(&mut s, cited).unwrap();
    let by_path = item(
        &mut s,
        Kind::Debt,
        "Store has no connection pool",
        None,
        &["crates/nomd-core/src/store.rs"],
    );
    let by_text = item(
        &mut s,
        Kind::Decision,
        "Sessões compartilhadas entre worktrees",
        Some("O banco fica no git-common-dir"),
        &[],
    );
    let unrelated = item(&mut s, Kind::Task, "Write the README", None, &[]);
    let closed = item(&mut s, Kind::Task, "Sessão antiga de worktree", None, &[]);
    done(&mut s, closed).unwrap();

    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let t = prompt(
        &mut s,
        &format!("see #{cited}; change store.rs for the sessão em worktrees"),
    );
    assert!(
        t.contains("Old finished task"),
        "cited closed item comes: {t}"
    );
    assert!(t.contains("connection pool"), "path match: {t}");
    assert!(t.contains("Sessões compartilhadas"), "text match: {t}");
    assert!(t.contains("git-common-dir"), "body comes with it: {t}");
    assert!(!t.contains("README"), "{t}");
    assert!(
        !t.contains("Sessão antiga"),
        "closed task only when cited: {t}"
    );
    let _ = (by_path, by_text, unrelated);
}

#[test]
fn changed_files_and_path_rules() {
    let mut s = store();
    item(
        &mut s,
        Kind::Bug,
        "Parser drops BOM",
        None,
        &["src/parser/lex.rs"],
    );
    s.create_rule("src/parser/**", "Parser changes need a fuzz run", false)
        .unwrap();
    s.create_rule("docs/**", "Docs rule", false).unwrap();

    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let changed = vec!["src/parser/lex.rs".to_owned()];
    let c = s
        .context_prompt("go on", &changed, PROMPT_BUDGET, &DEFAULT_COUNTER)
        .unwrap();
    assert!(c.text.contains("Parser drops BOM"), "{}", c.text);
    assert_eq!(
        recorded_signals(&s),
        [
            ("item".to_owned(), "path_changed".to_owned()),
            ("rule".to_owned(), "path_changed".to_owned())
        ],
        "why each entry came is recorded"
    );
    assert!(c.text.contains("fuzz run"), "{}", c.text);
    assert!(!c.text.contains("Docs rule"), "{}", c.text);
}

/// #302, #856: a path with where in the file it points (line and column, as
/// rustc, clippy and the tests write it; a range of lines; the anchor of a
/// link) is the file: the item that refers to it and the rule scoped to it
/// come.
#[test]
fn path_with_a_position_is_the_file() {
    for at in [":1290:27", ":120-140", "#L10", "#L10-L20"] {
        path_with_position(at);
    }
}

fn path_with_position(at: &str) {
    let mut s = store();
    item(
        &mut s,
        Kind::Decision,
        "Signals with points and a threshold",
        None,
        &["crates/nomd-core/src/context.rs"],
    );
    s.create_rule("**/*.rs", "Rust changes need clippy", false)
        .unwrap();

    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let c = s
        .context_prompt(
            &format!("corrige o erro em crates/nomd-core/src/context.rs{at}"),
            &[],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
        )
        .unwrap();
    assert!(c.text.contains("Signals with points"), "{at}: {}", c.text);
    assert!(c.text.contains("need clippy"), "{at}: {}", c.text);
    assert_eq!(
        recorded_signals(&s),
        [
            ("item".to_owned(), "path_in_prompt".to_owned()),
            ("rule".to_owned(), "path_in_prompt".to_owned())
        ],
        "{at}"
    );
}

/// #856: a file whose name ends as a line anchor does is found by its name:
/// the item that refers to it and the rule scoped to it come.
#[test]
fn file_named_like_a_line_anchor_is_found() {
    let mut s = store();
    item(
        &mut s,
        Kind::Decision,
        "Signals with points and a threshold",
        None,
        &["docs/notes#L10"],
    );
    s.create_rule("docs/*#L10", "Anchored names need care", false)
        .unwrap();

    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let t = prompt(&mut s, "corrige o erro em docs/notes#L10");
    assert!(t.contains("Signals with points"), "{t}");
    assert!(t.contains("Anchored names"), "{t}");
    assert_eq!(
        recorded_signals(&s),
        [
            ("item".to_owned(), "path_in_prompt".to_owned()),
            ("rule".to_owned(), "path_in_prompt".to_owned())
        ]
    );
}

#[test]
fn blockers_and_parent_come_along() {
    let mut s = store();
    let epic = item(&mut s, Kind::Task, "Epic: hooks", None, &[]);
    let mut child = NewItem::new(Kind::Task, "Stop hook");
    child.parent_id = Some(epic);
    let child = s.create_item(child).unwrap();
    let blocker = item(&mut s, Kind::Task, "Decide session linking", None, &[]);
    s.link(blocker, LinkKind::Blocks, child).unwrap();

    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let t = prompt(&mut s, &format!("work on #{child}"));
    assert!(t.contains("Epic: hooks"), "{t}");
    assert!(t.contains("Decide session linking"), "{t}");
}

#[test]
fn prompt_dedupes_until_the_item_changes_or_context_resets() {
    let mut s = store();
    let id = item(&mut s, Kind::Task, "Budget overflow index", None, &[]);
    // Created before the session: not by it.
    s.start_session(Some("a")).unwrap();
    let q = format!("#{id}");
    assert!(prompt(&mut s, &q).contains("Budget overflow"));
    assert_eq!(prompt(&mut s, &q), "", "already injected");

    // Changed by this session alone (#81): the agent made the change.
    age_injections(&s);
    s.claim(id, "session-1").unwrap();
    s.update_item(
        id,
        ItemPatch {
            body: Some(Some("my own body".into())),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(prompt(&mut s, &q), "", "own change: not again");

    // Changed by another session: injected again, then deduped.
    s.start_session(Some("b")).unwrap();
    s.update_item(
        id,
        ItemPatch {
            body: Some(Some("now with a body".into())),
            ..Default::default()
        },
    )
    .unwrap();
    s.start_session(Some("a")).unwrap();
    assert!(
        prompt(&mut s, &q).contains("now with a body"),
        "changed: injected again"
    );
    assert_eq!(prompt(&mut s, &q), "");

    compact(&mut s);
    assert!(prompt(&mut s, &q).contains("Budget overflow"), "new epoch");
}

#[test]
fn what_the_session_created_is_not_given_back_to_it() {
    let mut s = store();
    s.start_session(Some("a")).unwrap();
    let mine = item(
        &mut s,
        Kind::Decision,
        "Weights stay until week 2",
        None,
        &[],
    );
    let q = format!("#{mine}");
    assert_eq!(prompt(&mut s, &q), "", "the agent wrote it");

    // Another session changes it: the agent no longer knows it as it is.
    s.start_session(Some("b")).unwrap();
    s.update_item(
        mine,
        ItemPatch {
            body: Some(Some("unless noise passes 50%".into())),
            ..Default::default()
        },
    )
    .unwrap();
    s.start_session(Some("a")).unwrap();
    assert!(prompt(&mut s, &q).contains("unless noise passes 50%"));

    // A compaction after the creation loses it too.
    let other = item(&mut s, Kind::Note, "Pilot started on Sunday", None, &[]);
    let q = format!("#{other}");
    assert_eq!(prompt(&mut s, &q), "");
    compact(&mut s);
    assert!(
        prompt(&mut s, &q).contains("Pilot started"),
        "after compaction"
    );
}

#[test]
fn what_does_not_fit_goes_to_the_index() {
    let mut s = store();
    let long = "x".repeat(500);
    let ids: Vec<i64> = (0..6)
        .map(|i| item(&mut s, Kind::Task, &format!("Item {i}"), Some(&long), &[]))
        .collect();
    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let q: Vec<String> = ids.iter().map(|i| format!("#{i}")).collect();
    let c = s
        .context_prompt(&q.join(" "), &[], 300, &CharRatio(3.0))
        .unwrap();
    assert!(c.injected >= 1 && c.indexed >= 1, "{c:?}");
    assert!(c.text.contains("also relevant"), "{}", c.text);
    assert_eq!(c.injected + c.indexed, 6);

    // Indexed items were not recorded: they can still come in full later.
    let rest = s
        .context_prompt(&q.join(" "), &[], 100_000, &CharRatio(3.0))
        .unwrap();
    assert_eq!(rest.injected, c.indexed, "{}", rest.text);
}

#[test]
fn one_common_word_is_not_enough() {
    let mut s = store();
    item(&mut s, Kind::Note, "Migração do banco para WAL", None, &[]);
    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let t = prompt(
        &mut s,
        "qual o estado do banco de testes e da documentação?",
    );
    assert_eq!(t, "", "only 'banco' matches");
    let t = prompt(&mut s, "o banco está em WAL?");
    assert!(t.contains("Migração"), "{t}");
}

#[test]
fn one_name_in_the_title_is_enough() {
    let mut s = store();
    item(
        &mut s,
        Kind::Decision,
        "SQLite + FTS5 embutido, não PostgreSQL nem Dolt",
        Some("Arquivo único, sem servidor."),
        &[],
    );
    item(
        &mut s,
        Kind::Task,
        "README: pôr os números do piloto",
        Some("Já tem a comparação da busca com o PostgreSQL."),
        &[],
    );
    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let t = prompt(&mut s, "vamos trocar o banco para postgresql?");
    assert!(t.contains("não PostgreSQL"), "name in the title: {t}");
    assert!(!t.contains("README"), "name only in the body: {t}");
}

#[test]
fn closed_work_does_not_set_the_bar_of_the_text_match() {
    // #249: what cannot enter uncited is left out of the search before the
    // ranking: it neither takes the candidates' places nor sets the best
    // score the ratios are measured against.
    let ask = "the upload retry backoff queue";
    for close in [
        |s: &mut Store, id| done(s, id).unwrap(),
        |s: &mut Store, id| s.set_status(id, Status::Discarded, None).unwrap(),
        |s: &mut Store, id| {
            done(s, id).unwrap();
            s.archive(id).unwrap()
        },
    ] {
        let mut s = store();
        filler(&mut s);
        let bug = item(
            &mut s,
            Kind::Bug,
            "Upload retry backoff queue fails",
            None,
            &[],
        );
        item(
            &mut s,
            Kind::Decision,
            "Transfers resume where they stopped",
            Some("An upload retry starts from the last chunk the server confirmed."),
            &[],
        );
        // No session yet: nothing is recorded as given.
        let t = prompt(&mut s, ask);
        assert!(t.contains("backoff queue fails"), "{t}");
        assert!(!t.contains("Transfers resume"), "far below the bug: {t}");

        close(&mut s, bug);
        s.ensure_session().unwrap();
        let t = prompt(&mut s, ask);
        assert!(!t.contains("backoff queue fails"), "{t}");
        assert!(
            t.contains("Transfers resume"),
            "the best that can enter: {t}"
        );
    }
}

#[test]
fn a_discarded_or_archived_decision_does_not_set_the_bar_of_a_claim() {
    // #249, the claim's side: among decisions and notes, the discarded and
    // archived ones are left out of the search before the ranking.
    for drop in [
        |s: &mut Store, id| s.set_status(id, Status::Discarded, None).unwrap(),
        |s: &mut Store, id| {
            s.set_status(id, Status::Discarded, None).unwrap();
            s.archive(id).unwrap()
        },
    ] {
        let mut s = store();
        filler(&mut s);
        let task = item(
            &mut s,
            Kind::Task,
            "Upload retry backoff queue",
            Some("Retries wait longer each time."),
            &[],
        );
        let old = item(
            &mut s,
            Kind::Decision,
            "Upload retry backoff queue in memory",
            Some("Retries wait longer each time, in a queue kept in memory."),
            &[],
        );
        let note = item(
            &mut s,
            Kind::Note,
            "Transfers resume where they stopped",
            Some("An upload retry starts from the last chunk the server confirmed."),
            &[],
        );
        let t = s
            .context_related(task, "MCP claim", &DEFAULT_COUNTER, None)
            .unwrap()
            .text;
        assert!(t.contains(&format!("#{old} ")), "{t}");
        assert!(
            !t.contains(&format!("#{note} ")),
            "far below the decision: {t}"
        );

        drop(&mut s, old);
        let t = s
            .context_related(task, "MCP claim", &DEFAULT_COUNTER, None)
            .unwrap()
            .text;
        assert!(!t.contains(&format!("#{old} ")), "{t}");
        assert!(
            t.contains(&format!("#{note} ")),
            "the best that can enter: {t}"
        );
    }
}

#[test]
fn priority_and_work_in_progress_do_not_lift_an_item_past_the_threshold() {
    // #250: the bonuses only order. A text match below the threshold stays
    // out at P0 and in progress: the judge is not asked about it, it does
    // not enter, and its blocker does not come either.
    let ask = "the upload retry backoff queue";
    let mut s = store();
    filler(&mut s);
    let best = item(
        &mut s,
        Kind::Bug,
        "Upload retry backoff queue fails",
        None,
        &[],
    );
    let mut n = NewItem::new(Kind::Task, "Upload retry of chunks");
    n.body = Some("Chunks wait for a server answer per part".into());
    n.priority = 0;
    n.refs = vec![(RefKind::File, "src/chunks.rs".into())];
    let weak = s.create_item(n).unwrap();
    s.set_status(weak, Status::InProgress, None).unwrap();
    let blocker = item(&mut s, Kind::Task, "Pick the chunk size", None, &[]);
    s.link(blocker, LinkKind::Blocks, weak).unwrap();

    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let judge = FakeJudge::new(&[format!("#{best}"), format!("#{weak}")], false);
    let ctx = s
        .context_prompt_with(ask, &[], PROMPT_BUDGET, &DEFAULT_COUNTER, Some(&judge))
        .unwrap();
    assert!(ctx.text.contains("backoff queue fails"), "{}", ctx.text);
    assert!(!ctx.text.contains("Upload retry of chunks"), "{}", ctx.text);
    assert!(!ctx.text.contains("chunk size"), "{}", ctx.text);
    assert_eq!(judge.asked.borrow()[0].2, [format!("#{best}")]);
    let t = prompt(&mut s, ask);
    assert!(!t.contains("Upload retry of chunks"), "no judge: {t}");

    // The text match is there, below the threshold: with the diff it adds
    // to it, and the item brings its blocker. The score recorded is the
    // signals' points, without the bonuses (1.7 here).
    let changed = vec!["src/chunks.rs".to_owned()];
    let t = s
        .context_prompt(ask, &changed, PROMPT_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    assert!(t.contains("Upload retry of chunks"), "{t}");
    assert!(t.contains("chunk size"), "{t}");
    let (score, signals) = score_and_signals(&s, weak);
    assert_eq!(signals, "path_changed,text");
    let text = score - 4.0;
    assert!((1.25..2.0).contains(&text), "text points {text}");
}

#[test]
fn the_bonuses_order_what_reached_the_threshold() {
    let mut s = store();
    let mut ids = Vec::new();
    for (title, priority) in [("Later P3 work", 3), ("Urgent P0 work", 0)] {
        let mut n = NewItem::new(Kind::Task, title);
        n.priority = priority;
        n.refs = vec![(RefKind::File, "src/lib.rs".into())];
        ids.push(s.create_item(n).unwrap());
    }

    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let t = s
        .context_prompt(
            "go on",
            &["src/lib.rs".to_owned()],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
        )
        .unwrap()
        .text;
    let (later, urgent) = (t.find("Later P3").unwrap(), t.find("Urgent P0").unwrap());
    assert!(urgent < later, "{t}");
    for id in ids {
        // The file's points, shared by the two that cite it (#823).
        assert_eq!(score_and_signals(&s, id), (2.0, "path_changed".to_owned()));
    }
}

#[test]
fn without_a_session_nothing_is_recorded() {
    let mut s = store();
    let id = item(&mut s, Kind::Task, "Anything", None, &[]);
    let q = format!("#{id}");
    assert!(prompt(&mut s, &q).contains("Anything"));
    assert!(
        prompt(&mut s, &q).contains("Anything"),
        "no dedupe without session"
    );
    let n: i64 = s
        .connection()
        .query_row("SELECT count(*) FROM injections", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0);
}

/// Everything in the text counts against the budget: the preamble and the
/// index of what did not fit too (#154). Only the "… and N more" line may
/// go past it, so the agent knows the list is cut.
#[test]
fn the_whole_context_fits_the_budget() {
    let mut s = store();
    let mut ids = Vec::new();
    for n in 0..40 {
        ids.push(item(
            &mut s,
            Kind::Task,
            &format!("A task with a fairly long title, number {n}"),
            Some(&"Some words of body to make each block cost. ".repeat(4)),
            &[],
        ));
    }
    s.start_session(Some("a")).unwrap();
    let cites: String = ids.iter().map(|id| format!("#{id} ")).collect();
    for budget in [200, 400, 900] {
        let t = s
            .context_prompt(&cites, &[], budget, &DEFAULT_COUNTER)
            .unwrap()
            .text;
        let more = t
            .lines()
            .find(|l| l.starts_with("... and "))
            .map_or(0, |l| DEFAULT_COUNTER.tokens(&format!("{l}\n")));
        let used = DEFAULT_COUNTER.tokens(&t);
        assert!(used <= budget + more, "{used} > {budget}: {t}");
        assert!(t.contains("... and "), "the cut is said: {t}");
    }
    // The start too, guide included.
    s.start_session(Some("b")).unwrap();
    let t = s
        .context_start(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    assert!(DEFAULT_COUNTER.tokens(&t) <= START_BUDGET, "{t}");
}

#[test]
fn what_was_recorded_is_read_whole_whatever_the_budget() {
    // #172: the budget is checked when the brief and the handoffs are
    // written; the start never cuts them, even with a small `--budget`.
    let mut s = store();
    s.start_session(Some("a")).unwrap();
    let long = "Did a long piece of work on the parser. ".repeat(40);
    s.record_session(&long, "Go on with the parser").unwrap();
    s.start_session(Some("b")).unwrap();
    let t = s.context_start(300, &DEFAULT_COUNTER).unwrap().text;
    assert!(t.contains(long.trim()), "{t}");
    assert!(t.contains("Go on with the parser"), "{t}");
    assert!(!t.contains("call todo to read it"), "{t}");
}

/// #174: a body is never cut. Up to `BODY_MAX_CHARS` it comes whole; past
/// it, only the title line, not given, so `show` brings all of it (no
/// `full`, no part of it twice).
#[test]
fn a_body_comes_whole_or_not_at_all() {
    use nomd_core::render::History;
    let mut s = store();
    let medium = format!("start {} end of the medium body", "word ".repeat(250));
    let long = format!("start {} end of the long body", "word ".repeat(900));
    let m = item(&mut s, Kind::Task, "Medium body", Some(&medium), &[]);
    let l = item(&mut s, Kind::Task, "Long body", Some(&long), &[]);
    s.start_session(Some("a")).unwrap();
    let t = prompt(&mut s, &format!("look at #{m} and #{l}"));
    assert!(t.contains("end of the medium body"), "{t}");
    assert!(!t.contains(" …"), "{t}");
    let chars = long.chars().count();
    assert!(
        t.contains(&format!(
            "Long body  (body of {chars} characters: show #{l} for it)"
        )),
        "{t}"
    );
    assert!(!t.contains("end of the long body"), "{t}");
    // Shown afterwards: whole, without `full`.
    let shown = s.show_text(l, History::Hidden, false).unwrap();
    assert!(shown.contains("end of the long body"), "{shown}");
    // The medium one was given whole: only what changed.
    let shown = s.show_text(m, History::Hidden, false).unwrap();
    assert!(!shown.contains("end of the medium body"), "{shown}");
}

/// #308: an item that cannot be read fails the context instead of leaving
/// it out in silence; a number cited that is no item is still nothing.
#[test]
fn an_item_that_cannot_be_read_is_an_error_not_an_empty_context() {
    let mut s = store();
    s.start_session(Some("cc-1")).unwrap();
    let work = s
        .create_item(NewItem::new(Kind::Task, "Write the tokenizer cache"))
        .unwrap();
    let note = s
        .create_item(NewItem::new(
            Kind::Note,
            "The tokenizer cache is keyed by hash",
        ))
        .unwrap();
    s.link(work, LinkKind::Related, note).unwrap();
    let ask = |s: &mut Store, q: &str| s.context_prompt(q, &[], PROMPT_BUDGET, &DEFAULT_COUNTER);
    ask(&mut s, "look at #999").unwrap();
    assert!(s.compact_instructions().unwrap().is_some());

    // Text that is not UTF-8 in a column only the read of the item takes.
    s.connection()
        .execute(
            "UPDATE items SET created_at = CAST(x'ff' AS TEXT) WHERE id = ?1",
            [note],
        )
        .unwrap();
    assert!(s.get_item(note).is_err());
    assert!(ask(&mut s, &format!("look at #{note}")).is_err());
    assert!(s.compact_instructions().is_err());
    assert!(
        s.context_related(work, "MCP claim", &DEFAULT_COUNTER, None)
            .is_err()
    );
}
