//! Keys, tokens and passwords stored before nomd refused or masked them
//! ([`crate::secrets`]): where each text is kept, and what is done about it.

use std::borrow::Cow;

use rusqlite::params;

use super::checks::Run;
use super::finding::{Finding, Repair, SECRETS, Severity};
use crate::search::search_body;
use crate::{Error, Result, Store, db, render, secrets};

/// The columns of a table with text written on purpose.
struct TextColumns {
    table: &'static str,
    /// The SQL that names a row (NULL: one that is not such text).
    row: &'static str,
    /// Each one, and what it is called after the row's name.
    columns: &'static [(&'static str, &'static str)],
}

/// The text written on purpose that can be written again without the value,
/// where a secret is only reported ([`Store::secrets_to_rewrite`]).
///
/// Every text column of the schema is here, in [`UNWRITABLE`], in
/// [`CAPTURED`], in [`HISTORY`] or in the test's list of those left out, with
/// why (#733).
const WRITTEN: &[TextColumns] = &[
    TextColumns {
        table: "items",
        row: "'item #' || id",
        columns: &[
            ("title", "title"),
            ("body", "body"),
            ("blocked_reason", "blocked reason"),
            ("review_note", "review note"),
            ("choices", "choices"),
        ],
    },
    TextColumns {
        table: "refs",
        row: "'item #' || item_id",
        columns: &[("value", "reference")],
    },
    TextColumns {
        table: "rules",
        row: "'rule R' || id",
        columns: &[
            ("text", "text"),
            ("scope", "scope"),
            ("triggers", "triggers"),
        ],
    },
    TextColumns {
        table: "meta",
        row: "CASE key WHEN 'name' THEN 'the name' WHEN 'brief' THEN 'the brief' \
              WHEN 'objective' THEN 'the objective' \
              ELSE CASE WHEN key LIKE 'workflow:%' THEN 'the workflow ' || substr(key, 10) END END",
        columns: &[("value", "")],
    },
    // An ended session's is in [`UNWRITABLE`].
    TextColumns {
        table: "sessions",
        row: "CASE WHEN ended_at IS NULL THEN 'session ' || id END",
        columns: HANDOFF,
    },
    TextColumns {
        table: "topics",
        row: "'topic ' || name",
        columns: &[("description", "description")],
    },
    TextColumns {
        table: "md_files",
        row: "'md #' || id",
        columns: &[("summary", "summary"), ("note", "note")],
    },
];

/// The parts of a handoff.
const HANDOFF: &[(&str, &str)] = &[
    ("summary", "handoff summary"),
    ("next_step", "handoff next step"),
];

/// The text written on purpose that no command writes again as it is (#769):
/// the summary of closed work, short of reopening it, what tells a topic
/// from another, which stays when its description changes, and the handoff of
/// an ended session, short of resuming it (#926). A secret is
/// reported by name in any run, as in [`WRITTEN`], and masked by `--fix` in
/// the full one ([`Store::mask_unwritable`]): not by the quick one that
/// follows a session's start, which nobody asked for.
const UNWRITABLE: &[TextColumns] = &[
    TextColumns {
        table: "items",
        row: "'item #' || id",
        columns: &[("resolution", "summary")],
    },
    TextColumns {
        table: "topics",
        row: "'topic ' || name",
        columns: &[("distinctions", "distinctions")],
    },
    TextColumns {
        table: "sessions",
        row: "CASE WHEN ended_at IS NOT NULL THEN 'session ' || id END",
        columns: HANDOFF,
    },
];

/// What is said, short of `--fix`, of a secret in [`UNWRITABLE`].
pub(super) const FIX_MASKS: &str = "nomd verify --fix masks it";

/// The text a secret is masked in, by `--fix` ([`Store::secrets_captured`]):
/// what nomd captured, and the texts of the review rounds, which were
/// written on purpose but have no command that writes them again.
const CAPTURED: &[(&str, &str)] = &[
    ("injections", "message"),
    ("injections", "text"),
    ("sessions", "last_prompt"),
    ("calls", "args"),
    ("calls", "error"),
    ("calls", "judge_error"),
    ("calls", "commits"),
    ("rounds", "title"),
    // The units of its candidates, joined (#749).
    ("round_batches", "label"),
    ("round_candidates", "title"),
    ("round_candidates", "body"),
    ("round_candidates", "category"),
    ("round_candidates", "evidence"),
    ("round_candidates", "scenario"),
    ("round_candidates", "unit"),
    ("round_candidates", "verdict_note"),
];

