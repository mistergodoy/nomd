//! A branch made, switched, renamed, deleted or left, and a HEAD on none: the
//! branch each write is on.

use super::*;

/// #181: creating a branch and switching back and forth in one place. Each
/// write takes the branch of that moment; a branch just created from the
/// base is contained in it but not merged.
#[test]
fn switching_branches_mid_session() {
    let tmp = repo();
    let d = tmp.path();
    ok(d, &["add", "On main"]); // #1
    git(d, &["switch", "-q", "-c", "feat"]);
    ok(d, &["add", "On feat"]); // #2
    ok(d, &["status", "1", "in_progress"]);

    // Contained in main (no commit yet), and still not merged.
    ok(d, &["verify", "--fix"]);
    let ls = ok(d, &["branch", "ls"]);
    assert!(
        ls.lines()
            .any(|l| l.contains("feat") && l.contains("active")),
        "{ls}"
    );

    git(d, &["switch", "-q", "main"]);
    ok(d, &["add", "Back on main"]); // #3
    assert_eq!(pending(d, "1").as_deref(), Some("feat"));
    assert_eq!(pending(d, "2").as_deref(), Some("feat"));
    assert_eq!(pending(d, "3"), None);
    let history = ok(d, &["show", "3", "--history"]);
    assert!(history.contains("main"), "{history}");
    let history = ok(d, &["show", "2", "--history"]);
    assert!(history.contains("feat"), "{history}");

    // checkout -b does the same.
    git(d, &["checkout", "-q", "-b", "fix"]);
    ok(d, &["status", "3", "in_progress"]);
    git(d, &["checkout", "-q", "main"]);
    assert_eq!(pending(d, "3").as_deref(), Some("fix"));
    ok(d, &["verify", "--fix"]);
    let ls = ok(d, &["branch", "ls"]);
    assert!(
        ls.lines()
            .any(|l| l.contains("fix") && l.contains("active")),
        "{ls}"
    );

    // A commit on the branch, merged into main: verify says so, and
    // verify --fix (what the start of a session runs) makes its writes
    // definitive.
    git(d, &["switch", "-q", "feat"]);
    std::fs::write(d.join("b.txt"), "b").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "b"]);
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--ff-only", "feat"]);
    let report = ok(d, &["verify"]);
    assert!(report.contains("feat is merged into the base"), "{report}");
    assert_eq!(
        pending(d, "2").as_deref(),
        Some("feat"),
        "verify only says it"
    );
    ok(d, &["verify", "--fix"]);
    assert_eq!(pending(d, "2"), None);
    assert_eq!(pending(d, "1"), None);
    assert_eq!(pending(d, "3").as_deref(), Some("fix"));
}

/// #182: `git branch -m` with pending writes. The old name is gone, but
/// the new branch's reflog says it was renamed: verify follows it instead
/// of asking to discard live work, and the new name starts tracking where
/// the old one did.
#[test]
fn renaming_a_branch_with_pending_writes() {
    let tmp = repo();
    let d = tmp.path();
    git(d, &["switch", "-q", "-c", "feat"]);
    ok(d, &["add", "On feat"]); // #1
    std::fs::write(d.join("b.txt"), "b").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "b"]);
    git(d, &["branch", "-m", "feat", "feat2"]);

    let report = ok(d, &["verify", "--fix"]);
    assert!(
        report.contains("feat was renamed to feat2") && !report.contains("is gone"),
        "{report}"
    );
    assert_eq!(pending(d, "1").as_deref(), Some("feat"));
    let ls = ok(d, &["branch", "ls"]);
    assert!(ls.contains("renamed to feat2"), "{ls}");

    // Written under the new name, after the commit: tracking starts where
    // feat started, so a merge with no new commit still counts.
    ok(d, &["add", "On feat2"]); // #2
    assert_eq!(pending(d, "2").as_deref(), Some("feat2"));
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--ff-only", "feat2"]);
    ok(d, &["verify", "--fix"]);
    assert_eq!(pending(d, "1"), None);
    assert_eq!(pending(d, "2"), None);

    // -M over an existing name, then deleted unmerged: verify asks.
    git(d, &["switch", "-q", "-c", "spike"]);
    ok(d, &["status", "1", "in_progress"]);
    std::fs::write(d.join("c.txt"), "c").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "c"]);
    git(d, &["branch", "-M", "spike", "spike2"]);
    git(d, &["switch", "-q", "main"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("spike was renamed to spike2"), "{report}");
    git(d, &["branch", "-q", "-D", "spike2"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("spike is gone"), "{report}");
    assert!(
        ok(d, &["show", "1"]).contains("in_progress"),
        "nothing discarded"
    );
}

/// #917: `nomd init` on a branch other than the base writes nothing of that
/// branch, the review it turns on included: deleted, or merged by squash, it
/// leaves nothing to ask about.
#[test]
fn init_on_a_branch_does_not_leave_it_pending() {
    let tmp = common::repo_of_one_commit();
    let d = tmp.path();
    // The base as a clone knows it.
    git(d, &["update-ref", "refs/remotes/origin/main", "main"]);
    let head = ["refs/remotes/origin/HEAD", "refs/remotes/origin/main"];
    git(d, &[&["symbolic-ref"][..], &head].concat());
    git(d, &["switch", "-q", "-c", "feat"]);
    let init = ok(d, &["init"]);
    assert!(init.contains("base branch: main"), "{init}");
    let branches = ok(d, &["branch", "ls"]);
    assert!(
        branches.starts_with("(no branches with writes"),
        "{branches}"
    );
    let review = ok(d, &["review"]);
    assert!(review.contains("required for task, bug, debt"), "{review}");

    commit(d, "b.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-D", "feat"]);
    let report = ok(d, &["verify"]);
    assert!(!report.contains("feat"), "{report}");

    // Given by someone, it is a write of the branch as any other.
    git(d, &["switch", "-q", "-c", "other"]);
    ok(d, &["review", "off"]);
    assert!(active(d, "other"));
}

