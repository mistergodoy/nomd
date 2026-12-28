//! The relevance judge: what it is asked, what its answer changes, one that
//! fails or declines; and the decisions a claim brings.

use super::*;

#[test]
fn relevance_judge_decides_only_on_weak_entries() {
    let mut s = store();
    let cited = item(&mut s, Kind::Task, "Cited task", None, &[]);
    let _named = item(
        &mut s,
        Kind::Debt,
        "Pool de conexões",
        None,
        &["src/store.rs"],
    );
    let kept = item(
        &mut s,
        Kind::Decision,
        "Sessões compartilhadas entre worktrees",
        Some("O banco fica no git-common-dir"),
        &[],
    );
    let dropped = item(
        &mut s,
        Kind::Note,
        "Worktrees de teste e sessões antigas",
        None,
        &[],
    );
    let in_diff = item(
        &mut s,
        Kind::Note,
        "Sobre o parser",
        None,
        &["src/parser.rs"],
    );
    s.ensure_session().unwrap();
    s.record_session("did the parser", "worktree sessions")
        .unwrap();

    let msg = format!("see #{cited} and src/store.rs: sessões em worktrees");
    let changed = vec!["src/parser.rs".to_owned()];
    let judge = FakeJudge::new(&[format!("#{kept}")], false);
    let ctx = s
        .context_prompt_with(
            &msg,
            &changed,
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
            Some(&judge),
        )
        .unwrap();

    let asked = judge.asked.borrow();
    assert_eq!(asked.len(), 1);
    let (message, handoff, keys) = &asked[0];
    assert_eq!(message, &msg);
    assert!(handoff.as_deref().unwrap().contains("did the parser"));
    let mut keys = keys.clone();
    keys.sort();
    let mut want = vec![
        format!("#{kept}"),
        format!("#{dropped}"),
        format!("#{in_diff}"),
    ];
    want.sort();
    assert_eq!(keys, want, "a #N or a path the user wrote is not judged");

    let t = &ctx.text;
    assert!(
        t.contains("Cited task") && t.contains("Pool de conexões"),
        "{t}"
    );
    assert!(
        t.contains("Sessões compartilhadas"),
        "kept by the judge: {t}"
    );
    assert!(!t.contains("Worktrees de teste"), "left out: {t}");
    assert!(
        !t.contains("Sobre o parser"),
        "a diff file is weak too: {t}"
    );
    let mut gone = ctx.dropped.clone();
    gone.sort();
    let mut want = vec![format!("#{dropped}"), format!("#{in_diff}")];
    want.sort();
    assert_eq!(gone, want);
    assert_eq!(ctx.kept, [format!("#{kept}")]);
    assert_eq!(ctx.judge_error, None);
    drop(asked);
    let signals = |id: i64| -> String {
        s.connection()
            .query_row(
                "SELECT signals FROM injections WHERE target_type = 'item' AND target_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(signals(kept), "text,judged", "what the judge kept says so");
    assert_eq!(signals(cited), "cited", "a #N is never judged");

    // Given already: not judged again, and nothing to ask.
    let again = FakeJudge::new(&[], false);
    let ctx = s
        .context_prompt_with(
            &msg,
            &changed,
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
            Some(&again),
        )
        .unwrap();
    let asked = again.asked.borrow();
    assert!(
        asked
            .iter()
            .all(|(_, _, k)| !k.contains(&format!("#{kept}"))),
        "{asked:?}"
    );
    assert!(!ctx.dropped.contains(&format!("#{kept}")));
}

/// #389: the message goes to the judge masked whoever calls (the hook
/// masks it before, `nomd context --prompt` gives it raw), and the
/// selection is the one the masked message makes: a word of the key
/// brings nothing.
#[test]
fn the_judge_never_gets_a_key_from_the_message() {
    let mut s = store();
    let parser = item(&mut s, Kind::Note, "Parser de configuração", None, &[]);
    let in_key = item(&mut s, Kind::Note, "Rotação da Hunter22db", None, &[]);
    s.ensure_session().unwrap();
    let raw = "parser de configuração: postgres://app:Hunter22db@db/app e \
               ghp_1234567890abcdefghijABCDEFGHIJ123456";
    let judge = FakeJudge::new(&[format!("#{parser}")], false);
    let ctx = s
        .context_prompt_with(raw, &[], PROMPT_BUDGET, &DEFAULT_COUNTER, Some(&judge))
        .unwrap();
    let asked = judge.asked.borrow();
    assert_eq!(asked.len(), 1);
    let (message, _, keys) = &asked[0];
    assert_eq!(
        message,
        "parser de configuração: postgres://app:[secret: a password in a URL]@db/app e \
         [secret: a GitHub token]"
    );
    assert_eq!(
        keys,
        &[format!("#{parser}")],
        "#{in_key} is in the key only"
    );
    assert!(ctx.text.contains("Parser de configuração"), "{}", ctx.text);
    assert!(!ctx.text.contains("Hunter22db"), "{}", ctx.text);
}

#[test]
fn a_failing_judge_leaves_the_mechanical_selection() {
    let mut s = store();
    item(
        &mut s,
        Kind::Decision,
        "Sessões compartilhadas entre worktrees",
        None,
        &[],
    );
    s.ensure_session().unwrap();
    let judge = FakeJudge::new(&[], true);
    let ctx = s
        .context_prompt_with(
            "sessões em worktrees",
            &[],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
            Some(&judge),
        )
        .unwrap();
    assert_eq!(ctx.judge_error.as_deref(), Some("no answer"));
    assert!(ctx.dropped.is_empty());
    assert!(ctx.text.contains("Sessões compartilhadas"), "{}", ctx.text);
    let signals: String = s
        .connection()
        .query_row(
            "SELECT signals FROM injections WHERE target_type = 'item'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        signals, "text,judge_failed",
        "not judged, and the failure says so (#291)"
    );

    // Nothing weak: the judge is not called.
    let quiet = FakeJudge::new(&[], false);
    let ctx = s
        .context_prompt_with(
            "nada a ver",
            &[],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
            Some(&quiet),
        )
        .unwrap();
    assert!(quiet.asked.borrow().is_empty());
    assert!(ctx.asked.is_empty());
}

/// A judge that has too little time left when it would be asked (the
/// hook's, #700).
struct Declining(std::cell::Cell<usize>);

impl RelevanceJudge for Declining {
    fn relevant(&self, _: &RelevanceAsk<'_>) -> Result<Vec<String>, String> {
        unreachable!("a judge that declines is not asked")
    }

    fn declines(&self) -> Option<String> {
        self.0.set(self.0.get() + 1);
        Some("1.2 s left".to_owned())
    }
}

/// #700 (review of 0ec07c7): a judge that declines, asked right before it
/// would be, leaves the selection as without a judge: nothing judged,
/// nothing left out, no failure said or marked; the reason goes to the
/// caller. With nothing weak, it is not even asked.
#[test]
fn a_judge_that_declines_leaves_the_selection_as_without_one() {
    let mut s = store();
    item(
        &mut s,
        Kind::Decision,
        "Sessões compartilhadas entre worktrees",
        None,
        &[],
    );
    s.ensure_session().unwrap();
    let judge = Declining(Default::default());
    let ctx = s
        .context_prompt_with(
            "sessões em worktrees",
            &[],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
            Some(&judge),
        )
        .unwrap();
    assert_eq!(judge.0.get(), 1);
    assert_eq!(ctx.judge_declined.as_deref(), Some("1.2 s left"));
    assert_eq!(ctx.judge_error, None);
    assert!(ctx.asked.is_empty() && ctx.dropped.is_empty());
    assert!(ctx.text.contains("Sessões compartilhadas"), "{}", ctx.text);
    let signals: String = s
        .connection()
        .query_row(
            "SELECT signals FROM injections WHERE target_type = 'item'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(signals, "text", "not judged, and nothing failed");

    let quiet = Declining(Default::default());
    let ctx = s
        .context_prompt_with(
            "nada a ver",
            &[],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
            Some(&quiet),
        )
        .unwrap();
    assert_eq!(quiet.0.get(), 0);
    assert_eq!(ctx.judge_declined, None);
}

#[test]
fn what_the_judge_left_out_comes_back_by_the_graph_alone() {
    // #303: the words bring a task, its parent and its blocker; the judge
    // keeps only the task. The parent and the blocker come by the graph,
    // recorded with that signal alone (not the match the judge refused),
    // and are not listed as left out.
    let ask = "upload retry backoff";
    let mut s = store();
    filler(&mut s);
    let parent = item(&mut s, Kind::Task, "Epic: upload retry backoff", None, &[]);
    let mut n = NewItem::new(Kind::Task, "Upload retry backoff for chunks");
    n.parent_id = Some(parent);
    let child = s.create_item(n).unwrap();
    let blocker = item(
        &mut s,
        Kind::Task,
        "Pick the upload retry backoff limits",
        None,
        &[],
    );
    s.link(blocker, LinkKind::Blocks, child).unwrap();
    let other = item(
        &mut s,
        Kind::Note,
        "Upload retry backoff in the CLI",
        None,
        &[],
    );

    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let judge = FakeJudge::new(&[format!("#{child}")], false);
    let ctx = s
        .context_prompt_with(ask, &[], PROMPT_BUDGET, &DEFAULT_COUNTER, Some(&judge))
        .unwrap();
    let mut asked = judge.asked.borrow()[0].2.clone();
    asked.sort();
    let mut want: Vec<String> = [parent, child, blocker, other]
        .iter()
        .map(|id| format!("#{id}"))
        .collect();
    want.sort();
    assert_eq!(asked, want, "all four came by the words");

    let t = &ctx.text;
    for title in ["Epic: upload", "for chunks", "backoff limits"] {
        assert!(t.contains(title), "{title}: {t}");
    }
    assert!(!t.contains("in the CLI"), "{t}");
    assert_eq!(ctx.kept, [format!("#{child}")]);
    assert_eq!(ctx.dropped, [format!("#{other}")]);
    assert_eq!(score_and_signals(&s, parent), (4.0, "parent".to_owned()));
    assert_eq!(score_and_signals(&s, blocker), (6.0, "blocker".to_owned()));
    assert_eq!(score_and_signals(&s, child).1, "text,judged");
}

#[test]
fn a_weak_entry_the_conversation_has_brings_no_blocker_or_parent() {
    // #312: the session showed a task, and a message matches it by its
    // words alone. It is not judged (it is not given again), and with a
    // judge it brings neither its parent nor its blocker: those come only
    // for what the judge kept, also when the judge is not called. With no
    // judge, or one that failed, the mechanical selection brings them.
    use nomd_core::render::History;
    let ask = "retentativa do upload na fila";
    let setup = || {
        let mut s = store();
        filler(&mut s);
        let parent = item(
            &mut s,
            Kind::Task,
            "Migrar o painel administrativo",
            None,
            &[],
        );
        let mut n = NewItem::new(Kind::Task, "Retentativa do upload na fila de envio");
        n.parent_id = Some(parent);
        let child = s.create_item(n).unwrap();
        let blocker = item(
            &mut s,
            Kind::Task,
            "Escolher o servidor de arquivos",
            None,
            &[],
        );
        s.link(blocker, LinkKind::Blocks, child).unwrap();
        let note = item(&mut s, Kind::Note, "Limites da fila de upload", None, &[]);
        // Created before the session: not by it.
        s.ensure_session().unwrap();
        let text = s.show_text(child, History::Hidden, false).unwrap();
        pull(&mut s, child, "MCP show", &text);
        (s, parent, blocker, note)
    };
    let came = |s: &Store, id: i64| -> bool {
        s.connection()
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM injections
                                 WHERE origin = 'prompt' AND target_type = 'item'
                                   AND target_id = ?1)",
                [id],
                |r| r.get(0),
            )
            .unwrap()
    };

    // The judge answers on the note alone and keeps it.
    let (mut s, parent, blocker, note) = setup();
    let judge = FakeJudge::new(&[format!("#{note}")], false);
    let ctx = s
        .context_prompt_with(ask, &[], PROMPT_BUDGET, &DEFAULT_COUNTER, Some(&judge))
        .unwrap();
    assert_eq!(judge.asked.borrow().len(), 1);
    assert_eq!(judge.asked.borrow()[0].2, [format!("#{note}")]);
    assert!(ctx.text.contains("Limites da fila"), "{}", ctx.text);
    for (id, title) in [
        (parent, "Migrar o painel"),
        (blocker, "Escolher o servidor"),
    ] {
        assert!(!ctx.text.contains(title), "{}", ctx.text);
        assert!(!came(&s, id), "{title}");
    }
    assert!(ctx.dropped.is_empty(), "{:?}", ctx.dropped);

    // Nothing else to judge: not called, and still nothing by the graph.
    let quiet = FakeJudge::new(&[], false);
    let ctx = s
        .context_prompt_with(ask, &[], PROMPT_BUDGET, &DEFAULT_COUNTER, Some(&quiet))
        .unwrap();
    assert!(quiet.asked.borrow().is_empty());
    assert!(ctx.asked.is_empty());
    for (id, title) in [
        (parent, "Migrar o painel"),
        (blocker, "Escolher o servidor"),
    ] {
        assert!(!ctx.text.contains(title), "{}", ctx.text);
        assert!(!came(&s, id), "{title}");
    }

    // Nor one with too little time left (#700): with nothing to ask it,
    // its time changes nothing, and it is not asked whether it declines.
    let late = Declining(Default::default());
    let ctx = s
        .context_prompt_with(ask, &[], PROMPT_BUDGET, &DEFAULT_COUNTER, Some(&late))
        .unwrap();
    assert_eq!(late.0.get(), 0);
    assert_eq!(ctx.judge_declined, None);
    assert!(!came(&s, parent) && !came(&s, blocker), "{}", ctx.text);

    // No judge, or one that failed: the mechanical selection.
    let failing = FakeJudge::new(&[], true);
    for judge in [None, Some(&failing as &dyn RelevanceJudge)] {
        let (mut s, parent, blocker, _) = setup();
        let ctx = s
            .context_prompt_with(ask, &[], PROMPT_BUDGET, &DEFAULT_COUNTER, judge)
            .unwrap();
        assert_eq!(ctx.judge_error.is_some(), judge.is_some());
        assert!(ctx.text.contains("Migrar o painel"), "{}", ctx.text);
        assert_eq!(score_and_signals(&s, parent), (4.0, "parent".to_owned()));
        assert_eq!(score_and_signals(&s, blocker), (6.0, "blocker".to_owned()));
    }
}

#[test]
fn claim_lists_related_decisions_and_notes() {
    // #97: linked, same file, text; only decisions and notes.
    let mut s = store();
    let task = item(
        &mut s,
        Kind::Task,
        "Tokenizer for the grammar",
        Some("Split source into tokens following the grammar rules."),
        &["src/lexer.rs"],
    );
    let linked = item(
        &mut s,
        Kind::Decision,
        "Hand-written parsers only",
        None,
        &[],
    );
    s.link(task, LinkKind::Related, linked).unwrap();
    let same_file = item(
        &mut s,
        Kind::Decision,
        "Lexer keeps byte offsets",
        None,
        &["src/lexer.rs"],
    );
    let by_text = item(
        &mut s,
        Kind::Note,
        "Tokenizer grammar ambiguity found",
        Some("The grammar has two token rules for the same input."),
        &[],
    );
    item(&mut s, Kind::Decision, "Use SQLite for state", None, &[]);
    item(
        &mut s,
        Kind::Task,
        "Another task on the lexer",
        None,
        &["src/lexer.rs"],
    );
    let gone = item(
        &mut s,
        Kind::Decision,
        "Old lexer choice",
        None,
        &["src/lexer.rs"],
    );
    s.set_status(gone, Status::Discarded, None).unwrap();

    // Without a judge: the mechanical ranking, linked first.
    let c = s
        .context_related(task, "MCP claim", &DEFAULT_COUNTER, None)
        .unwrap();
    let t = &c.text;
    assert!(
        t.starts_with(&format!(
            "## decisions and notes related to #{task} (titles only: call show for details)\n#{linked}"
        )),
        "{t}"
    );
    for want in [same_file, by_text] {
        assert!(t.contains(&format!("#{want} ")), "#{want} missing: {t}");
    }
    for title in ["SQLite", "Another task", "Old lexer"] {
        assert!(!t.contains(title), "{title}: {t}");
    }

    // The judge decides on all but the linked one, asked as "Work on #N".
    let judge = FakeJudge::new(&[format!("#{by_text}")], false);
    let c = s
        .context_related(task, "MCP claim", &DEFAULT_COUNTER, Some(&judge))
        .unwrap();
    let asked = judge.asked.borrow();
    assert!(
        asked[0]
            .0
            .starts_with(&format!("Work on #{task} (task): Tokenizer"))
    );
    assert!(!asked[0].2.contains(&format!("#{linked}")));
    assert!(c.text.contains(&format!("#{linked} ")) && c.text.contains(&format!("#{by_text} ")));
    assert!(!c.text.contains(&format!("#{same_file} ")), "{}", c.text);
    assert_eq!(c.dropped, vec![format!("#{same_file}")]);
    assert_eq!(c.kept, [format!("#{by_text}")]);
    // A failing judge leaves the mechanical ranking.
    let failing = FakeJudge::new(&[], true);
    let c = s
        .context_related(task, "MCP claim", &DEFAULT_COUNTER, Some(&failing))
        .unwrap();
    assert!(c.judge_error.is_some() && c.text.contains(&format!("#{same_file} ")));

    // In a session: recorded as pulled title lines via MCP claim, and not
    // listed again in the same epoch.
    s.start_session(Some("a")).unwrap();
    let first = s
        .context_related(task, "MCP claim", &DEFAULT_COUNTER, None)
        .unwrap();
    assert!(!first.text.is_empty());
    let (n, via): (i64, String) = s
        .connection()
        .query_row(
            "SELECT count(*), max(via) FROM injections
              WHERE origin = 'pulled' AND title_only = 1 AND target_type = 'item'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((n, via.as_str()), (3, "MCP claim"));
    assert!(
        s.context_related(task, "MCP claim", &DEFAULT_COUNTER, None)
            .unwrap()
            .text
            .is_empty()
    );
}

/// #535: the related decisions in steps, the judge reading with the store
/// free: one that another call gave the conversation meanwhile is not
/// listed again, nor is one discarded meanwhile, and the rest comes.
#[test]
fn related_decisions_given_while_the_judge_reads_do_not_come_twice() {
    let mut s = store();
    s.start_session(Some("a")).unwrap();
    let first = item(&mut s, Kind::Task, "Tokenizer", None, &["src/lexer.rs"]);
    let second = item(&mut s, Kind::Task, "Lookahead", None, &["src/parser.rs"]);
    s.start_session(Some("b")).unwrap();
    let both = item(
        &mut s,
        Kind::Decision,
        "Spans are byte offsets",
        None,
        &["src/lexer.rs", "src/parser.rs"],
    );
    let gone = item(&mut s, Kind::Note, "Old", None, &["src/lexer.rs"]);
    let stays = item(&mut s, Kind::Note, "Tabs", None, &["src/lexer.rs"]);
    s.start_session(Some("a")).unwrap();

    let read = s.related_ask(first).unwrap().judge(None);
    let other = s
        .context_related(second, "MCP show", &DEFAULT_COUNTER, None)
        .unwrap();
    assert!(other.text.contains(&format!("#{both} ")), "{}", other.text);
    s.set_status(gone, Status::Discarded, None).unwrap();
    let c = s.give_related(read, "MCP claim", &DEFAULT_COUNTER).unwrap();
    assert!(c.text.contains(&format!("#{stays} ")), "{}", c.text);
    for id in [both, gone] {
        assert!(!c.text.contains(&format!("#{id} ")), "#{id}: {}", c.text);
    }
}

/// `n` notes about `file`, one line each, and their ids.
fn citing(s: &mut Store, n: usize, file: &str) -> Vec<i64> {
    (0..n)
        .map(|i| item(s, Kind::Note, &format!("Zebra {i}"), None, &[file]))
        .collect()
}

/// The keys of `ids`, as a judge reads them.
fn keys(ids: &[i64]) -> Vec<String> {
    ids.iter().map(|id| format!("#{id}")).collect()
}

/// #823: a file dozens of items cite says little about each. With no judge
/// to decide (none, one that failed or one that declined), its points are
/// shared among them; a judge that answers still decides on all of them.
#[test]
fn a_changed_file_many_items_cite_brings_none_when_no_judge_decides() {
    let mut s = store();
    let many = citing(&mut s, 3, "README.md");
    let few = citing(&mut s, 2, "src/parser.rs");
    let closed = item(&mut s, Kind::Task, "Zebra closed", None, &["src/parser.rs"]);
    done(&mut s, closed).unwrap();
    let changed = ["README.md".to_owned(), "src/parser.rs".to_owned()];
    let mut ask = |judge: Option<&dyn RelevanceJudge>| {
        s.context_prompt_with("go on", &changed, PROMPT_BUDGET, &DEFAULT_COUNTER, judge)
            .unwrap()
    };
    let has = |text: &str, id: i64| text.contains(&format!("#{id} "));

    let failing = FakeJudge::new(&[], true);
    let declining = Declining(Default::default());
    for judge in [
        None,
        Some(&failing as &dyn RelevanceJudge),
        Some(&declining),
    ] {
        let ctx = ask(judge);
        assert!(few.iter().all(|&id| has(&ctx.text, id)), "{}", ctx.text);
        assert!(!many.iter().any(|&id| has(&ctx.text, id)), "{}", ctx.text);
        // The closed one does not take a share.
        assert!(!has(&ctx.text, closed), "{}", ctx.text);
    }

    let judge = FakeJudge::new(&keys(&many[..1]), false);
    let ctx = ask(Some(&judge));
    let mut asked = judge.asked.borrow()[0].2.clone();
    asked.sort();
    let mut want = keys(&[many, few].concat());
    want.sort();
    assert_eq!(asked, want);
    assert_eq!(ctx.kept.len(), 1);
}

/// #823: a path the user wrote is a strong signal while few items cite it;
/// past that the judge decides, and with none it brings none by itself.
#[test]
fn a_written_path_many_items_cite_goes_to_the_judge() {
    let mut s = store();
    let few = citing(&mut s, 4, "src/parser.rs");
    let many = citing(&mut s, 5, "README.md");
    // A rule scoped to the file stays strong, however many cite it.
    s.create_rule("**/README.md", "Keep both languages", false)
        .unwrap();
    let ask = "look at src/parser.rs and README.md";
    let judge = FakeJudge::new(&keys(&many[..1]), false);
    let ctx = s
        .context_prompt_with(ask, &[], PROMPT_BUDGET, &DEFAULT_COUNTER, Some(&judge))
        .unwrap();
    let mut asked = judge.asked.borrow()[0].2.clone();
    asked.sort();
    assert_eq!(asked, keys(&many));
    assert_eq!(ctx.injected, 6, "{}", ctx.text);
    assert!(ctx.text.contains("Keep both"), "{}", ctx.text);
    assert!(ctx.text.contains(&format!("#{} ", many[0])), "{}", ctx.text);

    let ctx = s
        .context_prompt(ask, &[], PROMPT_BUDGET, &DEFAULT_COUNTER)
        .unwrap();
    assert_eq!(ctx.injected, 5, "{}", ctx.text);
    assert!(
        few.iter().all(|id| ctx.text.contains(&format!("#{id} "))),
        "{}",
        ctx.text
    );
}

/// #823: an item that writes the same file two ways gets its points once.
/// Counted twice, five items citing it would each pass the threshold.
#[test]
fn a_file_an_item_cites_in_two_spellings_counts_once() {
    let mut s = store();
    let spellings: [&[&str]; 5] = [
        &["src/parser.rs", "./src/parser.rs"],
        &["src/parser.rs", r"src\parser.rs"],
        &["src/parser.rs", "parser.rs"],
        &["src/parser.rs"],
        &["src/parser.rs"],
    ];
    let mut ids: Vec<i64> = Vec::new();
    for files in spellings {
        ids.push(item(&mut s, Kind::Note, "Zebra", None, files));
    }
    let changed = ["src/parser.rs".to_owned()];
    for (ask, changed) in [("go on", &changed[..]), ("look at src/parser.rs", &[])] {
        // No judge: a fifth of the points each, under the threshold.
        let ctx = s
            .context_prompt(ask, changed, PROMPT_BUDGET, &DEFAULT_COUNTER)
            .unwrap();
        assert_eq!(ctx.injected, 0, "{ask}: {}", ctx.text);
        // With one, it decides on all five, the two spellings too.
        let judge = FakeJudge::new(&[], false);
        s.context_prompt_with(ask, changed, PROMPT_BUDGET, &DEFAULT_COUNTER, Some(&judge))
            .unwrap();
        let mut asked = judge.asked.borrow()[0].2.clone();
        asked.sort();
        assert_eq!(asked, keys(&ids), "{ask}");
    }

    // Two files are still two: both shares count.
    let two = item(
        &mut s,
        Kind::Note,
        "Zebra two",
        None,
        &["src/parser.rs", "src/lexer.rs"],
    );
    let changed = ["src/parser.rs".to_owned(), "src/lexer.rs".to_owned()];
    let ctx = s
        .context_prompt("go on", &changed, PROMPT_BUDGET, &DEFAULT_COUNTER)
        .unwrap();
    assert_eq!(ctx.injected, 1, "{}", ctx.text);
    assert!(ctx.text.contains(&format!("#{two} ")), "{}", ctx.text);
}

/// #823: a short name in the message matches every file so named, but the
/// whole paths beside it still tell them apart; and a short reference is no
/// second file.
#[test]
fn a_short_name_beside_whole_paths_does_not_merge_their_files() {
    let mut s = store();
    citing(&mut s, 4, "src/a/parser.rs");
    citing(&mut s, 4, "src/b/parser.rs");
    let both = ["src/a/parser.rs", "src/b/parser.rs"];
    let both = item(&mut s, Kind::Note, "Zebra both", None, &both);
    // One file in two spellings: a share of one path only.
    let one = ["parser.rs", "src/b/parser.rs"];
    item(&mut s, Kind::Note, "Zebra one", None, &one);
    for ask in [
        "parser.rs: see src/a/parser.rs and src/b/parser.rs",
        "see src/a/parser.rs and src/b/parser.rs, each parser.rs",
    ] {
        let ctx = s
            .context_prompt(ask, &[], PROMPT_BUDGET, &DEFAULT_COUNTER)
            .unwrap();
        assert_eq!(ctx.injected, 1, "{ask}: {}", ctx.text);
        assert!(ctx.text.contains(&format!("#{both} ")), "{}", ctx.text);
    }
}

/// #823: a short reference that two whole paths of one length match goes to
/// the same one whatever their order, so the order does not change what goes
/// in: on the path four items cite, it would leave all of them out.
#[test]
fn the_order_of_the_paths_does_not_change_what_a_short_reference_brings() {
    let mut s = store();
    citing(&mut s, 1, "src/a/parser.rs");
    citing(&mut s, 4, "src/b/parser.rs");
    item(&mut s, Kind::Note, "Zebra short", None, &["parser.rs"]);
    for ask in [
        "parser.rs: see src/a/parser.rs and src/b/parser.rs",
        "parser.rs: see src/b/parser.rs and src/a/parser.rs",
    ] {
        let ctx = s
            .context_prompt(ask, &[], PROMPT_BUDGET, &DEFAULT_COUNTER)
            .unwrap();
        assert_eq!(ctx.injected, 6, "{ask}: {}", ctx.text);
    }
}

/// #823: git's paths are whole, so a changed file at the root is not a short
/// name of another.
#[test]
fn changed_files_of_the_same_name_are_two() {
    let mut s = store();
    citing(&mut s, 2, "README.md");
    citing(&mut s, 2, "docs/README.md");
    let both = ["README.md", "docs/README.md"];
    let both = item(&mut s, Kind::Note, "Zebra both", None, &both);
    let mut changed = ["README.md".to_owned(), "docs/README.md".to_owned()];
    for _ in 0..2 {
        let ctx = s
            .context_prompt("go on", &changed, PROMPT_BUDGET, &DEFAULT_COUNTER)
            .unwrap();
        assert_eq!(ctx.injected, 1, "{changed:?}: {}", ctx.text);
        assert!(ctx.text.contains(&format!("#{both} ")), "{}", ctx.text);
        changed.reverse();
    }
}
