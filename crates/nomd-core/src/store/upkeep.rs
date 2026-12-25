//! What nomd writes by itself, signed by no session (#338): a claim it
//! releases or a twin link it removes, on the branch whose pending work it is.

use rusqlite::{OptionalExtension, params};

use super::links::link_id;
use super::project::base_branch_of;
use super::{Actor, NOW, Store, Writer};
use crate::model::LinkKind;
use crate::{Result, secrets};

impl Store {
    /// Runs `f` with what it writes signed by no session nor subagent:
    /// nomd's upkeep, such as the repairs of `verify --fix` that the start
    /// of every session runs, is not the work of the conversation that runs
    /// it (#285). What a session's events say it wrote is what its draft
    /// and the Stop hook count.
    pub(crate) fn upkeep<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let session = self.actor.session_id.take();
        let agent = self.actor.agent.take();
        let out = f(self);
        self.actor.session_id = session;
        self.actor.agent = agent;
        out
    }

    /// Releases `holder`'s claim on item `id` for nomd, as the end of its
    /// session would have ([`Writer::release_claim`], #338): `verify --fix`
    /// on a claim whose session ended. Not registered as a write of the
    /// branch it runs on, which it does not write.
    pub(crate) fn release_for_upkeep(&mut self, id: i64, holder: &str) -> Result<()> {
        self.write_with(false, |w| w.release_claim(id, holder).map(|_| ()))
    }

    /// Removes `src related dst` for nomd, while `dst related src` is there
    /// to say the same: `verify --fix` on a pair made both ways round
    /// (#331). Nothing to do if either is already gone.
    ///
    /// Not a write of the branch it runs on (#780), as
    /// [`Store::release_for_upkeep`]. It is recorded on the branch whose
    /// pending work the link that stays is, so that a discard of it, which
    /// takes that one off, puts this one back; otherwise on the branch
    /// whose pending work this one is, whose discard sees it come and go;
    /// otherwise on the base.
    pub(crate) fn unlink_twin_for_upkeep(&mut self, src: i64, dst: i64) -> Result<()> {
        self.write_with(false, |w| w.unlink_twin(src, dst))
    }
}

impl Writer<'_> {
    /// Releases the claim `held_by` has on `item` for nomd: at the end of
    /// a session or subagent ([`Writer::release_claims`]), or when verify
    /// finds its session over. False if `held_by` no longer holds it.
    ///
    /// Signed by no session nor subagent (#285), and not on the branch the
    /// command runs on (#338): nomd's upkeep is no branch's work. Recorded
    /// there, it made a branch already merged or discarded active again (a
    /// session that ends on it after the merge), and on an active branch it
    /// was pending work, whose discard put back the claim of a session that
    /// is over. It goes where the claim stands ([`Writer::claim_branch`]).
    pub(crate) fn release_claim(&self, item: i64, held_by: &str) -> Result<bool> {
        let n = self.conn.execute(
            &format!(
                "UPDATE items SET claimed_by = NULL, claimed_at = NULL, updated_at = {NOW}
                  WHERE id = ?1 AND claimed_by = ?2"
            ),
            params![item, held_by],
        )?;
        if n == 0 {
            return Ok(false);
        }
        let upkeep = Actor {
            session_id: None,
            agent: None,
            branch: self.claim_branch(item, held_by)?,
            ..self.actor.clone()
        };
        Writer {
            conn: self.conn,
            actor: &upkeep,
        }
        .event(
            "item",
            &item.to_string(),
            "update",
            Some("claimed_by"),
            Some(held_by),
            None,
        )?;
        Ok(true)
    }

    /// The branch nomd's release of `held_by`'s claim on `item` is
    /// recorded on (#338): the branch whose pending work the claim is (the
    /// last event on the claim set it there, the branch is active and the
    /// event came after its last resolution), so that a discard of it sees
    /// the claim come and go, neither putting it back nor taking the
    /// release for a change made elsewhere. Otherwise the claim is
    /// definitive, and so is its release: the base (no branch while the
    /// base is unknown).
    fn claim_branch(&self, item: i64, held_by: &str) -> Result<Option<String>> {
        let set: Option<i64> = self
            .conn
            .query_row(
                "SELECT e.id FROM events e
                  WHERE e.id = (SELECT max(x.id) FROM events x
                                 WHERE x.target_type = 'item' AND x.target_id = ?1
                                   AND x.field = 'claimed_by' AND x.reverted_at IS NULL)
                    AND e.new_value = ?2",
                params![item.to_string(), secrets::mask(held_by)],
                |r| r.get(0),
            )
            .optional()?;
        match self.pending_branch(set)? {
            Some(branch) => Ok(Some(branch)),
            None => Ok(base_branch_of(self.conn)?),
        }
    }

    /// The branch whose pending work `event` is: active, not the base, and
    /// last resolved before it.
    fn pending_branch(&self, event: Option<i64>) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT b.name FROM events e JOIN branches b ON b.name = e.branch
                      WHERE e.id = ?1 AND b.state = 'active' AND e.id > {}
                        AND b.name IS NOT (SELECT value FROM meta WHERE key = 'base_branch')",
                    crate::branch::resolved_mark("b.name")
                ),
                [event],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The branch whose pending work the link `src related dst` is, by the
    /// last event on it.
    fn related_branch(&self, src: i64, dst: i64) -> Result<Option<String>> {
        let made: Option<i64> = self.conn.query_row(
            "SELECT max(id) FROM events
              WHERE target_type = 'link' AND target_id = ?1 AND reverted_at IS NULL",
            [link_id(src, LinkKind::Related, dst)],
            |r| r.get(0),
        )?;
        self.pending_branch(made)
    }

    /// See [`Store::unlink_twin_for_upkeep`].
    fn unlink_twin(&self, src: i64, dst: i64) -> Result<()> {
        let n = self.conn.execute(
            "DELETE FROM links WHERE src_id = ?1 AND dst_id = ?2 AND kind = ?3
                AND EXISTS (SELECT 1 FROM links m
                             WHERE m.src_id = ?2 AND m.dst_id = ?1 AND m.kind = ?3)",
            params![src, dst, LinkKind::Related],
        )?;
        if n == 0 {
            return Ok(());
        }
        let branch = match self.related_branch(dst, src)? {
            Some(branch) => Some(branch),
            None => match self.related_branch(src, dst)? {
                Some(branch) => Some(branch),
                None => base_branch_of(self.conn)?,
            },
        };
        let upkeep = Actor {
            session_id: None,
            agent: None,
            branch,
            ..self.actor.clone()
        };
        Writer {
            conn: self.conn,
            actor: &upkeep,
        }
        .event(
            "link",
            &link_id(src, LinkKind::Related, dst),
            "delete",
            None,
            None,
            None,
        )
    }
}
