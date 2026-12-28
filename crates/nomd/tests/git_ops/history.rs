//! What joins or rewrites the history: merges, rebases, cherry-picks, resets,
//! pulls and pushes, garbage collection.

use super::*;

/// #185: merges. Fast-forward and --no-ff of the branch into the base
/// resolve it; a merge stopped on a conflict, or aborted, changes nothing;
/// the base merged into the branch (bringing it up to date, even as a
/// fast-forward) never makes it merged.
#[test]
fn merging_in_every_way() {
    let tmp = repo();
    let d = tmp.path();

    // The base into a branch with no commit of its own: a fast-forward
    // that leaves the branch inside the base, and not merged.
    git(d, &["switch", "-q", "-c", "behind"]);
    ok(d, &["add", "On behind"]); // #1
    git(d, &["switch", "-q", "main"]);
    commit(d, "b.txt");
    git(d, &["switch", "-q", "behind"]);
    git(d, &["merge", "-q", "main"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "behind"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "1").as_deref(), Some("behind"));
    // The base into a branch with commits: a merge commit on the branch.
    commit(d, "c.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "d.txt");
    git(d, &["switch", "-q", "behind"]);
    git(d, &["merge", "-q", "--no-edit", "main"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "behind"));

    // Fast-forward into the base.
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--ff-only", "behind"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "behind"));
    assert_eq!(pending(d, "1"), None);

    // --no-ff into the base.
    git(d, &["switch", "-q", "-c", "noff"]);
    ok(d, &["add", "On noff"]); // #2
    commit(d, "e.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "--no-edit", "noff"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "noff"));
    assert_eq!(pending(d, "2"), None);

    // A merge stopped on a conflict: HEAD stays on main, writes go there,
    // and verify resolves nothing; abort changes nothing either.
    git(d, &["switch", "-q", "-c", "clash"]);
    ok(d, &["add", "On clash"]); // #3
    std::fs::write(d.join("a.txt"), "clash").unwrap();
    git(d, &["commit", "-qam", "clash"]);
    git(d, &["switch", "-q", "main"]);
    std::fs::write(d.join("a.txt"), "main").unwrap();
    git(d, &["commit", "-qam", "main"]);
    let merge = git_cmd()
        .args(["merge", "clash"])
        .current_dir(d)
        .output()
        .unwrap();
    assert!(!merge.status.success(), "the merge stops on the conflict");
    ok(d, &["add", "During the merge"]); // #4
    assert_eq!(pending(d, "4"), None);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "clash"));
    git(d, &["merge", "--abort"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "clash"));
    assert_eq!(pending(d, "3").as_deref(), Some("clash"));
}

