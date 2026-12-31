//! The judges of what `add`, `update`, `rule` and `import-md` write: what is
//! already recorded, the kind, the links and what it contradicts.

use super::*;

#[test]
fn add_brings_the_second_opinion_on_the_kind() {
    // #231.
    let (dir, db) = new_project();
    let d = dir.path();
    let add = |url: &str, args: &[&str]| {
        let out = nomd_with_jev(d, &db, url, args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };

    // A note that describes a defect: created as asked, with the advice.
    let (url, _) = serve_once(
        "200 OK",
        r#"{"answers": {"kind": {"type": "choice", "choice": "bug",
            "probabilities": {"bug": 0.9, "note": 0.1}}}}"#,
    );
    let out = add(&url, &["add", "Upload fails on 503", "--kind", "note"]);
    assert!(
        out.starts_with("created #1\nnote: Jev reads #1 as a bug (0.90)"),
        "{out}"
    );
    assert!(ok(d, &db, &["show", "1"]).contains("kind: note"));

    // A task that also sets a decision.
    let (url, _) = serve_once(
        "200 OK",
        r#"{"answers": {"kind": {"choice": "task", "probabilities": {"task": 0.8}},
            "also_decision": {"noul": 0.9}}}"#,
    );
    let out = add(&url, &["add", "List only open items in the TODO"]);
    assert!(out.contains("as also holding a decision (0.90)"), "{out}");

    // Jev out of reach (it hangs up on every call): the item is there all
    // the same.
    let (gone, url) = listen();
    std::thread::spawn(move || gone.incoming().for_each(drop));
    let out = add(&url, &["add", "Write the docs"]);
    assert!(
        out.starts_with("created #3\nnote: the second opinion on the kind did not run"),
        "{out}"
    );
    assert!(ok(d, &db, &["show", "3"]).contains("Write the docs"));
}

/// #393: a judge's endpoint on this machine is reached with a proxy in the
/// environment, which would look for it on its own.
#[test]
fn a_local_endpoint_is_called_without_the_proxy() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    ok(dir.path(), &db, &["init"]);
    let (url, _) = serve_once(
        "200 OK",
        r#"{"answers": {"kind": {"choice": "bug", "probabilities": {"bug": 0.9}}}}"#,
    );
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", proxy.local_addr().unwrap());
    std::thread::spawn(move || proxy.incoming().for_each(drop));
    let mut cmd = common::command(env!("CARGO_BIN_EXE_nomd"));
    for var in ["NO_PROXY", "no_proxy", "CLAUDE_CODE_SESSION_ID"] {
        cmd.env_remove(var);
    }
    for var in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        cmd.env(var, &at);
    }
    let out = cmd
        .env("NOMD_KIND_JUDGE", "jev")
        .env("NOMD_KIND_JUDGE_URL", &url)
        .env("TYPESAFE_API_KEY", "test-key")
        .env("NOMD_DB", &db)
        .current_dir(dir.path())
        .args(["add", "Upload fails on 503", "--kind", "note"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("note: Jev reads #1 as a bug (0.90)"),
        "{text}"
    );
}

