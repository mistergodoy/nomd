//! #169: keys, tokens and passwords never go into the database. Written
//! on purpose: refused, the value never echoed. Captured: masked.

use nomd_core::draft::Activity;
use nomd_core::import::Entry;
use nomd_core::verify::VerifyOptions;
use nomd_core::{Actor, ItemPatch, Kind, NewItem, RulePatch, Status, Store};

const GH: &str = "ghp_1234567890abcdefghijABCDEFGHIJ123456";

fn refused(r: nomd_core::Result<impl std::fmt::Debug>, field: &str) {
    let err = r.expect_err("should be refused").to_string();
    assert!(err.contains(field) && err.contains("secret"), "{err}");
    assert!(!err.contains("ghp_") && !err.contains("hunter"), "{err}");
}

/// The user's message `prompt`, as the session keeps it.
fn recorded(s: &mut Store, prompt: &str) -> String {
    s.note_activity(&Activity {
        prompt: Some(prompt),
        files: &[],
        head: None,
        branch: None,
        transcript: None,
    })
    .unwrap();
    s.connection()
        .query_row("SELECT last_prompt FROM sessions", [], |r| r.get(0))
        .unwrap()
}

fn count(s: &Store, sql: &str) -> i64 {
    s.connection().query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn what_is_written_on_purpose_is_refused() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let mut new = NewItem::new(Kind::Task, "Deploy");
    new.body = Some(format!("use the token {GH}"));
    refused(s.create_item(new), "the body");
    refused(
        s.create_item(NewItem::new(Kind::Note, "password=hunter22")),
        "the title",
    );
    // #281: a form body, the password after `&`.
    let mut new = NewItem::new(Kind::Note, "Login");
    new.body = Some(r#"curl -d "user=bob&password=hunter22" https://x/login"#.to_owned());
    refused(s.create_item(new), "the body");
    // #690: the name after a prefix with `:`.
    let mut new = NewItem::new(Kind::Note, "Login");
    new.body = Some("the server uses config:senha=hunter22".to_owned());
    refused(s.create_item(new), "the body");
    assert_eq!(count(&s, "SELECT count(*) FROM items"), 0);
    // An ARN names a secret, it does not hold it.
    let mut new = NewItem::new(Kind::Note, "Where the password is");
    new.body =
        Some("arn:aws:secretsmanager:us-east-1:123456789012:secret:prod/db-a1B2c3".to_owned());
    s.create_item(new).unwrap();

    let id = s.create_item(NewItem::new(Kind::Task, "Deploy")).unwrap();
    refused(
        s.update_item(
            id,
            ItemPatch {
                body: Some(Some(format!("export GITHUB_TOKEN={GH}"))),
                ..Default::default()
            },
        ),
        "the body",
    );
    refused(
        s.set_status(id, Status::Blocked, Some("waiting: senha: hunter2024")),
        "the reason",
    );
    refused(
        s.create_rule("project", &format!("Push with {GH}"), true),
        "the rule",
    );
    // #725: the scope too, of a new rule and of one there is.
    refused(
        s.create_rule("password=hunter22", "Push after the tests", false),
        "the rule's scope",
    );
    let rule = s.create_rule("src/secrets/**", "Test it", false).unwrap();
    refused(
        s.update_rule(
            rule,
            RulePatch {
                scope: Some(format!("src/{GH}/**")),
                ..Default::default()
            },
        ),
        "the rule's scope",
    );
    assert_eq!(s.list_rules(true).unwrap()[0].scope, "src/secrets/**");
    refused(s.set_brief(&format!("A parser. Key {GH}")), "the brief");
    s.start_session(Some("cc-1")).unwrap();
    refused(
        s.record_session("done", &format!("push with {GH}")),
        "the next step",
    );

    // Talking about secrets is fine.
    s.update_item(
        id,
        ItemPatch {
            body: Some(Some(
                "The token lives in $GITHUB_TOKEN; password=<from the vault>".to_owned(),
            )),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        count(
            &s,
            "SELECT count(*) FROM events WHERE new_value LIKE '%ghp_%'"
        ),
        0
    );
}

/// #825: a token glued to an escape written in two characters, as in any JSON
/// or log pasted, is refused, masked and reported as one apart is; and so is
/// a secret after its name, or in a URL, with the escapes next to them (#872)
/// or its quotes escaped (#874, #877).
#[test]
fn a_token_glued_to_a_written_escape_is_seen_everywhere() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    s.start_session(Some("cc-1")).unwrap();
    let id = s.create_item(NewItem::new(Kind::Note, "Log")).unwrap();
    let assigned = "[secret: a password or token assigned to a name]";
    let texts = [
        (
            r"done\ntoken=hunter22".to_owned(),
            format!(r"done\ntoken={assigned}"),
            "assigned to a name",
        ),
        (
            r"https:\/\/bob:hunter22@db.example.com\/x".to_owned(),
            r"https:\/\/bob:[secret: a password in a URL]@db.example.com\/x".to_owned(),
            "a password in a URL",
        ),
        (
            r"https://bob:hunter\u002722@db.example.com/x".to_owned(),
            "https://bob:[secret: a password in a URL]@db.example.com/x".to_owned(),
            "a password in a URL",
        ),
        (
            r#"{\"token\":\"riverstone\"}"#.to_owned(),
            format!(r#"{{\"token\":\"{assigned}\"}}"#),
            "assigned to a name",
        ),
        (
            r#"{"body":"{\"token\":\n\"riverstone\"}"}"#.to_owned(),
            format!(r#"{{"body":"{{\"token\":\n\"{assigned}\"}}"}}"#),
            "assigned to a name",
        ),
        (
            r"{\u0022token\u0022:\u0022riverstone\u0022}".to_owned(),
            format!(r"{{\u0022token\u0022:\u0022{assigned}\u0022}}"),
            "assigned to a name",
        ),
    ];
    let keys = [r"\n", r"\r", r"\t", r#"\""#, r"\/"].iter().flat_map(|e| {
        [
            (
                format!(r#"{{"stdout":"{GH}{e}"}}"#),
                format!(r#"{{"stdout":"[secret: a GitHub token]{e}"}}"#),
                "a GitHub token",
            ),
            (
                format!(r#"{{"stdout":"done:{e}{GH}"}}"#),
                format!(r#"{{"stdout":"done:{e}[secret: a GitHub token]"}}"#),
                "a GitHub token",
            ),
        ]
    });
    for (text, masked, kind) in keys.chain(texts) {
        let mut new = NewItem::new(Kind::Note, "Output");
        new.body = Some(text.clone());
        refused(s.create_item(new), "the body");
        assert_eq!(recorded(&mut s, &text), masked);
        // As an older nomd stored it.
        s.connection()
            .execute("UPDATE items SET body = ?1 WHERE id = ?2", (&text, id))
            .unwrap();
        let opts = VerifyOptions {
            full: false,
            fix: false,
        };
        let found = s.verify(None, opts).unwrap();
        assert!(
            found
                .iter()
                .any(|f| f.check == "secrets" && f.message.contains(kind)),
            "{text}: {found:?}"
        );
    }
}

#[test]
fn what_is_captured_is_masked() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    s.start_session(Some("cc-1")).unwrap();
    // The user's message.
    let prompt = format!("deploy with {GH} now");
    let last = recorded(&mut s, &prompt);
    assert_eq!(last, "deploy with [secret: a GitHub token] now");
    // #690: a name after a prefix with `:`.
    let last = recorded(&mut s, "deploy with config:senha=hunter22 now");
    assert_eq!(
        last,
        "deploy with config:senha=[secret: a password or token assigned to a name] now"
    );
    // The context built for it.
    s.context_prompt(&prompt, &[], 2000, &nomd_core::context::DEFAULT_COUNTER)
        .unwrap();
    assert_eq!(
        count(
            &s,
            "SELECT count(*) FROM injections WHERE message LIKE '%ghp_%'"
        ),
        0
    );

    // An imported markdown file.
    let report = s
        .import_entries(
            "NOTES.md",
            &[
                Entry::Item {
                    kind: Kind::Note,
                    title: "Deploy key".to_owned(),
                    body: Some(format!("token {GH}")),
                    done: false,
                    parent: None,
                },
                Entry::Rule {
                    text: "Connect with postgres://app:hunter22@db/app".to_owned(),
                },
            ],
            None,
        )
        .unwrap();
    assert_eq!((report.items, report.rules), (1, 1));
    let body: String = s
        .connection()
        .query_row("SELECT body FROM items", [], |r| r.get(0))
        .unwrap();
    assert_eq!(body, "token [secret: a GitHub token]");
    assert_eq!(
        count(
            &s,
            "SELECT count(*) FROM rules WHERE text LIKE '%hunter22%'"
        ),
        0
    );
}

/// #311: the start of the message kept with its context is cut from the
/// masked text: the command a rule came with (the hook gives it raw) and
/// the message. Cut first, a key across the 120th character lost its
/// shape, and its start was kept as it came.
#[test]
fn a_key_across_the_cut_of_the_message_is_masked_whole() {
    use nomd_core::RuleTrigger::Command;
    use nomd_core::context::{COMMAND_BUDGET, DEFAULT_COUNTER, Shell};
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    s.create_rule_with(
        "project",
        "Calls to the API go through the proxy",
        false,
        &[Command("curl*".into())],
    )
    .unwrap();
    s.create_rule("project", "Commit when the checks pass", true)
        .unwrap();
    s.start_session(Some("cc-1")).unwrap();
    // The key goes past the cut; masked, the text fits.
    let across = |text: &str| {
        let at = text.find("ghp_").unwrap();
        assert!(at < 120 && at + GH.len() > 120, "{at}");
    };
    let path = "a".repeat(34);
    let command = format!(r#"curl https://api.github.com/{path} -H "Authorization: token {GH}""#);
    across(&format!("$ {command}"));
    let c = s
        .context_command(&command, Shell::Bash, COMMAND_BUDGET, &DEFAULT_COUNTER)
        .unwrap();
    assert!(c.text.contains("through the proxy"), "{}", c.text);
    let start = "x".repeat(90);
    let prompt = format!("{start} {GH} now");
    across(&prompt);
    let c = s
        .context_prompt(&prompt, &[], 2000, &DEFAULT_COUNTER)
        .unwrap();
    assert!(c.text.contains("Commit when"), "{}", c.text);

    let messages: Vec<String> = s
        .connection()
        .prepare("SELECT message FROM injections GROUP BY message ORDER BY min(id)")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        messages,
        [
            format!(
                r#"$ curl https://api.github.com/{path} -H "Authorization: token [secret: a GitHub token]""#
            ),
            format!("{start} [secret: a GitHub token] now"),
        ]
    );
}

#[test]
fn a_service_account_json_is_caught() {
    // #282: the private key on one line, its line breaks written as `\n`.
    let json = concat!(
        r#"{"type": "service_account", "private_key": "-----BEGIN PRIVATE KEY-----\n"#,
        r"MIIEvAIBADANSyntheticKey/Material0nlyForTests0123456789abcdef+AB\n",
        r#"AbCd1234==\n-----END PRIVATE KEY-----\n", "client_id": "1"}"#,
    );
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let mut new = NewItem::new(Kind::Note, "Service account");
    new.body = Some(json.to_owned());
    refused(s.create_item(new), "the body");

    s.start_session(Some("cc-1")).unwrap();
    let last = recorded(&mut s, &format!("use this: {json}"));
    assert_eq!(
        last,
        r#"use this: {"type": "service_account", "private_key": "[secret: a private key]\n", "client_id": "1"}"#
    );
}

#[test]
fn code_that_gives_a_secret_name_something_is_kept() {
    // #283: a body that cites code is not refused, and the user's message
    // with it is not masked.
    let code = concat!(
        r#"In auth.rs, `let token = req.header("Authorization");`, then "#,
        "`password = input.password` and `use token::decode_hs256;`; ",
        "the estimate is token = chars / 2.2",
    );
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let mut new = NewItem::new(Kind::Bug, "Login reads the header twice");
    new.body = Some(code.to_owned());
    let id = s.create_item(new).unwrap();
    let body: String = s
        .connection()
        .query_row("SELECT body FROM items WHERE id = ?1", [id], |r| r.get(0))
        .unwrap();
    assert_eq!(body, code);

    s.start_session(Some("cc-1")).unwrap();
    let last = recorded(&mut s, code);
    assert_eq!(last, code);
}

/// #361: a URL whose password is a word in its place, as documentation
/// writes it, is no secret: the note that explains `DATABASE_URL` is
/// written, the README line is imported as it is. A real one is refused.
#[test]
fn a_word_in_place_of_the_password_is_kept() {
    let url = "DATABASE_URL=postgres://user:password@localhost:5432/db";
    let body = format!("The format: {url}, or mysql://root:pass@localhost/app");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let mut new = NewItem::new(Kind::Note, "DATABASE_URL");
    new.body = Some(body.clone());
    s.create_item(new).unwrap();
    s.import_entries(
        "README.md",
        &[Entry::Item {
            kind: Kind::Note,
            title: "Setup".to_owned(),
            body: Some(url.to_owned()),
            done: false,
            parent: None,
        }],
        None,
    )
    .unwrap();
    for want in [&body, url] {
        assert_eq!(
            count(
                &s,
                &format!("SELECT count(*) FROM items WHERE body = '{want}'")
            ),
            1,
            "{want}"
        );
    }

    let mut new = NewItem::new(Kind::Note, "DATABASE_URL");
    new.body = Some("postgres://user:hunter22@localhost:5432/db".to_owned());
    refused(s.create_item(new), "the body");
}

/// #360: a password with spaces in quotes, or with a parenthesis, is whole:
/// refused in a body, masked whole in the user's message; and what an
/// older nomd masked only in part is masked whole by `verify --fix`.
#[test]
fn a_password_with_spaces_or_brackets_is_whole() {
    let a = "[secret: a password or token assigned to a name]";
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let mut new = NewItem::new(Kind::Note, "Login");
    new.body = Some("log in with password=abc(Xyz)9! today".to_owned());
    refused(s.create_item(new), "the body");

    s.start_session(Some("cc-1")).unwrap();
    let last = recorded(
        &mut s,
        r#"connect with password="mesa azul cadeira" please"#,
    );
    assert_eq!(last, format!(r#"connect with password="{a}" please"#));

    // Masked by an older nomd up to the first space: the rest stayed.
    let id = s.create_item(NewItem::new(Kind::Task, "Deploy")).unwrap();
    let part = format!(r#"connect with password="{a} azul cadeira" please"#);
    s.connection()
        .execute("UPDATE sessions SET last_prompt = ?1", [&part])
        .unwrap();
    s.connection()
        .execute(
            "INSERT INTO events (target_type, target_id, action, field, old_value, new_value)
             VALUES ('item', ?1, 'update', 'body', NULL, ?2)",
            rusqlite::params![id.to_string(), part],
        )
        .unwrap();
    s.verify(
        None,
        VerifyOptions {
            full: true,
            fix: true,
        },
    )
    .unwrap();
    for sql in [
        "SELECT count(*) FROM sessions WHERE last_prompt LIKE '%cadeira%'",
        "SELECT count(*) FROM events WHERE new_value LIKE '%cadeira%'",
    ] {
        assert_eq!(count(&s, sql), 0, "{sql}");
    }
    assert_eq!(
        count(
            &s,
            &format!("SELECT count(*) FROM sessions WHERE last_prompt = '{last}'")
        ),
        1
    );
}

#[test]
fn verify_finds_what_an_older_nomd_stored() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let id = s.create_item(NewItem::new(Kind::Task, "Deploy")).unwrap();
    s.start_session(Some("cc-1")).unwrap();
    // Written before #169, outside the checks.
    s.connection()
        .execute(
            "UPDATE items SET body = ?1 WHERE id = ?2",
            rusqlite::params![format!("token {GH}"), id],
        )
        .unwrap();
    s.connection()
        .execute(
            "UPDATE sessions SET last_prompt = ?1",
            [format!("use {GH}")],
        )
        .unwrap();

    // The quick run (SessionStart): what was written on purpose only.
    let quick = s
        .verify(
            None,
            VerifyOptions {
                full: false,
                fix: true,
            },
        )
        .unwrap();
    let found: Vec<&str> = quick
        .iter()
        .filter(|f| f.check == "secrets")
        .map(|f| f.message.as_str())
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].contains(&format!("item #{id} body (a GitHub token)")),
        "{found:?}"
    );
    assert!(!found[0].contains("ghp_"));

    // The full run masks the captured message.
    let full = s
        .verify(
            None,
            VerifyOptions {
                full: true,
                fix: true,
            },
        )
        .unwrap();
    let captured = full
        .iter()
        .find(|f| f.check == "secrets" && f.message.contains("captured"))
        .expect("captured message reported");
    assert!(captured.fixed);
    assert_eq!(
        count(
            &s,
            "SELECT count(*) FROM sessions WHERE last_prompt LIKE '%ghp_%'"
        ),
        0
    );
}

/// #733: the summary of closed work, a rule's scope and triggers and a
/// topic's distinctions are written on purpose too: reported by name. No
/// command writes the first and the last again as they are, so it is said
/// that `--fix` masks them (#769).
#[test]
fn verify_finds_a_secret_in_every_text_written_on_purpose() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let id = s.create_item(NewItem::new(Kind::Task, "Deploy")).unwrap();
    s.connection()
        .execute_batch(&format!(
            "UPDATE items SET resolution = 'done with {GH}';
             INSERT INTO rules(id, scope, text, search_text, triggers)
               VALUES (1, 'use {GH}', 'a rule', 'a rule', 'word: {GH}');
             INSERT INTO topics(name, description, distinctions)
               VALUES ('deploys', 'what goes to the server', 'other: {GH}');"
        ))
        .unwrap();
    let opts = VerifyOptions {
        full: false,
        fix: false,
    };
    let found: Vec<String> = s
        .verify(None, opts)
        .unwrap()
        .into_iter()
        .filter(|f| f.check == "secrets")
        .map(|f| f.message)
        .collect();
    assert_eq!(
        found,
        [
            "possible key, token or password in rule R1 scope (a GitHub token), \
             rule R1 triggers (a GitHub token): rewrite it without the value"
                .to_owned(),
            format!(
                "possible key, token or password in item #{id} summary (a GitHub token), \
                 topic deploys distinctions (a GitHub token): nomd verify --fix masks it"
            )
        ]
    );
}

/// #769: the summary of an item and the distinctions of a topic are masked
/// by the full run with `fix`, the search with them; the quick one, which
/// follows a session's start, only says so, and its note goes once they are.
#[test]
fn verify_masks_what_no_command_writes_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Store::open(&dir.path().join("state.db"), Actor::default()).unwrap();
    let mut new = NewItem::new(Kind::Task, "Deploy");
    new.body = Some("to the server".into());
    let id = s.create_item(new).unwrap();
    s.connection()
        .execute_batch(&format!(
            "UPDATE items SET resolution = 'finished with {GH}';
             INSERT INTO topics(name, description, distinctions)
               VALUES ('deploys', 'what goes to the server', 'other: {GH}');"
        ))
        .unwrap();
    s.reindex().unwrap();

    let round = s.begin_upkeep(false).unwrap().unwrap();
    s.run_upkeep(round, None).unwrap();
    let notes = s.upkeep_notes().unwrap();
    assert!(
        matches!(notes.as_slice(), [note] if note.ends_with("nomd verify --fix masks it")),
        "{notes:?}"
    );
    let held = format!("finished with {GH}");
    assert_eq!(s.get_item(id).unwrap().resolution, Some(held));

    let mut run = |fix| {
        s.verify(None, VerifyOptions { full: true, fix })
            .unwrap()
            .into_iter()
            .filter(|f| f.check == "secrets" || f.check == "search index")
            .collect::<Vec<_>>()
    };
    let found = run(false);
    assert!(
        matches!(found.as_slice(), [f] if f.fixable && !f.fixed),
        "{found:?}"
    );
    let found = run(true);
    assert!(
        matches!(found.as_slice(), [f] if f.fixed && f.message.ends_with(": masked")),
        "{found:?}"
    );
    // Nor is the search index left behind.
    assert_eq!(run(false), []);
    assert_eq!(s.upkeep_notes().unwrap(), Vec::<String>::new());

    let item = s.get_item(id).unwrap();
    let mask = "[secret: a GitHub token]";
    assert_eq!(item.resolution, Some(format!("finished with {mask}")));
    assert_eq!(item.body.as_deref(), Some("to the server"));
    assert_eq!(s.search("finished", 5).unwrap().len(), 1);
    assert_eq!(
        count(
            &s,
            &format!("SELECT count(*) FROM topics WHERE distinctions = 'other: {mask}'")
        ),
        1
    );
}

/// #926: `record_session` writes only the handoff of an open session, so
/// that of an ended one is masked too. It is no change to the handoff: it
/// stays pending, or taken over, and whoever got it has it as it is.
#[test]
fn verify_masks_the_handoff_of_an_ended_session() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let mut handoff = |external: &str| {
        s.start_session(Some(external)).unwrap();
        s.record_session(&format!("did {external}"), "go on")
            .unwrap()
    };
    let [taken, pending, open, reader] = ["taken", "pending", "open", "reader"].map(&mut handoff);
    s.close_handoff(taken).unwrap();
    for id in [taken, pending] {
        s.close_session(id, None).unwrap();
    }
    s.connection()
        .execute(
            "UPDATE sessions SET summary = 'did it with ' || ?1, next_step = 'use ' || ?1
              WHERE id <> ?2",
            rusqlite::params![GH, reader],
        )
        .unwrap();
    let mark = s.event_mark().unwrap();
    let read = s.pending_handoffs().unwrap();
    s.record_handoffs_read(&read, "MCP todo", mark).unwrap();
    let told = |s: &mut Store, full, fix| -> Vec<(String, bool)> {
        s.verify(None, VerifyOptions { full, fix })
            .unwrap()
            .into_iter()
            .filter(|f| f.check == "secrets" && f.message.contains("handoff"))
            .map(|f| (f.message, f.fixable))
            .collect()
    };
    let rewrite = format!(
        "possible key, token or password in session {open} handoff summary (a GitHub token), \
         session {open} handoff next step (a GitHub token): rewrite it without the value"
    );
    let ended = format!(
        "possible key, token or password in session {taken} handoff summary (a GitHub token), \
         session {pending} handoff summary (a GitHub token), \
         session {taken} handoff next step (a GitHub token), \
         session {pending} handoff next step (a GitHub token): "
    );
    let masks = (format!("{ended}nomd verify --fix masks it"), true);
    let rewrite = (rewrite, false);
    assert_eq!(told(&mut s, true, false), [rewrite.clone(), masks.clone()]);
    assert_eq!(told(&mut s, false, true), [rewrite.clone(), masks]);
    let masked = (format!("{ended}masked"), true);
    assert_eq!(told(&mut s, true, true), [rewrite.clone(), masked]);
    assert_eq!(told(&mut s, true, false), [rewrite]);

    let mask = "[secret: a GitHub token]";
    for id in [taken, pending] {
        let got = s.get_session(id).unwrap().unwrap();
        assert_eq!(got.summary, Some(format!("did it with {mask}")));
        assert_eq!(got.next_step, Some(format!("use {mask}")));
        assert_eq!(got.taken_over_at.is_some(), id == taken);
    }
    assert_eq!(s.event_mark().unwrap(), mark);

    // The open one is written again, and the reader takes over what it got.
    s.set_session(Some(open));
    s.record_session("did it", "use the key").unwrap();
    assert_eq!(told(&mut s, true, false), []);
    s.set_session(Some(reader));
    s.record_session("did the rest", "rest").unwrap();
    let got = s.get_session(pending).unwrap().unwrap();
    assert_eq!(got.taken_over_by, Some(reader));
}

/// #830: a secret whose masking failed is not said to be masked.
#[test]
fn verify_does_not_say_masked_when_masking_failed() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    s.create_item(NewItem::new(Kind::Task, "Deploy")).unwrap();
    s.connection()
        .execute_batch(&format!(
            "UPDATE items SET resolution = 'finished with {GH}';
             CREATE TRIGGER refuse BEFORE UPDATE OF resolution ON items
             BEGIN SELECT RAISE(ABORT, 'refused'); END;"
        ))
        .unwrap();
    let opts = VerifyOptions {
        full: true,
        fix: true,
    };
    let found = s
        .verify(None, opts)
        .unwrap()
        .into_iter()
        .find(|f| f.check == "secrets")
        .expect("reported");
    assert!(found.fixable && !found.fixed, "{found:?}");
    let why = found.repair_error.as_deref().unwrap_or_default();
    assert!(why.contains("refused"), "{found:?}");
    assert!(
        found.message.ends_with(": nomd verify --fix masks it"),
        "{found:?}"
    );
}

/// #830: nor is one whose text another process changed between its reading
/// and its writing (here a trigger, as the first of each is masked): it is
/// named, the others are masked, and the next run masks it.
#[test]
fn verify_does_not_say_masked_what_changed_meanwhile() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    s.create_item(NewItem::new(Kind::Task, "Deploy")).unwrap();
    s.create_item(NewItem::new(Kind::Task, "Release")).unwrap();
    s.connection()
        .execute_batch(&format!(
            "UPDATE items SET resolution = 'finished with {GH}';
             INSERT INTO topics(name, description, distinctions)
               VALUES ('alpha', 'The first of the two topics', 'other: {GH}'),
                      ('beta', 'The second of the two topics', 'other: {GH}');
             CREATE TRIGGER item_meanwhile AFTER UPDATE OF resolution ON items WHEN NEW.id = 1
             BEGIN UPDATE items SET body = 'changed' WHERE id = 2; END;
             CREATE TRIGGER topic_meanwhile AFTER UPDATE OF distinctions ON topics
               WHEN NEW.name = 'alpha'
             BEGIN UPDATE topics SET distinctions = distinctions || '!' WHERE name = 'beta'; END;"
        ))
        .unwrap();
    let mut secrets = |fix| {
        s.verify(None, VerifyOptions { full: true, fix })
            .unwrap()
            .into_iter()
            .find(|f| f.check == "secrets")
    };
    let found = secrets(true).expect("reported");
    assert!(found.fixable && !found.fixed, "{found:?}");
    assert_eq!(
        found.repair_error.as_deref(),
        Some("item #2, topic beta changed while being masked; run it again")
    );
    assert!(
        found.message.ends_with(": nomd verify --fix masks it"),
        "{found:?}"
    );
    let left = secrets(false).expect("still there").message;
    assert!(
        left.contains("in item #2 summary (a GitHub token), topic beta distinctions"),
        "{left}"
    );
    assert!(secrets(true).expect("reported").fixed);
    assert_eq!(secrets(false), None);
}