/// The texts of the append-only tables, by table
/// ([`Store::secrets_in_history`]): each has a trigger `TABLE_append_only`.
/// Of the targets, only a reference's holds text: its value (#325).
const HISTORY: &[(&str, &[&str])] = &[
    ("events", &["old_value", "new_value", "target_id"]),
    ("review_returns", &["why"]),
];

impl Store {
    /// The secrets in what was written on purpose, from before #169 (or
    /// written outside the core).
    pub(super) fn check_written_secrets(&self, run: &mut Run) -> Result<()> {
        run.found.extend(self.secrets_to_rewrite()?);
        // The quick run only says what the full one masks.
        run.found.extend(self.secrets_to_mask(run.fix && run.full)?);
        Ok(())
    }

    /// The secrets in the captured text and in the history, larger: in the
    /// full run only.
    pub(super) fn check_kept_secrets(&self, run: &mut Run) -> Result<()> {
        let fix = run.fix;
        let mut hold = |n: usize, what: &str, masked: &str| {
            if n > 0 {
                let done = if fix {
                    masked
                } else {
                    "; nomd verify --fix masks them"
                };
                run.push(
                    Severity::Warning,
                    SECRETS,
                    format!("{n} {what} hold a possible secret{done}"),
                    Repair::done(fix),
                );
            }
        };
        hold(
            self.secrets_captured(fix)?,
            "captured message(s), injected text(s), logged call(s) or review round text(s)",
            ": masked",
        );
        hold(
            self.secrets_in_history(fix)?,
            "value(s) of the history",
            ": masked (older backups still hold them)",
        );
        Ok(())
    }

    /// The secrets in [`WRITTEN`], if any.
    pub(super) fn secrets_to_rewrite(&self) -> Result<Option<Finding>> {
        self.secrets_written(WRITTEN, || ("rewrite it without the value", Repair::None))
    }

    /// The secrets in [`UNWRITABLE`], if any: masked, with `fix`, and said to
    /// be only once they are (#830).
    pub(super) fn secrets_to_mask(&self, fix: bool) -> Result<Option<Finding>> {
        self.secrets_written(UNWRITABLE, || {
            let repair = Repair::run(fix, || self.mask_unwritable());
            let what = if repair.made() { "masked" } else { FIX_MASKS };
            (what, repair)
        })
    }

