//! Codex's sandbox (#663). The commands Codex's agent runs go in a sandbox,
//! `workspace-write` by default in a project the user trusts, which leaves
//! read-only `.git/` (where nomd's database is by default) and every folder
//! outside the workspace (nomd's state folder, `session_dbs`): there the
//! agent's `nomd` reads the database and cannot write it. Codex runs its
//! hooks and its MCP servers outside the sandbox: nomd's MCP tools write.
//! A writable root for the database's folder (`writable_roots` of
//! `[sandbox_workspace_write]`) does not open it on Windows: Codex refuses
//! to run any command in a sandbox with a writable folder inside a
//! read-only one (`.git/nomd` inside `.git`), elevated or not
//! ("cannot reopen writable descendants under read-only carveouts",
//! `sandboxing/src/windows.rs` of rust-v0.178.0; a real Codex 0.178.0 on
//! Windows refused every command so). `init` does not write it. So in the
//! agent's shell ([`in_shell`]) a write the database refuses as read-only
//! says to write with nomd's MCP tools ([`read_only_note`]), and what a
//! read writes on the side (the session's log, the pull `show` counts, the
//! handoffs `nomd handoff` read, the note of the session's database) is
//! left out without a word ([`sandboxed`]). That shell is told by the
//! session the command works in, not by `CODEX_SESSION_ID` alone: one left
//! in a terminal where another harness's agent runs nomd is not Codex's
//! sandbox.

/// Codex's variable of the session in its agent's shell (`harness`'s
/// `SESSION_ENV`): Codex sets it in every command its agent runs, and in
/// nothing else of nomd's (not its hooks, not its MCP server).
pub const SESSION_ENV: &str = "CODEX_SESSION_ID";

/// Whether this process runs in the shell of Codex's agent, in Codex's
/// sandbox when the session has one ([`shell_in`] of the environment).
pub fn in_shell() -> bool {
    shell_in(
        |name| std::env::var(name).ok(),
        crate::harness::session_from_env(),
    )
}

/// Whether the environment `var` gives is the shell of Codex's agent:
/// `session`, the one the command works in (`harness::session_from_env`),
/// is the one [`SESSION_ENV`] names. Not when it works in another
/// harness's (review of b8ff3e4; of several open, the one opened last,
/// #655): a `CODEX_SESSION_ID` left in a terminal where
/// Claude Code's agent runs nomd (`CLAUDE_CODE_SESSION_ID`), or under an
/// adapter's `NOMD_SESSION_ID`, is not Codex's sandbox, and what nomd
/// fails to write there is said as anywhere else. `NOMD_SESSION_ID` set to
/// Codex's own session names it: Codex's.
fn shell_in(var: impl Fn(&str) -> Option<String>, session: Option<String>) -> bool {
    let codexs = var(SESSION_ENV)
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty());
    codexs.is_some() && session == codexs
}

/// What nomd adds, in the shell of Codex's agent, to the error of a write
/// the database refused as read-only ([`read_only_note`]).
const READ_ONLY: &str = "this is a shell of Codex's agent, and Codex's sandbox (workspace-write, \
                             its default) leaves .git/, where nomd's database is by default, and \
                             every folder outside the workspace read-only: here nomd's commands \
                             read the database but cannot write it. Write with nomd's MCP tools \
                             instead (create_item, update_item, start, set_status, \
                             record_session...), which Codex runs outside its sandbox. `nomd init \
                             --harness codex` registers them in .codex/config.toml.";

/// Whether `e` is a write the database refused as read-only
/// (`nomd_core::Error::is_read_only`) in the shell of Codex's agent: its
/// sandbox's doing, which nothing in that shell can change.
pub fn sandboxed(e: &nomd_core::Error) -> bool {
    e.is_read_only() && in_shell()
}

/// [`READ_ONLY`] when `e`, a command's error, is a write the database
/// refused as read-only, at any level of its chain, in the shell of
/// Codex's agent; none elsewhere.
pub fn read_only_note(e: &anyhow::Error) -> Option<&'static str> {
    (in_shell() && read_only(e)).then_some(READ_ONLY)
}

/// Whether the database refused `e` as read-only, at any level of its
/// chain (`nomd_core::Error::is_read_only`): under the context nomd puts
/// on it (`opening <db>`) too.
fn read_only(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<nomd_core::Error>()
            .is_some_and(nomd_core::Error::is_read_only)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #663: a write the database refused as read-only is found in a
    /// command's error, under the context nomd puts on it (`opening <db>`)
    /// too; another error is not one, even one that says the same.
    #[test]
    fn a_write_refused_as_read_only_is_found_in_the_error() {
        let refused = || {
            anyhow::Error::from(nomd_core::Error::from(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_READONLY),
                None,
            )))
        };
        assert!(read_only(&refused()));
        assert!(read_only(&refused().context("opening state.db")));
        let other = anyhow::Error::from(nomd_core::Error::NotFound(9)).context("opening state.db");
        assert!(!read_only(&other));
        assert!(!read_only(&anyhow::anyhow!(
            "database error: attempt to write a readonly database"
        )));
    }

    /// #663, review of b8ff3e4: the shell of Codex's agent is the one whose
    /// session comes from `CODEX_SESSION_ID`, in `harness::SESSION_ENV`'s
    /// order: another harness's variable before it, with text and another
    /// session, makes it that harness's, Claude Code's and an adapter's
    /// (`NOMD_SESSION_ID`) above all; `NOMD_SESSION_ID` with Codex's own
    /// session, or one blank, leaves it Codex's.
    #[test]
    fn the_shell_is_codexs_only_when_the_session_is() {
        let shell = |pairs: &[(&str, &str)]| {
            let pairs: Vec<(String, String)> = pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect();
            let var = |name: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v.clone())
            };
            shell_in(var, crate::harness::session_in(var))
        };
        let codex = (SESSION_ENV, "019b-cx");
        assert!(shell(&[codex]));
        assert!(!shell(&[]));
        assert!(!shell(&[(SESSION_ENV, " \t")]));
        assert!(!shell(&[("CLAUDE_CODE_SESSION_ID", "cc-1")]));
        assert!(!shell(&[("CODEX_THREAD_ID", "t")]));
        for other in [
            "NOMD_SESSION_ID",
            "CLAUDE_CODE_SESSION_ID",
            "KIMI_CODE_SESSION_ID",
            "OPENCODE_SESSION_ID",
        ] {
            assert!(!shell(&[(other, "cc-1"), codex]), "{other}");
            assert!(shell(&[(other, " "), codex]), "{other} blank");
        }
        // Codex's own session under nomd's variable, trimmed as it is read.
        assert!(shell(&[("NOMD_SESSION_ID", " 019b-cx\n"), codex]));
        assert!(shell(&[
            ("NOMD_SESSION_ID", "019b-cx"),
            (SESSION_ENV, " 019b-cx ")
        ]));
        assert!(!shell(&[
            ("NOMD_SESSION_ID", "019b-cx"),
            ("CLAUDE_CODE_SESSION_ID", "cc-1"),
            (SESSION_ENV, "other")
        ]));
        // #655: Codex's session, opened last, chosen over an inherited one.
        let var = |name: &str| match name {
            "CLAUDE_CODE_SESSION_ID" => Some("cc-1".to_owned()),
            SESSION_ENV => Some("019b-cx".to_owned()),
            _ => None,
        };
        assert!(shell_in(var, Some("019b-cx".to_owned())));
        assert!(!shell_in(var, Some("cc-1".to_owned())));
    }
}
