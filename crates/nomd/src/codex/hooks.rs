//! nomd's hooks in a `hooks.json` of Codex's: installing them, and whether they
//! are there.
//!
//! Whether nomd's start hook runs for a worktree is looked for in its
//! `.codex/hooks.json` and in Codex's home (`$CODEX_HOME`, by default
//! `~/.codex`): [`start_hook_installed`]. Hooks written inline in a
//! `config.toml` (`[hooks]`) are not looked for: the MCP server then gives
//! the whole guide, which costs only tokens.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde_json::json;

use super::matcher::{all_but, names_matcher};
use super::needs::{Left, Need, needs, shell_needs, start_need};
use super::{DIR, EXCLUDED, HOOKS_FILE, SESSION_END_TIMEOUT};
use crate::config_file::{self, JsonFile};
use crate::exclude::exclude;
use crate::harness::{self, Harness};
use crate::hook::{self, Event, PROGRAM};

/// The command of nomd's hook for `event` in Codex: shell form, the only
/// one Codex has.
pub(super) fn command(event: Event) -> String {
    format!("{PROGRAM} {}", Harness::Codex.hook_args(event).join(" "))
}

/// Whether nomd's hook for `event` brings context, where Codex takes
/// `additionalContextLimit` (it warns of one elsewhere).
fn brings_context(event: Event) -> bool {
    matches!(
        event,
        Event::SessionStart | Event::Prompt | Event::PreToolUse | Event::SubagentStart
    )
}

/// The handler `init` writes for `event`.
pub(super) fn handler(event: Event) -> serde_json::Value {
    let timeout = match event {
        Event::SessionEnd => SESSION_END_TIMEOUT,
        _ => hook::TIMEOUT.as_secs(),
    };
    let mut h = json!({
        "type": "command",
        "command": command(event),
        "timeout": timeout,
    });
    if brings_context(event) {
        h["additionalContextLimit"] = json!(0);
    }
    h
}

/// What [`install_hooks`] changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Installed {
    /// Groups added: one for each event, and each PreToolUse need, that
    /// no hook of nomd's ran for; one for what of it they left out.
    pub added: usize,
    /// Events whose nomd hook runs under a regular expression that nomd
    /// cannot tell matches every subagent type, left as they are
    /// ([`Left::Unknown`], `every_left`).
    pub partial: Vec<&'static str>,
}

/// nomd's hooks for Codex merged into the JSON object `file` (a
/// `hooks.json`); every other group and field kept. `shell`: also the hook
/// before every shell command (#202).
///
/// What nomd's hooks already there run for is read as Codex reads their
/// matchers ([`Need::left`]), all the groups of an event with a hook of
/// nomd's together. A group that runs nomd's hook where nomd needs it is
/// kept as it is, whatever its matcher: the user's `Bash|mcp__nomd__.*`
/// keeps its hook before `Bash` with no rule asking for it, `*` keeps
/// nomd's hook before every tool, and the handler keeps its options
/// (`timeout` and the rest). Only what none covers is added: a group of
/// nomd's matcher where none runs for any of it, and one of the names left
/// out where some do (a SessionStart of `startup` alone gets
/// `resume|clear|compact|fork`; a SubagentStart of `worker` alone, one of
/// every type but `worker`, [`all_but`]): never a second hook where one
/// runs, since Codex would run both. Where that cannot be told, under a
/// regular expression of SubagentStart or SubagentStop that nomd cannot
/// tell matches every type (`every_left`), nothing is added, and the
/// event is in [`Installed::partial`], which `init` says.
///
/// Groups are only added, at the end of their event's: none already there
/// is removed, moved or changed, nor any handler in one (review of
/// 8739e19). Codex keys a hook's trust and its being turned off by its
/// place, the event and the indexes of its group and of the handler in it
/// (`hook_key`, `hooks/src/engine/discovery.rs` of rust-v0.178.0), and
/// trusts it by a hash of its matcher and its handler: a group taken out
/// would move each one after it, and a matcher changed would change the
/// hash of every hook of its group, each then asking to be reviewed again
/// (`/hooks`), and a hook turned off would hand that on to another.
pub(super) fn install_hooks(file: &mut serde_json::Value, shell: bool) -> Result<Installed> {
    let Some(root) = file.as_object_mut() else {
        bail!("it is not a JSON object");
    };
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("its \"hooks\" is not a JSON object")?;
    let mut done = Installed::default();
    for event in Harness::Codex.events() {
        let groups = hooks
            .entry(event.name())
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .with_context(|| format!("its hooks.{} is not a JSON array", event.name()))?;
        for need in needs(event, shell) {
            let matcher = match need.left(groups, event) {
                Left::Nothing => continue,
                Left::All => need.matcher.map(str::to_owned),
                Left::Some(names) => Some(names_matcher(&names)),
                Left::AllBut(names) => Some(all_but(&names)),
                Left::Unknown => {
                    done.partial.push(event.name());
                    continue;
                }
            };
            let mut group = serde_json::Map::new();
            if let Some(m) = matcher {
                group.insert("matcher".into(), json!(m));
            }
            group.insert("hooks".into(), json!([handler(event)]));
            groups.push(serde_json::Value::Object(group));
            done.added += 1;
        }
    }
    Ok(done)
}

