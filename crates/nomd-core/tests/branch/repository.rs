//! What git says of a branch: merged, deleted, left for another, not yet with
//! a commit; and the base, never one to resolve.

use super::*;

/// [`common::git`], noted for the test's limit ([`time_limit`]).
fn git(dir: &Path, args: &[&str]) {
    note_git(args);
    common::git(dir, args);
}

/// Makes `repo` a repository on `main` ([`common::new_repo`]), noted too.
fn new_repo(repo: &Path) {
    std::fs::create_dir(repo).unwrap();
    git(repo, &["init", "-q", "-b", "main"]);
    git(repo, &["config", "user.name", "t"]);
    git(repo, &["config", "user.email", "t@example.invalid"]);
}

fn commit(dir: &Path, file: &str) {
    std::fs::write(dir.join(file), file).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", file]);
}

/// What a hook records for the actor's session in `dir`: HEAD and the
/// branch it is on. Returns HEAD.
fn seen(s: &mut Store, dir: &Path) -> String {
    let (head, branch) = nomd_core::git::head_and_branch(dir).unwrap();
    s.note_activity(&nomd_core::draft::Activity {
        head: Some(&head),
        branch: branch.as_deref(),
        ..Default::default()
    })
    .unwrap();
    head
}

/// #266: a session that began on a branch and went to the base. HEAD is
/// on the base when its hooks read it, past the branch's start and inside
/// the base: it is not what the branch reached. Deleted unmerged, with or
/// without the base moving on, the branch is gone (verify asks), not
/// merged.
#[test]
fn a_session_that_left_its_branch_does_not_merge_it() {
    common::out_of_git_env!();
    let _limit = time_limit(LIMIT);
    let tmp = tempfile::tempdir().unwrap();
    let repo = &tmp.path().join("repo");
    new_repo(repo);
    commit(repo, "a");
    let wt = repo.display().to_string();
    let mut s = Store::open(
        &tmp.path().join("state.db"),
        Actor {
            branch: Some("main".into()),
            worktree: Some(wt.clone()),
            ..Actor::default()
        },
    )
    .unwrap();
    s.set_base_branch("main").unwrap();

    let drop_branch = |s: &mut Store, b: &str, base_moves: bool| -> String {
        git(repo, &["switch", "-q", "-c", b]);
        commit(repo, &format!("{b}-1"));
        s.set_location(Some(b.into()), Some(wt.clone()));
        s.start_session(Some(b)).unwrap();
        let on_branch = seen(s, repo);
        // Tracking starts at the branch's commit.
        s.create_item(NewItem::new(Kind::Task, b)).unwrap();
        git(repo, &["switch", "-q", "main"]);
        git(repo, &["branch", "-q", "-D", b]);
        s.set_location(Some("main".into()), Some(wt.clone()));
        if base_moves {
            commit(repo, &format!("main-after-{b}"));
        }
        seen(s, repo);
        s.end_session(nomd_core::git::head_commit(repo).as_deref())
            .unwrap();
        on_branch
    };
    let feat = drop_branch(&mut s, "feat", false);
    let spike = drop_branch(&mut s, "spike", true);

    let review = s.review_branches(repo).unwrap();
    let verdict = |name: &str| {
        review
            .iter()
            .find(|(b, _)| b.name == name)
            .map(|(_, v)| v.clone())
            .unwrap()
    };
    assert_eq!(
        verdict("feat"),
        Verdict::Gone {
            last_commit: Some(feat)
        }
    );
    assert_eq!(
        verdict("spike"),
        Verdict::Gone {
            last_commit: Some(spike)
        }
    );
}

