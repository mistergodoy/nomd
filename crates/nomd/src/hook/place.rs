//! Where a hook works: the database of its session and the folder git is read
//! in.
//!
//! Each event comes with the session's current folder (`cwd`), which follows
//! its `cd` and EnterWorktree: the database and git are found from it. In
//! another worktree of the repository that is the same database, and HEAD is
//! that worktree's: the handoff names the HEAD of the worktree the hooks last
//! read it in, wherever it is recorded from (`draft.rs`, #261). In a
//! repository nested in the project (a submodule, a clone in vendor/), the
//! session keeps the database that knows it, found above, and git is read in
//! that database's worktree ([`locate`]); the nomd its agent runs finds them
//! the same way (#455). A database on the way that cannot be read, or stays
//! busy past its timeout, may be the session's: the hook (the message's
//! blocks) and the command fail, naming it, instead of working in another one
//! or saying there is none. So does a folder on the way that cannot be read,
//! where nothing can tell whether the session's database is there, when it
//! comes before the database that knows the session in the order the places
//! take precedence (`location::places`), the same with git and without it. A
//! hook waits for the locks on its database [`DB_WAIT`] in all (#476), or what
//! the harness leaves it ([`Harness::db_wait`]: Codex kills its SessionEnd at
//! 3 s, so there no wait goes past that deadline, to the hook's end): finding
//! it and opening it, another connection's migration included, by the clock
//! from its start; then its statements, its writes, what that left, all
//! together. The message's hook still has the relevance judge to wait for
//! within Claude Code's limit.
//!
//! [`Harness::db_wait`]: crate::harness::Harness::db_wait

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use nomd_core::{Actor, Store, db, git, location};

use super::compactions::take_compactions;
use super::outcome::NoDatabase;

/// How long a hook waits for the locks other connections hold on its
/// database, in all (#476). By the clock from its start: asking the
/// databases on the way up for its session ([`locate`]), a development
/// build's look at the version of its own (`guard_migration`) and opening
/// it, another connection's migration included, which a command or the
/// MCP server waits for as long as its version moves (`db::open_until`),
/// with the backup before it and the read of the base branch. Then what
/// that left, for the waits of all its statements together, its writes
/// (`Store::open_until`): what it does between them, git or the relevance
/// judge, takes nothing from it. Before, each of those statements waited
/// up to 5 s. Past it the hook fails with "database is locked", saying
/// why, instead of being killed at [`TIMEOUT`](super::TIMEOUT) with nothing said; the
/// message's relevance judge has what the rest leaves (`relevance.rs`).
pub const DB_WAIT: Duration = Duration::from_secs(5);

/// Where a hook works (#261), and a command the agent runs (#455): what
/// [`locate`] found.
pub(crate) struct Place {
    /// The database.
    pub(crate) db: PathBuf,
    /// The folder git is read in: HEAD, the changed files, the branch.
    pub(crate) dir: PathBuf,
    /// Given with --db/NOMD_DB.
    pub(crate) explicit: bool,
}

impl Place {
    /// The root of the project worked in ([`location::root`]); it runs git.
    pub(crate) fn root(&self) -> PathBuf {
        location::root(&self.dir, (!self.explicit).then_some(self.db.as_path()))
    }
}