/// A repository on `master`, `nomd init` run in it (the base is master),
/// with `commits` commits made before the init.
fn repo_on_master(commits: usize) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    new_repo(d, "master");
    for n in 0..commits {
        commit(d, &format!("{n}.txt"));
    }
    assert!(ok(d, &["init"]).contains("base branch: master"));
    tmp
}

/// #269: the base renamed after the init (`git branch -M main`, the flow
/// GitHub suggests, on a machine whose git starts repositories on
/// master). Until verify sees it, main is taken for a branch: what is
/// written there is pending, and a branch merged into it and deleted is
/// not judged (no question about discarding it). `verify --fix` follows
/// the rename by main's reflog: main is the base, its writes are
/// definitive, and the merge is found. A branch named master afterwards
/// does not take the old base's writes for its own.
#[test]
fn renaming_the_base_after_init() {
    let tmp = repo_on_master(1);
    let d = tmp.path();
    ok(d, &["add", "On master"]); // #1
    git(d, &["branch", "-M", "main"]);
    ok(d, &["add", "On main"]); // #2
    assert_eq!(pending(d, "2").as_deref(), Some("main"));

    git(d, &["switch", "-q", "-c", "feat"]);
    ok(d, &["add", "On feat"]); // #3
    commit(d, "b.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "-m", "merge", "feat"]);
    git(d, &["branch", "-q", "-d", "feat"]);

    let report = ok(d, &["verify"]);
    assert!(
        report.contains("the base branch master was renamed to main")
            && report.contains("nomd verify --fix"),
        "{report}"
    );
    assert!(!report.contains("is gone"), "{report}");
    assert_eq!(
        pending(d, "2").as_deref(),
        Some("main"),
        "verify only says it"
    );

    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("main is the base now"), "{report}");
    assert!(report.contains("feat is merged into the base"), "{report}");
    assert_eq!(pending(d, "2"), None);
    assert_eq!(pending(d, "3"), None);
    assert!(ok(d, &["branch", "base"]).contains("base branch: main"));
    ok(d, &["add", "Later on main"]); // #4
    assert_eq!(pending(d, "4"), None);
    let report = ok(d, &["verify", "--fix"]);
    assert!(!report.contains("base branch"), "{report}");

    // A branch named master: #1, created on master when it was the base,
    // is only touched by it, not created on it.
    git(d, &["switch", "-q", "-c", "master"]);
    ok(d, &["status", "1", "in_progress"]);
    assert_eq!(pending(d, "1").as_deref(), Some("master"));
    let plan = ok(d, &["branch", "discard", "master"]);
    assert!(
        !plan.contains("discarded (created on master)") && plan.contains("#1 status"),
        "{plan}"
    );
}

