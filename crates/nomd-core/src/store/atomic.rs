//! One transaction per write (`Store::write`), and several writes in one with
//! the reads that decide them ([`Store::atomically`]); what a rollback that
//! fails leaves, and the interrupt that gives an operation up.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{OptionalExtension, params};

use super::project::base_branch_of;
use super::{Store, Writer};
use crate::{Error, Result};

/// The transaction [`Store::atomically`] holds (the outermost one, when
/// one runs inside another).
pub(super) struct Atomic {
    /// The base branch the database had when it began: what it has again
    /// once SQLite undoes all of it by itself (an interrupt, a full disk, a
    /// trigger's `RAISE(ROLLBACK)`), even under one inside another, whose
    /// savepoint may have begun after the outer one set another base.
    pub(super) began_with: Option<String>,
    /// What the commit hook it sets answers (review of 64b70c2): true, it
    /// refuses the commit, which SQLite then undoes. False only for its
    /// own `COMMIT`, and once it ends: every other commit while it runs is
    /// a write that SQLite would commit apart from the transaction, which
    /// it undid by itself (a write made by `self.conn` directly, in
    /// autocommit, that did not ask [`Store::check_atomic`] first). Set
    /// before the `BEGIN` (review of 94dcce8).
    refusing: Arc<AtomicBool>,
    /// A rollback of it, or of a savepoint of it, failed even when tried
    /// again (review of cdc5fd9: SQLite could not even prepare the
    /// `ROLLBACK`, out of memory): its transaction is still open, with
    /// writes that must not stay. What is left of it is refused, as once
    /// SQLite undid it, and its end undoes it all.
    doomed: bool,
    /// The outermost ended with its transaction still open, its
    /// `ROLLBACK` failed ([`Atomic::doomed`]): no `atomically` runs, but
    /// the transaction holds the write lock until the next write of the
    /// store, or the next `atomically`, undoes it before it begins (each
    /// is refused while it cannot), or until the store is dropped (closing
    /// the connection undoes it).
    stranded: bool,
    /// Savepoints begun in it so far, one per `atomically` inside it: each
    /// is named by its number (review of 94dcce8). With one name for all, a
    /// savepoint left open inside another, its rollback failed, was the one
    /// the other's `ROLLBACK TO` undid, and the other's stayed in the
    /// transaction with what it wrote.
    savepoints: u64,
}

/// Times [`Store::try_undo`] runs a `ROLLBACK` that fails with the
/// transaction still open, in all.
const UNDO_TRIES: usize = 3;

/// Says whether the caller gave up on what the store is doing for it: the
/// MCP server's, when the client cancelled the call (#314).
pub type Interrupt = std::sync::Arc<dyn Fn() -> bool + Send + Sync>;

/// [`Error::Cancelled`] once `interrupt` says the caller gave up.
pub(crate) fn check_interrupt(interrupt: Option<&Interrupt>) -> Result<()> {
    match interrupt {
        Some(gave_up) if gave_up() => Err(Error::Cancelled),
        _ => Ok(()),
    }
}

