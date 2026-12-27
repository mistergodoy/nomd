//! The record of the shell commands that run nomd (#525,
//! `nomd_core::shell_calls`): whose conversation each run is, for the nomd
//! it starts.

use nomd_core::context::Shell;
use nomd_core::{Actor, Store};

fn store() -> Store {
    let mut s = Store::open_in_memory(Actor {
        branch: Some("main".into()),
        ..Actor::default()
    })
    .unwrap();
    s.set_base_branch("main").unwrap();
    s
}

fn args(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| (*w).to_owned()).collect()
}

fn rows(s: &Store) -> i64 {
    s.connection()
        .query_row("SELECT count(*) FROM shell_calls", [], |r| r.get(0))
        .unwrap()
}

/// As the hook before a shell command records it, for conversation
/// `agent` (`None`: the main one).
fn record(s: &mut Store, agent: Option<&str>, command: &str, shell: Shell) -> usize {
    s.set_agent(agent.map(str::to_owned));
    let n = s.record_shell_call(command, shell).unwrap();
    s.set_agent(None);
    n
}

/// The conversation the nomd run with `args` takes.
fn take(s: &mut Store, args: &[String]) -> Option<Option<String>> {
    s.take_shell_call(args).unwrap().map(|c| c.agent)
}

/// The same, with whether it may be another's.
fn take_sure(s: &mut Store, args: &[String]) -> (Option<String>, bool) {
    let c = s.take_shell_call(args).unwrap().unwrap();
    (c.agent, c.ambiguous)
}

#[test]
fn the_nomd_a_command_runs_takes_the_conversation_that_recorded_it() {
    let mut s = store();
    // No session: nothing recorded, nothing found.
    assert_eq!(s.record_shell_call("nomd show 1", Shell::Bash).unwrap(), 0);
    assert_eq!(take(&mut s, &args(&["show", "1"])), None);

    s.start_session(Some("cc")).unwrap();
    // A command that runs no nomd records nothing.
    assert_eq!(
        record(&mut s, Some("a1"), "git status; echo nomd", Shell::Bash),
        0
    );
    assert_eq!(rows(&s), 0);

    assert_eq!(
        record(
            &mut s,
            Some("a1"),
            "cd /x && nomd show 5 2>&1 | head",
            Shell::Bash
        ),
        1
    );
    assert_eq!(
        record(
            &mut s,
            Some("a2"),
            "& 'C:\\bin\\nomd.exe' show 5 | Select-Object -First 3",
            Shell::PowerShell
        ),
        1
    );
    assert_eq!(record(&mut s, None, "nomd show 5", Shell::Bash), 1);
    // The newest of the same words first: a row whose nomd never ran stays
    // older than the next one recorded.
    let show = args(&["show", "5"]);
    assert_eq!(take(&mut s, &show), Some(None));
    assert_eq!(take(&mut s, &show), Some(Some("a2".into())));
    assert_eq!(take(&mut s, &show), Some(Some("a1".into())));
    assert_eq!(take(&mut s, &show), None, "each is taken once");
    assert_eq!(rows(&s), 0);

    // Other words do not take it; a line with two runs is taken twice.
    record(&mut s, Some("a1"), "nomd show 7; nomd show 7", Shell::Bash);
    assert_eq!(take(&mut s, &args(&["show", "77"])), None);
    assert_eq!(take(&mut s, &args(&["show", "7", "--full"])), None);
    let seven = args(&["show", "7"]);
    assert_eq!(take(&mut s, &seven), Some(Some("a1".into())));
    assert_eq!(take(&mut s, &seven), Some(Some("a1".into())));
    assert_eq!(take(&mut s, &seven), None);

    // A value only the shell knows matches any word.
    record(
        &mut s,
        Some("a1"),
        "nomd add \"a title\" --body \"$(cat <<'EOF'\nline \"one\"\nEOF\n)\"",
        Shell::Bash,
    );
    assert_eq!(
        take(&mut s, &args(&["add", "a title", "--body", "line \"one\""])),
        Some(Some("a1".into()))
    );
}

#[test]
fn rows_go_with_their_subagent_their_session_or_their_time() {
    let mut s = store();
    s.start_session(Some("cc")).unwrap();
    record(&mut s, Some("a1"), "nomd ls", Shell::Bash);
    record(&mut s, Some("a2"), "nomd ls", Shell::Bash);
    record(&mut s, None, "nomd todo", Shell::Bash);
    assert_eq!(rows(&s), 3);

    // The end of a subagent: its rows, whose nomd never ran.
    s.end_agent("a1").unwrap();
    assert_eq!(rows(&s), 2);
    assert_eq!(take(&mut s, &args(&["ls"])), Some(Some("a2".into())));

    // Past the window: no longer taken, and the next record deletes it.
    s.connection()
        .execute(
            "UPDATE shell_calls SET at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-601 seconds')",
            [],
        )
        .unwrap();
    assert_eq!(take(&mut s, &args(&["todo"])), None);
    assert_eq!(rows(&s), 1);
    record(&mut s, None, "nomd ls", Shell::Bash);
    assert_eq!(rows(&s), 1, "the old row went with the new record");

    // The end of the session: all of its rows.
    s.end_session(None).unwrap();
    assert_eq!(rows(&s), 0);
}

