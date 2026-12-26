//! The judges, Jev and the `claude` CLI: which one runs, what reaches it, and
//! what is said of one that fails.

use super::*;

/// A Jev that answers every request with 503, as a TypeSafe that is down
/// does.
fn jev_down() -> (String, Got) {
    serve_recorded(|_| ("503 Service Unavailable", "down for maintenance".into()))
}

/// #291: the relevance judge fails (here Jev answers 503). The mechanical
/// selection goes in, and the message says so once per context epoch,
/// after its context, with the reason; every failure goes to stderr and
/// marks the entries it let through, and `nomd stats` counts it.
#[test]
fn a_failing_relevance_judge_is_said_once_and_recorded() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(
        d,
        &db,
        &[
            "add",
            "Sessões compartilhadas entre worktrees",
            "--kind",
            "note",
        ],
    );
    ok(d, &db, &["add", "Parser de configuração", "--kind", "note"]);
    let cwd = d.to_str().unwrap();
    let (url, _) = jev_down();
    let run = |event: &str, input: Value| -> (String, String) {
        let mut cmd = nomd_cmd();
        // The fake Jev is local: no proxy in the way (#393), and the
        // user's own ~/.claude settings stay out.
        for proxy in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            cmd.env_remove(proxy);
        }
        let mut child = cmd
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_SUMMARY", "off")
            .env("NOMD_KIND_JUDGE", "off")
            .env("NOMD_RELEVANCE", "jev")
            .env("NOMD_RELEVANCE_URL", &url)
            .env("TYPESAFE_API_KEY", "test-key")
            .env("NOMD_DB", &db)
            .env("USERPROFILE", cwd)
            .env("HOME", cwd)
            .args(["hook", event])
            .current_dir(d)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        common::feed(&mut child, &input.to_string());
        let out = child.wait_with_output().unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "hook {event}: {err}");
        let text = String::from_utf8(out.stdout).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        (context(&v).to_owned(), err)
    };
    let prompt = |text: &str| {
        run(
            "prompt",
            json!({"session_id": "cc-1", "cwd": cwd, "prompt": text}),
        )
    };
    let signals = |title: &str| -> String {
        let s = open(&db);
        s.connection()
            .query_row(
                "SELECT j.signals FROM injections j JOIN items i ON i.id = j.target_id
                  WHERE j.target_type = 'item' AND i.title = ?1",
                [title],
                |r| r.get(0),
            )
            .unwrap()
    };
    let notice = "the relevance judge failed on this message";
    run(
        "session-start",
        json!({"session_id": "cc-1", "cwd": cwd, "source": "startup"}),
    );

    let (_, last) = recorded_since(&db, 0);
    let (first, err) = prompt("sessões em worktrees");
    assert!(first.contains("Sessões compartilhadas"), "{first}");
    let tail = first.lines().last().unwrap();
    assert!(tail.starts_with(&format!("nomd: {notice}")), "{first}");
    assert!(
        tail.contains("Jev answered 503: down for maintenance"),
        "{first}"
    );
    assert!(tail.contains("NOMD_RELEVANCE=off"), "{first}");
    assert!(err.contains("relevance judge failed"), "{err}");
    let (recorded, _) = recorded_since(&db, last);
    assert_eq!(recorded, first, "recorded as sent (#103)");
    assert_eq!(
        signals("Sessões compartilhadas entre worktrees"),
        "text,judge_failed"
    );

    // It fails again: said once, still marked and on stderr.
    let (second, err) = prompt("parser de configuração");
    assert!(second.contains("Parser de configuração"), "{second}");
    assert!(!second.contains(notice), "once: {second}");
    assert!(err.contains("relevance judge failed"), "{err}");
    assert_eq!(signals("Parser de configuração"), "text,judge_failed");

    let stats = ok(d, &db, &["stats"]);
    assert!(stats.contains("relevance judge: failed on "), "{stats}");
    // By the messages' calls (#503).
    assert!(
        stats.contains(
            "relevance judge by message (2 recorded): answered 0 (kept 0 of 0 entries), failed \
             2, no time left 0, nothing to ask 0, no judge 0; waited for it: median "
        ),
        "{stats}"
    );
    assert!(stats.contains("judge_failed"), "{stats}");
}