impl Store {
    /// Runs `f` with all it reads and writes in one transaction (#667):
    /// it takes the write lock first (`BEGIN IMMEDIATE`), each write of
    /// `f` is a savepoint of it, and it commits only if `f` succeeds;
    /// otherwise nothing `f` wrote stays. For a caller that checks what an
    /// item is before changing it (a form made from a page, which is
    /// refused when the item changed since): no other connection writes
    /// between the check and the write. Inside another, it is a savepoint
    /// of that one: `f` failing undoes what `f` wrote, not what the outer
    /// one wrote before, and the outer one decides whether it all stays.
    /// `f` must not wait on anything outside the database (a judge on the
    /// network): every other writer waits for it.
    ///
    /// Undone, it leaves the store as the transaction found it (review of
    /// 63415ea): the base branch the store keeps
    /// ([`Store::base_branch`]) goes back to the one the database has
    /// again, not the one `f` set and the rollback took away; and a panic
    /// in `f` rolls it back too, before it goes on to the caller, so a
    /// caller that catches it does not keep the write lock, nor a store
    /// whose every later write is a savepoint of a transaction that never
    /// ends.
    ///
    /// SQLite may undo the whole transaction by itself (an interrupt, a
    /// full disk, a trigger's `RAISE(ROLLBACK)`), also under one inside
    /// another (review of 52bda82). Then the base the store keeps, and
    /// says it has to the rest of `f` ([`Store::base_branch`]), is the one
    /// the outermost began with (review of 64b70c2), and every later write
    /// of the outer `f`, and the outer one's end, are refused
    /// ([`rusqlite::ffi::SQLITE_ABORT_ROLLBACK`]): otherwise a write after
    /// it, with no transaction around, would be one of its own, committed
    /// apart from the rest, which was undone. The writes of the Store
    /// refuse before they begin; any other, one that `self.conn` makes
    /// directly in autocommit (the record of a tool call) or in a
    /// transaction of its own, is refused when it would commit: while it
    /// runs, the outermost sets a commit hook on the connection that lets
    /// through only its own `COMMIT` (the connection's only commit hook).
    ///
    /// A rollback that fails (review of cdc5fd9: SQLite could not even
    /// prepare the `ROLLBACK`, out of memory) is tried again after freeing
    /// what memory the connection can (its prepared statements, its page
    /// cache). One inside another that still cannot undo its savepoint
    /// undoes the whole transaction, which can no longer commit without
    /// what it wrote: the outer one goes on as when SQLite undoes it all.
    /// If even that, or the outermost's `ROLLBACK`, keeps failing, the
    /// transaction is refused all that is left of it and, once the
    /// outermost ends, stranded, still open: the base the store says it has is
    /// the one the connection reads in it, and the next write of the store
    /// undoes it before it begins, or is refused. A write that goes around
    /// the Store's (the record of a tool call, what the hooks note of a
    /// session, what is recorded as given to the conversation: a context,
    /// a text, review of edfadf8) asks first too (`Store::check_atomic`,
    /// review of 94dcce8), before it reads what decides it (review of 55f359a):
    /// refused while the transaction is doomed and, stranded, it undoes it
    /// before it reads and writes, or is refused; it never writes, and
    /// says it wrote, in what is undone after it, nor writes what it read
    /// there. A long-running process undoes a stranded one before each
    /// operation reads anything ([`Store::settle`]). The commit hook is set
    /// before the `BEGIN`: a transaction stranded before `f`, at its first
    /// read, is under it too. Each savepoint has a name of its own: one
    /// left open inside another, its rollback failed, is undone with the
    /// other, not in its place. And nothing `f` returns is dropped before
    /// the transaction and the store are put back: a value whose `Drop`
    /// panics would skip that.
    pub fn atomically<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.check_interrupt()?;
        // Inside one SQLite undid, a savepoint would begin a transaction;
        // one stranded is undone first.
        self.check_atomic()?;
        // From here on whatever undoes it finds it.
        let savepoint = self.begin_transaction()?;
        let (sp, nested) = (savepoint.as_deref(), savepoint.is_some());
        let base = match self.begin_atomically(nested) {
            Ok(base) => base,
            Err(e) => {
                let kept = self.base_branch.clone();
                self.undo_atomically(sp, kept);
                if !nested {
                    self.leave_atomically();
                }
                return Err(e);
            }
        };
        let out = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self))) {
            Ok(out) => out,
            Err(panic) => {
                self.undo_atomically(sp, base);
                if !nested {
                    self.leave_atomically();
                }
                std::panic::resume_unwind(panic)
            }
        };
        let ended = match &out {
            Ok(_) => self.end_atomically(sp),
            Err(_) => Ok(()),
        };
        if out.is_err() || ended.is_err() {
            // A commit that failed may leave the transaction open.
            self.undo_atomically(sp, base);
        }
        if !nested {
            self.leave_atomically();
        }
        // What `f` returned, refused at the end, is dropped only now.
        ended.and(out)
    }

    /// Begins what [`Store::atomically`] holds. Inside another, a
    /// savepoint of its transaction, with a name no other savepoint of it
    /// has ([`Atomic::savepoints`]), which it returns. Outermost, the
    /// transaction (`None`), its commit hook set before the `BEGIN`
    /// (review of 94dcce8): from then on no commit goes by that the hook
    /// does not let through, also when the transaction is stranded before
    /// it read anything (the base, at its first read, and the `ROLLBACK`
    /// both failing). A hook not set leaves no transaction begun; a
    /// `BEGIN` that fails takes the hook off.
    fn begin_transaction(&mut self) -> Result<Option<String>> {
        if let Some(outermost) = &mut self.atomic {
            outermost.savepoints += 1;
            let name = format!("atomically{}", outermost.savepoints);
            self.conn.execute_batch(&format!("SAVEPOINT {name}"))?;
            return Ok(Some(name));
        }
        let refusing = Arc::new(AtomicBool::new(true));
        let refuses = Arc::clone(&refusing);
        self.conn
            .commit_hook(Some(move || refuses.load(Ordering::SeqCst)))?;
        if let Err(e) = self.conn.execute_batch("BEGIN IMMEDIATE") {
            refusing.store(false, Ordering::SeqCst);
            let _ = self.conn.commit_hook(None::<fn() -> bool>);
            return Err(e.into());
        }
        self.atomic = Some(Atomic {
            began_with: self.base_branch.clone(),
            refusing,
            doomed: false,
            stranded: false,
            savepoints: 0,
        });
        Ok(None)
    }

    /// What [`Store::atomically`] does once its transaction (or its
    /// savepoint, when `nested`) began: reads the base as the database has
    /// it now, which undoing it puts back.
    fn begin_atomically(&mut self, nested: bool) -> Result<Option<String>> {
        let base = base_branch_of(&self.conn)?;
        self.base_branch = base.clone();
        if !nested && let Some(outermost) = &mut self.atomic {
            outermost.began_with = base.clone();
        }
        Ok(base)
    }

    /// Commits what [`Store::atomically`] began (releases its savepoint,
    /// `savepoint`, inside another), unless SQLite undid it already. The
    /// outermost's `COMMIT` is the one commit its commit hook lets
    /// through.
    fn end_atomically(&mut self, savepoint: Option<&str>) -> Result<()> {
        self.check_atomic()?;
        if let Some(name) = savepoint {
            self.conn.execute_batch(&format!("RELEASE {name}"))?;
            return Ok(());
        }
        let refusing = self.atomic.as_ref().map(|a| Arc::clone(&a.refusing));
        let let_through = |refuse: bool| {
            if let Some(r) = &refusing {
                r.store(refuse, Ordering::SeqCst);
            }
        };
        let_through(false);
        let committed = self.conn.execute_batch("COMMIT");
        let_through(true);
        committed?;
        Ok(())
    }

    /// The outermost [`Store::atomically`] ended, its transaction committed
    /// or undone: its commit hook goes. If taking it off fails, the hook
    /// stays but lets every commit through. With its transaction still
    /// open (its `ROLLBACK` failed: review of cdc5fd9), it stays instead,
    /// stranded, its hook refusing every commit.
    fn leave_atomically(&mut self) {
        let Some(outermost) = &mut self.atomic else {
            return;
        };
        if !self.conn.is_autocommit() {
            outermost.doomed = true;
            outermost.stranded = true;
            return;
        }
        outermost.refusing.store(false, Ordering::SeqCst);
        self.atomic = None;
        let _ = self.conn.commit_hook(None::<fn() -> bool>);
    }

    /// Undoes what [`Store::atomically`] began (its transaction, or its
    /// savepoint, `savepoint`, inside another) and puts back the base
    /// branch the database has once it is undone: `base`, the one it found
    /// when it began; or, when the whole transaction is undone (by SQLite
    /// itself, or by one inside another that could not undo only its
    /// savepoint), the one the outermost began with, since under one
    /// inside another `base` may be one the outer set and the rollback took
    /// away (review of 52bda82). Not undone (review of cdc5fd9), the
    /// transaction is doomed and the base is the one the connection reads
    /// in it. Its savepoint undone takes with it any begun after it that
    /// was left open, its rollback failed (review of 94dcce8).
    fn undo_atomically(&mut self, savepoint: Option<&str>, base: Option<String>) {
        let undone = self.conn.is_autocommit()
            || self
                .try_undo(&match savepoint {
                    Some(name) => format!("ROLLBACK TO {name}; RELEASE {name}"),
                    None => "ROLLBACK".to_owned(),
                })
                .is_ok()
            || (savepoint.is_some() && self.try_undo("ROLLBACK").is_ok());
        if self.conn.is_autocommit() {
            // Some errors end the whole transaction themselves.
            self.base_branch = match &self.atomic {
                Some(outermost) => outermost.began_with.clone(),
                None => base,
            };
        } else if undone {
            self.base_branch = base;
        } else {
            if let Some(outermost) = &mut self.atomic {
                outermost.doomed = true;
            }
            // Each write keeps it as the connection reads it; read again
            // when it can be.
            if let Ok(read) = base_branch_of(&self.conn) {
                self.base_branch = read;
            }
        }
    }

    /// Runs `sql`, which undoes the transaction or a savepoint of it; while
    /// it fails with the transaction still open (SQLite could not even
    /// prepare it, out of memory: review of cdc5fd9), again, [`UNDO_TRIES`]
    /// times in all, each after freeing what memory the connection can
    /// (its prepared statements, its page cache). Ok once it ran, or once
    /// SQLite undid the whole transaction by itself; the last error, if it
    /// never did.
    fn try_undo(&self, sql: &str) -> rusqlite::Result<()> {
        let mut tries = 1;
        loop {
            match self.conn.execute_batch(sql) {
                Ok(()) => return Ok(()),
                Err(_) if self.conn.is_autocommit() => return Ok(()),
                Err(e) if tries == UNDO_TRIES => return Err(e),
                Err(_) => {
                    tries += 1;
                    self.conn.flush_prepared_statement_cache();
                    let _ = self.conn.release_memory();
                }
            }
        }
    }

    /// Refuses to go on inside [`Store::atomically`] once SQLite undid its
    /// whole transaction by itself (review of 52bda82): with no transaction
    /// around, a write would be one of its own, committed apart from the
    /// rest, which was undone; and so would one inside it, and the end of
    /// the outermost would say it all stayed. A write that does not ask
    /// here is refused by the commit hook when it would commit. So with
    /// one doomed (review of cdc5fd9), whose transaction is still open with
    /// what must not stay. One stranded, with no `atomically` running, is
    /// undone first ([`Store::undo_stranded`]).
    ///
    /// Every write that goes around the Store's write path, made with the
    /// connection directly (the record of a tool call, what the hooks note
    /// of a session, the reads counted, the parts of an archived file
    /// read, the contexts and texts recorded as given, a compaction taken,
    /// the search index rebuilt),
    /// asks here before it writes (review of 94dcce8): otherwise it
    /// would write in the transaction doomed or stranded, say it wrote, and
    /// be undone with it. And before it reads what decides the write
    /// (review of 55f359a): a read in a transaction stranded sees what the
    /// transaction wrote, which this check then undoes; the write decided
    /// by it went on as if that had stayed (a part of an archived file
    /// counted as read, a file closed without `force`, a session's
    /// baseline left unset).
    pub(crate) fn check_atomic(&mut self) -> Result<()> {
        match &self.atomic {
            None => Ok(()),
            Some(outermost) if outermost.stranded => self.undo_stranded(),
            Some(outermost) if outermost.doomed || self.conn.is_autocommit() => {
                Err(Error::undone_atomically())
            }
            Some(_) => Ok(()),
        }
    }

    /// Undoes the transaction a [`Store::atomically`] left open, its
    /// `ROLLBACK` failed, before the caller reads anything (review of
    /// 55f359a): what a read sees in it is undone by the next write of the
    /// store, and what was read from it (shown, or recorded as read, as
    /// `show` does with its text) would no longer be there. Still not
    /// undone, refused with the error of the `ROLLBACK`. For long-running
    /// processes (the MCP server), before every operation, as
    /// [`Store::check_version`]: one whose write stranded its transaction
    /// leaves it to the next. Out of [`Store::atomically`] and with nothing
    /// stranded, it does nothing.
    pub fn settle(&mut self) -> Result<()> {
        self.check_atomic()
    }

    /// Undoes the transaction a [`Store::atomically`] left open, its
    /// `ROLLBACK` failed ([`Atomic::stranded`]), before the store does
    /// anything more (review of cdc5fd9): undone, or found undone by SQLite
    /// itself, the store goes on as before it, with the base it began with;
    /// still not, refused with the error of the `ROLLBACK`.
    fn undo_stranded(&mut self) -> Result<()> {
        if !self.conn.is_autocommit() {
            self.try_undo("ROLLBACK")?;
        }
        if let Some(outermost) = &self.atomic {
            self.base_branch = outermost.began_with.clone();
        }
        self.leave_atomically();
        Ok(())
    }

    /// Whether a [`Store::atomically`] is under way: what the store writes
    /// around its own writes (a context recorded as given) goes in its
    /// transaction, not in one of its own, which would not begin.
    pub(crate) fn in_atomically(&self) -> bool {
        self.atomic.is_some()
    }

    /// Whether SQLite undid by itself the whole transaction of the
    /// [`Store::atomically`] under way.
    pub(super) fn undone_atomically(&self) -> bool {
        self.atomic.is_some() && self.conn.is_autocommit()
    }

    /// What says the caller gave up on the operation under way (#314):
    /// the MCP server's, when the client cancels the call while a judge
    /// is being waited for. Once it does, no write transaction starts and
    /// nothing more is recorded as given to the conversation (the
    /// injections): [`Error::Cancelled`]. What was written before stands.
    /// `None` takes it off.
    pub fn set_interrupt(&mut self, interrupt: Option<Interrupt>) {
        self.interrupt = interrupt;
    }

    /// [`Error::Cancelled`] once the interrupt ([`Store::set_interrupt`])
    /// says the caller gave up.
    pub fn check_interrupt(&self) -> Result<()> {
        check_interrupt(self.interrupt.as_ref())
    }

    /// The interrupt set with [`Store::set_interrupt`].
    pub(crate) fn interrupt(&self) -> Option<&Interrupt> {
        self.interrupt.as_ref()
    }

    pub(crate) fn write<T>(&mut self, f: impl FnOnce(&Writer<'_>) -> Result<T>) -> Result<T> {
        self.write_with(true, f)
    }

    /// One transaction (a savepoint of the one [`Store::atomically`]
    /// holds, inside it). With `register_branch`, a non-base branch the
    /// actor writes on is recorded in `branches` (its writes are pending).
    /// None once the caller gave up ([`Store::set_interrupt`]).
    ///
    /// Its transaction is an `atomically`'s (review of cdc5fd9): undone
    /// the same way, its own or a savepoint of the one under way, a
    /// `ROLLBACK` that fails included, which a savepoint of rusqlite's
    /// would leave with what the write did before it failed, for the outer
    /// one to commit. And the base it compares the branch with is the one
    /// `atomically` reads under the lock, not kept from the open: another
    /// process (the start of a session, `nomd branch base`) may have
    /// changed it since this store opened, and a long-lived one (the MCP
    /// server) would go on registering the new base as a pending branch
    /// (#269).
    pub(crate) fn write_with<T>(
        &mut self,
        register_branch: bool,
        f: impl FnOnce(&Writer<'_>) -> Result<T>,
    ) -> Result<T> {
        self.atomically(|s| s.write_locked(register_branch, f))
    }

    /// [`Store::write_with`], in its transaction.
    fn write_locked<T>(
        &mut self,
        register_branch: bool,
        f: impl FnOnce(&Writer<'_>) -> Result<T>,
    ) -> Result<T> {
        let Store {
            conn,
            actor,
            base_branch,
            ..
        } = self;
        let tx = &*conn;
        if register_branch
            && let Some(b) = actor.branch.as_deref()
            && Some(b) != base_branch.as_deref()
        {
            let known: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM branches WHERE name = ?1)",
                [b],
                |r| r.get(0),
            )?;
            if !known {
                let dir = actor.worktree.as_deref().map(Path::new);
                // A renamed branch (#182) keeps tracking from where its
                // old name started: its HEAD now may be past the base.
                let inherited = match dir {
                    Some(d) => {
                        let mut found = None;
                        for old in crate::git::renamed_from(d, b) {
                            found = tx
                                .query_row(
                                    "SELECT start_commit FROM branches WHERE name = ?1",
                                    [&old],
                                    |r| r.get::<_, Option<String>>(0),
                                )
                                .optional()?
                                .flatten();
                            if found.is_some() {
                                break;
                            }
                        }
                        found
                    }
                    None => None,
                };
                let start = inherited.or_else(|| dir.and_then(crate::git::head_commit));
                tx.execute(
                    "INSERT INTO branches(name, worktree, start_commit) VALUES (?1, ?2, ?3)",
                    params![b, actor.worktree, start],
                )?;
            }
        }
        let mark: i64 =
            tx.query_row("SELECT coalesce(max(id), 0) FROM events", [], |r| r.get(0))?;
        let w = Writer {
            conn: tx,
            actor: &*actor,
        };
        let out = f(&w)?;
        if register_branch
            && let Some(b) = actor.branch.as_deref()
            && Some(b) != base_branch.as_deref()
        {
            crate::branch::resume_if_resolved(&w, b, mark)?;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    use rusqlite::Connection;

    use crate::model::{ItemPatch, Kind, LinkKind, NewItem};
    use crate::store::Actor;
    use crate::store::sessions::Compaction;

    /// Makes SQLite refuse to prepare, on `s`'s connection, the next
    /// `refusals` rollbacks of the whole transaction (with `whole`) and to
    /// a savepoint of it (with `savepoints`), as it would out of memory
    /// (review of cdc5fd9): not authorized. With `usize::MAX`, until it is
    /// set to 0.
    fn refuse_rollbacks(s: &mut Store, whole: bool, savepoints: bool, refusals: &Arc<AtomicUsize>) {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization, TransactionOperation};
        let refusals = Arc::clone(refusals);
        s.connection_mut()
            .authorizer(Some(move |ctx: AuthContext<'_>| {
                let rollback = match ctx.action {
                    AuthAction::Transaction {
                        operation: TransactionOperation::Rollback,
                    } => whole,
                    AuthAction::Savepoint {
                        operation: TransactionOperation::Rollback,
                        ..
                    } => savepoints,
                    _ => false,
                };
                if rollback && refusals.load(Ordering::SeqCst) > 0 {
                    refusals.fetch_sub(1, Ordering::SeqCst);
                    Authorization::Deny
                } else {
                    Authorization::Allow
                }
            }))
            .unwrap();
    }

    /// A store, on a file, with one task ("Parser", P2) and the base
    /// branch main; and another connection to it, which gives up at once
    /// on a held lock.
    fn store_and_other() -> (tempfile::TempDir, Store, i64, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let mut s = Store::open(&db, Actor::default()).unwrap();
        s.set_base_branch("main").unwrap();
        let id = s.create_item(NewItem::new(Kind::Task, "Parser")).unwrap();
        let other = Connection::open(&db).unwrap();
        other.busy_timeout(std::time::Duration::ZERO).unwrap();
        (dir, s, id, other)
    }

    /// Whether `other` takes the write lock now, writing nothing.
    fn takes_the_write_lock(other: &Connection) -> rusqlite::Result<()> {
        other.execute_batch("BEGIN IMMEDIATE; ROLLBACK")
    }

    fn retitle(title: &str) -> ItemPatch {
        ItemPatch {
            title: Some(title.into()),
            ..ItemPatch::default()
        }
    }

    fn reprioritize(priority: u8) -> ItemPatch {
        ItemPatch {
            priority: Some(priority),
            ..ItemPatch::default()
        }
    }

    /// The base the store says it has, and the one its connection reads.
    fn bases(s: &Store) -> (Option<String>, Option<String>) {
        (
            s.base_branch().map(str::to_owned),
            base_branch_of(s.connection()).unwrap(),
        )
    }

    /// A `ROLLBACK` that SQLite could not prepare (review of cdc5fd9) is
    /// tried again: `atomically` refused leaves no transaction open, nor
    /// the write lock, and the base the store keeps is the one the
    /// database has again.
    #[test]
    fn a_rollback_that_fails_is_tried_again() {
        let (_dir, mut s, id, other) = store_and_other();
        let refusals = Arc::new(AtomicUsize::new(1));
        refuse_rollbacks(&mut s, true, false, &refusals);

        let r = s.atomically(|s| {
            s.set_base_branch("trunk")?;
            s.update_item(id, retitle("Parser, fast"))?;
            s.link(id, LinkKind::Related, id)
        });
        assert!(matches!(r, Err(Error::Invalid(_))), "{r:?}");
        assert_eq!(refusals.load(Ordering::SeqCst), 0, "one was refused");
        assert!(s.connection().is_autocommit());
        assert_eq!(s.get_item(id).unwrap().title, "Parser");
        let main = Some("main".to_owned());
        assert_eq!(bases(&s), (main.clone(), main));
        takes_the_write_lock(&other).unwrap();
    }

    /// A `ROLLBACK` that keeps failing (review of cdc5fd9) leaves the
    /// transaction of `atomically` open, stranded: the base the store says
    /// it has is the one the connection reads in it, the transaction holds
    /// the write lock, and every write is refused, committing nothing,
    /// until one, once SQLite lets the `ROLLBACK` run, undoes it before it
    /// begins.
    #[test]
    fn a_rollback_that_keeps_failing_is_undone_before_the_next_write() {
        let (_dir, mut s, id, other) = store_and_other();
        let refusals = Arc::new(AtomicUsize::new(usize::MAX));
        refuse_rollbacks(&mut s, true, false, &refusals);
        let not_authorized = |e: &Error| {
            matches!(e, Error::Sqlite(e)
                if e.sqlite_error_code()
                    == Some(rusqlite::ErrorCode::AuthorizationForStatementDenied))
        };

        let r = s.atomically(|s| {
            s.set_base_branch("trunk")?;
            s.update_item(id, retitle("Parser, fast"))?;
            s.link(id, LinkKind::Related, id)
        });
        assert!(matches!(r, Err(Error::Invalid(_))), "{r:?}");
        assert!(!s.connection().is_autocommit(), "still open");
        let trunk = Some("trunk".to_owned());
        assert_eq!(bases(&s), (trunk.clone(), trunk));
        let busy = takes_the_write_lock(&other).unwrap_err();
        assert_eq!(
            busy.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy),
            "{busy}"
        );
        let refused = s.update_item(id, reprioritize(1)).unwrap_err();
        assert!(not_authorized(&refused), "{refused}");
        let refused = s.atomically(|_| Ok(())).unwrap_err();
        assert!(not_authorized(&refused), "{refused}");
        assert!(!s.connection().is_autocommit());

        refusals.store(0, Ordering::SeqCst);
        s.update_item(id, reprioritize(1)).unwrap();
        assert!(s.connection().is_autocommit());
        let i = s.get_item(id).unwrap();
        assert_eq!((i.title.as_str(), i.priority), ("Parser", 1));
        let main = Some("main".to_owned());
        assert_eq!(bases(&s), (main.clone(), main));
        takes_the_write_lock(&other).unwrap();
        let committed: u8 = other
            .query_row("SELECT priority FROM items WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(committed, 1);
    }

    /// A write inside `atomically`, or one `atomically` inside another,
    /// that cannot undo its savepoint (review of cdc5fd9: a savepoint of
    /// rusqlite's left what the write did before it failed, for the outer
    /// one to commit) undoes the whole transaction, which can no longer
    /// commit without what it wrote: the outer one, if it takes the error
    /// and goes on, writes nothing more and does not say it all stayed, as
    /// when SQLite undoes it all by itself.
    #[test]
    fn a_savepoint_that_cannot_be_undone_undoes_it_all() {
        let (_dir, mut s, id, other) = store_and_other();
        s.connection()
            .execute_batch(
                "CREATE TEMP TRIGGER refuse BEFORE UPDATE OF title ON items
                 WHEN NEW.title = 'Parser, refused'
                 BEGIN SELECT RAISE(ABORT, 'refused in a test'); END;",
            )
            .unwrap();
        let refusals = Arc::new(AtomicUsize::new(usize::MAX));
        refuse_rollbacks(&mut s, false, true, &refusals);
        let undone = |e: &Error| {
            matches!(e, Error::Sqlite(e)
                if e.sqlite_error().map(|f| f.extended_code)
                    == Some(rusqlite::ffi::SQLITE_ABORT_ROLLBACK))
        };

        for nested in [false, true] {
            let r = s.atomically(|s| {
                s.update_item(id, reprioritize(1))?;
                let refused = if nested {
                    s.atomically(|s| {
                        s.update_item(id, retitle("Parser, fast"))?;
                        s.update_item(id, retitle("Parser, refused"))
                    })
                } else {
                    s.update_item(id, retitle("Parser, refused"))
                };
                assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
                assert!(s.connection().is_autocommit(), "all of it undone");
                assert_eq!(s.base_branch(), Some("main"));
                let after = s.update_item(id, retitle("Parser, after")).unwrap_err();
                assert!(undone(&after), "{after}");
                Ok(())
            });
            let outer = r.unwrap_err();
            assert!(undone(&outer), "{outer}");
            let i = s.get_item(id).unwrap();
            assert_eq!((i.title.as_str(), i.priority), ("Parser", 2), "{nested}");
            takes_the_write_lock(&other).unwrap();
        }
    }

    /// One `atomically` inside another that can undo neither its savepoint
    /// nor the whole transaction (review of cdc5fd9) leaves it open with
    /// what it wrote, doomed: the outer one, if it takes the error and goes
    /// on, sees the base the connection reads, writes nothing more and does
    /// not say it all stayed; ended, the transaction is stranded until a
    /// write, once SQLite lets the `ROLLBACK` run, undoes it all.
    #[test]
    fn a_transaction_that_cannot_be_undone_refuses_the_rest() {
        let (_dir, mut s, id, other) = store_and_other();
        let refusals = Arc::new(AtomicUsize::new(usize::MAX));
        refuse_rollbacks(&mut s, true, true, &refusals);
        let undone = |e: &Error| {
            matches!(e, Error::Sqlite(e)
                if e.sqlite_error().map(|f| f.extended_code)
                    == Some(rusqlite::ffi::SQLITE_ABORT_ROLLBACK))
        };
        let trunk = Some("trunk".to_owned());

        let r = s.atomically(|s| {
            s.update_item(id, reprioritize(1))?;
            let inner = s.atomically(|s| {
                s.set_base_branch("trunk")?;
                s.update_item(id, retitle("Parser, fast"))?;
                s.link(id, LinkKind::Related, id)
            });
            assert!(matches!(inner, Err(Error::Invalid(_))), "{inner:?}");
            assert!(!s.connection().is_autocommit(), "still open");
            assert_eq!(bases(s), (trunk.clone(), trunk.clone()));
            let after = s.update_item(id, retitle("Parser, after")).unwrap_err();
            assert!(undone(&after), "{after}");
            let nested = s.atomically(|_| Ok(())).unwrap_err();
            assert!(undone(&nested), "{nested}");
            Ok(())
        });
        let outer = r.unwrap_err();
        assert!(undone(&outer), "{outer}");
        assert!(!s.connection().is_autocommit(), "stranded");
        assert_eq!(bases(&s), (trunk.clone(), trunk));

        refusals.store(0, Ordering::SeqCst);
        s.update_item(id, reprioritize(3)).unwrap();
        let i = s.get_item(id).unwrap();
        assert_eq!((i.title.as_str(), i.priority), ("Parser", 3));
        let main = Some("main".to_owned());
        assert_eq!(bases(&s), (main.clone(), main));
        takes_the_write_lock(&other).unwrap();
    }

    fn undone(e: &Error) -> bool {
        matches!(e, Error::Sqlite(e)
            if e.sqlite_error().map(|f| f.extended_code)
                == Some(rusqlite::ffi::SQLITE_ABORT_ROLLBACK))
    }

    fn not_authorized(e: &Error) -> bool {
        matches!(e, Error::Sqlite(e)
            if e.sqlite_error_code() == Some(rusqlite::ErrorCode::AuthorizationForStatementDenied))
    }

    /// A write that goes around the Store's, made with the connection
    /// directly (the record of a tool call, what the hooks note of a
    /// session), asks first too (review of 94dcce8): refused while the
    /// transaction of `atomically` is doomed; stranded, refused while its
    /// `ROLLBACK` cannot run and, once it can, it undoes the transaction
    /// before it writes. Before, it wrote in the transaction, said it
    /// wrote, and was undone with it.
    #[test]
    fn a_write_around_the_store_asks_first() {
        let (_dir, mut s, id, other) = store_and_other();
        let session = s.start_session(Some("conversation")).unwrap();
        s.set_session(Some(session));
        let refusals = Arc::new(AtomicUsize::new(usize::MAX));
        refuse_rollbacks(&mut s, true, true, &refusals);
        let calls = |c: &Connection| -> Vec<String> {
            c.prepare("SELECT tool_use_id FROM tool_calls ORDER BY tool_use_id")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };

        let r = s.atomically(|s| {
            let inner = s.atomically(|s| {
                s.update_item(id, retitle("Parser, fast"))?;
                s.link(id, LinkKind::Related, id)
            });
            assert!(matches!(inner, Err(Error::Invalid(_))), "{inner:?}");
            assert!(!s.connection().is_autocommit(), "doomed");
            let call = s.record_call("toolu_1", None, None, None).unwrap_err();
            assert!(undone(&call), "{call}");
            let turn = s.set_turn_open(true).unwrap_err();
            assert!(undone(&turn), "{turn}");
            Ok(())
        });
        let outer = r.unwrap_err();
        assert!(undone(&outer), "{outer}");
        assert!(!s.connection().is_autocommit(), "stranded");

        let call = s.record_call("toolu_2", None, None, None).unwrap_err();
        assert!(not_authorized(&call), "{call}");
        let turn = s.set_turn_open(true).unwrap_err();
        assert!(not_authorized(&turn), "{turn}");
        assert!(calls(s.connection()).is_empty());
        assert!(!s.connection().is_autocommit());

        refusals.store(0, Ordering::SeqCst);
        s.record_call("toolu_3", None, None, None).unwrap();
        s.set_turn_open(true).unwrap();
        assert!(s.connection().is_autocommit());
        takes_the_write_lock(&other).unwrap();
        assert_eq!(calls(&other), ["toolu_3"]);
        let open: bool = other
            .query_row(
                "SELECT turn_open FROM sessions WHERE id = ?1",
                [session],
                |r| r.get(0),
            )
            .unwrap();
        assert!(open);
        assert_eq!(s.get_item(id).unwrap().title, "Parser");
    }

    /// The transaction of `atomically` stranded before `f` runs (review of
    /// 94dcce8: its first read, the base, and its `ROLLBACK` both failed)
    /// is under the commit hook all the same, set before its `BEGIN`: a
    /// commit that goes around the Store is refused, and SQLite undoes the
    /// transaction instead. Before, the hook was set after that read, and
    /// such a commit went by. The next write of the store then goes on as
    /// before.
    #[test]
    fn a_transaction_stranded_before_f_refuses_commits() {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization, TransactionOperation};
        let (_dir, mut s, id, other) = store_and_other();
        let refusing = Arc::new(AtomicBool::new(true));
        let refuses = Arc::clone(&refusing);
        s.connection_mut()
            .authorizer(Some(move |ctx: AuthContext<'_>| {
                let refused = matches!(
                    ctx.action,
                    AuthAction::Read {
                        table_name: "meta",
                        ..
                    } | AuthAction::Transaction {
                        operation: TransactionOperation::Rollback,
                    }
                );
                if refused && refuses.load(Ordering::SeqCst) {
                    Authorization::Deny
                } else {
                    Authorization::Allow
                }
            }))
            .unwrap();

        let r = s.atomically(|_| -> Result<()> { unreachable!("the base was not read") });
        let refused = r.unwrap_err();
        assert!(not_authorized(&refused), "{refused}");
        assert!(!s.connection().is_autocommit(), "stranded");

        let commit = s.connection().execute_batch("COMMIT").unwrap_err();
        assert_eq!(
            commit.sqlite_error().map(|f| f.extended_code),
            Some(rusqlite::ffi::SQLITE_CONSTRAINT_COMMITHOOK),
            "{commit}"
        );
        assert!(s.connection().is_autocommit(), "undone instead");

        refusing.store(false, Ordering::SeqCst);
        s.update_item(id, reprioritize(1)).unwrap();
        let committed: u8 = other
            .query_row("SELECT priority FROM items WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(committed, 1);
        let main = Some("main".to_owned());
        assert_eq!(bases(&s), (main.clone(), main));
        takes_the_write_lock(&other).unwrap();
    }

    /// Three `atomically`, one inside the other (review of 94dcce8): the
    /// innermost undoes neither its savepoint nor the whole transaction,
    /// and leaves its savepoint open; the middle one, once it can, undoes
    /// its own savepoint, and that one with it. Before, all had one name,
    /// and the middle one's `ROLLBACK TO` undid the innermost's instead:
    /// what the middle one wrote (the base trunk) stayed in the
    /// transaction, and the store said the base was main.
    #[test]
    fn a_savepoint_left_open_is_undone_with_the_one_around_it() {
        let (_dir, mut s, id, other) = store_and_other();
        let refusals = Arc::new(AtomicUsize::new(0));
        refuse_rollbacks(&mut s, true, true, &refusals);
        let main = Some("main".to_owned());

        let r = s.atomically(|s| {
            let middle = s.atomically(|s| {
                s.set_base_branch("trunk")?;
                s.update_item(id, retitle("Parser, fast"))?;
                refusals.store(usize::MAX, Ordering::SeqCst);
                let inner = s.atomically(|s| {
                    s.update_item(id, reprioritize(1))?;
                    s.link(id, LinkKind::Related, id)
                });
                assert!(matches!(inner, Err(Error::Invalid(_))), "{inner:?}");
                assert!(!s.connection().is_autocommit(), "left open");
                refusals.store(0, Ordering::SeqCst);
                inner
            });
            assert!(matches!(middle, Err(Error::Invalid(_))), "{middle:?}");
            assert!(!s.connection().is_autocommit());
            assert_eq!(bases(s), (main.clone(), main.clone()));
            let i = s.get_item(id).unwrap();
            assert_eq!((i.title.as_str(), i.priority), ("Parser", 2));
            let after = s.update_item(id, retitle("Parser, after")).unwrap_err();
            assert!(undone(&after), "{after}");
            Ok(())
        });
        let outer = r.unwrap_err();
        assert!(undone(&outer), "{outer}");
        assert!(s.connection().is_autocommit());
        assert_eq!(bases(&s), (main.clone(), main));
        let i = s.get_item(id).unwrap();
        assert_eq!((i.title.as_str(), i.priority), ("Parser", 2));
        takes_the_write_lock(&other).unwrap();
    }

    /// Runs `f` in an `atomically` that fails while SQLite refuses its
    /// `ROLLBACK` ([`refuse_rollbacks`], with `refusals`): what `f` wrote
    /// stays in the transaction, left stranded, which SQLite lets undo from
    /// then on.
    fn strand(s: &mut Store, refusals: &AtomicUsize, f: impl FnOnce(&mut Store) -> Result<()>) {
        refusals.store(usize::MAX, Ordering::SeqCst);
        let r = s.atomically(|s| {
            f(s)?;
            Err::<(), _>(Error::invalid("undone in a test"))
        });
        assert!(matches!(r, Err(Error::Invalid(_))), "{r:?}");
        assert!(!s.connection().is_autocommit(), "stranded");
        refusals.store(0, Ordering::SeqCst);
    }

    /// A write that goes around the Store's asks `check_atomic` before it
    /// reads what decides it, not only before it writes (review of
    /// 55f359a): a transaction left stranded is undone first, and what it
    /// wrote decides nothing. Before, `md_done` read every part as read in
    /// it and closed the file without `force` once the check undid that;
    /// `md_part` kept the part counted in it as read with the one asked
    /// for; and `note_activity` read the baseline set in it and, with that
    /// undone, set none and counted its files as the session's.
    #[test]
    fn a_write_around_the_store_asks_before_it_reads() {
        let (dir, mut s, _id, other) = store_and_other();
        let session = s.start_session(Some("conversation")).unwrap();
        s.set_session(Some(session));
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let git = crate::git::git()
            .args(["init", "-q"])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(git.status.success(), "git init");
        let sentences = |n: usize| -> String {
            (0..n)
                .map(|k| format!("Sentence {k} says something about the parser. "))
                .collect()
        };
        std::fs::write(
            root.join("notes.md"),
            format!(
                "# One\n\n{}\n\n# Two\n\n{}\n",
                sentences(90).trim_end(),
                sentences(90).trim_end()
            ),
        )
        .unwrap();
        let archive_dir = root.join(".git").join("nomd").join("archive");
        let found = crate::mdarchive::scan(&s, &root, &[]).unwrap();
        let md = crate::mdarchive::archive(&mut s, &root, &archive_dir, &found).unwrap()[0].id;
        s.md_classify(md, "decisions", "the notes").unwrap();
        let last = s.md_file(md).unwrap().parts;
        assert!(last >= 2, "{last} part(s)");
        let refusals = Arc::new(AtomicUsize::new(0));
        refuse_rollbacks(&mut s, true, false, &refusals);

        strand(&mut s, &refusals, |s| {
            for part in 1..=last {
                s.md_part(&archive_dir, md, part)?;
            }
            Ok(())
        });
        let refused = s.md_done(md, "the notes, into items", false).unwrap_err();
        assert!(refused.to_string().contains("not read"), "{refused}");
        assert!(s.connection().is_autocommit(), "undone first");
        let f = s.md_file(md).unwrap();
        assert_eq!(f.status, "pending");
        assert!(f.parts_read.is_empty(), "{:?}", f.parts_read);

        strand(&mut s, &refusals, |s| {
            s.md_part(&archive_dir, md, 1).map(drop)
        });
        s.md_part(&archive_dir, md, 2).unwrap();
        assert!(s.connection().is_autocommit(), "undone first");
        assert_eq!(s.md_file(md).unwrap().parts_read, [2]);

        fn seen(files: &[String]) -> crate::draft::Activity<'_> {
            crate::draft::Activity {
                prompt: None,
                files,
                head: None,
                branch: None,
                transcript: None,
            }
        }
        let before = ["a.rs".to_owned()];
        let now = ["a.rs".to_owned(), "b.rs".to_owned()];
        strand(&mut s, &refusals, |s| s.note_activity(&seen(&before)));
        s.note_activity(&seen(&now)).unwrap();
        assert!(s.connection().is_autocommit(), "undone first");
        let (start, own): (Option<String>, Option<String>) = other
            .query_row(
                "SELECT start_files, files FROM sessions WHERE id = ?1",
                [session],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            (start.as_deref(), own.as_deref()),
            (Some("a.rs\nb.rs"), Some(""))
        );
        takes_the_write_lock(&other).unwrap();
    }

    /// [`Store::settle`], before a long-running process reads (review of
    /// 55f359a): a transaction an earlier write left stranded is undone,
    /// and the read sees what the database has, not what the transaction
    /// wrote; refused while its `ROLLBACK` still cannot run. With nothing
    /// stranded it does nothing.
    #[test]
    fn settling_undoes_a_stranded_transaction_before_a_read() {
        let (_dir, mut s, id, other) = store_and_other();
        s.settle().unwrap();
        let refusals = Arc::new(AtomicUsize::new(0));
        refuse_rollbacks(&mut s, true, false, &refusals);

        strand(&mut s, &refusals, |s| {
            s.update_item(id, retitle("Parser, fast")).map(drop)
        });
        assert_eq!(s.get_item(id).unwrap().title, "Parser, fast", "in it");
        refusals.store(usize::MAX, Ordering::SeqCst);
        let refused = s.settle().unwrap_err();
        assert!(not_authorized(&refused), "{refused}");
        assert!(!s.connection().is_autocommit());

        refusals.store(0, Ordering::SeqCst);
        s.settle().unwrap();
        assert!(s.connection().is_autocommit());
        assert_eq!(s.get_item(id).unwrap().title, "Parser");
        let main = Some("main".to_owned());
        assert_eq!(bases(&s), (main.clone(), main));
        takes_the_write_lock(&other).unwrap();
    }

    /// What is recorded as given to the conversation asks `check_atomic`
    /// before it reads too (review of edfadf8): after a transaction left
    /// stranded, a text, a hint, a context and a compaction go by what the
    /// database has, and stay. Before, `record_text` read the epoch a
    /// `reset_context` in the transaction moved, wrote in it and said it
    /// recorded the text, which the next write undid; `hint_once` found
    /// the hint recorded in it and gave none; the start context and the
    /// compaction read in it and were refused at their own `BEGIN`, as was
    /// the search index rebuilt.
    #[test]
    fn what_is_given_asks_before_it_reads() {
        use crate::context::{DEFAULT_COUNTER, Piece};
        let (_dir, mut s, _id, other) = store_and_other();
        let session = s.start_session(Some("conversation")).unwrap();
        s.set_session(Some(session));
        let epoch = s.context_epoch().unwrap();
        let refusals = Arc::new(AtomicUsize::new(0));
        refuse_rollbacks(&mut s, true, false, &refusals);
        let given = |piece: Piece| -> Vec<i64> {
            other
                .prepare("SELECT epoch FROM injections WHERE piece = ?1 ORDER BY id")
                .unwrap()
                .query_map([piece], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };

        strand(&mut s, &refusals, Store::reset_context);
        assert_eq!(s.context_epoch().unwrap(), epoch + 1, "in it");
        s.record_text(
            "stop",
            Piece::Stop,
            Some("Stop"),
            "Hand off.",
            &DEFAULT_COUNTER,
        )
        .unwrap();
        assert!(s.connection().is_autocommit(), "undone first");
        assert_eq!(given(Piece::Stop), [epoch]);

        let hint = |s: &mut Store| {
            s.hint_once(Piece::HintStart, "MCP show", "Start it.", &DEFAULT_COUNTER)
                .unwrap()
        };
        strand(&mut s, &refusals, |s| {
            assert!(hint(s).is_some());
            Ok(())
        });
        assert_eq!(hint(&mut s).as_deref(), Some("Start it."));
        assert!(s.connection().is_autocommit(), "undone first");
        assert_eq!(given(Piece::HintStart), [epoch]);
        assert_eq!(hint(&mut s), None, "given once");

        strand(&mut s, &refusals, Store::reset_context);
        let start = s.context_start(4000, &DEFAULT_COUNTER).unwrap();
        assert!(!start.text.is_empty());
        assert!(s.connection().is_autocommit(), "undone first");
        assert_eq!(given(Piece::Guide), [epoch]);

        strand(&mut s, &refusals, Store::reset_context);
        let taken = s.take_compaction("conversation", "compaction-1").unwrap();
        assert!(matches!(taken, Compaction::Opened), "{taken:?}");
        let committed: i64 = other
            .query_row(
                "SELECT context_epoch FROM sessions WHERE id = ?1",
                [session],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(committed, epoch + 1);

        strand(&mut s, &refusals, Store::reset_context);
        s.reindex().unwrap();
        assert!(s.connection().is_autocommit(), "undone first");
        takes_the_write_lock(&other).unwrap();
    }
}