/// Codex's home: `$CODEX_HOME`, or `~/.codex`.
fn codex_home() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("CODEX_HOME").filter(|h| !h.is_empty()) {
        return Some(PathBuf::from(home));
    }
    harness::home().map(|h| h.join(DIR))
}

/// Whether Codex runs nomd's SessionStart hook for the worktree at `root`,
/// for each of its sources ([`START_MATCHER`](super::needs::START_MATCHER)), by its `.codex/hooks.json`
/// and Codex's home's together, their matchers read as Codex reads them
/// ([`Need::left`]): what `init` would leave as it is. The MCP server then
/// leaves the guide to the start context (#82).
pub fn start_hook_installed(root: &Path) -> bool {
    hook_installed(root, Event::SessionStart, &start_need())
}

/// Whether Codex runs nomd's hook before its `Bash` tool for the worktree
/// at `root`, where [`start_hook_installed`] looks and as it reads them: a
/// group of the user's whose matcher covers `Bash` too
/// (`Bash|mcp__nomd__.*`, `*`) counts. `init --harness codex` adds it once
/// a rule has a command trigger (#202), and a new trigger too
/// ([`add_shell_hook`]).
pub fn shell_hook_installed(root: &Path) -> bool {
    shell_needs().all(|need| hook_installed(root, Event::PreToolUse, &need))
}

/// Adds that hook alone to the `.codex/hooks.json` of the worktree at
/// `root`, in a group at the end, and gives the file back (#708): the other
/// hooks, and the MCP server, may be in Codex's home.
pub fn add_shell_hook(root: &Path) -> Result<PathBuf> {
    let mut file = JsonFile::read(root.join(DIR).join(HOOKS_FILE))?;
    let top = file.value.as_object_mut().context("it is not an object")?;
    let event = Event::PreToolUse;
    let groups = config_file::object(top, "hooks")?
        .entry(event.name())
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .with_context(|| format!("its hooks.{} is not a JSON array", event.name()))?;
    for need in shell_needs() {
        if !hook_installed(root, event, &need) {
            groups.push(json!({"matcher": need.matcher, "hooks": [handler(event)]}));
        }
    }
    exclude(root, EXCLUDED)?;
    file.write(true)?;
    Ok(file.path)
}

