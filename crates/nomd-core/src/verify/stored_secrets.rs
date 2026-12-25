//! Keys, tokens and passwords stored before nomd refused or masked them
//! ([`crate::secrets`]): where each text is kept, and what is done about it.

use super::checks::Run;
use super::finding::{Repair, Severity};
use crate::search::search_body;
use crate::{Result, Store, db};

/// A column of text written on purpose, as [`WRITTEN`] gives it.
type Written = (&'static str, &'static str, &'static str, &'static str);

/// The text written on purpose that no command writes again as it is (#769),
/// as [`WRITTEN`] gives it: the summary of closed work, short of reopening
/// it, and what tells a topic from another, which stays when its description
/// changes. A secret is reported by name in any run, as in those, and masked
/// by `--fix` in the full one ([`Store::mask_unwritable`]): not by the quick
/// one that follows a session's start, which nobody asked for.
pub(super) const UNWRITABLE: &[Written] = &[
    ("items", "resolution", "'item #' || id", "summary"),
    ("topics", "distinctions", "'topic ' || name", "distinctions"),
];

/// What is said, short of `--fix`, of a secret in [`UNWRITABLE`].
pub(super) const FIX_MASKS: &str = "nomd verify --fix masks it";

/// The text written on purpose that can be written again without the value,
/// where a secret is reported ([`Store::secrets_written`]): table, column,
/// the SQL that names the row (NULL: a row that is not such text) and what
/// the column is called there.
///
/// Every text column of the schema is here, in [`UNWRITABLE`], in
/// [`CAPTURED`], in [`HISTORY`] or in the test's list of those left out, with why (#733).
pub(super) const WRITTEN: &[Written] = &[
    ("items", "title", "'item #' || id", "title"),
    ("items", "body", "'item #' || id", "body"),
    (
        "items",
        "blocked_reason",
        "'item #' || id",
        "blocked reason",
    ),
    ("items", "review_note", "'item #' || id", "review note"),
    ("items", "choices", "'item #' || id", "choices"),
    ("refs", "value", "'item #' || item_id", "reference"),
    ("rules", "text", "'rule R' || id", "text"),
    ("rules", "scope", "'rule R' || id", "scope"),
    ("rules", "triggers", "'rule R' || id", "triggers"),
    (
        "meta",
        "value",
        "CASE key WHEN 'brief' THEN 'the brief' WHEN 'objective' THEN 'the objective' END",
        "",
    ),
    ("sessions", "summary", "'session ' || id", "handoff summary"),
    (
        "sessions",
        "next_step",
        "'session ' || id",
        "handoff next step",
    ),
    ("topics", "description", "'topic ' || name", "description"),
    ("md_files", "summary", "'md #' || id", "summary"),
    ("md_files", "note", "'md #' || id", "note"),
];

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

/// What to do with a secret in [`WRITTEN`].
pub(super) const REWRITE: &str = "rewrite it without the value";

impl Store {
    /// The secrets in what was written on purpose, from before #169 (or
    /// written outside the core).
    pub(super) fn check_written_secrets(&self, run: &mut Run) -> Result<()> {
        if let Some(message) = self.secrets_message(WRITTEN, REWRITE)? {
            run.push(Severity::Warning, "secrets", message, Repair::None);
        }
        // The quick run only says what the full one masks.
        let fix = run.fix && run.full;
        let what = if fix { "masked" } else { FIX_MASKS };
        if let Some(message) = self.secrets_message(UNWRITABLE, what)? {
            let repair = Repair::run(fix, || self.mask_unwritable());
            run.push(Severity::Warning, "secrets", message, repair);
        }
        Ok(())
    }

    /// The secrets in the captured text and in the history, larger: in the
    /// full run only.
    pub(super) fn check_kept_secrets(&self, run: &mut Run) -> Result<()> {
        let captured = self.secrets_captured(run.fix)?;
        if captured > 0 {
            run.push(
                Severity::Warning,
                "secrets",
                format!(
                    "{captured} captured message(s), injected text(s), logged call(s) or \
                     review round text(s) hold a possible secret{}",
                    if run.fix {
                        ": masked"
                    } else {
                        "; nomd verify --fix masks them"
                    }
                ),
                Repair::done(run.fix),
            );
        }
        let history = self.secrets_in_history(run.fix)?;
        if history > 0 {
            run.push(
                Severity::Warning,
                "secrets",
                format!(
                    "{history} value(s) of the history hold a possible secret{}",
                    if run.fix {
                        ": masked (older backups still hold them)"
                    } else {
                        "; nomd verify --fix masks them"
                    }
                ),
                Repair::done(run.fix),
            );
        }
        Ok(())
    }