#[test]
fn review_reads_the_repository() {
    common::out_of_git_env!();
    let _limit = time_limit(LIMIT);
    let tmp = tempfile::tempdir().unwrap();
    let repo = &tmp.path().join("repo");
    new_repo(repo);
    commit(repo, "a");

    let db = tmp.path().join("state.db");
    let wt = repo.display().to_string();
    let mut s = Store::open(
        &db,
        Actor {
            session_id: None,
            agent: None,
            branch: Some("main".into()),
            worktree: Some(wt.clone()),
        },
    )
    .unwrap();
    s.set_base_branch("main").unwrap();
    let write_on = |s: &mut Store, b: &str| {
        git(repo, &["checkout", "-q", "-b", b]);
        s.set_location(Some(b.into()), Some(wt.clone()));
        s.create_item(NewItem::new(Kind::Task, b)).unwrap();
    };

    // Fresh branch, no commits: contained in main but not merged.
    write_on(&mut s, "fresh");
    git(repo, &["checkout", "-q", "main"]);

    // Committed and merged.
    write_on(&mut s, "done");
    commit(repo, "b");
    git(repo, &["checkout", "-q", "main"]);
    git(repo, &["merge", "-q", "--no-ff", "-m", "merge", "done"]);

    // Committed, then deleted without merging; its last session recorded
    // where it was.
    write_on(&mut s, "gone");
    s.start_session(None).unwrap();
    commit(repo, "c");
    let last = seen(&mut s, repo);
    s.end_session(Some(&last)).unwrap();
    git(repo, &["checkout", "-q", "main"]);
    git(repo, &["branch", "-q", "-D", "gone"]);

    // Merged, then deleted: found through its last session.
    write_on(&mut s, "merged-deleted");
    s.start_session(None).unwrap();
    commit(repo, "d");
    let tip = seen(&mut s, repo);
    s.end_session(Some(&tip)).unwrap();
    git(repo, &["checkout", "-q", "main"]);
    git(
        repo,
        &["merge", "-q", "--no-ff", "-m", "merge", "merged-deleted"],
    );
    git(repo, &["branch", "-q", "-d", "merged-deleted"]);
    // Only the sessions tell, not where HEAD left the branches.
    git(repo, &["reflog", "expire", "--expire=now", "--all"]);

    let review = s.review_branches(repo).unwrap();
    let verdict = |name: &str| {
        review
            .iter()
            .find(|(b, _)| b.name == name)
            .map(|(_, v)| v.clone())
            .unwrap()
    };
    assert_eq!(verdict("fresh"), Verdict::Pending);
    assert!(matches!(verdict("done"), Verdict::Merged { .. }));
    assert_eq!(
        verdict("gone"),
        Verdict::Gone {
            last_commit: Some(last)
        }
    );
    assert_eq!(verdict("merged-deleted"), Verdict::Merged { commit: tip });
}

/// A repository on `main` with one commit, and a store on it with `main`
/// as the base. Returns the folder, the store and the first commit.
fn repository(tmp: &tempfile::TempDir) -> (std::path::PathBuf, Store, String) {
    let repo = tmp.path().join("repo");
    new_repo(&repo);
    commit(&repo, "a");
    let mut s = Store::open(
        &tmp.path().join("state.db"),
        Actor {
            branch: Some("main".into()),
            worktree: Some(repo.display().to_string()),
            ..Actor::default()
        },
    )
    .unwrap();
    s.set_base_branch("main").unwrap();
    let first = nomd_core::git::head_commit(&repo).unwrap();
    (repo, s, first)
}

/// #343: before the first commit a write belongs to the branch HEAD is on,
/// which no ref has yet. One other than the base is registered with no
/// start, its writes pending; no review judges it while the base has no
/// commit, and it is merged once the base has its commits.
#[test]
fn a_branch_before_the_first_commit_is_tracked_without_a_start() {
    common::out_of_git_env!();
    let _limit = time_limit(LIMIT);
    let tmp = tempfile::tempdir().unwrap();
    let repo = &tmp.path().join("repo");
    new_repo(repo);
    let write_branch = || {
        let info = nomd_core::git::read(repo).unwrap().unwrap();
        nomd_core::git::write_branch(repo, &info).unwrap()
    };
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    s.set_base_branch("main").unwrap();
    let wt = repo.display().to_string();

    assert_eq!(write_branch(), "main");
    s.set_location(Some(write_branch()), Some(wt.clone()));
    task(&mut s, Kind::Task, "On the base");
    assert!(s.list_branches().unwrap().is_empty());

    git(repo, &["switch", "-q", "-c", "feat"]);
    assert_eq!(write_branch(), "feat");
    s.set_location(Some(write_branch()), Some(wt));
    let id = task(&mut s, Kind::Task, "On the branch");
    let branches = s.list_branches().unwrap();
    assert_eq!(branches.len(), 1);
    assert_eq!(branches[0].name, "feat");
    assert_eq!(branches[0].state, "active");
    assert_eq!(branches[0].start_commit, None);
    let plan = s.discard_plan("feat").unwrap();
    assert_eq!(plan.discard.iter().map(|i| i.id).collect::<Vec<_>>(), [id]);
    assert!(s.review_branches(repo).unwrap().is_empty());

    commit(repo, "a");
    assert!(s.review_branches(repo).unwrap().is_empty());
    git(repo, &["branch", "-q", "main"]);
    let commit = nomd_core::git::head_commit(repo).unwrap();
    assert_eq!(verdict(&s, repo, "feat"), Verdict::Merged { commit });
}