/// #186: a squash merge (local or GitHub's) and a rebase merge leave no
/// commit of the branch in the base's history. Its work is found there by
/// content, without the network; what does not match exactly still asks.
/// The commit named is the squash, whatever the user's log configuration
/// (#342), also when the base was merged into the branch first (#347).
#[test]
fn squash_and_rebase_merges() {
    let tmp = repo();
    let d = tmp.path();
    git(d, &["config", "log.abbrevCommit", "true"]);
    git(d, &["config", "format.pretty", "format:%h %s"]);

    // Squash, the branch kept: merged by content.
    git(d, &["switch", "-q", "-c", "squashed"]);
    ok(d, &["add", "On squashed"]); // #1
    commit(d, "b.txt");
    commit(d, "c.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "unrelated.txt");
    git(d, &["merge", "-q", "--squash", "squashed"]);
    git(d, &["commit", "-qm", "squashed (#1)"]);
    let squash = git_out(d, &["rev-parse", "HEAD"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(
        report.contains(&format!(
            "squashed's work is in the base by content (squash or rebase merge, at {})",
            &squash[..10]
        )),
        "{report}"
    );
    assert_eq!(pending(d, "1"), None);

    // Squash, then the branch deleted (GitHub's "Squash and merge" and
    // "delete branch"): the last known commit is enough.
    git(d, &["switch", "-q", "-c", "gone"]);
    ok(d, &["add", "On gone"]); // #2
    commit(d, "d.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--squash", "gone"]);
    git(d, &["commit", "-qm", "gone (#2)"]);
    git(d, &["branch", "-q", "-D", "gone"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("gone's work is in the base"), "{report}");
    assert_eq!(pending(d, "2"), None);

    // A rebase merge: each commit again on the base, with new hashes.
    git(d, &["switch", "-q", "-c", "rebased"]);
    ok(d, &["add", "On rebased"]); // #3
    commit(d, "e.txt");
    commit(d, "f.txt");
    let tip = git_out(d, &["rev-parse", "HEAD"]);
    git(d, &["switch", "-q", "main"]);
    commit(d, "g.txt");
    git(d, &["cherry-pick", "main..rebased"]);
    assert!(!git_out(d, &["branch", "--contains", &tip]).contains("main"));
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("rebased's work is in the base"), "{report}");
    assert_eq!(pending(d, "3"), None);

    // A squash whose content differs (a conflict resolved otherwise): no
    // proof, so the deleted branch is a question.
    git(d, &["switch", "-q", "-c", "differs"]);
    ok(d, &["add", "On differs"]); // #4
    commit(d, "h.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--squash", "differs"]);
    std::fs::write(d.join("h.txt"), "changed while merging").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "differs, edited"]);
    git(d, &["branch", "-q", "-D", "differs"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("differs is gone"), "{report}");
    assert_eq!(pending(d, "4").as_deref(), Some("differs"));

    // The base merged into the branch before the squash (GitHub's "Update
    // branch", #347), and the base on ahead of it: the squash holds only
    // the branch's changes, the diff since its start also the base's.
    git(d, &["switch", "-q", "-c", "updated"]);
    ok(d, &["add", "On updated"]); // #5
    commit(d, "i.txt");
    commit(d, "j.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "k.txt");
    git(d, &["switch", "-q", "updated"]);
    git(d, &["merge", "-q", "--no-edit", "main"]);
    git(d, &["switch", "-q", "main"]);
    commit(d, "l.txt");
    git(d, &["merge", "-q", "--squash", "updated"]);
    git(d, &["commit", "-qm", "updated (#5)"]);
    let squash = git_out(d, &["rev-parse", "HEAD"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(
        report.contains(&format!(
            "updated's work is in the base by content (squash or rebase merge, at {})",
            &squash[..10]
        )),
        "{report}"
    );
    assert_eq!(pending(d, "5"), None);

    // The same, the branch deleted after the squash: no question.
    git(d, &["switch", "-q", "-c", "refreshed"]);
    ok(d, &["add", "On refreshed"]); // #6
    commit(d, "m.txt");
    commit(d, "n.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "o.txt");
    git(d, &["switch", "-q", "refreshed"]);
    git(d, &["merge", "-q", "--no-edit", "main"]);
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--squash", "refreshed"]);
    git(d, &["commit", "-qm", "refreshed (#6)"]);
    git(d, &["branch", "-q", "-D", "refreshed"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(
        report.contains("refreshed's work is in the base"),
        "{report}"
    );
    assert_eq!(pending(d, "6"), None);
}

/// Runs git with `GIT_SEQUENCE_EDITOR` set to a sed script over the todo
/// list of an interactive rebase.
fn git_interactive(dir: &Path, sed: &str, args: &[&str]) {
    let out = git_cmd()
        .args(args)
        .env("GIT_SEQUENCE_EDITOR", format!("sed -i -e '{sed}'"))
        .env("GIT_EDITOR", "true")
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// #187: rebases rewrite the branch's commits; the start of tracking and
/// the sessions' commits are no longer in it. A merge after a simple
/// rebase, an interactive one (squash, fixup, reword, drop) or --onto is
/// still recognized; one that drops every commit does not make it
/// merged; an aborted one changes nothing.
#[test]
fn rebasing_a_branch() {
    let tmp = repo();
    let d = tmp.path();

    // Simple rebase, then a fast-forward merge.
    git(d, &["switch", "-q", "-c", "simple"]);
    ok(d, &["add", "On simple"]); // #1
    commit(d, "b.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "c.txt");
    git(d, &["switch", "-q", "simple"]);
    git(d, &["rebase", "-q", "main"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "simple"), "rebased, not merged");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--ff-only", "simple"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "simple"));
    assert_eq!(pending(d, "1"), None);

    // Interactive: squash, fixup, reword, drop, then merged.
    git(d, &["switch", "-q", "-c", "inter"]);
    ok(d, &["add", "On inter"]); // #2
    for f in ["d.txt", "e.txt", "f.txt", "g.txt", "h.txt"] {
        commit(d, f);
    }
    git_interactive(
        d,
        "2s/^pick/squash/;3s/^pick/fixup/;4s/^pick/reword/;5s/^pick/drop/",
        &["rebase", "-q", "-i", "main"],
    );
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "inter"));
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "--no-edit", "inter"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "inter"));
    assert_eq!(pending(d, "2"), None);

    // --onto: the branch's own commits moved from one base to another.
    git(d, &["switch", "-q", "-c", "topic"]);
    commit(d, "i.txt");
    git(d, &["switch", "-q", "-c", "onto"]);
    ok(d, &["add", "On onto"]); // #3
    commit(d, "j.txt");
    git(d, &["rebase", "-q", "--onto", "main", "topic", "onto"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "onto"));
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--ff-only", "onto"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "onto"));
    assert_eq!(pending(d, "3"), None);

    // The last session ended before the rebase: its commit is no longer
    // in the branch. Rebased, merged, deleted, with no reflog left: the
    // old commit's patches are in the base (#186).
    git(d, &["switch", "-q", "-c", "old"]);
    hook(d, "session-start", "cc-old");
    ok(d, &["add", "On old"]); // #4
    commit(d, "k.txt");
    hook(d, "session-end", "cc-old");
    git(d, &["switch", "-q", "main"]);
    commit(d, "l.txt");
    git(d, &["switch", "-q", "old"]);
    git(d, &["rebase", "-q", "main"]);
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--ff-only", "old"]);
    git(d, &["branch", "-q", "-d", "old"]);
    git(d, &["reflog", "expire", "--expire=now", "--all"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("old's work is in the base"), "{report}");
    assert_eq!(pending(d, "4"), None);

    // A rebase that drops every commit of the branch leaves it inside
    // the base, past its start: not merged.
    git(d, &["switch", "-q", "-c", "dropped"]);
    ok(d, &["add", "On dropped"]); // #5
    commit(d, "m.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "n.txt");
    git(d, &["switch", "-q", "dropped"]);
    git_interactive(d, "1s/^pick/drop/", &["rebase", "-q", "-i", "main"]);
    git(d, &["switch", "-q", "main"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "dropped"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "5").as_deref(), Some("dropped"));

    // Aborted: nothing changes.
    git(d, &["switch", "-q", "-c", "aborted"]);
    ok(d, &["add", "On aborted"]); // #6
    std::fs::write(d.join("a.txt"), "aborted").unwrap();
    git(d, &["commit", "-qam", "aborted"]);
    git(d, &["switch", "-q", "main"]);
    std::fs::write(d.join("a.txt"), "main again").unwrap();
    git(d, &["commit", "-qam", "main again"]);
    git(d, &["switch", "-q", "aborted"]);
    let rebase = git_cmd()
        .args(["rebase", "main"])
        .current_dir(d)
        .output()
        .unwrap();
    assert!(!rebase.status.success());
    git(d, &["rebase", "--abort"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "aborted"));
    assert_eq!(pending(d, "6").as_deref(), Some("aborted"));
}

/// #188: commits copied as patches. Cherry-picking only part of a branch
/// leaves it pending; all of it, by `git am` or by `git apply` and one
/// commit, is its work in the base by content (#186). A branch whose only
/// commit was cherry-picked into it from elsewhere has no work of its own
/// in the base. A merge reverted later (`git revert -m 1`) stays merged:
/// nomd does not take back what was recorded (decision in #188).
#[test]
fn cherry_picks_patches_and_reverted_merges() {
    let tmp = repo();
    let d = tmp.path();
    // Done directly, with no review (#903).
    ok(d, &["review", "off"]);
    let patches = tempfile::tempdir().unwrap();

    // Part of the branch cherry-picked into the base: still pending.
    git(d, &["switch", "-q", "-c", "part"]);
    ok(d, &["add", "On part"]); // #1
    commit(d, "b.txt");
    let first = git_out(d, &["rev-parse", "HEAD"]);
    commit(d, "c.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["cherry-pick", &first]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "part"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "1").as_deref(), Some("part"));

    // The whole branch by `git am`: merged by content.
    git(d, &["switch", "-q", "-c", "mailed"]);
    ok(d, &["add", "On mailed"]); // #2
    commit(d, "d.txt");
    commit(d, "e.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "unrelated.txt");
    let out = patches.path().join("mailed");
    git(
        d,
        &[
            "format-patch",
            "-q",
            "-o",
            out.to_str().unwrap(),
            "main..mailed",
        ],
    );
    let mut files: Vec<_> = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().path().to_str().unwrap().to_owned())
        .collect();
    files.sort();
    let mut am = vec!["am", "-q"];
    am.extend(files.iter().map(String::as_str));
    git(d, &am);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("mailed's work is in the base"), "{report}");
    assert_eq!(pending(d, "2"), None);

    // The whole branch by `git apply` and one commit: a squash by content.
    git(d, &["switch", "-q", "-c", "applied"]);
    ok(d, &["add", "On applied"]); // #3
    commit(d, "f.txt");
    commit(d, "g.txt");
    git(d, &["switch", "-q", "main"]);
    let diff = patches.path().join("applied.diff");
    let out = git_cmd()
        .args(["diff", "--binary", "main...applied"])
        .current_dir(d)
        .output()
        .unwrap();
    std::fs::write(&diff, out.stdout).unwrap();
    git(d, &["apply", diff.to_str().unwrap()]);
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "applied by hand"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("applied's work is in the base"), "{report}");
    assert_eq!(pending(d, "3"), None);

    // A fix from the base cherry-picked into a branch with nothing else:
    // the copy is in the base, but none of the branch's work is.
    git(d, &["switch", "-q", "-c", "port"]);
    ok(d, &["add", "On port"]); // #4
    git(d, &["switch", "-q", "main"]);
    commit(d, "h0.txt");
    commit(d, "h.txt");
    let fix = git_out(d, &["rev-parse", "HEAD"]);
    git(d, &["switch", "-q", "port"]);
    git(d, &["cherry-pick", &fix]);
    git(d, &["switch", "-q", "main"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(active(d, "port"), "{report}");
    assert_eq!(pending(d, "4").as_deref(), Some("port"));
    // With work of its own as well, merged as usual.
    git(d, &["switch", "-q", "port"]);
    commit(d, "i.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "--no-edit", "port"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "port"));
    assert_eq!(pending(d, "4"), None);

    // A merge reverted before verify saw it: merged, and what the branch
    // recorded (a task done) stays as it was.
    git(d, &["switch", "-q", "-c", "undone"]);
    ok(d, &["add", "On undone"]); // #5
    ok(d, &["start", "5"]);
    ok(
        d,
        &[
            "status",
            "5",
            "done",
            "--summary",
            "done on undone",
            "--no-notes",
            "a test",
        ],
    );
    commit(d, "j.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "--no-edit", "undone"]);
    git(d, &["revert", "--no-edit", "-m", "1", "HEAD"]);
    assert!(!d.join("j.txt").exists(), "the code is gone");
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "undone"));
    assert_eq!(pending(d, "5"), None);
    assert!(ok(d, &["show", "5"]).contains("status: done"));
}

/// #189: resets and restore. A branch reset to the base (past where it
/// started) is inside the base with nothing of it merged: still pending. A
/// base reset to before a merge already resolved leaves the branch merged
/// (as a reverted merge does, #217). The draft handoff follows what `git
/// status` shows at each hook: a restored file leaves it, a `reset --soft`
/// brings the commit's files back as changes and the commits go.
#[test]
fn resetting_and_restoring() {
    let tmp = repo();
    let d = tmp.path();

    // The branch reset --hard to the base, which moved on meanwhile.
    git(d, &["switch", "-q", "-c", "redo"]);
    ok(d, &["add", "On redo"]); // #1
    commit(d, "b.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "c.txt");
    git(d, &["switch", "-q", "redo"]);
    git(d, &["reset", "-q", "--hard", "main"]);
    git(d, &["switch", "-q", "main"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "redo"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "1").as_deref(), Some("redo"));

    // The base reset to before a merge already resolved: still merged.
    git(d, &["switch", "-q", "-c", "kept"]);
    ok(d, &["add", "On kept"]); // #2
    commit(d, "d.txt");
    git(d, &["switch", "-q", "main"]);
    let before = git_out(d, &["rev-parse", "HEAD"]);
    git(d, &["merge", "-q", "--no-ff", "--no-edit", "kept"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "kept"));
    git(d, &["reset", "-q", "--hard", &before]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "kept"));
    assert_eq!(pending(d, "2"), None);

    // The draft: files changed, then restored; a commit undone by reset
    // --soft. Each in a turn of the session's: what moves between its turns is
    // someone else's (#262).
    hook(d, "session-start", "cc-r");
    hook(d, "prompt", "cc-r");
    std::fs::write(d.join("a.txt"), "changed").unwrap();
    std::fs::write(d.join("scratch.txt"), "x").unwrap();
    hook(d, "stop", "cc-r");
    hook(d, "prompt", "cc-r");
    git(d, &["restore", "a.txt"]);
    std::fs::remove_file(d.join("scratch.txt")).unwrap();
    commit(d, "e.txt");
    hook(d, "stop", "cc-r");
    hook(d, "prompt", "cc-r");
    git(d, &["reset", "-q", "--soft", "HEAD~1"]);
    hook(d, "session-end", "cc-r");
    let handoff = ok(d, &["handoff"]);
    assert!(handoff.contains("e.txt"), "{handoff}");
    assert!(
        !handoff.contains("a.txt") && !handoff.contains("scratch.txt"),
        "{handoff}"
    );
    assert!(!handoff.contains("commits:"), "{handoff}");
}

/// #193: remotes. A branch merged on the remote (a PR) is pending until a
/// fetch, and merged after it without a pull, also on a remote not named
/// origin (the base's upstream). A rewritten branch pushed with --force
/// changes nothing; a `pull --rebase` of the base neither.
#[test]
fn fetching_pulling_and_force_pushing() {
    let tmp = repo();
    let d = tmp.path();
    let side = tempfile::tempdir().unwrap();
    let s = side.path();
    git(s, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
    let bare = s.join("remote.git");
    let bare = bare.to_str().unwrap();
    git(d, &["remote", "add", "up", bare]);
    git(d, &["push", "-q", "-u", "up", "main"]);

    git(d, &["switch", "-q", "-c", "feat"]);
    ok(d, &["add", "On feat"]); // #1
    commit(d, "b.txt");
    git(d, &["push", "-q", "up", "feat"]);
    git(d, &["switch", "-q", "main"]);

    // Someone merges it on the remote.
    git(s, &["clone", "-q", "-o", "up", bare, "other"]);
    let other = s.join("other");
    git(&other, &["config", "user.name", "o"]);
    git(&other, &["config", "user.email", "o@example.invalid"]);
    git(&other, &["merge", "-q", "--no-ff", "--no-edit", "up/feat"]);
    git(&other, &["push", "-q", "up", "main"]);

    ok(d, &["verify", "--fix"]);
    assert!(active(d, "feat"), "not fetched yet");
    git(d, &["fetch", "-q", "up"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "feat"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "1"), None);

    // A rewritten branch pushed with --force: still pending.
    git(d, &["switch", "-q", "-c", "redo"]);
    ok(d, &["add", "On redo"]); // #2
    commit(d, "c.txt");
    git(d, &["push", "-q", "-u", "up", "redo"]);
    git(d, &["commit", "-q", "--amend", "-m", "c, again"]);
    git(d, &["push", "-q", "--force", "up", "redo"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "redo"));
    assert_eq!(pending(d, "2").as_deref(), Some("redo"));

    // The base pulled with --rebase over a local commit.
    git(d, &["switch", "-q", "main"]);
    commit(d, "d.txt");
    git(&other, &["pull", "-q", "--no-rebase", "up", "main"]);
    std::fs::write(other.join("e.txt"), "e").unwrap();
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-qm", "e"]);
    git(&other, &["push", "-q", "up", "main"]);
    git(d, &["pull", "-q", "--rebase", "up", "main"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "redo"));
    assert_eq!(pending(d, "1"), None);
}

/// `git <args>` with its clock (of the reflog entries it writes, and of
/// any commit) at `at`, in seconds since the epoch.
fn git_at(dir: &Path, at: u64, args: &[&str]) {
    let out = git_cmd()
        .args(args)
        .env("GIT_COMMITTER_DATE", format!("{at} +0000"))
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// #346: a branch whose commits were made in another clone and came only by
/// `git pull`. Merged once they are in the base, while it still exists, also
/// when its branch on the remote was deleted after the merge and the fetch
/// here pruned it. What its branch on the remote got from the base, pulled
/// here, is not its own (#207 through the remote), and neither is what a push
/// from here put there.
#[test]
fn pulling_a_branch_worked_on_in_another_clone() {
    let tmp = repo();
    let d = tmp.path();
    let side = tempfile::tempdir().unwrap();
    let s = side.path();
    git(s, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
    let bare = s.join("remote.git");
    let bare = bare.to_str().unwrap();
    git(d, &["remote", "add", "origin", bare]);
    git(d, &["push", "-q", "-u", "origin", "main"]);
    git(s, &["clone", "-q", bare, "other"]);
    let other = s.join("other");
    git(&other, &["config", "user.name", "o"]);
    git(&other, &["config", "user.email", "o@example.invalid"]);

    // The base merged into the branch on the remote, with nothing of its
    // own, and pulled here: inside the base and past its start, not merged.
    git(&other, &["switch", "-q", "-c", "synced"]);
    git(&other, &["push", "-q", "-u", "origin", "synced"]);
    git(d, &["fetch", "-q"]);
    git(d, &["switch", "-q", "synced"]);
    ok(d, &["add", "On synced"]); // #1
    git(&other, &["switch", "-q", "main"]);
    commit(&other, "m1.txt");
    git(&other, &["push", "-q", "origin", "main"]);
    git(&other, &["switch", "-q", "synced"]);
    git(&other, &["merge", "-q", "--ff-only", "main"]);
    git(&other, &["push", "-q"]);
    git(d, &["pull", "-q", "--no-rebase"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "synced"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "1").as_deref(), Some("synced"));

    // The base merged here into a pushed branch with no commit, and pushed
    // again: what the push put on origin/pushed is not the branch's.
    git(d, &["switch", "-q", "main"]);
    git(d, &["pull", "-q", "--no-rebase"]);
    git(d, &["switch", "-q", "-c", "pushed"]);
    git(d, &["push", "-q", "-u", "origin", "pushed"]);
    ok(d, &["add", "On pushed"]); // #2
    git(d, &["switch", "-q", "main"]);
    commit(d, "m2.txt");
    git(d, &["switch", "-q", "pushed"]);
    git(d, &["merge", "-q", "--ff-only", "main"]);
    git(d, &["push", "-q"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "pushed"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "2").as_deref(), Some("pushed"));

    // Work committed in the other clone, pulled here, then merged there:
    // `feat` stays on the remote, `gone` is deleted after the merge (a PR
    // that deletes its branch), and the fetch here prunes it, reflog and
    // all; the pull itself says where it came from.
    for b in ["feat", "gone"] {
        git(&other, &["switch", "-q", "main"]);
        git(&other, &["switch", "-q", "-c", b]);
        commit(&other, &format!("{b}1.txt"));
        git(&other, &["push", "-q", "-u", "origin", b]);
    }
    git(d, &["fetch", "-q"]);
    git(d, &["switch", "-q", "feat"]);
    ok(d, &["add", "On feat"]); // #3
    git(d, &["switch", "-q", "gone"]);
    ok(d, &["add", "On gone"]); // #4
    for b in ["feat", "gone"] {
        git(&other, &["switch", "-q", b]);
        commit(&other, &format!("{b}2.txt"));
        git(&other, &["push", "-q"]);
        git(d, &["switch", "-q", b]);
        git(d, &["pull", "-q", "--no-rebase"]);
    }
    git(&other, &["switch", "-q", "main"]);
    git(&other, &["merge", "-q", "--no-ff", "--no-edit", "feat"]);
    git(&other, &["merge", "-q", "--no-ff", "--no-edit", "gone"]);
    git(&other, &["push", "-q", "origin", "main"]);
    git(&other, &["push", "-q", "origin", "--delete", "gone"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "feat") && active(d, "gone"), "not fetched yet");
    // Fetched later than the pulls (reflog times are in seconds): the base
    // did not hold the pulled commits when the branches moved to them.
    let later = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    git_at(d, later, &["fetch", "-q", "--prune"]);
    ok(d, &["verify", "--fix"]);
    let ls = ok(d, &["branch", "ls"]);
    assert!(!active(d, "feat") && !active(d, "gone"), "{ls}");
    assert_eq!(pending(d, "3"), None);
    assert_eq!(pending(d, "4"), None);
    assert!(active(d, "synced") && active(d, "pushed"));
}

/// #195: commits the database names that git no longer has. A branch
/// deleted unmerged, then `gc --prune=now` with the reflogs expired:
/// verify still works and asks. The whole history rewritten
/// (`filter-branch`, as `filter-repo` does): nothing becomes merged or
/// discarded by itself, and `.git/nomd` is left alone.
#[test]
fn gc_and_rewritten_history() {
    let tmp = repo();
    let d = tmp.path();
    let db = d.join(".git/nomd/state.db");

    git(d, &["switch", "-q", "-c", "spike"]);
    hook(d, "session-start", "cc-g");
    ok(d, &["add", "Try a cache"]); // #1
    commit(d, "b.txt");
    hook(d, "session-end", "cc-g");
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-D", "spike"]);
    git(d, &["reflog", "expire", "--expire=now", "--all"]);
    git(d, &["gc", "-q", "--prune=now"]);
    assert!(db.exists(), "gc leaves .git/nomd alone");
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("spike is gone"), "{report}");
    assert_eq!(pending(d, "1").as_deref(), Some("spike"));
    ok(d, &["verify", "--fix"]);
    assert_eq!(pending(d, "1").as_deref(), Some("spike"), "still asked");

    // Every commit rewritten, the base's included.
    git(d, &["switch", "-q", "-c", "feat"]);
    ok(d, &["add", "On feat"]); // #2
    commit(d, "c.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "d.txt");
    let out = git_cmd()
        .args([
            "filter-branch",
            "-f",
            "--msg-filter",
            "sed 's/^/rewritten: /'",
            "--",
            "--all",
        ])
        .env("FILTER_BRANCH_SQUELCH_WARNING", "1")
        .current_dir(d)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(db.exists(), "filter-branch leaves .git/nomd alone");
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "feat"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "2").as_deref(), Some("feat"));
    assert_eq!(pending(d, "1").as_deref(), Some("spike"));
}
