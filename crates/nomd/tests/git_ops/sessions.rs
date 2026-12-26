//! Whose a commit or a changed file is: the session's, made in a turn of it,
//! or someone else's.

use super::*;

/// #190: `git commit --amend` after the handoff rewrites the commit it
/// names: the Stop hook does not ask for the handoff again for that (a new
/// commit still makes it ask). Commits gone with `git gc` do not break
/// verify.
#[test]
fn amending_the_commit_of_the_handoff() {
    let tmp = repo();
    let d = tmp.path();
    hook(d, "session-start", "cc-a");
    commit(d, "b.txt");
    let asks = |d: &Path| hook(d, "stop", "cc-a").contains("record_session");
    assert!(asks(d), "committed, no handoff yet");
    ok_as(
        d,
        &["handoff", "--summary", "committed b", "--next", "c"],
        Some("cc-a"),
    );
    assert!(!asks(d), "the handoff names the commit");

    git(d, &["commit", "-q", "--amend", "-m", "b, reworded"]);
    assert!(!asks(d), "amended: the same commit, rewritten");
    git(d, &["commit", "-q", "--amend", "--no-edit"]);
    assert!(!asks(d), "amended twice");

    commit(d, "c.txt");
    assert!(asks(d), "a new commit");
    ok_as(
        d,
        &["handoff", "--summary", "committed b and c", "--next", "d"],
        Some("cc-a"),
    );
    hook(d, "session-end", "cc-a");

    // The commits the session saw before the amends are gone after gc.
    git(d, &["reflog", "expire", "--expire=now", "--all"]);
    git(d, &["gc", "-q", "--prune=now"]);
    ok(d, &["verify"]);
}

/// #222: two sessions in one folder. A commit made while a session is idle
/// (between its turns) is someone else's: its Stop does not ask for the
/// handoff again for it. A commit during its own turn still makes it ask.
#[test]
fn a_commit_made_while_the_session_is_idle_is_not_its_own() {
    let tmp = repo();
    let d = tmp.path();
    let asks = |d: &Path| hook(d, "stop", "cc-a").contains("record_session");
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    commit(d, "a2.txt");
    assert!(asks(d), "committed, no handoff yet");
    ok_as(
        d,
        &["handoff", "--summary", "committed a2", "--next", "go on"],
        Some("cc-a"),
    );
    assert!(!asks(d));

    // Another session (or the person) commits between this one's turns.
    commit(d, "b.txt");
    hook(d, "prompt", "cc-a");
    assert!(!asks(d), "not this session's commit");

    // Its own commit, in a turn.
    hook(d, "prompt", "cc-a");
    commit(d, "c.txt");
    assert!(asks(d), "committed during its turn");

    // A session that has not committed yet: an idle-time commit is not
    // its own either.
    hook(d, "session-start", "cc-b");
    let asks_b = |d: &Path| hook(d, "stop", "cc-b").contains("record_session");
    hook(d, "prompt", "cc-b");
    assert!(!asks_b(d), "nothing done");
    commit(d, "e.txt");
    hook(d, "prompt", "cc-b");
    assert!(!asks_b(d), "the commit came while it was idle");
}

/// #262: what moves while the session is closed or idle is someone else's,
/// whichever hook sees it first: a resume, a `/compact`, the end, not only
/// the next message. Neither the Stop hook nor the automatic handoff counts
/// it; the files the session itself left changed still count.
#[test]
fn what_moves_while_the_session_is_closed_is_not_its_own() {
    use serde_json::json;
    let tmp = repo();
    let d = tmp.path();
    let asks = |d: &Path| hook(d, "stop", "cc-a").contains("record_session");

    // Day 1: a question answered, and the end, with no handoff.
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    assert!(!asks(d));
    hook(d, "session-end", "cc-a");
    // Someone else commits, and leaves a file changed.
    commit(d, "b.txt");
    std::fs::write(d.join("theirs.txt"), "x").unwrap();

    // Day 2: resumed (`claude --continue`), one more question.
    hook_with(d, "session-start", "cc-a", json!({"source": "resume"}));
    hook(d, "prompt", "cc-a");
    assert!(!asks(d), "resumed: the commit is not its own");

    // Between its turns someone commits, and the person runs /compact.
    commit(d, "c.txt");
    hook_with(d, "pre-compact", "cc-a", json!({"trigger": "manual"}));
    hook_with(d, "session-start", "cc-a", json!({"source": "compact"}));
    hook(d, "prompt", "cc-a");
    assert!(!asks(d), "compacted: the commit is not its own");

    // Someone commits once more, and the session ends with no message.
    commit(d, "d.txt");
    hook(d, "session-end", "cc-a");
    let handoff = ok(d, &["handoff"]);
    assert!(handoff.contains("(no pending handoff)"), "{handoff}");

    // A session that leaves a file changed, then idles while someone else
    // changes another: its draft names its own only.
    hook(d, "session-start", "cc-b");
    hook(d, "prompt", "cc-b");
    std::fs::write(d.join("mine.txt"), "x").unwrap();
    hook(d, "stop", "cc-b");
    std::fs::write(d.join("later.txt"), "x").unwrap();
    hook(d, "prompt", "cc-b");
    hook(d, "stop", "cc-b");
    hook(d, "session-end", "cc-b");
    let handoff = ok(d, &["handoff"]);
    assert!(handoff.contains("mine.txt"), "{handoff}");
    assert!(
        !handoff.contains("later.txt") && !handoff.contains("theirs.txt"),
        "{handoff}"
    );
    assert!(!handoff.contains("commits:"), "{handoff}");
}