/// The review of f968f23: a token in the command is not kept, and the nomd
/// still finds its row.
#[test]
fn a_secret_of_the_command_is_not_kept() {
    let mut s = store();
    s.start_session(Some("cc")).unwrap();
    let token = format!("ghp_{}", "aB3dE5fG7h".repeat(4));
    let line = format!("nomd add t --body 'use {token}'");
    assert_eq!(record(&mut s, Some("a1"), &line, Shell::Bash), 1);
    let kept: String = s
        .connection()
        .query_row("SELECT command FROM shell_calls", [], |r| r.get(0))
        .unwrap();
    assert!(!kept.contains("ghp_"), "{kept}");
    let run = args(&["add", "t", "--body", &format!("use {token}")]);
    assert_eq!(take(&mut s, &run), Some(Some("a1".into())));
}

/// The review of f968f23: with the row not deleted (another connection
/// holds the write lock), the command is still its subagent's.
#[test]
fn a_row_that_cannot_be_deleted_still_names_its_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let mut s = Store::open(&path, Actor::default()).unwrap();
    s.start_session(Some("cc")).unwrap();
    record(&mut s, Some("a1"), "nomd ls", Shell::Bash);
    s.connection()
        .busy_timeout(std::time::Duration::ZERO)
        .unwrap();
    let other = Store::open(&path, Actor::default()).unwrap();
    other.connection().execute_batch("BEGIN IMMEDIATE").unwrap();
    let ls = args(&["ls"]);
    assert_eq!(take(&mut s, &ls), Some(Some("a1".into())));
    assert_eq!(rows(&s), 1);
    other.connection().execute_batch("ROLLBACK").unwrap();
    assert_eq!(take(&mut s, &ls), Some(Some("a1".into())));
    assert_eq!(rows(&s), 0);
}

/// #720: with rows of two conversations for the same words, neither nomd
/// knows which is its own; the second sees one row only, so the first marks
/// it.
#[test]
fn rows_of_two_conversations_with_the_same_words_are_ambiguous() {
    let mut s = store();
    s.start_session(Some("cc")).unwrap();
    let ls = args(&["ls"]);
    let (one, two) = (Some("a1".to_owned()), Some("a2".to_owned()));

    // The rows of one conversation, and those with other words: sure.
    record(&mut s, Some("a1"), "nomd ls; nomd ls", Shell::Bash);
    record(&mut s, Some("a2"), "nomd todo", Shell::Bash);
    assert_eq!(take_sure(&mut s, &ls), (one.clone(), false));
    assert_eq!(take_sure(&mut s, &ls), (one.clone(), false));
    assert_eq!(take_sure(&mut s, &args(&["todo"])), (two.clone(), false));

    // A subagent and the main conversation: both unsure, then sure again.
    record(&mut s, None, "nomd ls", Shell::Bash);
    record(&mut s, Some("a1"), "nomd ls", Shell::Bash);
    assert_eq!(take_sure(&mut s, &ls), (one.clone(), true));
    assert_eq!(take_sure(&mut s, &ls), (None, true));
    record(&mut s, Some("a1"), "nomd ls", Shell::Bash);
    assert_eq!(take_sure(&mut s, &ls), (one.clone(), false));

    // A newer row of the marked one's conversation: the nomd the mark is
    // for may be the one that takes it.
    record(&mut s, Some("a1"), "nomd ls", Shell::Bash);
    record(&mut s, Some("a2"), "nomd ls", Shell::Bash);
    assert_eq!(take_sure(&mut s, &ls), (two.clone(), true));
    record(&mut s, Some("a1"), "nomd ls", Shell::Bash);
    assert_eq!(take_sure(&mut s, &ls), (one.clone(), true));
    assert_eq!(take_sure(&mut s, &ls), (one, true));

    // The first nomd was a1's, which ends: the row left is still found by
    // the other's, as the main conversation's; an unmarked one goes.
    record(&mut s, Some("a1"), "nomd ls", Shell::Bash);
    record(&mut s, Some("a2"), "nomd ls", Shell::Bash);
    record(&mut s, Some("a1"), "nomd todo", Shell::Bash);
    assert_eq!(take_sure(&mut s, &ls), (two, true));
    s.end_agent("a1").unwrap();
    assert_eq!(rows(&s), 1);
    assert_eq!(take_sure(&mut s, &ls), (None, true));
    assert_eq!(rows(&s), 0);
}

/// #819: what a conversation that is a guess reads does not count as given
/// to it, an item or a handoff.
#[test]
fn what_a_guessed_conversation_reads_is_not_given_to_it() {
    let mut s = store();
    let old = s.start_session(Some("old")).unwrap();
    s.record_session("did x", "do y").unwrap();
    s.start_session(Some("cc")).unwrap();
    let read = vec![s.get_session(old).unwrap().unwrap()];
    let given = |s: &Store| -> i64 {
        s.connection()
            .query_row("SELECT count(*) FROM injections", [], |r| r.get(0))
            .unwrap()
    };
    for (guessed, count) in [(true, 0), (false, 2)] {
        s.set_guessed(guessed);
        let mark = s.event_mark().unwrap();
        s.record_pull(1, "nomd show", "#1", mark).unwrap();
        s.record_handoffs_read(&read, "nomd handoff", mark).unwrap();
        assert_eq!(given(&s), count);
        assert_eq!(s.handoff_given(old).unwrap(), !guessed);
    }
}