/// Where a hook run in `cwd` works, of the session `sessions` names: the
/// database found from `cwd` (which follows the session's `cd`) if it knows
/// the session. A session that went into a repository nested in its project (a
/// submodule, a clone in vendor/) finds there the nested one's database, or
/// none (#261): it works in the nearest database above that knows it, and
/// reads git in the worktree that database was found from, whose HEAD is the
/// one its handoff names, not the nested repository's. A session no database
/// knows yet (its start) or that started inside the nested repository keeps
/// the nearest database, or has none (#196). The command its agent runs (#61)
/// finds it the same way (#455), by any of the sessions its environment names
/// (#655); one with no session (`sessions` empty: a person at a terminal, or a
/// session that has just started, which no database knows) the nearest. `git`:
/// the database is found with git ([`location::find`]); otherwise from the
/// `.git` entries, with git only when nothing else finds one (the hooks before
/// every tool call, #202), or when git's environment sets the repository where
/// the entries do not say (`GIT_DIR`, `GIT_WORK_TREE`, `GIT_COMMON_DIR`:
/// [`location::git_set_by_env`]), so that the command and every hook take the
/// same one (#455).
///
/// The places are taken in one list, nearest first, in the order
/// [`location::find`] takes them ([`location::places`]): the same with
/// git and without it, and the same for the session's database and for
/// the nearest, so that no place is asked before one that takes
/// precedence over it (#455). Each database is asked only when the answer
/// can change the choice, and once: none when it is the only one on the
/// way up (the nearest is the session's either way: the common case, a
/// session in its own project); a database shared by worktrees, found
/// from a worktree and from the main one above it, once. A database that
/// cannot be read, or stays busy past its timeout, may be the one that
/// has the session: it fails the search, naming it, instead of letting
/// the session work in another (the nested repository's, which would get
/// its writes and its compactions) or be told there is no database
/// (#455). So does a place on the way that cannot be read, where the
/// search cannot tell whether there is a database (`location`'s errors),
/// when it comes before the database chosen: the session's, or with no
/// session the nearest; one after it does not matter. The first such
/// failure ends it, so the search waits at most one timeout; a hook's
/// (`until`, [`DB_WAIT`]) waits for nothing past its deadline (#476).
pub(crate) fn locate(
    cwd: &Path,
    db: Option<PathBuf>,
    sessions: &[&str],
    git: bool,
    until: Option<Instant>,
) -> Result<Place> {
    let here = |db: PathBuf, explicit: bool| Place {
        db,
        dir: cwd.to_owned(),
        explicit,
    };
    if let Some(p) = db {
        // A folder on the way that cannot be read is its own error, not
        // "does not exist".
        if !location::is_file(&p)? {
            bail!("{} does not exist; run `nomd init`", p.display());
        }
        return Ok(here(p, true));
    }
    let info = if git {
        git::info(cwd)
    } else {
        location::git_set_by_env(cwd)
    };
    // Past the folder's own places only for a session.
    let reach = if sessions.is_empty() {
        location::Reach::Own
    } else {
        location::Reach::All
    };
    let location::Places { list, own } = location::places(cwd, info.as_ref(), reach);
    // Each database once, where it first comes; a place that cannot be
    // read, in its place. The first of the folder's own is the nearest,
    // whose git is read in `cwd`.
    let mut places: Vec<(bool, std::io::Result<location::Found>)> = Vec::new();
    for (i, found) in list.into_iter().enumerate() {
        if let Ok(f) = &found
            && places
                .iter()
                .any(|(_, p)| matches!(p, Ok(g) if same_file(&g.db, &f.db)))
        {
            continue;
        }
        places.push((i == 0 && own > 0, found));
    }
    let knows = |p: &Path, session: &str| {
        match until {
            Some(until) => db::knows_session_until(p, session, until),
            None => db::knows_session(p, session),
        }
        .with_context(|| format!("reading {} to find the session's database", p.display()))
    };
    let alone = places.len() == 1;
    let mut nearest = None;
    for (first, found) in places {
        let found = found?;
        if sessions.is_empty() {
            nearest = first.then_some(found.db);
            break;
        }
        let mut known = alone && first;
        for session in sessions {
            known = known || knows(&found.db, session)?;
        }
        if known {
            return Ok(if first {
                here(found.db, false)
            } else {
                Place {
                    db: found.db,
                    dir: found.dir,
                    explicit: false,
                }
            });
        }
        if first {
            nearest = Some(found.db);
        }
    }
    let nearest = match nearest {
        None if !git => location::find(cwd)?,
        nearest => nearest,
    };
    match nearest {
        Some(p) => Ok(here(p, false)),
        None => Err(NoDatabase(cwd.to_owned()).into()),
    }
}

/// Whether `a` and `b` are the same database file: the same path, or
/// one file once links, case and short names are resolved (git spells
/// the path its way, the `.git` entries theirs).
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (std::fs::canonicalize(a), std::fs::canonicalize(b)),
            (Ok(x), Ok(y)) if x == y
        )
}

/// The database at `db` by its own path, as the system resolves it
/// (`std::fs::canonicalize`): absolute (a relative path is the process's
/// folder's), with links followed, and on Windows the final path of the
/// file, by its handle. Two paths to one database, a link to it among
/// them (`--db alias.db`, which SQLite opens as the file it points to),
/// are one path here (#644). What nomd keeps beside a database goes by
/// it, the same in the hooks, the MCP server and the CLI: the MCP servers
/// that work in its sessions (`owners`), the compactions waiting
/// ([`marks_dir`](super::compactions::marks_dir), #449) and the note of the databases a session works in
/// (`session_dbs`). As given, made absolute, when it cannot be resolved (no
/// file there).
pub(crate) fn real_path(db: &Path) -> PathBuf {
    std::fs::canonicalize(db)
        .or_else(|_| std::path::absolute(db))
        .unwrap_or_else(|_| db.to_owned())
}