/// #377: `nomd context --judge jev|claude` runs that judge or fails, with
/// the model NOMD_RELEVANCE_MODEL gives the judge NOMD_RELEVANCE picks, as
/// the hook does; `compare` names the judge it could not run and why, and
/// works with --prompt only; --judge needs --prompt or --claim.
#[test]
fn context_runs_the_judge_it_is_asked_for_or_says_why_not() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Parser de configuração", "--kind", "note"]);
    let fake = fake_relevance_claude(d);
    let fake = fake.to_str().unwrap();
    let args = d.join("args.txt");
    // No key and no judge from the user's environment: nothing here
    // reaches a real judge.
    let run = |cmd: &[&str], env: &[(&str, &str)]| -> (bool, String, String) {
        let _ = std::fs::remove_file(&args);
        let mut c = nomd_cmd();
        for var in [
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_PROJECT_DIR",
            "TYPESAFE_API_KEY",
            "NOMD_JUDGE_CMD",
            "NOMD_RELEVANCE",
            "NOMD_RELEVANCE_MODEL",
        ] {
            c.env_remove(var);
        }
        c.env("NOMD_SUMMARY", "off")
            .env("NOMD_KIND_JUDGE", "off")
            .env("NOMD_DB", &db);
        for (k, v) in env {
            c.env(k, v);
        }
        let out = c.args(cmd).current_dir(d).output().unwrap();
        (
            out.status.success(),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    };
    let model = || std::fs::read_to_string(&args).unwrap();
    let prompt = ["context", "--prompt", "parser de configuração"];
    let with = |judge: &'static str| [&prompt[..], &["--judge", judge]].concat();

    // Asked for by name and not available: an error, not the mechanical
    // selection as if the judge had kept everything.
    let (ok_, out, err) = run(&with("jev"), &[]);
    assert!(!ok_ && out.is_empty(), "{out}");
    assert!(
        err.contains("--judge jev: TYPESAFE_API_KEY is not set"),
        "{err}"
    );
    let (ok_, _, err) = run(&with("claude"), &[("PATH", d.to_str().unwrap())]);
    assert!(!ok_, "{err}");
    assert!(
        err.contains("--judge claude: the claude command was not found"),
        "{err}"
    );
    let (ok_, _, err) = run(&["context", "--claim", "1", "--judge", "jev"], &[]);
    assert!(!ok_ && err.contains("TYPESAFE_API_KEY"), "{err}");

    // The model the hook would use: NOMD_RELEVANCE's judge gets
    // NOMD_RELEVANCE_MODEL, the other its default.
    let claude = [
        ("NOMD_JUDGE_CMD", fake),
        ("NOMD_RELEVANCE", "claude"),
        ("NOMD_RELEVANCE_MODEL", "sonnet-test"),
    ];
    let (ok_, out, err) = run(&with("claude"), &claude);
    assert!(ok_, "{err}");
    assert!(model().contains("--model sonnet-test"), "{}", model());
    // The fake keeps nothing: the judge ran.
    assert!(out.contains("(nothing to inject)"), "{out}");
    assert!(err.contains("left out by the relevance judge: #1"), "{err}");
    let jev = [
        ("NOMD_JUDGE_CMD", fake),
        ("NOMD_RELEVANCE", "jev"),
        ("NOMD_RELEVANCE_MODEL", "jev-test"),
    ];
    let (ok_, _, err) = run(&with("claude"), &jev);
    assert!(ok_, "{err}");
    assert!(model().contains("--model haiku"), "{}", model());

    // compare: Jev unavailable, and why; Haiku with the hook's model, and
    // the entries judged listed before it.
    let (ok_, out, err) = run(&with("compare"), &claude);
    assert!(ok_, "{err}");
    assert!(
        out.contains("jev    unavailable: TYPESAFE_API_KEY is not set"),
        "{out}"
    );
    assert!(out.contains("judged: #1"), "{out}");
    assert!(out.contains("keeps: -"), "{out}");
    assert!(model().contains("--model sonnet-test"), "{}", model());

    // compare is for --prompt; --judge needs --prompt or --claim.
    let (ok_, _, err) = run(&["context", "--claim", "1", "--judge", "compare"], &claude);
    assert!(!ok_ && err.contains("--prompt only"), "{err}");
    let (ok_, _, err) = run(&["context", "--judge", "off"], &[]);
    assert!(!ok_ && err.contains("--prompt"), "{err}");
}