/// #269: a base gone with no rename to follow (renamed before the first
/// commit, when git keeps no reflog). Verify says so, with the branch to
/// set, and judges no branch; `nomd branch base` sets it, refusing a name
/// that is no branch.
#[test]
fn a_base_gone_with_no_rename_to_follow() {
    let tmp = repo_on_master(0);
    let d = tmp.path();
    git(d, &["branch", "-m", "main"]);
    commit(d, "a.txt");
    ok(d, &["add", "On main"]); // #1
    assert_eq!(pending(d, "1").as_deref(), Some("main"));

    let report = ok(d, &["verify", "--fix"]);
    assert!(
        report.contains("the base branch master is not in the repository")
            && report.contains("nomd branch base NAME (the only local branch is main)"),
        "{report}"
    );
    assert_eq!(pending(d, "1").as_deref(), Some("main"), "not followed");

    let typo = run(d, &["branch", "base", "mian"]);
    assert!(!typo.status.success());
    assert!(
        String::from_utf8_lossy(&typo.stderr).contains("mian is not a branch"),
        "{}",
        String::from_utf8_lossy(&typo.stderr)
    );
    let out = ok(d, &["branch", "base", "main"]);
    assert!(
        out.contains("base branch: main (was master)")
            && out.contains("written on main are definitive now"),
        "{out}"
    );
    assert_eq!(pending(d, "1"), None);
    let report = ok(d, &["verify"]);
    assert!(!report.contains("base branch"), "{report}");
    assert!(ok(d, &["branch", "base", "main"]).contains("unchanged"));
}

/// #183: deleting a branch. Merged and deleted (-d), it is still known as
/// merged: by the commit of the last session that ended on it, or, with
/// no session ended there, by where HEAD was when the worktree left it.
/// Deleted unmerged (-D), verify asks, and a discard reverts the work but
/// keeps the knowledge (#14). Where HEAD left the branch before its work,
/// or what an older branch of the same name reached, does not make it
/// merged (#413).
#[test]
fn deleting_merged_and_unmerged_branches() {
    let tmp = repo();
    let d = tmp.path();

    // 1. A session ended on the branch, then merged and deleted.
    git(d, &["switch", "-q", "-c", "feat"]);
    hook(d, "session-start", "cc-1");
    ok(d, &["add", "On feat"]); // #1
    commit(d, "b.txt");
    hook(d, "session-end", "cc-1");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--ff-only", "feat"]);
    git(d, &["branch", "-q", "-d", "feat"]);
    // Without reflogs, only the session's commit tells.
    git(d, &["reflog", "expire", "--expire=now", "--all"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("feat is merged"), "{report}");
    assert_eq!(pending(d, "1"), None);

    // 2. No session ended there (the app was closed): HEAD's reflog.
    git(d, &["switch", "-q", "-c", "quick"]);
    ok(d, &["add", "On quick"]); // #2
    commit(d, "c.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--ff-only", "quick"]);
    git(d, &["branch", "-q", "-d", "quick"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("quick is merged"), "{report}");
    assert_eq!(pending(d, "2"), None);

    // 2b. Nothing known past its start (no commit on it): verify asks.
    git(d, &["switch", "-q", "-c", "empty"]);
    ok(d, &["add", "On empty"]); // #3
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-d", "empty"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("empty is gone"), "{report}");
    assert_eq!(pending(d, "3").as_deref(), Some("empty"));
    ok(d, &["branch", "merged", "empty"]);

    // 3. Deleted unmerged: verify asks; a discard reverts the task and
    // keeps the decision.
    git(d, &["switch", "-q", "-c", "spike"]);
    ok(d, &["add", "Try a cache"]); // #4
    ok(d, &["add", "-k", "decision", "Caches are per process"]); // #5
    ok(d, &["status", "2", "in_progress"]);
    commit(d, "d.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-D", "spike"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("spike is gone"), "{report}");
    assert!(
        ok(d, &["show", "4"]).contains("status: open"),
        "asked, not done"
    );
    ok(d, &["branch", "discard", "spike", "--yes"]);
    assert!(ok(d, &["show", "4"]).contains("status: discarded"));
    assert!(
        ok(d, &["show", "5"]).contains("status: open"),
        "knowledge kept"
    );
    assert!(ok(d, &["show", "2"]).contains("status: open"), "reverted");

    // 4. There and back before its first commit (#413): HEAD left it on
    // the base's tip, which is no commit of its work. Deleted unmerged,
    // verify asks.
    git(d, &["switch", "-q", "-c", "back"]);
    git(d, &["switch", "-q", "main"]);
    git(d, &["switch", "-q", "back"]);
    commit(d, "e.txt");
    ok(d, &["add", "Try a queue"]); // #6
    commit(d, "f.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-D", "back"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("back is gone"), "{report}");
    assert_eq!(pending(d, "6").as_deref(), Some("back"));

    // 5. A name used again (#413): feat, merged in 1 and seen there by a
    // session, now a new branch from the base, deleted unmerged.
    git(d, &["switch", "-q", "-c", "feat"]);
    ok(d, &["add", "Try feat again"]); // #7
    commit(d, "g.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-D", "feat"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("feat is gone"), "{report}");
    assert_eq!(pending(d, "7").as_deref(), Some("feat"));
    assert_eq!(pending(d, "1"), None, "merged before");
}

/// #266: a session that began on a branch and left it for the base. Its
/// hooks go on reading HEAD there, and the base's tip is no commit of the
/// branch: deleted unmerged, the branch is asked about, not merged.
#[test]
fn a_session_that_left_its_branch_does_not_merge_it() {
    let tmp = repo();
    let d = tmp.path();

    // The branch has a commit when the session starts and writes on it:
    // tracking starts there. Dropped in the same session, the base not
    // moving: back to main, the branch deleted.
    git(d, &["switch", "-q", "-c", "feat"]);
    commit(d, "b.txt");
    hook(d, "session-start", "cc-1");
    hook(d, "prompt", "cc-1");
    ok_as(d, &["add", "Try a cache"], Some("cc-1")); // #1
    hook(d, "stop", "cc-1");
    hook(d, "prompt", "cc-1");
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-D", "feat"]);
    hook(d, "stop", "cc-1");
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("feat is gone"), "{report}");
    assert_eq!(pending(d, "1").as_deref(), Some("feat"));
    ok(d, &["branch", "discard", "feat", "--yes"]);
    assert!(ok(d, &["show", "1"]).contains("status: discarded"));

    // The same with a commit on the base afterwards, and the session
    // ending there.
    git(d, &["switch", "-q", "-c", "spike"]);
    commit(d, "c.txt");
    hook(d, "session-start", "cc-2");
    hook(d, "prompt", "cc-2");
    ok_as(d, &["add", "Try a queue"], Some("cc-2")); // #2
    hook(d, "stop", "cc-2");
    hook(d, "prompt", "cc-2");
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-D", "spike"]);
    commit(d, "d.txt");
    hook(d, "stop", "cc-2");
    hook(d, "session-end", "cc-2");
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("spike is gone"), "{report}");
    assert_eq!(pending(d, "2").as_deref(), Some("spike"));
}