    /// Where the text written on purpose, in `texts`, holds a secret, if
    /// anywhere: `item #12 body (a GitHub token)`, never the value. `repair`,
    /// which comes after it is read, gives what to do about it, or what it
    /// did.
    fn secrets_written(
        &self,
        texts: &[TextColumns],
        repair: impl FnOnce() -> (&'static str, Repair),
    ) -> Result<Option<Finding>> {
        let mut found = Vec::new();
        for of in texts {
            let (table, row) = (of.table, of.row);
            for (column, called) in of.columns {
                let rows: Vec<(String, String)> = db::rows(
                    self.connection(),
                    &format!(
                        "SELECT {row}, {column} FROM {table}
                          WHERE {column} IS NOT NULL AND {row} IS NOT NULL"
                    ),
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                for (row, text) in rows {
                    if let Some(s) = secrets::scan(&text).first() {
                        let sep = if called.is_empty() { "" } else { " " };
                        found.push(format!("{row}{sep}{called} ({})", s.kind));
                    }
                }
            }
        }
        Ok((!found.is_empty()).then(|| {
            let (what, repair) = repair();
            let message = format!(
                "possible key, token or password in {}: {what}",
                found.join(", ")
            );
            Finding::new(Severity::Warning, SECRETS, message, repair)
        }))
    }

    /// Masks the secrets in [`UNWRITABLE`]. What an item is searched by holds
    /// its summary (#288), and is written with it. No event tells of a masked
    /// handoff: it is no new version of it, and whoever got it before still
    /// has it (`store::handoff_seen`). A text changed since it
    /// was read is left for the next run, and is an error that names it, given
    /// once the others are masked (#830).
    fn mask_unwritable(&self) -> Result<()> {
        let conn = self.connection();
        let mut left = Vec::new();
        let summaries: Vec<(i64, Option<String>, String)> = db::rows(
            conn,
            "SELECT id, body, resolution FROM items WHERE resolution IS NOT NULL",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        for (id, body, text) in summaries {
            if let Cow::Owned(masked) = secrets::mask(&text) {
                let searched = search_body(body.as_deref(), Some(&masked));
                let written = conn.execute(
                    "UPDATE items SET resolution = ?1, search_body = ?2
                      WHERE id = ?3 AND resolution = ?4 AND body IS ?5",
                    params![masked, searched, id, text, body],
                )?;
                if written == 0 {
                    left.push(format!("item #{id}"));
                }
            }
        }
        let distinctions: Vec<(String, String)> = db::rows(
            conn,
            "SELECT name, distinctions FROM topics WHERE distinctions IS NOT NULL",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        for (name, text) in distinctions {
            if let Cow::Owned(masked) = secrets::mask(&text) {
                let written = conn.execute(
                    "UPDATE topics SET distinctions = ?1 WHERE name = ?2 AND distinctions = ?3",
                    [&masked, &name, &text],
                )?;
                if written == 0 {
                    left.push(format!("topic {name}"));
                }
            }
        }
        for (column, called) in HANDOFF {
            let handoffs: Vec<(i64, String)> = db::rows(
                conn,
                &format!(
                    "SELECT id, {column} FROM sessions
                      WHERE {column} IS NOT NULL AND ended_at IS NOT NULL"
                ),
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            for (id, text) in handoffs {
                if let Cow::Owned(masked) = secrets::mask(&text) {
                    let written = conn.execute(
                        &format!(
                            "UPDATE sessions SET {column} = ?1
                              WHERE id = ?2 AND {column} = ?3 AND ended_at IS NOT NULL"
                        ),
                        params![masked, id, text],
                    )?;
                    if written == 0 {
                        left.push(format!("session {id} {called}"));
                    }
                }
            }
        }
        if left.is_empty() {
            return Ok(());
        }
        Err(Error::Invalid(format!(
            "{} changed while being masked; run it again",
            left.join(", ")
        )))
    }

    /// Values of [`CAPTURED`] with a secret (masked or refused when
    /// recorded, but by the detector of that version, #677); masked with
    /// `fix`. Returns how many. The arguments of an MCP call are JSON,
    /// masked string by string ([`secrets::mask_json`]).
    fn secrets_captured(&self, fix: bool) -> Result<usize> {
        let conn = self.connection();
        let mut n = 0;
        for (table, column) in CAPTURED {
            let json = if *column == "args" {
                "via = 'mcp'"
            } else {
                "0"
            };
            let rows: Vec<(i64, String, bool)> = db::rows(
                conn,
                &format!("SELECT rowid, {column}, {json} FROM {table} WHERE {column} IS NOT NULL"),
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            for (rowid, text, json) in rows {
                let masked = if json {
                    secrets::mask_json(&text)
                } else {
                    secrets::mask(&text)
                };
                if let Cow::Owned(masked) = masked {
                    n += 1;
                    if fix {
                        conn.execute(
                            &format!("UPDATE {table} SET {column} = ?1 WHERE rowid = ?2"),
                            params![masked, rowid],
                        )?;
                    }
                }
            }
        }
        // The files of a candidate: a table with no rowid, its value in the
        // key, so two files under one mask become one.
        let files: Vec<(i64, String)> = db::rows(
            conn,
            "SELECT candidate, value FROM round_refs WHERE kind = 'file'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        for (candidate, file) in files {
            if let Cow::Owned(masked) = secrets::mask(&file) {
                n += 1;
                if fix {
                    conn.execute(
                        "UPDATE OR REPLACE round_refs SET value = ?1
                          WHERE candidate = ?2 AND kind = 'file' AND value = ?3",
                        params![masked, candidate, file],
                    )?;
                }
            }
        }
        Ok(n)
    }

    /// Values of [`HISTORY`] with a secret; masked with `fix` (#177). Returns
    /// how many. These tables are append-only by a trigger: masking drops it
    /// and creates it again from its own SQL, in one transaction that
    /// changes nothing else, so no migration is needed and the rule holds
    /// for every other write.
    fn secrets_in_history(&self, fix: bool) -> Result<usize> {
        let conn = self.connection();
        let mut n = 0;
        for (table, columns) in HISTORY {
            let mut changes = Vec::new();
            for column in *columns {
                let target = *column == "target_id";
                let of = if target { "target_type = 'ref'" } else { "1" };
                let mut stmt = conn.prepare(&format!(
                    "SELECT rowid, {column} FROM {table} WHERE {column} IS NOT NULL AND {of}"
                ))?;
                let mut rows = stmt.query([])?;
                while let Some(r) = rows.next()? {
                    let text: String = r.get(1)?;
                    let masked = if target {
                        render::masked_target("ref", &text)
                    } else {
                        secrets::mask(&text)
                    };
                    if let Cow::Owned(masked) = masked {
                        changes.push((*column, r.get::<_, i64>(0)?, masked));
                    }
                }
            }
            n += changes.len();
            if !fix || changes.is_empty() {
                continue;
            }
            let trigger = format!("{table}_append_only");
            let sql: String = conn.query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = ?1",
                [&trigger],
                |r| r.get(0),
            )?;
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(&format!("DROP TRIGGER {trigger}"))?;
            for (column, rowid, masked) in &changes {
                tx.execute(
                    &format!("UPDATE {table} SET {column} = ?1 WHERE rowid = ?2"),
                    params![masked, rowid],
                )?;
            }
            tx.execute_batch(&sql)?;
            tx.commit()?;
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A secret in a workflow's text is said to be there, by its name (#906).
    #[test]
    fn a_secret_in_a_workflow_is_found() {
        let s = Store::open_in_memory(crate::Actor::default()).unwrap();
        db::set_meta(
            s.connection(),
            "workflow:queue",
            Some("Use password=hunter22"),
        )
        .unwrap();
        db::set_meta(s.connection(), "focus:/x", Some("password=hunter22")).unwrap();
        let found = format!("{:?}", s.secrets_to_rewrite().unwrap().unwrap());
        assert!(found.contains("the workflow queue"), "{found}");
        assert!(!found.contains("hunter22"), "{found}");
    }

    /// The text columns no secret is looked for in, by why.
    const LEFT_OUT: &[(&str, &[&str])] = &[
        (
            "made from other columns of the row",
            &[
                "items.search_title",
                "items.search_body",
                "rules.search_text",
            ],
        ),
        (
            "a command the hook records already checked, gone in ten minutes",
            &["shell_calls.command"],
        ),
        (
            "looked at apart from the lists, its table having no rowid (`secrets_captured`)",
            &["round_refs.value"],
        ),
        (
            "paths, branches and commits",
            &[
                "branches.name",
                "branches.worktree",
                "branches.start_commit",
                "branches.base_commit",
                "items.origin_branch",
                "rules.origin_branch",
                "events.branch",
                "sessions.branch",
                "sessions.worktree",
                "sessions.commit_hash",
                "sessions.start_commit",
                "sessions.start_files",
                "sessions.files",
                "sessions.transcript",
                "sessions.handoff_commit",
                "sessions.commit_worktree",
                "sessions.branch_commit",
                "sessions.handoff_files",
                "md_files.path",
                "md_files.archive_path",
                "md_files.sha256",
                "md_files.worktree",
                "tool_calls.dir",
            ],
        ),
        (
            "dates",
            &[
                "branches.created_at",
                "branches.resolved_at",
                "calls.at",
                "compactions.at",
                "events.at",
                "events.reverted_at",
                "injections.at",
                "items.claimed_at",
                "items.closed_at",
                "items.created_at",
                "items.due",
                "items.updated_at",
                "links.created_at",
                "md_files.archived_at",
                "md_files.done_at",
                "md_reads.at",
                "round_batches.taken_at",
                "round_candidates.added_at",
                "round_candidates.verdict_at",
                "rounds.closed_at",
                "rounds.opened_at",
                "rules.created_at",
                "rules.updated_at",
                "sessions.activity_at",
                "sessions.context_reset_at",
                "sessions.ended_at",
                "sessions.started_at",
                "sessions.summarized_at",
                "sessions.taken_over_at",
                "shell_calls.at",
                "tool_calls.at",
                "topics.created_at",
                "topics.updated_at",
            ],
        ),
        (
            "ids and names (of agents, reviewers and topics)",
            &[
                "calls.agent",
                "compactions.token",
                "events.agent",
                "injections.agent",
                "items.claimed_by",
                "md_reads.agent",
                "meta.key",
                "round_batches.holder",
                "round_candidates.added_by",
                "round_candidates.verdict_by",
                "rounds.opened_by",
                "sessions.external_id",
                "shell_calls.agent_id",
                "tags.name",
                "tool_calls.agent_id",
                "tool_calls.agent_type",
                "tool_calls.tool_use_id",
                "topic_aliases.alias",
                "topic_aliases.topic",
                "topics.name",
            ],
        ),
        (
            "values nomd chooses",
            &[
                "branches.state",
                "calls.judge",
                "calls.name",
                "calls.via",
                "events.action",
                "events.field",
                "events.target_type",
                "injections.origin",
                "injections.piece",
                "injections.signals",
                "injections.target_type",
                "injections.via",
                "items.kind",
                "items.status",
                "links.kind",
                "md_files.category",
                "md_files.parts_read",
                "md_files.status",
                "refs.kind",
                "review_returns.decided_by",
                "round_candidates.confidence",
                "round_candidates.kind",
                "round_candidates.severity",
                "round_candidates.verdict",
                "round_refs.kind",
                "rounds.kind",
                "sessions.ended_by",
                "sessions.handoff_source",
                "sessions.harness",
                "sessions.opened_by",
                "shell_calls.shell",
            ],
        ),
    ];

    /// #733: a text column added to the schema says whether a secret is
    /// looked for in it: in [`WRITTEN`], [`UNWRITABLE`], [`CAPTURED`] or
    /// [`HISTORY`], or left out here.
    #[test]
    fn every_text_column_is_looked_at_or_left_out() {
        let s = crate::Store::open_in_memory(crate::Actor::default()).unwrap();
        let schema: Vec<String> = s
            .connection()
            .prepare(
                "SELECT t.name || '.' || c.name
                   FROM pragma_table_list t JOIN pragma_table_info(t.name) c
                  WHERE t.schema = 'main' AND t.type = 'table'
                    AND t.name NOT LIKE 'sqlite_%' AND c.type = 'TEXT'
                  ORDER BY 1",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        // The handoffs are in both of the first two lists, by whether their
        // session ended.
        let mut known: Vec<String> = WRITTEN
            .iter()
            .chain(UNWRITABLE.iter().filter(|t| t.table != "sessions"))
            .flat_map(|t| t.columns.iter().map(|(c, _)| format!("{}.{c}", t.table)))
            .chain(CAPTURED.iter().map(|(t, c)| format!("{t}.{c}")))
            .chain(
                HISTORY
                    .iter()
                    .flat_map(|(t, columns)| columns.iter().map(move |c| format!("{t}.{c}"))),
            )
            .chain(
                LEFT_OUT
                    .iter()
                    .flat_map(|(_, columns)| columns.iter().map(|c| (*c).to_owned())),
            )
            .collect();
        known.sort();
        let missing: Vec<_> = schema.iter().filter(|c| !known.contains(c)).collect();
        assert!(
            missing.is_empty(),
            "text columns in none of WRITTEN, UNWRITABLE, CAPTURED, HISTORY and LEFT_OUT: {missing:#?}"
        );
        let gone: Vec<_> = known.iter().filter(|c| !schema.contains(c)).collect();
        assert!(gone.is_empty(), "not text columns of the schema: {gone:?}");
        let twice: Vec<_> = known.windows(2).filter(|w| w[0] == w[1]).collect();
        assert!(twice.is_empty(), "listed twice: {twice:?}");
    }
}