/// #515: `update` of a decision and `rule add` name what the new text
/// contradicts, with the CLI's calls; a judge that fails stops neither.
#[test]
fn an_edited_decision_and_a_rule_name_what_they_contradict() {
    let (dir, db) = new_project();
    let d = dir.path();
    for title in [
        "Uploads retry 503 errors three times",
        "Uploads log 503 errors to the console",
    ] {
        ok(d, &db, &["add", title, "--kind", "decision"]);
    }
    let run = |url: &str, args: &[&str]| {
        let out = nomd_with_jev(d, &db, url, args);
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let (url, _) =
        serve_always(r#"{"answers": {"conflict_1": {"noul": 0.95}, "conflict_2": {"noul": 0.1}}}"#);
    let text = "Uploads never retry 503 errors";
    let edit = ["update", "2", "--body", text];
    let similar = run(&url, &["similar", "2", "--body", text]);
    assert!(
        similar.contains("#1 0.95 decision: Uploads retry 503 errors three times  contradicts"),
        "{similar}"
    );
    // With no judge, what is close in words (#809).
    let close = "#1 decision: Uploads retry 503 errors three times";
    for args in [
        &["similar", "2", "--body", text][..],
        &["similar", "--rule", text][..],
    ] {
        let out = ok(d, &db, args);
        assert!(
            out.contains(close) && out.contains("(no judge: close in words only)"),
            "{out}"
        );
    }
    let out = run(&url, &edit);
    assert!(
        out.contains("note: Jev reads decision #2 as diverging from or contradicting #1 (0.95)")
            && out.contains("nomd status 1 discarded"),
        "{out}"
    );
    assert!(run(&url, &["similar", "--rule", text]).contains("#1 0.95"));
    let out = run(&url, &["rule", "add", text]);
    assert!(
        out.contains("created rule R1\nnote: Jev reads rule R1 as diverging")
            && out.contains("nomd rule edit 1"),
        "{out}"
    );
    // No answer to read: written, and said not to be checked.
    let (broken, _) = serve_always("{}");
    for (args, what) in [
        (
            &["update", "2", "--title", "Uploads hide 503 errors"][..],
            "decision",
        ),
        (&["rule", "add", "Uploads hide 503 errors"][..], "rule"),
    ] {
        let out = run(&broken, args);
        assert!(
            out.contains(&format!(
                "note: the check for what the {what} diverges from or contradicts did not run: "
            )),
            "{out}"
        );
    }
}

/// What is already recorded is complemented, not created again (#237).
#[test]
fn add_refuses_what_is_already_recorded() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(
        d,
        &db,
        &[
            "add",
            "Retry the upload on 503 errors",
            "--body",
            "The upload fails with 503 from the server: retry it three times.",
        ],
    );
    let (url, _) = serve_always(
        r##"{"answers": {"same": {"type": "choice", "choice": "#1",
            "probabilities": {"#1": 0.93, "none": 0.07}}}}"##,
    );
    let run = |args: &[&str]| nomd_with_jev(d, &db, &url, args);
    let again = [
        "add",
        "Retry uploads when the server answers 503",
        "--body",
        "Uploads fail with a 503 error; retry them.",
    ];
    let out = run(&again);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("not created"), "{err}");
    assert!(
        err.contains(
            "#1 (0.93) task: Retry the upload on 503 errors\n  | The upload fails with 503 from \
             the server: retry it three times.\nCompare the two."
        ),
        "{err}"
    );
    assert!(err.contains("--not-same-as 1"), "{err}");
    // How to complement it, with a command the CLI has (#378).
    assert!(
        err.contains("complement it with what is new (nomd update 1 --append --body"),
        "{err}"
    );
    assert!(!err.contains("update_item"), "{err}");
    assert!(!ok(d, &db, &["ls"]).contains("Retry uploads"));
    // Looked at and not the same: created.
    let mut args = again.to_vec();
    args.extend(["--not-same-as", "1"]);
    let out = run(&args);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("created #2"));
    // What the check sees, for an item already there.
    let out = run(&["similar", "2"]);
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(
        shown.contains("#1 0.93 Retry the upload on 503 errors  same"),
        "{shown}"
    );
    // Without a judge, only what is close in words.
    let shown = ok(d, &db, &["similar", "2"]);
    assert!(
        shown.contains("#1 Retry the upload on 503 errors"),
        "{shown}"
    );
    assert!(shown.contains("(no judge"), "{shown}");
}