/// #184: a detached HEAD. A rebase stopped on a conflict and a bisect
/// write on the branch they come back to; a plain checkout of a commit
/// writes on `detached@<commit>`, pending until someone decides.
#[test]
fn writing_with_a_detached_head() {
    let tmp = repo();
    let d = tmp.path();
    let first = git_out(d, &["rev-parse", "HEAD"]);
    commit(d, "b.txt");
    commit(d, "c.txt");

    // A plain checkout of a commit.
    git(d, &["checkout", "-q", &first]);
    ok(d, &["add", "While detached"]); // #1
    let pseudo = format!("detached@{}", &first[..10]);
    assert_eq!(pending(d, "1").as_deref(), Some(pseudo.as_str()));
    let report = ok(d, &["verify", "--fix"]);
    assert!(
        report.contains("written with a detached HEAD") && report.contains(&pseudo),
        "{report}"
    );
    git(d, &["switch", "-q", "main"]);
    ok(d, &["branch", "merged", &pseudo]);
    assert_eq!(pending(d, "1"), None);

    // A bisect over three commits: its writes belong to main, where
    // `bisect reset` comes back.
    git(d, &["bisect", "start"]);
    git(d, &["bisect", "bad"]);
    git(d, &["bisect", "good", &first]);
    assert_eq!(git_out(d, &["branch", "--show-current"]), "");
    ok(d, &["add", "Found while bisecting"]); // #2
    assert_eq!(pending(d, "2"), None);
    git(d, &["bisect", "reset"]);

    // A rebase stopped on a conflict: its writes belong to the branch
    // being rewritten.
    git(d, &["switch", "-q", "-c", "feat"]);
    std::fs::write(d.join("a.txt"), "feat").unwrap();
    git(d, &["commit", "-qam", "feat"]);
    git(d, &["switch", "-q", "main"]);
    std::fs::write(d.join("a.txt"), "main").unwrap();
    git(d, &["commit", "-qam", "main"]);
    git(d, &["switch", "-q", "feat"]);
    let rebase = git_cmd()
        .args(["rebase", "main"])
        .current_dir(d)
        .output()
        .unwrap();
    assert!(!rebase.status.success(), "the rebase stops on the conflict");
    assert_eq!(git_out(d, &["branch", "--show-current"]), "");
    ok(d, &["add", "During the rebase"]); // #3
    assert_eq!(pending(d, "3").as_deref(), Some("feat"));
    git(d, &["rebase", "--abort"]);
}