/// #389: the message goes to the relevance judge masked whoever gives it:
/// `nomd context --prompt` with `--judge claude`, `jev` and `compare`, as
/// the message hook does. What the fake `claude` read and what the fake
/// Jev got hold `[secret: …]` where the password and the token were.
#[test]
fn a_key_in_the_message_never_reaches_the_relevance_judge() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Parser de configuração", "--kind", "note"]);
    let fake = fake_relevance_claude(d);
    let (url, got) = jev_down();
    let read = d.join("prompt.txt");
    let message = "parser de configuração: postgres://app:Hunter22db@db/app e \
                   ghp_1234567890abcdefghijABCDEFGHIJ123456";
    // Only the fakes: no proxy in the way (#393), no model from the user's
    // environment, and the user's own ~/.claude settings stay out.
    let run = |args: &[&str], stdin: &str, relevance: &str| -> String {
        let _ = std::fs::remove_file(&read);
        let mut cmd = nomd_cmd();
        for var in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_PROJECT_DIR",
            "NOMD_RELEVANCE_MODEL",
        ] {
            cmd.env_remove(var);
        }
        let mut child = cmd
            .env("NOMD_SUMMARY", "off")
            .env("NOMD_KIND_JUDGE", "off")
            .env("NOMD_RELEVANCE", relevance)
            .env("NOMD_JUDGE_CMD", &fake)
            .env("NOMD_RELEVANCE_URL", &url)
            .env("TYPESAFE_API_KEY", "test-key")
            .env("NOMD_DB", &db)
            .env("USERPROFILE", cwd)
            .env("HOME", cwd)
            .args(args)
            .current_dir(d)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        common::feed(&mut child, stdin);
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let masked = |sent: &str| {
        assert!(
            !sent.contains("Hunter22db") && !sent.contains("ghp_"),
            "{sent}"
        );
        assert!(
            sent.contains("postgres://app:[secret: a password in a URL]@db/app"),
            "{sent}"
        );
        assert!(sent.contains("[secret: a GitHub token]"), "{sent}");
    };
    let claude_read = || {
        let sent = std::fs::read(&read).expect("the fake claude ran");
        masked(&String::from_utf8_lossy(&sent));
    };
    let jev_got = || {
        let sent = std::mem::take(&mut *got.lock().unwrap());
        assert!(!sent.is_empty(), "the fake Jev was called");
        for s in &sent {
            masked(s);
        }
    };

    let prompt = ["context", "--prompt", message, "--judge"];
    let out = run(&[&prompt[..], &["claude"]].concat(), "", "off");
    assert!(out.contains("(nothing to inject)"), "the judge ran: {out}");
    claude_read();
    run(&[&prompt[..], &["jev"]].concat(), "", "off");
    jev_got();
    let out = run(&[&prompt[..], &["compare"]].concat(), "", "off");
    assert!(out.contains("judged: #1"), "{out}");
    claude_read();
    jev_got();

    // The message hook, one conversation per judge: one that was given
    // the item already would not ask about it again.
    let message_hook = |session: &str, judge: &str| {
        let input = json!({"session_id": session, "cwd": cwd, "prompt": message});
        run(&["hook", "prompt"], &input.to_string(), judge);
    };
    message_hook("cc-1", "claude");
    claude_read();
    message_hook("cc-2", "jev");
    jev_got();
}