/// What `review_branches` says of branch `name`.
fn verdict(s: &Store, dir: &Path, name: &str) -> Verdict {
    s.review_branches(dir)
        .unwrap()
        .into_iter()
        .find(|(b, _)| b.name == name)
        .map(|(_, v)| v)
        .unwrap()
}

/// #413: where HEAD was when the worktree left a branch before its work (a
/// round trip before its first commit) is inside the base, but it is not
/// what the branch reached: deleted unmerged, it is gone, not merged. Nor
/// does a name used again after a merge take the old branch's commits,
/// from where HEAD left it or from a session that saw it, for its own.
#[test]
fn an_old_departure_does_not_merge_a_branch() {
    common::out_of_git_env!();
    let _limit = time_limit(LIMIT);
    let tmp = tempfile::tempdir().unwrap();
    let (repo, mut s, _) = repository(&tmp);
    let repo = &repo;
    let wt = repo.display().to_string();
    let head = || nomd_core::git::head_commit(repo).unwrap();

    // There and back before the first commit: HEAD left feat on the
    // base's tip. Tracking starts at its first commit.
    git(repo, &["switch", "-q", "-c", "feat"]);
    git(repo, &["switch", "-q", "main"]);
    git(repo, &["switch", "-q", "feat"]);
    commit(repo, "f1");
    s.set_location(Some("feat".into()), Some(wt.clone()));
    s.create_item(NewItem::new(Kind::Task, "Try a cache"))
        .unwrap();
    commit(repo, "f2");
    let f2 = head();
    git(repo, &["switch", "-q", "main"]);
    git(repo, &["branch", "-q", "-D", "feat"]);
    s.set_location(Some("main".into()), Some(wt.clone()));
    assert_eq!(
        verdict(&s, repo, "feat"),
        Verdict::Gone {
            last_commit: Some(f2)
        }
    );

    // spike: a session sees its commit, it is merged and deleted.
    git(repo, &["switch", "-q", "-c", "spike"]);
    s.set_location(Some("spike".into()), Some(wt.clone()));
    s.start_session(Some("spike")).unwrap();
    s.create_item(NewItem::new(Kind::Task, "Try a queue"))
        .unwrap();
    commit(repo, "s1");
    let s1 = seen(&mut s, repo);
    s.end_session(Some(&s1)).unwrap();
    git(repo, &["switch", "-q", "main"]);
    git(repo, &["merge", "-q", "--no-ff", "-m", "merge", "spike"]);
    git(repo, &["branch", "-q", "-d", "spike"]);
    s.set_location(Some("main".into()), Some(wt.clone()));
    assert!(matches!(verdict(&s, repo, "spike"), Verdict::Merged { .. }));
    s.merge_branch("spike").unwrap();
    // A new spike from the base, abandoned: the old one's commit is in
    // the base, but this one never had it past its start.
    git(repo, &["switch", "-q", "-c", "spike"]);
    s.set_location(Some("spike".into()), Some(wt.clone()));
    s.create_item(NewItem::new(Kind::Task, "Try a queue again"))
        .unwrap();
    commit(repo, "s2");
    let s2 = head();
    git(repo, &["switch", "-q", "main"]);
    git(repo, &["branch", "-q", "-D", "spike"]);
    s.set_location(Some("main".into()), Some(wt.clone()));
    assert_eq!(
        verdict(&s, repo, "spike"),
        Verdict::Gone {
            last_commit: Some(s2)
        }
    );
}