/// #219: a branch already merged that goes on being used. A session that
/// only ends there leaves it merged; a new write makes it active again,
/// pending from that write on, and a discard then reverts only that: what
/// it wrote before the merge stays as the merge left it.
#[test]
fn writing_on_a_branch_after_it_was_merged() {
    let tmp = repo();
    let d = tmp.path();
    git(d, &["switch", "-q", "-c", "feat"]);
    ok(d, &["add", "Before the merge"]); // #1
    commit(d, "b.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "--no-edit", "feat"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "feat"));
    assert_eq!(pending(d, "1"), None);

    // A session that starts and ends on it writes no work: still merged.
    git(d, &["switch", "-q", "feat"]);
    hook(d, "session-start", "cc-1");
    hook(d, "session-end", "cc-1");
    assert!(!active(d, "feat"), "{}", ok(d, &["branch", "ls"]));

    // New work on it: active again, and only that is pending.
    ok(d, &["add", "After the merge"]); // #2
    assert!(active(d, "feat"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "2").as_deref(), Some("feat"));
    assert_eq!(pending(d, "1"), None, "merged before: definitive");
    let report = ok(d, &["verify", "--fix"]);
    assert!(!report.contains("after it was resolved"), "{report}");
    assert!(active(d, "feat"), "nothing new of it is in the base");

    // Abandoned: the discard reverts what came after the merge only.
    commit(d, "c.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-D", "feat"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("feat is gone"), "{report}");
    ok(d, &["branch", "discard", "feat", "--yes"]);
    assert!(ok(d, &["show", "2"]).contains("status: discarded"));
    assert!(ok(d, &["show", "1"]).contains("status: open"));
}

/// #338: a session takes a task on a branch, the branch is merged and the
/// start of another session marks it so, and the first one ends still on
/// it, holding the task. Its claim goes, and the branch stays merged: not
/// pending again from HEAD, nor asked about once deleted.
#[test]
fn a_session_ending_with_a_claim_on_a_merged_branch() {
    let tmp = repo();
    let d = tmp.path();
    git(d, &["switch", "-q", "-c", "feat"]);
    hook(d, "session-start", "cc-1");
    ok_as(d, &["add", "On feat"], Some("cc-1")); // #1
    ok_as(d, &["start", "1"], Some("cc-1"));
    commit(d, "b.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "--no-edit", "feat"]);
    hook(d, "session-start", "cc-2");
    assert!(!active(d, "feat"), "{}", ok(d, &["branch", "ls"]));

    git(d, &["switch", "-q", "feat"]);
    hook(d, "session-end", "cc-1");
    assert!(!active(d, "feat"), "{}", ok(d, &["branch", "ls"]));
    let show = ok(d, &["show", "1", "--full"]);
    assert!(!show.contains("claimed by"), "{show}");
    assert_eq!(pending(d, "1"), None);

    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-d", "feat"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(!report.contains("feat"), "{report}");
}

/// #198: operations that do not touch branches, HEAD or files change
/// nothing (tag, notes, describe, log, blame, bundle, archive). A tag with
/// a branch's or the base's name does not stand in for the branch.
#[test]
fn tags_notes_and_read_only_commands() {
    let tmp = repo();
    let d = tmp.path();
    let first = git_out(d, &["rev-parse", "HEAD"]);
    git(d, &["switch", "-q", "-c", "feat"]);
    ok(d, &["add", "On feat"]); // #1
    commit(d, "b.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "c.txt");
    let events = || ok(d, &["export"]);
    let before = events();

    // Tags named like the branch and the base, on other commits: the base
    // tag points at the branch's tip, so a short name would read feat as
    // merged.
    let tip = git_out(d, &["rev-parse", "refs/heads/feat"]);
    git(d, &["tag", "feat", &first]);
    git(d, &["tag", "-a", "-m", "base", "main", &tip]);
    git(d, &["notes", "add", "-m", "a note", "HEAD"]);
    for args in [
        &["describe", "--always"][..],
        &["log", "--oneline", "-3"],
        &["blame", "a.txt"],
        &["bundle", "create", "-q", ".git/x.bundle", "--all"],
        &["archive", "-o", ".git/x.tar", "HEAD"],
    ] {
        git(d, args);
    }
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "feat"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "1").as_deref(), Some("feat"));
    assert_eq!(events(), before, "nothing changed in the database");
}