/// #390: a judge asked for that cannot run is said, not taken for `off`: an
/// unknown value of NOMD_KIND_JUDGE or NOMD_RELEVANCE, and `claude` without
/// the command. The item is created, and the message gets the mechanical
/// selection.
#[test]
fn a_judge_asked_for_that_cannot_run_is_said() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Parser de configuração", "--kind", "note"]);
    // The PATH without the folders that have a claude.
    let dirs: Vec<_> = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .filter(|p| {
            !["claude", "claude.exe", "claude.cmd"]
                .iter()
                .any(|n| p.join(n).is_file())
        })
        .collect();
    let path = std::env::join_paths(dirs).unwrap();
    let base = [
        ("PATH", path.to_str().unwrap()),
        ("USERPROFILE", cwd),
        ("HOME", cwd),
        ("TYPESAFE_API_KEY", ""),
    ];
    let run = |args: &[&str], stdin: &str, env: (&str, &str)| -> String {
        let out = nomd_env(d, &db, args, stdin, None, &[&base[..], &[env]].concat());
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "nomd {args:?}: {err}");
        String::from_utf8(out.stdout).unwrap()
    };
    let missing = "the claude command was not found in the PATH";
    let kind = "the second opinion on the kind did not run: ";
    let same = "the check for the same item already recorded did not run: ";
    let unknown = "unknown NOMD_KIND_JUDGE=\"on\" (use jev, claude or off)";

    let add = |title: &str, judge: &str| {
        let out = run(&["add", title], "", ("NOMD_KIND_JUDGE", judge));
        assert!(out.contains("created #"), "{out}");
        out
    };
    let out = add("Lexer drops the BOM", "on");
    assert!(out.contains(&format!("{kind}{unknown}")), "{out}");
    assert!(out.contains(&format!("{same}{unknown}")), "{out}");
    let out = add("Upload retries forever", "claude");
    assert!(out.contains(&format!("{kind}{missing}")), "{out}");
    // Off, and the default without its key, stay silent.
    for judge in ["off", "", "jev"] {
        let out = add(&format!("Quiet one {judge}"), judge);
        assert!(!out.contains("did not run"), "{judge:?}: {out}");
    }

    let message = |session: &str, judge: &str| {
        let input = json!({"session_id": session, "cwd": cwd, "prompt": "parser de configuração"});
        let out = run(
            &["hook", "prompt"],
            &input.to_string(),
            ("NOMD_RELEVANCE", judge),
        );
        let v: Value = serde_json::from_str(&out).unwrap();
        let text = context(&v).to_owned();
        assert!(text.contains("Parser de configuração"), "{judge:?}: {text}");
        text
    };
    let failed = "the relevance judge failed on this message";
    let out = message("cc-1", "on");
    assert!(
        out.contains(&format!("{failed} (unknown NOMD_RELEVANCE=\"on\"")),
        "{out}"
    );
    let out = message("cc-2", "claude");
    assert!(out.contains(&format!("{failed} ({missing}")), "{out}");
    for (session, judge) in [("cc-3", "off"), ("cc-4", "")] {
        let out = message(session, judge);
        assert!(!out.contains(failed), "{judge:?}: {out}");
    }
}

/// #384: a model's answer with a `}` before its first `{` and none after
/// it is a judge that failed, not a panic: the item and the topic are
/// created with the note that says why, and the message gets the
/// mechanical selection.
#[test]
fn an_answer_with_braces_out_of_order_fails_the_judge_without_a_panic() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Parser de configuração", "--kind", "note"]);
    let fake = fake_claude_answering(d, "} see {");
    let fake = fake.to_str().unwrap();
    // The user's own ~/.claude settings stay out.
    let base = [
        ("NOMD_JUDGE_CMD", fake),
        ("USERPROFILE", cwd),
        ("HOME", cwd),
    ];
    let run = |args: &[&str], stdin: &str, env: &[(&str, &str)]| -> (String, String) {
        let out = nomd_env(d, &db, args, stdin, None, &[&base[..], env].concat());
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "nomd {args:?}: {err}");
        (String::from_utf8(out.stdout).unwrap(), err)
    };
    let no_json = "the answer had no JSON";

    // The kind judge (`nomd add`, like create_item).
    let (out, err) = run(
        &["add", "Lexer drops the BOM", "--kind", "bug"],
        "",
        &[("NOMD_KIND_JUDGE", "claude")],
    );
    assert!(out.contains("created #2"), "{out}{err}");
    assert!(
        out.contains(&format!(
            "the second opinion on the kind did not run: {no_json}"
        )),
        "{out}{err}"
    );

    // The topic judge (`nomd topic add`, like create_topic).
    let topic = |name: &str, desc: &str, seen: &str, judge: &str| {
        run(
            &["topic", "add", name, desc, "--seen", seen],
            "",
            &[("NOMD_JUDGE", judge)],
        )
    };
    topic(
        "rede",
        "Networking: uploads, retries, HTTP errors and timeouts.",
        "1",
        "off",
    );
    let (out, err) = topic(
        "lexer",
        "Tokenizer of the configuration language: BOM, escapes.",
        "2",
        "claude",
    );
    assert!(out.contains("lexer"), "{out}{err}");
    assert!(
        format!("{out}{err}").contains(&format!("the semantic check did not run ({no_json})")),
        "{out}{err}"
    );

    // The relevance judge (the message hook): the mechanical selection.
    let relevance = [("NOMD_RELEVANCE", "claude")];
    let start = json!({"session_id": "cc-1", "cwd": cwd, "source": "startup"});
    run(&["hook", "session-start"], &start.to_string(), &relevance);
    let prompt = json!({"session_id": "cc-1", "cwd": cwd, "prompt": "parser de configuração"});
    let (out, err) = run(&["hook", "prompt"], &prompt.to_string(), &relevance);
    let v: Value = serde_json::from_str(&out).unwrap_or(Value::Null);
    let ctx = context(&v);
    assert!(ctx.contains("Parser de configuração"), "{out}{err}");
    assert!(
        ctx.contains("the relevance judge failed on this message") && ctx.contains(no_json),
        "{ctx}"
    );
}