    /// What is said of the secrets in what was written on purpose, in
    /// `columns` ([`Store::secrets_written`]), if any, and `what` to do or done
    /// about them.
    pub(super) fn secrets_message(
        &self,
        columns: &[Written],
        what: &str,
    ) -> Result<Option<String>> {
        let written = self.secrets_written(columns)?;
        Ok((!written.is_empty()).then(|| {
            format!(
                "possible key, token or password in {}: {what}",
                written.join(", ")
            )
        }))
    }

    /// Masks the secrets in [`UNWRITABLE`]. What an item is searched by holds
    /// its summary (#288), and is written with it. A text changed since it
    /// was read is left for the next run.
    fn mask_unwritable(&self) -> Result<()> {
        use std::borrow::Cow;

        let conn = self.connection();
        let summaries: Vec<(i64, Option<String>, String)> = db::rows(
            conn,
            "SELECT id, body, resolution FROM items WHERE resolution IS NOT NULL",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        for (id, body, text) in summaries {
            if let Cow::Owned(masked) = crate::secrets::mask(&text) {
                let searched = search_body(body.as_deref(), Some(&masked));
                conn.execute(
                    "UPDATE items SET resolution = ?1, search_body = ?2
                      WHERE id = ?3 AND resolution = ?4 AND body IS ?5",
                    rusqlite::params![masked, searched, id, text, body],
                )?;
            }
        }
        let distinctions: Vec<(String, String)> = db::rows(
            conn,
            "SELECT name, distinctions FROM topics WHERE distinctions IS NOT NULL",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        for (name, text) in distinctions {
            if let Cow::Owned(masked) = crate::secrets::mask(&text) {
                conn.execute(
                    "UPDATE topics SET distinctions = ?1 WHERE name = ?2 AND distinctions = ?3",
                    [masked, name, text],
                )?;
            }
        }
        Ok(())
    }

    /// Where text written on purpose, in `columns`, holds a secret: `item
    /// #12 body (a GitHub token)`. Never the value.
    fn secrets_written(&self, columns: &[Written]) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for (table, column, place, field) in columns {
            let rows: Vec<(String, String)> = db::rows(
                self.connection(),
                &format!(
                    "SELECT {place}, {column} FROM {table}
                      WHERE {column} IS NOT NULL AND {place} IS NOT NULL"
                ),
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            for (place, text) in rows {
                if let Some(s) = crate::secrets::scan(&text).first() {
                    let place = if field.is_empty() {
                        place
                    } else {
                        format!("{place} {field}")
                    };
                    out.push(format!("{place} ({})", s.kind));
                }
            }
        }
        Ok(out)
    }

    /// Values of [`CAPTURED`] with a secret (masked or refused when
    /// recorded, but by the detector of that version, #677); masked with
    /// `fix`. Returns how many. The arguments of an MCP call are JSON,
    /// masked string by string ([`crate::secrets::mask_json`]).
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
                    crate::secrets::mask_json(&text)
                } else {
                    crate::secrets::mask(&text)
                };
                if let std::borrow::Cow::Owned(masked) = masked {
                    n += 1;
                    if fix {
                        conn.execute(
                            &format!("UPDATE {table} SET {column} = ?1 WHERE rowid = ?2"),
                            rusqlite::params![masked, rowid],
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
            if let std::borrow::Cow::Owned(masked) = crate::secrets::mask(&file) {
                n += 1;
                if fix {
                    conn.execute(
                        "UPDATE OR REPLACE round_refs SET value = ?1
                          WHERE candidate = ?2 AND kind = 'file' AND value = ?3",
                        rusqlite::params![masked, candidate, file],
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
                        crate::render::masked_target("ref", &text)
                    } else {
                        crate::secrets::mask(&text)
                    };
                    if let std::borrow::Cow::Owned(masked) = masked {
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
                    rusqlite::params![masked, rowid],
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
        let mut known: Vec<String> = WRITTEN
            .iter()
            .chain(UNWRITABLE)
            .map(|(t, c, ..)| format!("{t}.{c}"))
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
