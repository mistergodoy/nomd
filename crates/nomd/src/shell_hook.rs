//! The hook that runs before shell commands, which a rule's command trigger
//! needs (#202): added, where a harness's nomd hooks run without it, when a
//! rule gets such a trigger ([`ensure`]).

use std::path::{Path, PathBuf};

use anyhow::Result;
use nomd_core::{RuleTrigger, location};

use crate::cli::{DB_ENV, db_from_env};
use crate::harness::Harness;
use crate::hook::same_file;
use crate::{claude, codex, kimi, opencode, zcode};

/// The hook on shell commands of one harness.
struct ShellHook {
    harness: Harness,
    /// Whether it is installed for the worktree at a root.
    installed: fn(&Path) -> bool,
    /// Adds it there, alone; gives the file it went into.
    add: fn(&Path) -> Result<PathBuf>,
    /// The command that adds it.
    init: &'static str,
    /// What the harness still asks for before it runs a new hook.
    then: &'static str,
}

/// Every harness whose hook can bring a rule before a shell command: Kimi
/// Code's cannot (`kimi.rs`).
const SHELL_HOOKS: [ShellHook; 4] = [
    ShellHook {
        harness: Harness::ClaudeCode,
        installed: claude::shell_hook_installed,
        add: claude::add_shell_hook,
        init: "nomd init --hooks",
        then: "",
    },
    ShellHook {
        harness: Harness::Codex,
        installed: codex::shell_hook_installed,
        add: codex::add_shell_hook,
        init: "nomd init --harness codex",
        then: ", which Codex runs once the user reviews it there (/hooks), in a new session",
    },
    ShellHook {
        harness: Harness::OpenCode,
        installed: opencode::shell_hook_installed,
        add: opencode::add_shell_hook,
        init: "nomd init --harness opencode",
        then: ", from a new session on",
    },
    ShellHook {
        harness: Harness::ZCode,
        installed: zcode::shell_hook_installed,
        add: zcode::add_shell_hook,
        init: "nomd init --harness zcode",
        then: ", which ZCode runs once the user trusts it there (zcode hooks trust), in a new session",
    },
];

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
/// by its own hooks ([`SHELL_HOOKS`]), and Claude Code's is also named when
/// no harness's are there. In a project set up for Kimi Code, whose hooks
/// cannot bring a rule before a command, the note says so; and in ZCode,
/// where the user turned that hook off, that it was left so. `db` is the
/// rule's database: where the hooks at `root` open another
/// ([`hooks_database`]), nothing is added, and the note says why.
pub(crate) fn ensure(root: &Path, db: &Path, triggers: &[RuleTrigger]) -> Option<String> {
    if !triggers.iter().any(RuleTrigger::is_command) {
        return None;
    }
    let by_env = match hooks_database(root, db) {
        Ok(note) => note,
        Err(note) => return Some(note),
    };
    let set_up = SHELL_HOOKS.map(|h| h.harness.start_hook_installed(root));
    let kimi = kimi::set_up(root);
    let none = !kimi && !set_up.contains(&true);
    let mut added = Vec::new();
    let mut missing = Vec::new();
    let mut zcode_off = None;
    for (hook, set_up) in SHELL_HOOKS.iter().zip(set_up) {
        let named = set_up || (none && hook.harness == Harness::ClaudeCode);
        if !named || (hook.installed)(root) {
            continue;
        }
        if hook.harness == Harness::ZCode {
            zcode_off = zcode::shell_hook_off(root);
            if zcode_off.is_some() {
                continue;
            }
        }
        // Named by its tools: the PreToolUse on nomd's own MCP tools was
        // taken for this one (#708).
        let name = format!("PreToolUse on {}", hook.harness.shell_tools().join(", "));
        let failed = match set_up.then(|| (hook.add)(root)) {
            Some(Ok(path)) => {
                let (harness, path) = (hook.harness.label(), path.display());
                added.push(format!("{harness} ({name}) in {path}{}", hook.then));
                continue;
            }
            Some(Err(e)) => format!(" (nomd could not add it now: {e:#})"),
            None => String::new(),
        };
        missing.push(format!("{name}: run `{}` to add it{failed}", hook.init));
    }
    let mut notes = Vec::from_iter(by_env);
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

/// Whether nomd's hooks at `root` open `db`, the rule's database. `Err` is the
/// note that says they open another: the rule's was given with `--db`, which
/// no hook carries. Where only `NOMD_DB` names it and `root` has a database of
/// its own, they open the rule's only if the harness has the variable too,
/// which is not known here: `Ok` then has the note that says so (#796).
fn hooks_database(root: &Path, db: &Path) -> Result<Option<String>, String> {
    let own = location::find(root).ok().flatten();
    let set = db_from_env();
    let by_env = set.is_some();
    let theirs = set.or_else(|| own.clone());
    if !theirs.as_deref().is_some_and(|t| same_file(t, db)) {
        let theirs = theirs.map_or_else(|| "none".to_owned(), |t| t.display().to_string());
        return Err(format!(
            "note: this command trigger will not fire in {}: the rule is in {}, and nomd's hooks \
             there open their own database ({theirs}); no hook was added",
            root.display(),
            db.display()
        ));
    }
    let own = own.filter(|own| by_env && !same_file(own, db));
    Ok(own.map(|own| {
        format!(
            "note: the rule is in {}, which {DB_ENV} names: this command trigger fires in {} only \
             where the harness has that variable too; without it, nomd's hooks there open {}",
            db.display(),
            root.display(),
            own.display()
        )
    }))
}