/// Where nomd keeps something of the database at `db` beside it: in `folder`,
/// next to `files/` and `backups/`, a folder named as the database's file, so
/// that two databases in one folder never take each other's (the name is one
/// the folder already holds). By its own path ([`real_path`]).
pub(crate) fn beside(db: &Path, folder: &str) -> Option<PathBuf> {
    let db = real_path(db);
    Some(db.parent()?.join(folder).join(db.file_name()?))
}

/// Every database a hook of a session run in `cwd` may work in, found without
/// opening any and without git (#449), unless git's environment sets the
/// repository where the `.git` entries do not say
/// ([`location::git_set_by_env`]): the one given with --db/NOMD_DB; otherwise
/// every one on the way up, the nearest first ([`location::places`]), which
/// [`locate`] picks from by asking each whether it knows the session. The hook
/// after a compaction (SessionStart, or PostCompact in Kimi Code) marks it in
/// all of them before [`locate`] opens any: a database busy past its timeout,
/// or one that cannot be read, fails the hook there (#455), and the hook could
/// be stopped while it waits. A database that does not know the session has
/// nothing to reopen, and its mark goes with the next start on it
/// ([`take_compactions`]); one that does, the session's or another that gave
/// the conversation something too, opens its window. A folder on the way that
/// cannot be read leaves out only what it hides: [`locate`] fails on it if it
/// matters. Found from `cwd`, they leave out a database the session worked in
/// elsewhere (one below, in a nested repository it left, or beside): the hook
/// adds the ones it noted (`session_dbs`).
pub(super) fn candidates(cwd: &Path, db: Option<&Path>) -> Vec<PathBuf> {
    if let Some(p) = db {
        return if p.is_file() {
            vec![p.to_owned()]
        } else {
            Vec::new()
        };
    }
    let mut all: Vec<PathBuf> = Vec::new();
    let git = location::git_set_by_env(cwd);
    let found = location::places(cwd, git.as_ref(), location::Reach::All)
        .list
        .into_iter()
        .filter_map(|f| f.ok().map(|f| f.db));
    for p in found {
        if !all.contains(&p) {
            all.push(p);
        }
    }
    all
}

/// A hook's database, open at its [`Place`].
pub(super) struct Opened {
    pub(super) store: Store,
    /// The database's path.
    pub(super) db: PathBuf,
    /// The folder git is read in.
    pub(super) dir: PathBuf,
}

/// The database of a hook of session `session` at `place` ([`locate`]), its
/// compactions taken ([`take_compactions`]). `git`: the actor has the
/// branch and the worktree of the place. No wait for another connection's
/// lock while it opens goes past `until` ([`DB_WAIT`]), and its statements'
/// waits add up to what is left then (`Store::open_until`); with `whole`,
/// none of them goes past `until` either, to the hook's end
/// (`Store::open_within`: Codex's SessionEnd,
/// [`Harness::db_wait`](crate::harness::Harness::db_wait)).
pub(super) fn open(
    place: Place,
    session: &str,
    git: bool,
    until: Instant,
    whole: bool,
) -> Result<Opened> {
    let Place { db, dir, explicit } = place;
    crate::guard_migration(&db, explicit, Some(until))?;
    let actor = if git {
        crate::actor_in(&dir)?
    } else {
        Actor::default()
    };
    let store = if whole {
        Store::open_within(&db, actor, until)
    } else {
        Store::open_until(&db, actor, until)
    };
    let mut store = store.with_context(|| format!("opening {}", db.display()))?;
    take_compactions(&db, &mut store, Some(session))?;
    Ok(Opened { store, db, dir })
}

