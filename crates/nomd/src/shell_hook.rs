//! The hook that runs before shell commands, which a rule's command trigger
//! needs (#202): added, where a harness's nomd hooks run without it, when a rule
//! gets such a trigger ([`ensure`]).

use std::path::{Path, PathBuf};

use anyhow::Result;
use nomd_core::location;

use crate::claude;
use crate::cli::DB_ENV;
use crate::harness::Harness;
use crate::hook::same_file;

/// What a rule's new triggers need when one of them is a shell command: the
/// hook on shell commands, which `init` installs only once a rule has a
/// command trigger (#202), but for Claude Code, where an install from
/// before #688 may lack it. In the usual order (hooks first, rule later) the
/// trigger would never fire, so where a harness's nomd hooks run for the
/// worktree at `root` without that one, it is added here (#708), alone.
/// The answer is the note that says so, or, where it was not added (no
/// nomd hooks there, a file nomd cannot merge into), what is missing and
/// the `init` that adds it. The CLI prints it and the MCP tools add it to
/// their answer, in the same words (#256, #62). Each harness is looked for
/// by its own hooks: Codex (#649), ZCode (#652), OpenCode's plugin (#651),
/// and Claude Code, also named when no harness's hooks are there. In a
/// project set up for Kimi Code, whose hooks cannot bring a rule before a
/// command (`kimi.rs`), the note says so; and in ZCode, where the user
/// turned that hook off, that it was left so. `db` is the rule's database:
/// where it is not the one the hooks at `root` open (another, given with
/// `--db`, which no hook carries), nothing is added, and the note says why.
/// Where only `NOMD_DB` names it and `root` has a database of its own, the
/// hooks open the rule's only if the harness has the variable too, which is
/// not known here: the hook is added, and a note says so (#796).
pub(crate) fn ensure(
    root: &Path,
    db: &Path,
    triggers: &[nomd_core::RuleTrigger],
) -> Option<String> {
    let command = triggers.iter().any(nomd_core::RuleTrigger::is_command);
    if !command {
        return None;
    }
    let own = location::find(root).ok().flatten();
    let set = std::env::var_os(DB_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let by_env = set.is_some();
    let theirs = set.or_else(|| own.clone());
    if !theirs.as_deref().is_some_and(|t| same_file(t, db)) {
        let theirs = theirs.map_or_else(|| "none".to_owned(), |t| t.display().to_string());
        return Some(format!(
            "note: this command trigger will not fire in {}: the rule is in {}, and nomd's hooks \
             there open their own database ({theirs}); no hook was added",
            root.display(),
            db.display()
        ));
    }
    let claude = claude::start_hook_installed(root);
    let codex = crate::codex::start_hook_installed(root);
    let opencode = crate::opencode::start_hook_installed(root);
    let zcode = crate::zcode::start_hook_installed(root);
    let kimi = crate::kimi::set_up(root);
    let mut added = Vec::new();
    let mut missing = Vec::new();
    // `then`: what the harness still asks for before it runs a new hook.
    let mut ensure = |harness: Harness,
                      hooks: bool,
                      add: fn(&Path) -> Result<PathBuf>,
                      run: &str,
                      then: &str| {
        // Named by its tools: the PreToolUse on nomd's own MCP tools was
        // taken for this one (#708).
        let hook = format!("PreToolUse on {}", harness.shell_tools().join(", "));
        let failed = match hooks.then(|| add(root)) {
            Some(Ok(path)) => {
                added.push(format!(
                    "{} ({hook}) in {}{then}",
                    harness.label(),
                    path.display()
                ));
                return;
            }
            Some(Err(e)) => format!(" (nomd could not add it now: {e:#})"),
            None => String::new(),
        };
        missing.push(format!("{hook}: run `{run}` to add it{failed}"));
    };
    if (claude || !(codex || opencode || zcode || kimi)) && !claude::shell_hook_installed(root) {
        ensure(
            Harness::ClaudeCode,
            claude,
            claude::add_shell_hook,
            "nomd init --hooks",
            "",
        );
    }
    if codex && !crate::codex::shell_hook_installed(root) {
        ensure(
            Harness::Codex,
            true,
            crate::codex::add_shell_hook,
            "nomd init --harness codex",
            ", which Codex runs once the user reviews it there (/hooks), in a new session",
        );
    }
    if opencode && !crate::opencode::shell_hook_installed(root) {
        ensure(
            Harness::OpenCode,
            true,
            crate::opencode::add_shell_hook,
            "nomd init --harness opencode",
            ", from a new session on",
        );
    }
    let zcode_missing = zcode && !crate::zcode::shell_hook_installed(root);
    let zcode_off = zcode_missing
        .then(|| crate::zcode::shell_hook_off(root))
        .flatten();
    if zcode_missing && zcode_off.is_none() {
        ensure(
            Harness::ZCode,
            true,
            crate::zcode::add_shell_hook,
            "nomd init --harness zcode",
            ", which ZCode runs once the user trusts it there (zcode hooks trust), in a new session",
        );
    }
    let mut notes = Vec::new();
    if by_env && let Some(own) = own.filter(|own| !same_file(own, db)) {
        notes.push(format!(
            "note: the rule is in {}, which {} names: this command trigger fires in {} only where \
             the harness has that variable too; without it, nomd's hooks there open {}",
            db.display(),
            DB_ENV,
            root.display(),
            own.display()
        ));
    }
    if !added.is_empty() {
        notes.push(format!(
            "note: this command trigger needs the hook that runs before shell commands, which \
             was not installed here; nomd added it: {}",
            added.join("; ")
        ));
    }
    if !missing.is_empty() {
        notes.push(format!(
            "note: this command trigger will not fire: the hook that runs before shell commands \
             is not installed here (a PreToolUse on mcp__nomd__ tools is another hook). Missing: {}",
            missing.join("; ")
        ));
    }
    if let Some(path) = zcode_off {
        notes.push(format!(
            "note: in ZCode this command trigger will not fire: the hook that runs before shell \
             commands is turned off in {} (enabled: false), and nomd left it so; it is the \
             user's to turn on",
            path.display()
        ));
    }
    if kimi {
        notes.push(
            "note: in Kimi Code this command trigger never brings the rule: its hooks pass no \
             context on before a command. Give the rule words too, or make it an always rule, if \
             it matters there"
                .to_owned(),
        );
    }
    (!notes.is_empty()).then(|| notes.join("\n"))
}