/// `git` with its clock at `date`: the reflog's entries and the commits
/// are dated then.
fn git_at(dir: &Path, date: &str, args: &[&str]) {
    note_git(args);
    let out = common::command("git")
        .args(args)
        .env("GIT_COMMITTER_DATE", date)
        .env("GIT_AUTHOR_DATE", date)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// #413: a branch is judged by what it did since its first write. Years
/// before, other branches had its name: one was left at a commit that was
/// merged, another renamed to a branch that was merged. Both commits are
/// in the base and past where the new branches started (they started
/// further back), but neither is theirs: deleted unmerged, in a worktree
/// since removed, they are gone with nothing known, not merged nor
/// following the rename.
#[test]
fn what_a_name_did_before_the_branch_was_written_on_does_not_count() {
    common::out_of_git_env!();
    let _limit = time_limit(LIMIT);
    let tmp = tempfile::tempdir().unwrap();
    let (repo, mut s, first) = repository(&tmp);
    let repo = &repo;
    let old = "2001-01-01T00:00:00Z";
    git_at(repo, old, &["switch", "-q", "-c", "feat"]);
    std::fs::write(repo.join("x"), "x").unwrap();
    git_at(repo, old, &["add", "-A"]);
    git_at(repo, old, &["commit", "-qm", "x"]);
    git_at(repo, old, &["switch", "-q", "main"]);
    git_at(
        repo,
        old,
        &["merge", "-q", "--no-ff", "-m", "merge", "feat"],
    );
    git_at(repo, old, &["branch", "-q", "-d", "feat"]);
    git_at(repo, old, &["switch", "-q", "-c", "spike"]);
    std::fs::write(repo.join("y"), "y").unwrap();
    git_at(repo, old, &["add", "-A"]);
    git_at(repo, old, &["commit", "-qm", "y"]);
    git_at(repo, old, &["switch", "-q", "main"]);
    git_at(
        repo,
        old,
        &["merge", "-q", "--no-ff", "-m", "merge", "spike"],
    );
    git_at(repo, old, &["branch", "-q", "-m", "spike", "kept"]);

    // Now: both names again, from the first commit, in another worktree.
    let other = tmp.path().join("other");
    let wt = other.display().to_string();
    git(repo, &["worktree", "add", "-q", "-b", "feat", &wt, &first]);
    s.set_location(Some("feat".into()), Some(wt.clone()));
    s.create_item(NewItem::new(Kind::Task, "Try a cache"))
        .unwrap();
    commit(&other, "f");
    git(&other, &["switch", "-q", "-c", "spike", &first]);
    s.set_location(Some("spike".into()), Some(wt.clone()));
    s.create_item(NewItem::new(Kind::Task, "Try a queue"))
        .unwrap();
    commit(&other, "s");
    git(repo, &["worktree", "remove", "--force", &wt]);
    git(repo, &["branch", "-q", "-D", "feat", "spike"]);
    s.set_location(Some("main".into()), Some(repo.display().to_string()));

    for name in ["feat", "spike"] {
        assert_eq!(
            verdict(&s, repo, name),
            Verdict::Gone { last_commit: None },
            "{name}"
        );
    }
}

/// What a branch not merged yet wrote shows marked with it everywhere an
/// item is listed or shown (#148): another branch's agent must not take it
/// as definitive. A merge or a discard takes the mark away.
#[test]
fn a_pending_branch_marks_what_it_changed() {
    let mut s = store();
    let a = task(&mut s, Kind::Task, "Made on main");
    let b = task(&mut s, Kind::Task, "Only referenced on the branch");
    let untouched = task(&mut s, Kind::Task, "Nobody touches it");
    on(&mut s, "feat-a");
    s.set_status(a, Status::InProgress, None).unwrap();
    let c = task(&mut s, Kind::Task, "Made on the branch");
    s.add_ref(b, nomd_core::RefKind::File, "src/parser.rs")
        .unwrap();
    on(&mut s, "feat-b");
    s.set_status(a, Status::Blocked, Some("waits on the API"))
        .unwrap();
    on(&mut s, "main");

    let item = |s: &Store, id: i64| s.get_item(id).unwrap();
    assert_eq!(item(&s, a).pending_on, ["feat-a", "feat-b"]);
    assert_eq!(item(&s, c).pending_on, ["feat-a"]);
    assert!(item(&s, untouched).pending_on.is_empty());
    assert_eq!(item(&s, b).pending_on, ["feat-a"], "a reference counts");
    let line = nomd_core::render::item_line(&item(&s, a));
    assert!(line.ends_with("[pending on feat-a, feat-b]"), "{line}");
    let shown = nomd_core::render::detail(&s.show(c).unwrap());
    assert!(shown.contains("pending on branch: feat-a"), "{shown}");
    // Listed the same way.
    let listed = s.list_items(&nomd_core::ItemFilter::default()).unwrap();
    let la = listed.iter().find(|i| i.id == a).unwrap();
    assert_eq!(la.pending_on, ["feat-a", "feat-b"]);

    s.merge_branch("feat-a").unwrap();
    assert_eq!(item(&s, a).pending_on, ["feat-b"]);
    assert!(item(&s, c).pending_on.is_empty());
    s.discard_branch("feat-b").unwrap();
    assert!(item(&s, a).pending_on.is_empty());
}

/// #269: the base changed by another process (the start of a session's
/// verify, `nomd branch base`) counts at the next write of a store opened
/// before: the MCP server lives for the whole session, and it would go on
/// taking the new base for a branch and registering it as pending. A
/// branch named like the old base later does not take what the old base
/// wrote for its own pending work.
#[test]
fn a_store_opened_before_the_base_changed_writes_on_the_new_one() {
    let _limit = time_limit(LIMIT);
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("state.db");
    let on = |b: &str| Actor {
        branch: Some(b.into()),
        ..Actor::default()
    };
    let mut cli = Store::open(&db, on("master")).unwrap();
    cli.set_base_branch("master").unwrap();
    let old = task(&mut cli, Kind::Task, "Written on master, the base");
    let mut server = Store::open(&db, on("main")).unwrap();
    let early = task(&mut server, Kind::Task, "Written on main, a branch then");
    assert_eq!(server.get_item(early).unwrap().pending_on, ["main"]);

    cli.set_base_branch("main").unwrap();
    assert!(server.get_item(early).unwrap().pending_on.is_empty());
    let late = task(&mut server, Kind::Task, "Written on main, the base now");
    assert!(server.get_item(late).unwrap().pending_on.is_empty());
    assert_eq!(server.base_branch(), Some("main"));
    assert!(
        server.list_branches().unwrap().is_empty(),
        "main not registered"
    );

    // Written on a branch master now: only that is pending on it.
    cli.set_status(old, Status::InProgress, None).unwrap();
    assert_eq!(server.get_item(old).unwrap().pending_on, ["master"]);
    let plan = cli.discard_plan("master").unwrap();
    assert!(plan.discard.is_empty(), "{:?}", plan.discard);
    assert!(
        plan.restore
            .iter()
            .any(|c| c.item == old && c.field == "status"),
        "{:?}",
        plan.restore
    );
}

/// #330: a store opened while no base was set (a database made with a
/// detached HEAD and no origin/HEAD, then `nomd init` on main while the MCP
/// server lived) does not register the base set since at its next write
/// on it. A row of the base that an older binary left is never judged
/// (merged into itself on every run, by a merge that is refused), and
/// verify takes it out.
#[test]
fn the_base_is_never_a_branch_to_resolve() {
    common::out_of_git_env!();
    let _limit = time_limit(LIMIT);
    use nomd_core::verify::VerifyOptions;

    let tmp = tempfile::tempdir().unwrap();
    let repo = &tmp.path().join("repo");
    new_repo(repo);
    commit(repo, "a");
    let db = tmp.path().join("state.db");
    let actor = Actor {
        branch: Some("main".into()),
        worktree: Some(repo.display().to_string()),
        ..Actor::default()
    };
    let mut server = Store::open(&db, actor.clone()).unwrap();
    assert_eq!(server.base_branch(), None);
    let mut cli = Store::open(&db, actor).unwrap();
    cli.set_base_branch("main").unwrap();
    let item = task(&mut server, Kind::Task, "Written on main, the base now");
    assert_eq!(server.base_branch(), Some("main"));
    assert!(
        server.list_branches().unwrap().is_empty(),
        "main registered"
    );

    // What a binary from before #269 left: the base as an active branch,
    // tracked from the first commit, and the base moving past it.
    let first = nomd_core::git::head_commit(repo).unwrap();
    cli.connection()
        .execute(
            "INSERT INTO branches(name, worktree, start_commit) VALUES ('main', ?1, ?2)",
            [repo.display().to_string(), first],
        )
        .unwrap();
    server.set_status(item, Status::InProgress, None).unwrap();
    commit(repo, "b");
    assert!(server.get_item(item).unwrap().pending_on.is_empty());
    assert!(server.review_branches(repo).unwrap().is_empty(), "judged");
    assert!(server.merge_branch("main").is_err());

    let branches = |s: &mut Store, fix: bool| {
        s.verify(Some(repo), VerifyOptions { full: true, fix })
            .unwrap()
            .into_iter()
            .filter(|f| f.check == "branches")
            .collect::<Vec<_>>()
    };
    let found = branches(&mut server, false);
    assert!(
        matches!(found.as_slice(), [f] if f.message.contains("base branch main was registered")
            && !f.fixed),
        "{found:?}"
    );
    let found = branches(&mut server, true);
    assert!(matches!(found.as_slice(), [f] if f.fixed), "{found:?}");
    assert!(server.list_branches().unwrap().is_empty());
    assert_eq!(branches(&mut server, false), []);
    let state: String = server
        .connection()
        .query_row(
            "SELECT old_value || ' -> ' || new_value FROM events
              WHERE target_type = 'branch' AND target_id = 'main' AND field = 'state'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state, "active -> base");
}