/// #385: the kind judge's claude fails without reading a prompt longer
/// than the pipe's buffer (a long body): the note says the real reason,
/// not `writing the prompt: ...`, and the item is created.
#[test]
fn a_claude_that_fails_before_reading_a_long_prompt_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    let fake = fake_claude_failing(d, b"Invalid API key. Please run /login");
    let body = d.join("body.md");
    std::fs::write(&body, "A line of the body of a long item.\n".repeat(8_000)).unwrap();
    let out = nomd_env(
        d,
        &db,
        &[
            "add",
            "Lexer drops the BOM",
            "--kind",
            "bug",
            "--body-file",
            body.to_str().unwrap(),
        ],
        "",
        None,
        &[
            ("NOMD_KIND_JUDGE", "claude"),
            ("NOMD_JUDGE_CMD", fake.to_str().unwrap()),
            // The user's own ~/.claude settings stay out.
            ("USERPROFILE", cwd),
            ("HOME", cwd),
        ],
    );
    let (stdout, stderr) = (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    );
    assert!(out.status.success(), "{stderr}");
    assert!(stdout.contains("created #1"), "{stdout}{stderr}");
    assert!(
        stdout.contains("the second opinion on the kind did not run: claude exited with ")
            && stdout.contains(": Invalid API key. Please run /login\n"),
        "{stdout}{stderr}"
    );
    assert!(!stdout.contains("writing the prompt"), "{stdout}");
}

/// #387: with NOMD_KIND_JUDGE=claude the notes of `nomd add` name the
/// model that read the item (Haiku, or the one NOMD_KIND_JUDGE_MODEL
/// gives) and show no probability, instead of `Jev reads #1 as a bug
/// (1.00)`: Jev did not read it, and Claude gives no probability.
#[test]
fn the_kind_judge_notes_name_the_claude_model_that_read() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    let answer = json!({
        "kind": "bug", "also_task": false, "also_debt": false,
        "also_decision": true, "topic": "rede",
    });
    let fake = fake_claude_answering(d, &answer.to_string());
    let fake = fake.to_str().unwrap();
    let run = |args: &[&str], env: &[(&str, &str)]| -> String {
        let base = [
            ("NOMD_JUDGE_CMD", fake),
            // The user's own ~/.claude settings stay out.
            ("USERPROFILE", cwd),
            ("HOME", cwd),
        ];
        let out = nomd_env(d, &db, args, "", None, &[&base[..], env].concat());
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "nomd {args:?}: {err}");
        String::from_utf8(out.stdout).unwrap()
    };
    run(
        &[
            "topic",
            "add",
            "rede",
            "Networking: uploads, retries, HTTP errors and timeouts.",
            "--seen",
            "1",
        ],
        &[("NOMD_JUDGE", "off")],
    );

    let claude = [("NOMD_KIND_JUDGE", "claude")];
    let out = run(&["add", "Upload fails on 503", "--kind", "note"], &claude);
    assert!(
        out.starts_with(
            "created #1\nnote: Haiku reads #1 as a bug, not a note: a defect: something that \
             exists and behaves wrongly or breaks, to be fixed. If you agree, change it: nomd \
             update 1 --kind bug.\n"
        ),
        "{out}"
    );
    assert!(
        out.contains("note: Haiku reads #1 as also holding a decision: a choice"),
        "{out}"
    );
    assert!(
        out.contains("finds items by topic; Haiku reads it as about rede. Tag it: nomd tag 1"),
        "{out}"
    );
    assert!(!out.contains("Jev") && !out.contains("1.00"), "{out}");

    // Another model, named as given.
    let out = run(
        &["add", "Retry the upload on 503", "--kind", "task"],
        &[
            ("NOMD_KIND_JUDGE", "haiku"),
            ("NOMD_KIND_JUDGE_MODEL", "claude-sonnet-4-5"),
        ],
    );
    assert!(
        out.starts_with("created #2\nnote: claude-sonnet-4-5 reads #2 as a bug, not a task"),
        "{out}"
    );
    let args = std::fs::read_to_string(d.join("args.txt")).unwrap();
    assert!(args.contains("--model claude-sonnet-4-5"), "{args}");
}