/// #733: no command writes a review round's texts again, so the full run
/// masks them, as it does what was captured; and the name of a batch, which
/// is made of the units (#749).
#[test]
fn verify_masks_the_texts_of_a_review_round() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    s.create_item(NewItem::new(Kind::Task, "Review")).unwrap();
    s.connection()
        .execute_batch(&format!(
            "INSERT INTO rounds(id, item_id, title, opened_by)
               SELECT 1, id, 'round {GH}', 'me' FROM items;
             INSERT INTO round_batches(round_id, label) VALUES (1, 'a, u {GH}');
             INSERT INTO round_candidates(round_id, kind, title, body, severity, category,
                                          evidence, scenario, unit, added_by, verdict,
                                          verdict_note, verdict_by, verdict_at)
               VALUES (1, 'bug', 't {GH}', 'b {GH}', 'low', 'c {GH}', 'e {GH}', 's {GH}',
                       'u {GH}', 'me', 'refuted', 'n {GH}', 'me', '2026-12-23T00:00:00Z');"
        ))
        .unwrap();
    let mut secrets = |fix| {
        s.verify(None, VerifyOptions { full: true, fix })
            .unwrap()
            .into_iter()
            .find(|f| f.check == "secrets")
    };
    let found = secrets(false).expect("reported");
    assert!(found.message.starts_with("9 captured"), "{found:?}");
    assert!(found.fixable && !found.fixed, "{found:?}");
    assert!(secrets(true).expect("reported").fixed);
    assert_eq!(secrets(false), None);
    assert_eq!(
        count(
            &s,
            "SELECT count(*) FROM round_batches WHERE label = 'a, u [secret: a GitHub token]'"
        ),
        1
    );
    assert_eq!(
        count(
            &s,
            "SELECT count(*) FROM round_candidates
              WHERE title = 't [secret: a GitHub token]'
                AND verdict_note = 'n [secret: a GitHub token]'"
        ),
        1
    );
}