/// #782: with an unknown NOMD_KIND_JUDGE, an import and an update that
/// makes an item a decision say why no judge read it against the project
/// objective; with the judge off, or no objective, they say nothing of it.
#[test]
fn an_unknown_judge_is_said_by_import_md_and_by_an_update_to_a_decision() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    std::fs::write(
        d.join("decisions.md"),
        "# Decisions\n\n## Items live in SQLite\n\nOne file, no server.\n\n\
         ## Texts are UTF-8\n\nNothing else is read.\n",
    )
    .unwrap();
    let note = "note: the check against the project objective did not run: unknown \
                NOMD_KIND_JUDGE=\"on\" (use jev, claude or off)";
    let objective = "A local memory for any harness.";
    for (judge, with_objective, said) in [("on", true, 1), ("off", true, 0), ("on", false, 0)] {
        let db = d.join(format!("{judge}-{with_objective}.db"));
        let run = |args: &[&str]| {
            let out = common::command(env!("CARGO_BIN_EXE_nomd"))
                .env_remove("CLAUDE_CODE_SESSION_ID")
                .env("NOMD_KIND_JUDGE", judge)
                .env("TYPESAFE_API_KEY", "")
                .current_dir(d)
                .arg("--db")
                .arg(&db)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        run(&["init"]);
        run(&["add", "Exports are JSON", "--kind", "note"]);
        let version = nomd_core::objective_version(objective);
        let item = nomd_core::item_version("Exports are JSON", None);
        let mut update = vec!["update", "1", "--kind", "decision"];
        if with_objective {
            run(&["objective", "--set", objective]);
            update.extend(["--objective", "agrees", "--objective-version", &version]);
            update.extend(["--item-version", &item]);
        }
        let out = run(&update);
        assert!(out.starts_with("updated #1"), "{out}");
        assert_eq!(out.matches(note).count(), said, "{judge}: {out}");
        // Once, however many decisions it brings.
        let out = run(&["import-md", "decisions.md", "--apply"]);
        assert!(out.contains("imported: 2 item(s)"), "{out}");
        assert_eq!(out.matches(note).count(), said, "{judge}: {out}");
        // Nothing left to import, nothing unchecked.
        let out = run(&["import-md", "decisions.md", "--apply"]);
        assert!(!out.contains("did not run"), "{judge}: {out}");
    }
}

/// #245: what `add` refuses never reaches the judge: a secret is refused
/// before it leaves the machine, invalid input before a call.
#[test]
fn add_checks_the_item_before_asking_the_judge() {
    let (dir, db) = new_project();
    let d = dir.path();
    let title = "Deploy the release with the GitHub token";
    ok(
        d,
        &db,
        &[
            "add",
            title,
            "--body",
            "Push the release tag to GitHub with the deploy token.",
        ],
    );
    let (url, got) = serve_always(
        r#"{"answers": {"same": {"type": "choice", "choice": "none",
            "probabilities": {"none": 0.99}}}}"#,
    );
    let run = |args: &[&str]| nomd_with_jev(d, &db, &url, args);
    let body = "Push the release tag to GitHub with ghp_1234567890abcdefghijABCDEFGHIJ123456.";
    for (args, msg) in [
        (
            ["add", title, "--body", body],
            "the body looks like it holds a secret (a GitHub token",
        ),
        (["add", title, "--tag", "nope"], "'nope' is not a topic"),
        (["add", title, "--due", "tomorrow"], "YYYY-MM-DD"),
    ] {
        let out = run(&args);
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(msg), "{err}");
        assert!(!err.contains("ghp_"), "{err}");
    }
    assert!(got.lock().unwrap().is_empty(), "{:?}", got.lock().unwrap());
    assert_eq!(ok(d, &db, &["ls"]).lines().count(), 1);
    // A valid item is asked about: the judge is there.
    let out = run(&[
        "add",
        "Deploy the release with the GitHub token from CI",
        "--body",
        "Push the release tag to GitHub with the deploy token, from CI.",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let got = got.lock().unwrap();
    assert!(got.iter().any(|r| r.contains("token, from CI")), "{got:?}");
    assert!(got.iter().all(|r| !r.contains("ghp_")), "{got:?}");
}

/// A new item comes with the items it bears on and its missing topic (#238).
#[test]
fn add_names_what_to_link_and_the_topic_missing() {
    let (dir, db) = new_project();
    let d = dir.path();
    add_net(d, &db);
    ok(
        d,
        &db,
        &[
            "add",
            "Uploads retry 503 errors three times",
            "--kind",
            "decision",
            "--tag",
            "net",
        ],
    ); // #1
    let (url, _) = serve_always(
        r#"{"answers": {"related_1": {"type": "noul", "noul": 0.97},
            "kind": {"choice": "bug", "probabilities": {"bug": 0.9}},
            "topic": {"choice": "net", "probabilities": {"net": 0.88}}}}"#,
    );
    let add = ["add", "Upload retry on 503 errors loops", "--kind", "bug"];
    let out = nomd_with_jev(d, &db, &url, &add);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = String::from_utf8(out.stdout).unwrap();
    assert!(
        out.starts_with(
            "created #2\nnote: Jev suggests #2 may bear on #1 (0.97) decision: Uploads retry 503 \
             errors three times. A suggestion: you decide."
        ),
        "{out}"
    );
    // The commands of the CLI, not the MCP calls (#378).
    assert!(out.contains(": nomd link 2 related 1 (blocks"), "{out}");
    assert!(
        out.contains("note: #2 has no topic, and work on its subject finds items by topic; Jev reads it as about net (0.88)"),
        "{out}"
    );
    assert!(
        out.contains("Tag it: nomd tag 2 --add net, or with the topic that fits (nomd topic ls)."),
        "{out}"
    );
    assert!(!out.contains('{'), "{out}");
}