/// #386: on Windows a broken `claude.cmd` says why in the OEM code page
/// (`ã` is 0xC6 in CP850). The topic judge's note carries that reason, read
/// with losses, instead of `claude exited with exit code: 1: ` and
/// nothing; and an answer with such a byte is still read (the synonym is
/// refused), instead of `unexpected output: EOF while parsing a value`.
#[test]
fn claude_output_that_is_not_utf8_is_read_not_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    let topic = |name: &str, desc: &str, seen: &str, judge: &str, fake: &Path| {
        let out = nomd_env(
            d,
            &db,
            &["topic", "add", name, desc, "--seen", seen],
            "",
            None,
            &[
                ("NOMD_JUDGE", judge),
                ("NOMD_JUDGE_CMD", fake.to_str().unwrap()),
                // The user's own ~/.claude settings stay out.
                ("USERPROFILE", cwd),
                ("HOME", cwd),
            ],
        );
        let text = format!(
            "{}{}",
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap()
        );
        (out.status.success(), text)
    };
    let rede = "Networking: uploads, retries, HTTP errors and timeouts.";
    let (created, out) = topic("rede", rede, "1", "off", d);
    assert!(created, "{out}");

    // The failure says why.
    let fake = fake_claude_failing(
        d,
        b"O sistema n\xc6o pode encontrar o caminho especificado.",
    );
    let (created, out) = topic(
        "lexer",
        "Tokenizer of the configuration language: BOM, escapes.",
        "2",
        "claude",
        &fake,
    );
    assert!(created, "{out}");
    assert!(
        out.contains("the semantic check did not run (claude exited with ")
            && out.contains(": O sistema n\u{FFFD}o pode encontrar o caminho especificado.)"),
        "{out}"
    );

    // The answer is read.
    let answer = [
        &br#"{"is_error": false, "result": "Mesmo assunto, n"#[..],
        b"\xc6",
        br#"o outro: {\"same_as\": \"rede\", \"close\": []}"}"#,
        b"\n",
    ]
    .concat();
    let fake = fake_claude_printing(d, &answer);
    let (created, out) = topic(
        "conexoes",
        "Connections to remote servers: sockets, proxies and handshakes.",
        "3",
        "claude",
        &fake,
    );
    assert!(!created, "{out}");
    assert!(
        out.contains("judged 'conexoes' the same subject as the topic 'rede'"),
        "{out}"
    );
    assert!(!out.contains("did not run"), "{out}");
}

/// #391: the topic judge's prompt is filled in one pass. A `{name}` or a
/// `{desc}` written in an existing topic's description reaches the model as
/// written, not as the proposed topic's name and description.
#[test]
fn keys_written_in_a_topic_reach_the_topic_judge_as_written() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    let fake = fake_claude_answering(d, r#"{"same_as": null, "close": []}"#);
    let topic = |name: &str, desc: &str, seen: &str, judge: &str| {
        let out = nomd_env(
            d,
            &db,
            &["topic", "add", name, desc, "--seen", seen],
            "",
            None,
            &[
                ("NOMD_JUDGE", judge),
                ("NOMD_JUDGE_CMD", fake.to_str().unwrap()),
                // The user's own ~/.claude settings stay out.
                ("USERPROFILE", cwd),
                ("HOME", cwd),
            ],
        );
        let text = format!(
            "{}{}",
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap()
        );
        assert!(out.status.success(), "{text}");
        text
    };
    topic(
        "modelos",
        "Prompt templates: {name}, {desc} and {pool} are filled in one pass.",
        "1",
        "off",
    );
    let out = topic(
        "lexer",
        "Tokenizer of the configuration language: BOM, escapes.",
        "2",
        "claude",
    );
    assert!(!out.contains("did not run"), "{out}");
    let prompt = std::fs::read_to_string(d.join("prompt.txt")).unwrap();
    assert!(
        prompt.contains(
            "- modelos: Prompt templates: {name}, {desc} and {pool} are filled in one pass."
        ),
        "{prompt}"
    );
    assert!(
        prompt.contains(
            "Proposed new topic: lexer: Tokenizer of the configuration language: BOM, escapes."
        ),
        "{prompt}"
    );
    assert_eq!(prompt.matches("lexer").count(), 1, "{prompt}");
}