/// #677: what an older detector let into the log of calls is found by the
/// full run, in each of its texts, and masked with `fix`.
#[test]
fn verify_masks_the_log_of_calls() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    s.start_session(Some("cc-1")).unwrap();
    s.connection()
        .execute(
            "INSERT INTO calls(session_id, via, name, args, error, commits,
                               seen_event, seen_injection, at)
             SELECT id, 'mcp', 'search', ?1, ?2, ?3, 0, 0, started_at FROM sessions",
            [
                format!(r#"{{"query":"{GH}","limit":2}}"#),
                format!("no item {GH}"),
                format!("abc1234 use {GH}\ndef5678 other"),
            ],
        )
        .unwrap();
    let mut captured = |fix| {
        s.verify(None, VerifyOptions { full: true, fix })
            .unwrap()
            .into_iter()
            .find(|f| f.check == "secrets")
    };

    let found = captured(false).expect("reported");
    assert!(found.message.starts_with("3 captured"), "{found:?}");
    assert!(found.fixable && !found.fixed, "{found:?}");
    assert!(!found.message.contains("ghp_"), "{found:?}");
    assert!(captured(true).expect("reported").fixed);
    assert_eq!(captured(false), None);

    let id = s.actor().session_id.unwrap();
    let call = s.session_calls(id).unwrap().remove(0);
    let mask = "[secret: a GitHub token]";
    assert_eq!(
        call.args.unwrap(),
        format!(r#"{{"query":"{mask}","limit":2}}"#)
    );
    assert_eq!(call.error.unwrap(), format!("no item {mask}"));
    assert_eq!(
        call.commits.unwrap(),
        format!("abc1234 use {mask}\ndef5678 other")
    );
}