/// #927: the parent an item is created under is no link to suggest, as it is
/// none for a citation (#239).
#[test]
fn add_does_not_suggest_a_link_with_the_parent() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Uploads retry 503 errors three times"]); // #1
    ok(d, &db, &["add", "Uploads log 503 errors", "-k", "note"]); // #2
    let (url, _) =
        serve_always(r#"{"answers": {"related_1": {"noul": 0.97}, "related_2": {"noul": 0.96}}}"#);
    let add = ["add", "Upload retry on 503 errors loops", "--kind", "bug"];
    let out = nomd_with_jev(d, &db, &url, &[&add[..], &["--parent", "1"]].concat());
    let out = String::from_utf8(out.stdout).unwrap();
    assert!(out.contains("nomd link 3 related 2"), "{out}");
    assert_eq!(out.matches("Jev suggests").count(), 1, "{out}");
}

/// #860: a judge the caller's environment picks, its model and its key
/// reach no nomd of the tests: a child of this binary is given them all and
/// looks at the command every test starts from. In small letters too:
/// Windows reads them as the same variables.
#[test]
fn the_callers_judges_reach_no_test() {
    for spelled in [str::to_ascii_uppercase, str::to_ascii_lowercase] {
        let mut child = common::command(std::env::current_exe().unwrap());
        // On Windows a command keeps the first spelling of a name it was
        // given, and this one already has the judges': it starts over.
        child.env_clear();
        for judge in common::JUDGES {
            child
                .env(spelled(judge), "jev")
                .env(spelled(&format!("{judge}_MODEL")), "the-callers");
        }
        let out = child
            .env(spelled("TYPESAFE_API_KEY"), "the-callers")
            .args(["judges::every_judge_is_off_from_the_start", "--exact"])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}");
    }
}

#[test]
fn every_judge_is_off_from_the_start() {
    let cmd = common::command(env!("CARGO_BIN_EXE_nomd"));
    // What the command gets: its own changes over this process's, the names
    // compared as the system does (Windows takes any case).
    let given = |name: &str| {
        let own = cmd.get_envs().find(|(key, _)| {
            if cfg!(windows) {
                key.eq_ignore_ascii_case(name)
            } else {
                *key == name
            }
        });
        own.map_or_else(|| std::env::var_os(name), |(_, v)| v.map(Into::into))
    };
    for judge in common::JUDGES {
        assert_eq!(given(judge).as_deref(), Some("off".as_ref()), "{judge}");
        assert_eq!(given(&format!("{judge}_MODEL")), None, "{judge}");
    }
    assert_eq!(given("TYPESAFE_API_KEY"), None);
}