/// The database for a hook of session `session` that runs before every
/// tool call it matches (#202, #254): found from the `.git` entries,
/// without starting git unless they lead to none or git's environment
/// sets the repository where they do not say ([`locate`]); the actor has no
/// branch, so it writes no events. Its compactions taken ([`open`]), the
/// rest of a turn compacted in the middle goes by the new window. Its
/// failure does not block the call (exit 1); the MCP server and the nomd
/// the agent runs take them themselves. No wait for another connection's
/// lock, finding the database or opening it, goes past `until`
/// ([`DB_WAIT`]).
pub(super) fn open_without_git(
    cwd: &Path,
    db: Option<PathBuf>,
    session: &str,
    until: Instant,
) -> Result<Opened> {
    let place = locate(cwd, db, &[session], false, Some(until))?;
    open(place, session, false, until, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Harness;
    use crate::hook::compactions::{COMPACTIONS_DIR, marks_dir};
    use crate::hook::input::Input;
    use crate::hook::tool_calls::record_call;

    /// #644 (review of 053de1e): a link to the database, given for it
    /// (`--db alias.db`), is the database to what nomd keeps beside it: the
    /// MCP servers that work in its sessions keep one list, and the
    /// compactions wait in one folder, its own, beside the database. On
    /// Windows, skipped where this user may not make a link (no Developer
    /// Mode, not an administrator: ERROR_PRIVILEGE_NOT_HELD, 1314).
    #[test]
    fn a_link_to_the_database_is_the_database() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("state.db");
        std::fs::write(&db, "").unwrap();
        let alias = tmp.path().join("alias.db");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&db, &alias);
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&db, &alias);
        match linked {
            Err(e) if cfg!(windows) && e.raw_os_error() == Some(1314) => {
                eprintln!("a_link_to_the_database_is_the_database skipped: no link here ({e})");
                return;
            }
            linked => linked.unwrap(),
        }
        let real = std::fs::canonicalize(tmp.path()).unwrap();
        assert_eq!(real_path(&alias), real.join("state.db"));
        let owners = |p: &Path| crate::owners::Owners::of(p).unwrap().dir().to_owned();
        assert_eq!(owners(&alias), owners(&db));
        assert_eq!(owners(&alias), real.join("owners").join("state.db"));
        assert_eq!(marks_dir(&alias), marks_dir(&db));
        assert_eq!(
            marks_dir(&alias),
            Some(real.join(COMPACTIONS_DIR).join("state.db"))
        );
    }

    /// The most a wait with a deadline (0.3 s in these tests) may take:
    /// just under the least one without it does, SQLite's busy timeout
    /// (5 s). A loaded machine went past a limit of 2 s (#755).
    const UNDER_A_BUSY_TIMEOUT: Duration = Duration::from_millis(4900);

    /// #476: a hook waits for the locks on its database no longer than
    /// its deadline ([`DB_WAIT`] from its start, in a hook), opening it and
    /// finding it: here another connection holds it the whole time, and
    /// each wait lasted a whole busy timeout (5 s) without the deadline.
    #[test]
    fn a_hook_waits_for_its_database_no_longer_than_its_deadline() {
        let tmp = tempfile::tempdir().unwrap();
        let soon = || Instant::now() + Duration::from_millis(300);
        let quick = |what: &str, started: Instant, err: anyhow::Error| {
            let took = started.elapsed();
            assert!(
                format!("{err:#}").contains("database is locked"),
                "{what}: {err:#}"
            );
            assert!(took < UNDER_A_BUSY_TIMEOUT, "{what}: {took:?}");
        };

        // An old database, whose write lock another connection holds, as
        // one migrating it would.
        let old = tmp.path().join("old.db");
        let held = rusqlite::Connection::open(&old).unwrap();
        held.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))
            .unwrap();
        for sql in &db::MIGRATIONS[..10] {
            held.execute_batch(sql).unwrap();
        }
        held.pragma_update(None, "user_version", 10).unwrap();
        held.execute_batch("BEGIN IMMEDIATE").unwrap();
        let place = Place {
            db: old.clone(),
            dir: tmp.path().to_owned(),
            explicit: true,
        };
        let started = Instant::now();
        let Err(err) = open(place, "s", true, soon(), false) else {
            panic!("opened");
        };
        quick("the hooks' open", started, err);
        let started = Instant::now();
        let Err(err) = open_without_git(tmp.path(), Some(old), "s", soon()) else {
            panic!("opened");
        };
        quick("the open before a tool call", started, err);
        held.execute_batch("ROLLBACK").unwrap();

        // The nearest of two databases on the way up, held whole: asked
        // whether it knows the session.
        let inner = tmp.path().join("sub");
        let mut found = Vec::new();
        for dir in [tmp.path(), inner.as_path()] {
            let db = dir.join(".nomd").join("state.db");
            std::fs::create_dir_all(db.parent().unwrap()).unwrap();
            drop(Store::open(&db, Actor::default()).unwrap());
            found.push(db);
        }
        let whole = rusqlite::Connection::open(&found[1]).unwrap();
        whole
            .execute_batch(
                "PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; \
                 UPDATE sessions SET ended_at = ended_at;",
            )
            .unwrap();
        let started = Instant::now();
        let Err(err) = locate(&inner, None, &["s"], false, Some(soon())) else {
            panic!("found");
        };
        quick("the search for the session's database", started, err);
    }

    /// #476: before a hook opens a database it found by itself, the guard
    /// of a development build (`guard_migration`, #165), which this test
    /// binary is, looks at its version no longer than the hook's deadline
    /// either: here another connection holds an old database whole, and
    /// the look lasted a whole busy timeout (5 s). A database given with
    /// --db, as the other tests give it, skips the guard. Let go, the
    /// guard reads the version and refuses to migrate it.
    #[test]
    fn a_hooks_migration_guard_waits_no_longer_than_its_deadline() {
        if std::env::var_os(crate::ALLOW_MIGRATE_ENV).is_some_and(|v| v == "1") {
            eprintln!(
                "a_hooks_migration_guard_waits_no_longer_than_its_deadline skipped: no guard"
            );
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(".nomd").join("state.db");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let whole = rusqlite::Connection::open(&path).unwrap();
        whole
            .pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))
            .unwrap();
        for sql in &db::MIGRATIONS[..10] {
            whole.execute_batch(sql).unwrap();
        }
        whole.pragma_update(None, "user_version", 10).unwrap();
        whole
            .execute_batch(
                "PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; \
                 UPDATE meta SET value = value;",
            )
            .unwrap();
        let found = || Place {
            db: path.clone(),
            dir: tmp.path().to_owned(),
            explicit: false,
        };
        let soon = || Instant::now() + Duration::from_millis(300);
        let quick = |what: &str, started: Instant, err: anyhow::Error| {
            let took = started.elapsed();
            let said = format!("{err:#}");
            assert!(
                said.contains("reading the schema version") && said.contains("database is locked"),
                "{what}: {said}"
            );
            assert!(took < UNDER_A_BUSY_TIMEOUT, "{what}: {took:?}");
        };
        let started = Instant::now();
        let Err(err) = open(found(), "s", true, soon(), false) else {
            panic!("opened");
        };
        quick("the hooks' open", started, err);
        let started = Instant::now();
        let Err(err) = open_without_git(tmp.path(), None, "s", soon()) else {
            panic!("opened");
        };
        quick("the open before a tool call", started, err);
        drop(whole);
        let Err(err) = open(found(), "s", true, Instant::now() + DB_WAIT, false) else {
            panic!("opened");
        };
        assert!(format!("{err:#}").contains("development build"), "{err:#}");
    }

    /// #476: a hook's writes wait for another connection's lock what its
    /// deadline left once its database was open, all together: each one
    /// waited a whole busy timeout (5 s) before, past [`DB_WAIT`], and a
    /// hook with several writes went on towards Claude Code's limit. Here
    /// another connection holds the write lock of a current database the
    /// whole time: the hook opens it (in WAL a read waits for no writer),
    /// and the session's creation, the first write of the start and of the
    /// message's hook, gives up by the deadline; the next write, at once.
    /// So does the record of a tool call, the hook before it runs. How the
    /// time between the writes is not taken from it is in nomd-core
    /// (`a_store_opened_with_a_deadline_waits_what_it_left_in_all`).
    #[test]
    fn a_hooks_writes_wait_for_a_lock_no_longer_than_its_deadline() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.db");
        let mut store = Store::open(&path, Actor::default()).unwrap();
        let opener = Harness::ClaudeCode.hook_opener();
        store.open_session(Some("s"), opener).unwrap();
        drop(store);
        let holder = rusqlite::Connection::open(&path).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let soon = || Instant::now() + Duration::from_millis(300);
        let quick = |what: &str, started: Instant, err: anyhow::Error| {
            let took = started.elapsed();
            assert!(
                format!("{err:#}").contains("database is locked"),
                "{what}: {err:#}"
            );
            assert!(took < UNDER_A_BUSY_TIMEOUT, "{what}: {took:?}");
        };

        let place = Place {
            db: path.clone(),
            dir: tmp.path().to_owned(),
            explicit: true,
        };
        let started = Instant::now();
        let mut store = open(place, "new", true, soon(), false).unwrap().store;
        let err = store.open_session(Some("new"), opener).unwrap_err();
        quick("the session's creation", started, err.into());
        assert!(store.attach_session("s").unwrap().is_some());
        let started = Instant::now();
        let err = store.set_turn_open(true).unwrap_err();
        quick("the next write", started, err.into());

        let started = Instant::now();
        let Err(err) = record_call(
            tmp.path(),
            Some(path.clone()),
            "s",
            Some("toolu_476"),
            &Input::default(),
            soon(),
        ) else {
            panic!("recorded");
        };
        quick("the record of a tool call", started, err);
        holder.execute_batch("ROLLBACK").unwrap();
    }
}