/// #263: a turn that ends without the Stop hook (the person pressed Esc)
/// stays open: the commit made in it is the session's at the next message,
/// whose Stop asks for the handoff, and at the end, whose automatic
/// handoff names it. A message that comes in the middle of a turn (a
/// background task's notification) leaves it the session's too.
#[test]
fn a_commit_in_an_interrupted_turn_is_the_sessions() {
    let tmp = repo();
    let d = tmp.path();
    let asks = |d: &Path| hook(d, "stop", "cc-a").contains("record_session");
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    commit(d, "b.txt");
    // Esc: no Stop. Then the next message.
    hook(d, "prompt", "cc-a");
    assert!(asks(d), "its commit, in the interrupted turn");
    ok_as(
        d,
        &["handoff", "--summary", "committed b", "--next", "go on"],
        Some("cc-a"),
    );
    assert!(!asks(d));

    // A notification in the middle of a turn, after its commit.
    hook(d, "prompt", "cc-a");
    commit(d, "c.txt");
    hook_with(
        d,
        "prompt",
        "cc-a",
        serde_json::json!({"prompt": "<task-notification> done"}),
    );
    assert!(asks(d), "its commit, before the notification");

    // A session that only commits, in a turn interrupted, then one more
    // message and the end: its automatic handoff names the commit.
    hook(d, "session-start", "cc-b");
    hook(d, "prompt", "cc-b");
    commit(d, "e.txt");
    hook(d, "prompt", "cc-b");
    hook(d, "session-end", "cc-b");
    let handoff = ok(d, &["handoff"]);
    assert!(handoff.contains("commits:"), "{handoff}");
}

/// #261: a session that goes to another worktree of the repository (`cd`,
/// EnterWorktree) and commits there. Its hooks read HEAD there, and a
/// handoff recorded from the folder the session started in (the MCP
/// server's, played by the CLI run in the root) names that worktree's
/// HEAD: the Stop hook asks once for the commit, not at the end of every
/// turn. A new commit there still makes it ask.
#[test]
fn a_session_in_another_worktree_is_asked_once() {
    let tmp = repo();
    let d = tmp.path();
    let wt = d.join(".claude").join("worktrees").join("feat");
    add_worktree(d, "feat", &wt);
    commit(&wt, "f0.txt");
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    let asks = || hook(&wt, "stop", "cc-a").contains("record_session");

    // Into the worktree, a commit there.
    commit(&wt, "f1.txt");
    assert!(asks(), "committed in the worktree");
    ok_as(
        d,
        &["handoff", "--summary", "committed f1", "--next", "go on"],
        Some("cc-a"),
    );
    for turn in 1..=3 {
        hook(&wt, "prompt", "cc-a");
        assert!(!asks(), "turn {turn}: nothing since the handoff");
    }

    hook(&wt, "prompt", "cc-a");
    commit(&wt, "f2.txt");
    assert!(asks(), "a new commit in the worktree");
    // Recorded from the worktree itself (the CLI in the agent's shell).
    ok_as(
        &wt,
        &["handoff", "--summary", "committed f2", "--next", "go on"],
        Some("cc-a"),
    );
    hook(&wt, "prompt", "cc-a");
    assert!(!asks());

    // Back in the root between turns: HEAD differs there, the session did
    // not commit.
    hook(d, "prompt", "cc-a");
    assert!(!hook(d, "stop", "cc-a").contains("record_session"));
}

/// #191: `git stash` (push, pop, apply, drop). The session's changed files
/// are git status at each hook: they leave with the stash and come back
/// with pop or apply; the automatic handoff names what is there at the end
/// and says nothing of lost work. Branches are not touched.
#[test]
fn stashing() {
    let tmp = repo();
    let d = tmp.path();
    let files = |d: &Path| -> String {
        let db = rusqlite::Connection::open(d.join(".git/nomd/state.db")).unwrap();
        db.query_row(
            "SELECT coalesce(files, '') FROM sessions WHERE external_id = 'cc-s'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    hook(d, "session-start", "cc-s");
    std::fs::write(d.join("a.txt"), "changed").unwrap();
    std::fs::write(d.join("new.txt"), "new").unwrap();
    hook(d, "stop", "cc-s");
    assert_eq!(files(d), "a.txt\nnew.txt");

    git(d, &["stash", "push", "-q", "-u"]);
    git(d, &["switch", "-q", "-c", "other"]);
    hook(d, "stop", "cc-s");
    assert_eq!(files(d), "", "stashed: nothing changed in the worktree");
    git(d, &["switch", "-q", "main"]);
    git(d, &["stash", "pop", "-q"]);
    hook(d, "stop", "cc-s");
    assert_eq!(files(d), "a.txt\nnew.txt");

    git(d, &["stash", "push", "-q", "-u"]);
    git(d, &["stash", "apply", "-q"]);
    hook(d, "stop", "cc-s");
    assert_eq!(files(d), "a.txt\nnew.txt", "applied");

    // Stashed again and dropped: the work is gone from the worktree, and
    // the handoff says only what is there. The second stash holds other
    // content: the same tree on the same commit within the same second is
    // the same stash commit, and git adds no second entry for it (seen on
    // the Linux CI, where both pushes fall in one second).
    std::fs::write(d.join("a.txt"), "changed again").unwrap();
    git(d, &["stash", "push", "-q", "-u"]);
    git(d, &["stash", "drop", "-q", "stash@{0}"]);
    git(d, &["stash", "drop", "-q"]);
    hook(d, "session-end", "cc-s");
    let handoff = ok(d, &["handoff"]);
    assert!(
        !handoff.contains("a.txt") && !handoff.contains("new.txt"),
        "{handoff}"
    );
    assert!(!handoff.contains("lost"), "{handoff}");
    // No branch was registered or touched by the stash: `other` has no
    // writes and stays out of the list.
    let branches = ok(d, &["branch", "ls"]);
    assert!(!branches.contains("other"), "{branches}");
}