/// #677 (the review of 8378a24): the arguments of an MCP call are JSON, and
/// each string is masked as what it says. A secret glued to an escape is
/// found, one in escaped quotes is masked whole and nothing more, and what
/// was JSON still is; also when recorded, and when the log cut the JSON.
#[test]
fn the_arguments_of_a_logged_call_are_masked_string_by_string() {
    use nomd_core::session_log::{CallVia, NewCall};

    let gh = "[secret: a GitHub token]";
    let named = "[secret: a password or token assigned to a name]";
    let cases = [
        // Glued to an escape.
        (
            format!(r#"{{"body":"keys:\n{GH}\tend","limit":2}}"#),
            format!(r#"{{"body":"keys:\n{gh}\tend","limit":2}}"#),
        ),
        (
            format!(r#"{{"body":"\u00e7\ud83d\ude00 \"{GH}\" \\ end"}}"#),
            format!(r#"{{"body":"ç😀 \"{gh}\" \\ end"}}"#),
        ),
        // In escaped quotes, with a space, with text and strings after it.
        (
            r#"{"body":"password=\"ab 12\" stays","tags":["one","two"]}"#.to_owned(),
            format!(r#"{{"body":"password=\"{named}\" stays","tags":["one","two"]}}"#),
        ),
        // At the end of the string: its closing quote stays.
        (
            r#"{"body":"password=hunter22","ok":true,"n":null}"#.to_owned(),
            format!(r#"{{"body":"password={named}","ok":true,"n":null}}"#),
        ),
        // By the name of the string.
        (
            r#"{"password":"hunter \"22\"","id":-1.5e3}"#.to_owned(),
            format!(r#"{{"password":"{named}","id":-1.5e3}}"#),
        ),
        // With spaces at its ends (#737).
        (
            r#"{"password":" riverstone","id":1}"#.to_owned(),
            format!(r#"{{"password":"{named}","id":1}}"#),
        ),
        (
            r#"{"id":1,"password":"  correct horse "}"#.to_owned(),
            format!(r#"{{"id":1,"password":"{named}"}}"#),
        ),
        // Cut by the log, in a string and out of one.
        (
            format!(r#"{{"id":1,"body":"a\n{GH} b…"#),
            format!(r#"{{"id":1,"body":"a\n{gh} b…"#),
        ),
        (
            format!(r#"{{"body":"a\n{GH}","ok":tr…"#),
            format!(r#"{{"body":"a\n{gh}","ok":tr…"#),
        ),
        // Not JSON: as running text.
        (
            format!(r#"{{"a":"b" use {GH}"#),
            format!(r#"{{"a":"b" use {gh}"#),
        ),
        // Nothing to mask: as it was, escapes included.
        (
            r#"{"body":"caf\u00e9 \/ \"x\"","id":1}"#.to_owned(),
            r#"{"body":"caf\u00e9 \/ \"x\"","id":1}"#.to_owned(),
        ),
    ];

    // Stored by an older nomd: found and masked by the full run.
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let id = s.start_session(Some("cc-1")).unwrap();
    for (args, _) in &cases {
        s.connection()
            .execute(
                "INSERT INTO calls(session_id, via, name, args, seen_event, seen_injection, at)
                 SELECT id, 'mcp', 'create_item', ?1, 0, 0, started_at FROM sessions",
                [args],
            )
            .unwrap();
    }
    let mut captured = |fix| {
        s.verify(None, VerifyOptions { full: true, fix })
            .unwrap()
            .into_iter()
            .find(|f| f.check == "secrets")
    };
    let found = captured(true).expect("reported");
    assert!(found.message.starts_with("10 captured"), "{found:?}");
    assert_eq!(captured(false), None);
    let calls = s.session_calls(id).unwrap();
    for (call, (_, want)) in calls.iter().zip(&cases) {
        assert_eq!(call.args.as_ref().unwrap(), want);
    }

    // Recorded now: the same.
    let mark = s.call_mark().unwrap();
    for (args, _) in &cases {
        let mut call = NewCall::new(CallVia::Mcp, "create_item");
        call.args = Some(args);
        s.log_call(&mark, &call).unwrap();
    }
    let calls = s.session_calls(id).unwrap();
    for (call, (_, want)) in calls[cases.len()..].iter().zip(&cases) {
        assert_eq!(call.args.as_ref().unwrap(), want);
    }
}

/// An Anthropic key in its documented shape (`sk-ant-api03-`, 93 characters
/// of base64url and `AA`) whose hyphens leave only runs shorter than 16,
/// built at run time so that the source holds nothing shaped like one.
fn short_runs_key() -> String {
    let body = "Fake_0nly-".repeat(10);
    format!("sk-ant-api03-{}AA", &body[..93])
}

/// #483: keys whose runs all read as words, with their kind, built at run
/// time: an Anthropic key of a family with no version, a Helicone key of
/// its older shape (four groups of 7 after a bare `sk-`) and its key to
/// write, and a Langfuse key as its operator may set it.
fn worded_keys() -> Vec<(String, &'static str)> {
    let groups = ["fake", "only", "body", "keys"]
        .map(|w| format!("{w}042"))
        .join("-");
    vec![
        (
            format!("sk-ant-usr-{}", "Fake-Only-Body-".repeat(3)),
            "an Anthropic API key",
        ),
        (format!("sk-{groups}"), "an API key (sk-)"),
        (format!("pk-helicone-{groups}"), "a Helicone key"),
        (
            format!("sk-lf-acme-prod-{}-{}", "secret", "2024"),
            "an API key (sk-)",
        ),
    ]
}

/// #483: the keys the reviews of 4b38862 and 5c79a37 found loose, built at
/// run time: a Langfuse key its operator set with no digit, and keys in
/// LiteLLM's shape (`sk-` and 22 characters of base64url) whose hyphens
/// leave two or three runs of lower-case letters that read as words.
fn review_keys() -> Vec<(String, &'static str)> {
    vec![
        (format!("sk-lf-{}", "NqVpZmtKaXwr"), "an API key (sk-)"),
        (
            format!("sk-{}-{}", "muspqcwgh8", "kvjnrytbzcw"),
            "an API key (sk-)",
        ),
        (
            format!("sk-{}-{}-{}", "qavomebu8", "toler", "ivanog"),
            "an API key (sk-)",
        ),
    ]
}

/// #483: slugs that start with the name of scikit-learn, as the review of
/// 5c79a37 wrote them: two words, and a word with five consonants in a row;
/// and one of a company of the SK group in the shape of a Helicone key of
/// its older shape (four groups of 7 after a bare `sk-`), as the review of
/// 0e99d2e wrote it.
const SLUGS: [&str; 4] = [
    "https://example.com/blog/sk-learn-tutorial-2024-intro",
    "https://example.com/sk-learn-introduction2024",
    "https://example.com/sk-learn-strengths-and-weaknesses-2024",
    "https://example.com/news/sk-telecom-network-upgrade-2024_q3",
];

/// #483: the key whose hyphens leave only short runs, keys whose runs all
/// read as words after a provider's mark or in a provider's shape, and the
/// keys of the reviews, in a URL (where the path's dots keep them from being
/// a random-looking string), are refused in a body, masked in the user's
/// message, and found and masked in the history by `verify`; a slug of
/// scikit-learn or of the SK group beside them is none of that.
#[test]
fn an_sk_key_with_short_runs_is_caught_everywhere_and_a_slug_is_not() {
    let mut keys = vec![(short_runs_key(), "an Anthropic API key")];
    keys.extend(worded_keys());
    keys.extend(review_keys());
    for (i, (key, kind)) in keys.iter().enumerate() {
        caught_everywhere_beside_a_slug(key, kind, SLUGS[i % SLUGS.len()]);
    }
}

/// The checks of the test above for `key`, of `kind`, beside `slug`.
fn caught_everywhere_beside_a_slug(key: &str, kind: &str, slug: &str) {
    let tail = &key[key.len().saturating_sub(20)..];
    let url = format!("https://console.example.com/keys/{key}/edit");
    let masked = format!("https://console.example.com/keys/[secret: {kind}]/edit");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let mut new = NewItem::new(Kind::Note, "Key");
    new.body = Some(format!("see {url}"));
    let err = s.create_item(new).unwrap_err().to_string();
    assert!(err.contains(kind) && !err.contains(tail), "{key}: {err}");
    let mut new = NewItem::new(Kind::Note, "Article");
    new.body = Some(format!("read {slug}"));
    let id = s.create_item(new).unwrap();

    s.start_session(Some("cc-1")).unwrap();
    let last = recorded(&mut s, &format!("{url} and {slug}"));
    assert_eq!(last, format!("{masked} and {slug}"));

    // As an older nomd recorded them: the key and the slug, each whole.
    for value in [format!("see {url}"), format!("read {slug}")] {
        s.connection()
            .execute(
                "INSERT INTO events (target_type, target_id, action, field, old_value, new_value)
                 VALUES ('item', ?1, 'update', 'body', ?2, 'new')",
                rusqlite::params![id.to_string(), value],
            )
            .unwrap();
    }
    let opts = |fix| VerifyOptions { full: true, fix };
    let seen = s.verify(None, opts(false)).unwrap();
    let f = seen
        .iter()
        .find(|f| f.check == "secrets" && f.message.contains("history"))
        .expect("reported");
    assert!(f.message.contains("1 value(s)"), "{}", f.message);
    s.verify(None, opts(true)).unwrap();
    let old: Vec<String> = s
        .connection()
        .prepare("SELECT old_value FROM events WHERE old_value IS NOT NULL ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(old.contains(&format!("see {masked}")), "{old:?}");
    assert!(old.contains(&format!("read {slug}")), "{old:?}");
    assert!(!old.iter().any(|v| v.contains(tail)), "{old:?}");
}

/// A reference with a secret, and its event, as nomd wrote them before
/// refusing it (#325).
fn legacy_ref(s: &Store, id: i64, kind: nomd_core::RefKind, value: &str) {
    s.connection()
        .execute_batch(&format!(
            "INSERT INTO refs(item_id, kind, value) VALUES ({id}, '{kind}', '{value}');
             INSERT INTO events(target_type, target_id, action, new_value)
               VALUES ('ref', '{id}:{kind}:{value}', 'create', '{}');",
            nomd_core::secrets::mask(value)
        ))
        .unwrap();
}

/// #325: a reference is written on purpose, whatever way it comes in; the
/// refusal writes nothing.
#[test]
fn a_secret_in_a_reference_is_refused() {
    use nomd_core::RefKind;
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let clone = format!("https://deploy:{GH}@git.example.org/repo.git");
    let mut new = NewItem::new(Kind::Task, "Clone the mirror");
    new.refs = vec![(RefKind::File, clone.clone())];
    refused(s.check_new_item(&new), "the reference");
    refused(s.create_item(new), "the reference");
    assert_eq!(count(&s, "SELECT count(*) FROM items"), 0);

    let id = s.create_item(NewItem::new(Kind::Task, "Clone")).unwrap();
    refused(s.add_ref(id, RefKind::Url, &clone), "the reference");
    refused(
        s.update_item(
            id,
            ItemPatch {
                priority: Some(0),
                add_refs: vec![(RefKind::File, "password=hunter22".into())],
                ..Default::default()
            },
        ),
        "the reference",
    );
    assert_eq!(count(&s, "SELECT count(*) FROM refs"), 0);
    assert_eq!(
        count(&s, "SELECT count(*) FROM events WHERE target_type = 'ref'"),
        0
    );
    assert!(s.show(id).unwrap().item.priority != 0);
    s.add_ref(id, RefKind::Url, "https://git.example.org/repo.git")
        .unwrap();
}

/// #325: one stored before is reported, comes off by the mask `show` lists
/// it under, leaves no value in the history, and the full fix masks the
/// target it was recorded with. A review round's files are masked too, two
/// under one mask becoming one.
#[test]
fn a_reference_stored_with_a_secret_is_found_and_comes_off() {
    use nomd_core::RefKind;
    const PIN: &str = "password=73519";
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let id = s.create_item(NewItem::new(Kind::Task, "Deploy")).unwrap();
    legacy_ref(&s, id, RefKind::File, PIN);
    let opts = |fix| VerifyOptions { full: true, fix };
    let messages = |s: &mut Store, fix| -> Vec<String> {
        s.verify(None, opts(fix))
            .unwrap()
            .into_iter()
            .filter(|f| f.check == "secrets")
            .map(|f| f.message)
            .collect()
    };
    let found = messages(&mut s, false);
    assert!(
        found[0].contains(&format!("item #{id} reference (")),
        "{found:?}"
    );
    assert!(
        found[1].starts_with("1 value(s) of the history"),
        "{found:?}"
    );

    let mut patch = ItemPatch {
        remove_refs: vec![(RefKind::File, nomd_core::secrets::mask(PIN).into_owned())],
        ..Default::default()
    };
    s.place_files(id, &mut patch, std::path::Path::new("."), None)
        .unwrap();
    assert!(s.update_item(id, patch).unwrap());
    assert_eq!(count(&s, "SELECT count(*) FROM refs"), 0);
    let raw = format!("SELECT count(*) FROM events WHERE target_id LIKE '%{PIN}%'");
    assert_eq!(count(&s, &raw), 1, "the removal has it masked");
    // Recorded whole and taken off masked: the same one, so no change.
    let d = s.show(id).unwrap();
    let events = s.item_events(id).unwrap();
    let refs: Vec<_> = events
        .into_iter()
        .filter(|e| e.target_type == "ref")
        .collect();
    assert_eq!(refs.len(), 2);
    assert_eq!(
        nomd_core::render::changes(&d.item, &d.item.created_at, &refs),
        None
    );

    s.connection()
        .execute_batch(&format!(
            "INSERT INTO rounds(id, item_id, title, opened_by) VALUES (1, {id}, 'round', 'me');
             INSERT INTO round_candidates(id, round_id, kind, title, severity, added_by)
               VALUES (1, 1, 'bug', 't', 'low', 'me');
             INSERT INTO round_refs(candidate, kind, value)
               VALUES (1, 'file', '{PIN}'), (1, 'file', 'password=28406'), (1, 'file', 'a.rs');"
        ))
        .unwrap();
    let fixed = messages(&mut s, true);
    assert_eq!(fixed.len(), 2, "{fixed:?}");
    assert!(fixed[0].starts_with("2 captured"), "{fixed:?}");
    assert_eq!(count(&s, &raw), 0);
    assert_eq!(
        count(
            &s,
            &format!(
                "SELECT count(*) FROM events
                  WHERE target_type = 'ref' AND target_id LIKE '{id}:file:password=[secret: %'"
            )
        ),
        2
    );
    assert_eq!(count(&s, "SELECT count(*) FROM round_refs"), 2);
    assert!(messages(&mut s, false).is_empty());
}

/// #325: so are the reasons that tell a topic from the ones close to it,
/// before the judge is asked, also a reason that reads as a secret only
/// after the topic's name, as it is stored.
#[test]
fn a_secret_in_a_reason_of_distinct_from_is_refused() {
    use nomd_core::topics::{NewTopic, NoJudge, TopicPatch};
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let mut topic = |name: &str, distinct_from: Vec<(String, String)>| {
        let (v, _) = s.list_topics().unwrap();
        s.create_topic(
            NewTopic {
                name: name.into(),
                description: "Finding items by words, ranked by relevance.".into(),
                distinct_from,
                seen_version: Some(v),
                ..Default::default()
            },
            &NoJudge,
        )
    };
    let reason = |topic: &str, r: &str| vec![(topic.to_owned(), r.to_owned())];
    refused(
        topic("search", reason("other", &format!("that one uses {GH}"))),
        "distinct_from",
    );
    refused(
        topic(
            "search",
            reason("token", "hunter2024 is what the other has"),
        ),
        "distinct_from",
    );
    topic("search", vec![]).unwrap();
    refused(
        s.update_topic(
            "search",
            TopicPatch {
                distinct_from: reason("other", "password=hunter22 is only there"),
                ..Default::default()
            },
            &NoJudge,
        ),
        "distinct_from",
    );
}

/// #498: a reference's value is in its event's target, whole in one from
/// before they were refused (#325); the history `show` writes
/// masks it there, also once the reference is removed, and so do the
/// changes `show` sends a conversation that has the item and the list of
/// the references it still has. A value that starts with the name of its
/// secret (`password=…`) is masked apart from the number and kind before
/// it in the target, which would hide the assignment; an address with two
/// has both masked.
#[test]
fn the_history_masks_a_reference_read_from_its_target() {
    use nomd_core::RefKind;
    use nomd_core::render::{History, changes, detail_with};
    const PIN: &str = "password=73519";
    const TWO: &str = "https://example.com/two?password=zq7391x&token=wv4826y";
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let id = s.create_item(NewItem::new(Kind::Task, "Hook")).unwrap();
    let url = format!("https://example.com/hook?access={GH}");
    let refs = vec![
        (RefKind::Url, url.clone()),
        (RefKind::File, PIN.to_owned()),
        (RefKind::Url, TWO.to_owned()),
    ];
    let leaks = |text: &str| {
        ["ghp_", PIN, "zq7391x", "wv4826y"]
            .iter()
            .any(|s| text.contains(s))
    };
    let kept = format!("https://example.com/kept?access={GH}");
    for (kind, value) in &refs {
        legacy_ref(&s, id, *kind, value);
    }
    legacy_ref(&s, id, RefKind::Url, &kept);
    s.update_item(
        id,
        ItemPatch {
            remove_refs: refs,
            ..Default::default()
        },
    )
    .unwrap();
    let d = s.show(id).unwrap();
    let full = detail_with(&d, History::Full);
    assert!(!leaks(&full), "{full}");
    assert_eq!(
        full.matches("https://example.com/two?password=[secret: ")
            .count(),
        2,
        "added and removed: {full}"
    );
    assert!(
        full.contains("create ref") && full.contains("delete ref"),
        "{full}"
    );
    assert!(
        full.contains("https://example.com/hook?access=[secret: "),
        "{full}"
    );
    assert_eq!(
        full.matches(&format!("ref {id}:file:password=[secret: "))
            .count(),
        2,
        "added and removed: {full}"
    );
    assert!(
        full.contains("references:\n  url: https://example.com/kept?access=[secret: "),
        "still on the item: {full}"
    );
    let hidden = detail_with(&d, History::Hidden);
    assert!(!hidden.contains("ghp_"), "{hidden}");
    // The removal alone, as the changes after the conversation got it.
    let removed: Vec<_> = s
        .item_events(id)
        .unwrap()
        .into_iter()
        .filter(|e| e.target_type == "ref" && e.action == "delete")
        .collect();
    let since = d.item.created_at.clone();
    let changed = changes(&d.item, &since, &removed).unwrap();
    assert!(!leaks(&changed), "{changed}");
    assert!(
        changed.contains("-url:https://example.com/two?password=[secret: "),
        "{changed}"
    );
    assert!(
        changed.contains("files: -url:https://example.com/hook?access=[secret: "),
        "{changed}"
    );
    assert!(changed.contains(", -file:password=[secret: "), "{changed}");
}

/// #498: `secrets::mask_after` masks a value apart from the fields before
/// it, one of which may name a secret and take the value as its own; the
/// fields too, and the text whole with fewer fields.
#[test]
fn mask_after_masks_the_value_apart_from_its_fields() {
    use nomd_core::secrets;
    let assigned = "[secret: a password or token assigned to a name]";
    assert_eq!(
        secrets::mask("1:token:password=73519"),
        format!("1:token:password={assigned}")
    );
    assert_eq!(
        secrets::mask_after(2, "1:file:password=73519"),
        format!("1:file:password={assigned}")
    );
    assert_eq!(
        secrets::mask_after(1, "file:password=73519"),
        format!("file:password={assigned}")
    );
    // The value keeps its own colons.
    assert_eq!(
        secrets::mask_after(2, "1:url:https://x.io/?a=b"),
        "1:url:https://x.io/?a=b"
    );
    // A secret in a field, and too few fields.
    assert!(!secrets::mask_after(2, &format!("{GH}:file:a")).contains("ghp_"));
    assert_eq!(
        secrets::mask_after(2, "password=73519"),
        format!("password={assigned}")
    );
    assert_eq!(secrets::mask_after(0, "a:b"), "a:b");
}

/// #177: a secret an older nomd left in the history is masked by the full
/// run with --fix; the history stays append-only for everything else.
#[test]
fn the_full_fix_masks_the_history() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let id = s.create_item(NewItem::new(Kind::Task, "Deploy")).unwrap();
    // An event as an older nomd recorded it, the value whole.
    s.connection()
        .execute(
            "INSERT INTO events (target_type, target_id, action, field, old_value, new_value)
             VALUES ('item', ?1, 'update', 'body', 'old', ?2)",
            rusqlite::params![id.to_string(), format!("token {GH}")],
        )
        .unwrap();
    let in_history = "SELECT count(*) FROM events WHERE new_value LIKE '%ghp_%'";
    let opts = |fix| VerifyOptions { full: true, fix };

    let seen = s.verify(None, opts(false)).unwrap();
    let f = seen
        .iter()
        .find(|f| f.check == "secrets" && f.message.contains("history"))
        .expect("reported");
    assert!(
        f.message.contains("1 value(s)") && !f.fixed,
        "{}",
        f.message
    );
    assert_eq!(count(&s, in_history), 1);

    let fixed = s.verify(None, opts(true)).unwrap();
    assert!(
        fixed
            .iter()
            .any(|f| f.check == "secrets" && f.message.contains("history") && f.fixed)
    );
    assert_eq!(count(&s, in_history), 0);
    assert_eq!(
        count(&s, "SELECT count(*) FROM events WHERE old_value = 'old'"),
        1,
        "the other value is kept"
    );
    // Still append-only.
    let e = s
        .connection()
        .execute("UPDATE events SET old_value = 'x'", [])
        .unwrap_err();
    assert!(e.to_string().contains("append-only"), "{e}");
    let again = s.verify(None, opts(true)).unwrap();
    assert!(
        !again
            .iter()
            .any(|f| f.check == "secrets" && f.message.contains("history"))
    );
}

/// #733: why a return from review kept its priority is in an append-only
/// table too: masked by the full run, and still append-only after.
#[test]
fn the_full_fix_masks_why_a_return_kept_its_priority() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    s.create_item(NewItem::new(Kind::Task, "Deploy")).unwrap();
    s.connection()
        .execute(
            "INSERT INTO review_returns(event, priority_before, priority_given, decided_by, why)
             SELECT min(id), 1, 1, 'kept', ?1 FROM events",
            [format!("judge said {GH}")],
        )
        .unwrap();
    let mut secrets = |fix| {
        s.verify(None, VerifyOptions { full: true, fix })
            .unwrap()
            .into_iter()
            .find(|f| f.check == "secrets")
    };
    let found = secrets(false).expect("reported");
    assert!(
        found.message.starts_with("1 value(s) of the history"),
        "{found:?}"
    );
    assert!(secrets(true).expect("reported").fixed);
    assert_eq!(secrets(false), None);
    assert_eq!(
        count(
            &s,
            "SELECT count(*) FROM review_returns WHERE why = 'judge said [secret: a GitHub token]'"
        ),
        1
    );
    let e = s
        .connection()
        .execute("UPDATE review_returns SET why = 'x'", [])
        .unwrap_err();
    assert!(e.to_string().contains("append-only"), "{e}");
}