fn hook_installed(root: &Path, event: Event, need: &Need) -> bool {
    let groups: Vec<serde_json::Value> = [Some(root.join(DIR)), codex_home()]
        .into_iter()
        .flatten()
        .filter_map(|dir| std::fs::read_to_string(dir.join(HOOKS_FILE)).ok())
        .filter_map(|raw| config_file::parse(&raw).ok())
        .filter_map(|v| v["hooks"][event.name()].as_array().cloned())
        .flatten()
        .collect();
    need.left(&groups, event) == Left::Nothing
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::matcher::Matcher;
    use crate::codex::needs::{START_MATCHER, command_on, nomd_tools};

    fn added(n: usize) -> Installed {
        Installed {
            added: n,
            partial: Vec::new(),
        }
    }

    /// #649: every event of Codex's, once, in shell form with the harness;
    /// SessionStart for each of Codex's sources (review of f1a6e3e: it had
    /// no matcher); SessionEnd within Codex's 3 s; the context limit off
    /// where a hook brings context, and only there.
    #[test]
    fn the_hooks_are_codexs_and_go_in_once() {
        let mut file = json!({});
        assert_eq!(install_hooks(&mut file, false).unwrap(), added(7));
        let hooks = file["hooks"].as_object().unwrap();
        let names: Vec<&str> = hooks.keys().map(String::as_str).collect();
        assert_eq!(
            names,
            [
                "SessionStart",
                "UserPromptSubmit",
                "Stop",
                "PreToolUse",
                "SubagentStart",
                "SubagentStop",
                "SessionEnd"
            ]
        );
        let only = |event: &str| hooks[event][0]["hooks"][0].clone();
        assert_eq!(
            only("SessionStart"),
            json!({"type": "command", "command": "nomd hook --harness codex session-start",
                   "timeout": 30, "additionalContextLimit": 0})
        );
        assert_eq!(
            hooks["SessionStart"][0]["matcher"],
            "startup|resume|clear|compact|fork"
        );
        for event in ["UserPromptSubmit", "Stop", "SessionEnd", "SubagentStart"] {
            assert!(hooks[event][0].get("matcher").is_none(), "{event}");
        }
        assert_eq!(only("SessionEnd")["timeout"], 3);
        assert_eq!(only("Stop").get("additionalContextLimit"), None);
        assert_eq!(only("SubagentStop").get("additionalContextLimit"), None);
        assert_eq!(only("UserPromptSubmit")["additionalContextLimit"], 0);
        assert_eq!(hooks["PreToolUse"][0]["matcher"], "mcp__nomd__.*");
        assert_eq!(hooks["PreToolUse"].as_array().unwrap().len(), 1);
        for (event, groups) in hooks {
            for g in groups.as_array().unwrap() {
                let h = &g["hooks"][0];
                assert!(h.get("args").is_none(), "{event}");
                assert!(
                    h["command"]
                        .as_str()
                        .unwrap()
                        .starts_with("nomd hook --harness codex "),
                    "{event}"
                );
            }
        }
        // Again: nothing; with a command trigger, only Bash's group, which
        // stays when the install runs without one.
        let before = file.clone();
        assert_eq!(install_hooks(&mut file, false).unwrap(), added(0));
        assert_eq!(file, before);
        assert_eq!(install_hooks(&mut file, true).unwrap(), added(1));
        assert_eq!(file["hooks"]["PreToolUse"][1]["matcher"], "Bash");
        let with_bash = file.clone();
        assert_eq!(install_hooks(&mut file, true).unwrap(), added(0));
        assert_eq!(install_hooks(&mut file, false).unwrap(), added(0));
        assert_eq!(file, with_bash);
    }

    /// nomd's handler of `event` as a user may write it: with spacing of
    /// their own and options nomd does not write.
    fn mine(event: &str) -> serde_json::Value {
        json!({"type": "command", "command": format!(" nomd  hook --harness codex {event}"),
               "timeout": 9, "statusMessage": "nomd"})
    }

    /// Review of 5ccdc59 (#649): nomd's hook already there is read by what
    /// Codex runs it for, its matcher read as Codex reads one, and kept as
    /// it is where it runs for what nomd needs: under a matcher wider than
    /// nomd's, the same, or one that takes nomd's in (`Bash|mcp__nomd__.*`,
    /// with no rule asking for Bash: its hook before Bash stays), with its
    /// options. Only what it leaves out is added, never where it runs: a
    /// group of nomd's matcher where it runs for none of it, one of the
    /// names left out where it runs for some. UserPromptSubmit and Stop
    /// run whatever their matcher, even one that is no expression.
    #[test]
    fn nomds_hook_is_kept_where_it_runs_and_completed_where_not() {
        let mut base = json!({});
        install_hooks(&mut base, true).unwrap();
        let tools = nomd_tools();
        assert!(tools.len() > 20 && tools.iter().all(|t| t.starts_with("mcp__nomd__")));
        let others: Vec<&str> = tools
            .iter()
            .map(String::as_str)
            .filter(|t| !matches!(*t, "mcp__nomd__show" | "mcp__nomd__todo"))
            .collect();
        let others = others.join("|");
        let none: Option<&str> = None;
        // The event, the user's matcher of nomd's hook, whether a rule has
        // a command trigger, and the matchers of the groups added.
        type Case<'a> = (&'a str, Option<&'a str>, bool, &'a [Option<&'a str>]);
        let cases: &[Case] = &[
            // The review's: with no command trigger, and with one.
            ("PreToolUse", Some("Bash|mcp__nomd__.*"), false, &[]),
            ("PreToolUse", Some("Bash|mcp__nomd__.*"), true, &[]),
            ("PreToolUse", Some("*"), true, &[]),
            ("PreToolUse", Some(""), true, &[]),
            ("PreToolUse", none, true, &[]),
            ("PreToolUse", Some(".*"), true, &[]),
            ("PreToolUse", Some("^(Bash|mcp__nomd__.+)$"), true, &[]),
            ("PreToolUse", Some("mcp__.*"), false, &[]),
            ("PreToolUse", Some("mcp__.*"), true, &[Some("Bash")]),
            ("PreToolUse", Some("Bash"), false, &[Some("mcp__nomd__.*")]),
            (
                "PreToolUse",
                Some("bash|BASH"),
                true,
                &[Some("mcp__nomd__.*"), Some("Bash")],
            ),
            (
                "PreToolUse",
                Some("mcp__nomd__show|mcp__nomd__todo"),
                false,
                &[Some(others.as_str())],
            ),
            ("SessionStart", none, false, &[]),
            ("SessionStart", Some("*"), false, &[]),
            (
                "SessionStart",
                Some("startup|resume|clear|compact|fork|new"),
                false,
                &[],
            ),
            (
                "SessionStart",
                Some("^(?:startup|resume|clear|compact|fork)$"),
                false,
                &[],
            ),
            (
                "SessionStart",
                Some("startup"),
                false,
                &[Some("resume|clear|compact|fork")],
            ),
            (
                "SessionStart",
                Some("^(startup|resume)$"),
                false,
                &[Some("clear|compact|fork")],
            ),
            ("SessionStart", Some("start"), false, &[Some(START_MATCHER)]),
            (
                "SessionStart",
                Some("(startup"),
                false,
                &[Some(START_MATCHER)],
            ),
            ("Stop", Some("anything"), false, &[]),
            ("UserPromptSubmit", Some("(no expression"), false, &[]),
            ("SessionEnd", Some("other"), false, &[]),
            ("SessionEnd", Some("o.*"), false, &[]),
            ("SessionEnd", Some("logout"), false, &[none]),
            ("SubagentStart", Some(".*"), false, &[]),
            ("SubagentStart", Some("$"), false, &[]),
            ("SubagentStart", Some("(?s)^.*$"), false, &[]),
            ("SubagentStop", Some("^"), false, &[]),
        ];
        for &(event, matcher, shell, more) in cases {
            let at = Harness::Codex
                .events()
                .into_iter()
                .find(|e| e.name() == event)
                .unwrap();
            let mut group = json!({"hooks": [mine(at.arg())]});
            if let Some(m) = matcher {
                group["matcher"] = json!(m);
            }
            let mut file = base.clone();
            file["hooks"][event] = json!([group.clone()]);
            let done = install_hooks(&mut file, shell).unwrap();
            let case = format!("{event} {matcher:?} {shell}");
            assert_eq!(done, added(more.len()), "{case}: {file:#}");
            let groups = file["hooks"][event].as_array().unwrap();
            assert_eq!(groups[0], group, "{case}");
            assert_eq!(groups.len(), 1 + more.len(), "{case}: {groups:?}");
            for (g, m) in groups[1..].iter().zip(more) {
                assert_eq!(g.get("matcher").and_then(|m| m.as_str()), *m, "{case}");
                assert_eq!(g["hooks"], json!([handler(at)]), "{case}");
            }
            for other in Harness::Codex.events() {
                if other != at {
                    assert_eq!(file["hooks"][other.name()], base["hooks"][other.name()]);
                }
            }
            let right = file.clone();
            assert_eq!(install_hooks(&mut file, shell).unwrap(), added(0), "{case}");
            assert_eq!(file, right, "{case}");
        }

        // A matcher of names that are not all words: an expression, each
        // name matched whole.
        let m = names_matcher(&["a-b", "c"]);
        assert_eq!(m, "^(?:a\\-b|c)$");
        let m = Matcher::of(&json!({ "matcher": m }));
        assert!(m.matches("a-b") && m.matches("c"));
        assert!(!m.matches("xa-b") && !m.matches("cc"));
        assert!(!Matcher::of(&json!({"matcher": 1})).matches("Bash"));
        assert!(Matcher::of(&json!({"matcher": null})).matches("Bash"));
    }

    /// Review of 8739e19 (#649): a SubagentStart or SubagentStop of nomd's
    /// under matchers of a few agent types, in groups of its own or with
    /// the user's hooks, each with options of its own: every group stays
    /// where it is, as it is (Codex keys a hook's trust by the indexes of
    /// its group and handler), and one group is added at the end, for every
    /// type but those ([`all_but`]), with nomd's options: each subagent runs
    /// nomd's hook once, the types of the user's groups with theirs. A
    /// matcher Codex does not load covers nothing. Under a regular
    /// expression of the user's that does not match every type, nothing is
    /// added and the event is said. Then a run changes nothing.
    #[test]
    fn a_subagent_hook_of_a_few_types_gets_a_group_for_the_others() {
        let theirs = json!({"type": "command", "command": "theirs"});
        let mut nomds_30 = mine("subagent-start");
        nomds_30["timeout"] = json!(30);
        let start = json!([
            {"matcher": "worker", "hooks": [mine("subagent-start")]},
            {"matcher": "explorer", "hooks": [theirs.clone(), nomds_30]},
            {"matcher": "default", "hooks": [theirs.clone()]},
            {"matcher": "(bad", "hooks": [mine("subagent-start")]},
        ]);
        let stop = json!([
            {"matcher": "work.*", "hooks": [mine("subagent-stop")]},
            {"matcher": "explorer", "hooks": [theirs]},
        ]);
        let mut file = json!({"hooks": {"SubagentStart": start, "SubagentStop": stop}});
        let done = install_hooks(&mut file, false).unwrap();
        assert_eq!(
            done,
            Installed {
                added: 6,
                partial: vec!["SubagentStop"]
            },
            "{file:#}"
        );
        let groups = file["hooks"]["SubagentStart"].as_array().unwrap();
        assert_eq!(groups.len(), 5, "{groups:#?}");
        assert_eq!(groups[..4], start.as_array().unwrap()[..]);
        assert_eq!(groups[4]["hooks"], json!([handler(Event::SubagentStart)]));
        let m = groups[4]["matcher"].as_str().unwrap();
        assert_eq!(m, all_but(&["worker", "explorer"]));
        let m = Matcher::of(&groups[4]);
        for t in ["default", "my-agent 2.é", "workers", "explore", ""] {
            assert!(m.matches(t), "{t}");
        }
        assert!(!m.matches("worker") && !m.matches("explorer"));
        assert_eq!(file["hooks"]["SubagentStop"], stop);

        let right = file.clone();
        assert_eq!(
            install_hooks(&mut file, true).unwrap(),
            Installed {
                added: 1,
                partial: vec!["SubagentStop"]
            }
        );
        assert_eq!(
            file["hooks"]["SubagentStart"],
            right["hooks"]["SubagentStart"]
        );
        assert_eq!(file["hooks"]["SubagentStop"], stop);

        // Only under a matcher Codex does not load: a group for all.
        let mut file = json!({"hooks": {"SubagentStop": [
            {"matcher": "(bad", "hooks": [mine("subagent-stop")]},
        ]}});
        install_hooks(&mut file, false).unwrap();
        let groups = file["hooks"]["SubagentStop"].as_array().unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[1], json!({"hooks": [handler(Event::SubagentStop)]}));
    }

    /// Review of b6794c0 (#649): a SubagentStart or SubagentStop of nomd's
    /// under a regular expression that matched four names taken as samples
    /// of every type was taken to run for every subagent: under
    /// `^(?:default|explorer|worker|my-.*)$` a custom agent `reviewer` got
    /// no hook of nomd's and `init` said nothing. Now that is told by the
    /// expression's structure: there nothing is added (a group for the
    /// others would run nomd's hook twice for some) and the event is said.
    /// The same when the group of names of a type is taken out after nomd
    /// added the one for every other type, or one more is put beside them:
    /// that group, the same names' alone, runs nomd's hook once for every
    /// type, and is left as it is with no word.
    #[test]
    fn a_subagent_hook_under_an_expression_is_complete_only_by_its_structure() {
        let partial = |event: &'static str| Installed {
            added: 0,
            partial: vec![event],
        };
        // The review's: the expression matches the four names, not reviewer.
        let review = "^(?:default|explorer|worker|my-.*)$";
        let re = regex::Regex::new(review).unwrap();
        assert!(
            ["default", "explorer", "worker", "my-agent 2.é"]
                .iter()
                .all(|t| re.is_match(t))
        );
        assert!(!re.is_match("reviewer"));
        let group = json!({"matcher": review, "hooks": [mine("subagent-start")]});
        let mut file = json!({"hooks": {"SubagentStart": [group.clone()]}});
        assert_eq!(
            install_hooks(&mut file, false).unwrap(),
            Installed {
                added: 6,
                partial: vec!["SubagentStart"]
            }
        );
        assert_eq!(file["hooks"]["SubagentStart"], json!([group]));
        let right = file.clone();
        assert_eq!(
            install_hooks(&mut file, false).unwrap(),
            partial("SubagentStart")
        );
        assert_eq!(file, right);

        // A group of names, then the one nomd adds for every other type.
        let reviewer = json!({"matcher": "reviewer", "hooks": [mine("subagent-stop")]});
        let mut file = json!({"hooks": {"SubagentStop": [reviewer.clone()]}});
        let done = install_hooks(&mut file, false).unwrap();
        assert_eq!(done.partial, Vec::<&str>::new());
        let groups = file["hooks"]["SubagentStop"].as_array().unwrap().clone();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[1]["matcher"], all_but(&["reviewer"]));
        let once = file.clone();
        let mut again = file.clone();
        assert_eq!(install_hooks(&mut again, false).unwrap(), added(0));
        assert_eq!(again, once);
        // The group of reviewer taken out: reviewer has no hook of nomd's.
        let mut taken = json!({"hooks": {"SubagentStop": [groups[1].clone()]}});
        let before = taken.clone();
        assert_eq!(
            install_hooks(&mut taken, false).unwrap().partial,
            ["SubagentStop"]
        );
        assert_eq!(
            taken["hooks"]["SubagentStop"],
            before["hooks"]["SubagentStop"]
        );
        // One more group of names beside them: tester runs it twice.
        let mut more = once.clone();
        more["hooks"]["SubagentStop"]
            .as_array_mut()
            .unwrap()
            .push(json!({"matcher": "tester", "hooks": [mine("subagent-stop")]}));
        let before = more.clone();
        assert_eq!(
            install_hooks(&mut more, false).unwrap().partial,
            ["SubagentStop"]
        );
        assert_eq!(
            more["hooks"]["SubagentStop"],
            before["hooks"]["SubagentStop"]
        );
        // The same names in two groups, in another order: the same one.
        let mut split = json!({"hooks": {"SubagentStart": [
            {"matcher": "worker|explorer", "hooks": [mine("subagent-start")]},
        ]}});
        install_hooks(&mut split, false).unwrap();
        let mut split = json!({"hooks": {"SubagentStart": [
            {"matcher": "explorer", "hooks": [mine("subagent-start")]},
            {"matcher": "worker|explorer", "hooks": [mine("subagent-start")]},
            split["hooks"]["SubagentStart"][1].clone(),
        ]}});
        let before = split.clone();
        install_hooks(&mut split, false).unwrap();
        assert_eq!(
            split["hooks"]["SubagentStart"],
            before["hooks"]["SubagentStart"]
        );
        // Two expressions of every type: nothing, as one.
        let mut two = json!({"hooks": {"SubagentStart": [
            {"matcher": "worker", "hooks": [mine("subagent-start")]},
            {"matcher": ".*", "hooks": [mine("subagent-start")]},
        ]}});
        let before = two.clone();
        install_hooks(&mut two, false).unwrap();
        assert_eq!(
            two["hooks"]["SubagentStart"],
            before["hooks"]["SubagentStart"]
        );
    }

    /// Review of 8739e19 (#649): a handler's command is the one Codex runs
    /// on this system: on Windows its `commandWindows` (or
    /// `command_windows`) when it has one, elsewhere its `command`. So on
    /// Windows a `commandWindows` of nomd's under a `command` of a Unix
    /// script runs nomd's hook before `Bash`, and nothing is added for it
    /// (Codex would run both); a `command` of nomd's under a
    /// `commandWindows` of another does not, and nomd's goes in.
    #[test]
    fn the_command_is_the_one_codex_runs_here() {
        let nomds = "nomd hook --harness codex pre-tool-use";
        let both = |command: &str, windows: serde_json::Value| json!({"type": "command", "command": command, "commandWindows": windows});
        let unix = both("./hook.sh", json!(nomds));
        assert_eq!(command_on(&unix, true), Some(nomds));
        assert_eq!(command_on(&unix, false), Some("./hook.sh"));
        let other = both(nomds, json!("other.cmd"));
        assert_eq!(command_on(&other, true), Some("other.cmd"));
        assert_eq!(command_on(&other, false), Some(nomds));
        let null = both(nomds, serde_json::Value::Null);
        assert_eq!(command_on(&null, true), Some(nomds));
        let alias = json!({"type": "command", "command": "x", "command_windows": nomds});
        assert_eq!(command_on(&alias, true), Some(nomds));
        assert_eq!(command_on(&alias, false), Some("x"));

        for (handler, runs_here) in [(unix, cfg!(windows)), (other, !cfg!(windows))] {
            let bash = json!({"matcher": "^Bash$", "hooks": [handler]});
            let mut file = json!({"hooks": {"PreToolUse": [bash.clone()]}});
            install_hooks(&mut file, true).unwrap();
            let groups = file["hooks"]["PreToolUse"].as_array().unwrap();
            assert_eq!(groups[0], bash);
            let matchers: Vec<&str> = groups[1..]
                .iter()
                .map(|g| g["matcher"].as_str().unwrap())
                .collect();
            if runs_here {
                assert_eq!(matchers, ["mcp__nomd__.*"], "{bash}");
            } else {
                assert_eq!(matchers, ["mcp__nomd__.*", "Bash"], "{bash}");
            }
        }
    }

    /// Another's hooks and fields stay; a nomd hook written with other
    /// spacing is nomd's; one of Claude Code's form is not Codex's.
    #[test]
    fn the_hooks_merge_into_what_is_there() {
        let mut file = json!({
            "description": "the team's",
            "hooks": {
                "Stop": [{"hooks": [{"type": "command", "command": "  nomd  hook --harness codex stop "}]}],
                "SessionStart": [{"matcher": "startup", "hooks": [{"type": "command", "command": "echo hi"}]}],
                "PostToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "lint"}]}],
                "PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "nomd hook pre-tool-use"}]}]
            }
        });
        assert_eq!(install_hooks(&mut file, true).unwrap(), added(7));
        assert_eq!(file["description"], "the team's");
        assert_eq!(file["hooks"]["Stop"].as_array().unwrap().len(), 1);
        assert_eq!(
            file["hooks"]["PostToolUse"][0]["hooks"][0]["command"],
            "lint"
        );
        let start = file["hooks"]["SessionStart"].as_array().unwrap();
        assert_eq!(start.len(), 2);
        assert_eq!(start[0]["hooks"][0]["command"], "echo hi");
        assert_eq!(start[0]["matcher"], "startup");
        assert_eq!(start[1]["matcher"], START_MATCHER);
        let pre = file["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(pre.len(), 3);
        assert_eq!(pre[0]["hooks"][0]["command"], "nomd hook pre-tool-use");
        for bad in [
            json!([]),
            json!({"hooks": []}),
            json!({"hooks": {"Stop": {}}}),
        ] {
            assert!(install_hooks(&mut bad.clone(), false).is_err(), "{bad}");
        }
    }
}