/// #596: with `NOMD_JUDGE` unset the topic judge is Jev when
/// `TYPESAFE_API_KEY` is set (here one on a local port, down), and the
/// Claude Code CLI without the key, as before; a value given is that judge
/// whatever the key.
#[test]
fn the_topic_judge_is_jev_by_default_and_claude_without_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    let fake = fake_claude_answering(d, r#"{"same_as": null, "close": []}"#);
    let (url, got) = jev_down();
    let read = d.join("prompt.txt");
    // Only the fakes: no judge, model or key from the user's environment,
    // no proxy in the way (#393), and the user's own ~/.claude settings
    // stay out.
    let topic = |name: &str, desc: &str, seen: &str, env: &[(&str, &str)]| -> String {
        let _ = std::fs::remove_file(&read);
        let mut cmd = nomd_cmd();
        for var in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_PROJECT_DIR",
            "NOMD_JUDGE",
            "NOMD_JUDGE_MODEL",
            "TYPESAFE_API_KEY",
        ] {
            cmd.env_remove(var);
        }
        let out = cmd
            .env("NOMD_SUMMARY", "off")
            .env("NOMD_KIND_JUDGE", "off")
            .env("NOMD_RELEVANCE", "off")
            .env("NOMD_JUDGE_CMD", &fake)
            .env("NOMD_JUDGE_URL", &url)
            .env("NOMD_DB", &db)
            .env("USERPROFILE", cwd)
            .env("HOME", cwd)
            .envs(env.iter().copied())
            .args(["topic", "add", name, desc, "--seen", seen])
            .current_dir(d)
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{text}");
        text
    };
    let claude_ran = || read.exists();
    let jev_got = || std::mem::take(&mut *got.lock().unwrap()).len();
    let key = ("TYPESAFE_API_KEY", "test-key");

    // The first topic has none to be compared with: no judge is asked.
    topic(
        "rede",
        "Networking: uploads, retries, HTTP errors and timeouts.",
        "1",
        &[key],
    );
    assert!(!claude_ran());
    assert_eq!(jev_got(), 0);

    // Unset, with the key: Jev (down, so the topic comes with the note).
    let out = topic(
        "lexer",
        "Tokenizer of the configuration language: BOM, escapes.",
        "2",
        &[key],
    );
    assert_eq!(jev_got(), 1, "{out}");
    assert!(!claude_ran(), "{out}");
    assert!(
        out.contains("the semantic check did not run (Jev answered 503"),
        "{out}"
    );

    // Unset, without the key: the CLI, the default until #596.
    let out = topic("banco", "SQLite schema, migrations and queries.", "3", &[]);
    assert!(claude_ran(), "{out}");
    assert_eq!(jev_got(), 0, "{out}");
    assert!(!out.contains("did not run"), "{out}");

    // A value given is that judge, whatever the key.
    let out = topic(
        "cli",
        "Terminal commands, flags and their help text.",
        "4",
        &[key, ("NOMD_JUDGE", "claude")],
    );
    assert!(claude_ran(), "{out}");
    assert_eq!(jev_got(), 0, "{out}");
    let out = topic(
        "pagina",
        "The local HTML page: tabs, forms and styles.",
        "5",
        &[("NOMD_JUDGE", "jev")],
    );
    assert!(!claude_ran(), "{out}");
    assert_eq!(jev_got(), 0, "{out}");
    assert!(
        out.contains(
            "the semantic check did not run (NOMD_JUDGE=jev, but TYPESAFE_API_KEY is not set)"
        ),
        "{out}"
    );
}
