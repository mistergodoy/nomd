//! Claude Code hooks: `nomd hook <event>`, with the event's JSON on stdin.
//!
//! - `session-start`: opens (or resumes) the session under Claude Code's
//!   `session_id` and injects the start context; after a compaction the
//!   deduplication starts over.
//! - `prompt` (UserPromptSubmit): injects what the message points at. A
//!   broken database blocks the message (exit 2) instead of letting the
//!   agent work without its memory.
//! - `stop`: if the session wrote to the database after its last handoff,
//!   asks the agent for `record_session` before stopping.
//! - `session-end`: closes the session (time, commit) and releases its
//!   claims.
//!
//! Context goes out as `hookSpecificOutput.additionalContext`. Other
//! failures exit 1: Claude Code shows them and carries on.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context as _, Result, bail};
use clap::ValueEnum;
use nomd_core::context::{DEFAULT_COUNTER, PROMPT_BUDGET, START_BUDGET};
use nomd_core::verify::{Severity, VerifyOptions};
use nomd_core::{Actor, Store, db, git, location};
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Event {
    SessionStart,
    Prompt,
    Stop,
    SessionEnd,
}

impl Event {
    fn name(self) -> &'static str {
        match self {
            Event::SessionStart => "SessionStart",
            Event::Prompt => "UserPromptSubmit",
            Event::Stop => "Stop",
            Event::SessionEnd => "SessionEnd",
        }
    }

    /// Subcommand, as written in the hook settings.
    pub fn arg(self) -> &'static str {
        match self {
            Event::SessionStart => "session-start",
            Event::Prompt => "prompt",
            Event::Stop => "stop",
            Event::SessionEnd => "session-end",
        }
    }

    pub const ALL: [Event; 4] = [
        Event::SessionStart,
        Event::Prompt,
        Event::Stop,
        Event::SessionEnd,
    ];
}

/// The fields nomd reads; Claude Code sends more.
#[derive(Debug, Default, Deserialize)]
struct Input {
    session_id: Option<String>,
    cwd: Option<PathBuf>,
    /// SessionStart: startup, resume, clear, compact, fork.
    source: Option<String>,
    /// UserPromptSubmit.
    prompt: Option<String>,
    /// Stop: already continuing because of a stop hook.
    #[serde(default)]
    stop_hook_active: bool,
}

pub fn run(event: Event, db: Option<PathBuf>) -> ExitCode {
    match handle(event, db) {
        Ok(Some(out)) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Ok(None) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("nomd: {e:#}");
            // Only UserPromptSubmit blocks on failure: better than letting
            // the agent work without its memory, and the user sees why.
            ExitCode::from(if event == Event::Prompt { 2 } else { 1 })
        }
    }
}

fn handle(event: Event, db: Option<PathBuf>) -> Result<Option<String>> {
    let mut raw = String::new();
    std::io::stdin()
        .read_to_string(&mut raw)
        .context("reading the hook input")?;
    let input: Input = if raw.trim().is_empty() {
        Input::default()
    } else {
        serde_json::from_str(&raw).context("parsing the hook input")?
    };
    let cwd = match &input.cwd {
        Some(c) => c.clone(),
        None => std::env::current_dir().context("reading the current directory")?,
    };
    let Some(session) = input.session_id.as_deref().filter(|s| !s.trim().is_empty()) else {
        bail!("hook input has no session_id");
    };
    let mut store = open(&cwd, db)?;

    match event {
        Event::SessionStart => {
            store.start_session(Some(session))?;
            if input.source.as_deref() == Some("compact") {
                store.reset_context()?;
            }
            let mut text = store.context_start(START_BUDGET, &DEFAULT_COUNTER)?.text;
            let notes = maintenance(&mut store, &cwd);
            if !notes.is_empty() {
                if text.is_empty() {
                    text.push_str(
                        "nomd:
",
                    );
                }
                text.push_str(
                    "## needs attention (nomd verify)
",
                );
                for n in notes {
                    text.push_str(&format!(
                        "- {n}
"
                    ));
                }
            }
            Ok(context_output(event, &text))
        }
        Event::Prompt => {
            store.start_session(Some(session))?;
            let prompt = input.prompt.unwrap_or_default();
            let changed = git::changed_files(&cwd);
            let ctx = store.context_prompt(&prompt, &changed, PROMPT_BUDGET, &DEFAULT_COUNTER)?;
            Ok(context_output(event, &ctx.text))
        }
        Event::Stop => {
            if input.stop_hook_active || store.attach_session(session)?.is_none() {
                return Ok(None);
            }
            if !store.needs_handoff()? {
                return Ok(None);
            }
            Ok(Some(
                json!({
                    "decision": "block",
                    "reason": "nomd: this session changed the project database since its last \
                               handoff. Call the nomd tool record_session (what was done and the \
                               next step) before finishing. Do not write a handoff file.",
                })
                .to_string(),
            ))
        }
        Event::SessionEnd => {
            if store.attach_session(session)?.is_some() {
                store.end_session(git::head_commit(&cwd).as_deref())?;
            }
            Ok(None)
        }
    }
}

/// At session start: the daily backup, and a quick `verify --fix`. Returns
/// what the agent should know (problems left, branches to ask about).
/// Never fails the hook: a failure here becomes a note.
fn maintenance(store: &mut Store, cwd: &Path) -> Vec<String> {
    let mut notes = Vec::new();
    if let Err(e) = db::daily_backup(store.connection()) {
        notes.push(format!("daily backup failed: {e}"));
    }
    let repo = git::info(cwd).map(|g| g.toplevel);
    match store.verify(
        repo.as_deref(),
        VerifyOptions {
            full: false,
            fix: true,
        },
    ) {
        Ok(findings) => notes.extend(
            findings
                .into_iter()
                .filter(|f| !f.fixed && f.severity != Severity::Info)
                .map(|f| format!("{} [{}]: {}", f.severity, f.check, f.message)),
        ),
        Err(e) => notes.push(format!("verify failed: {e}")),
    }
    notes
}

fn open(cwd: &Path, db: Option<PathBuf>) -> Result<Store> {
    let path = match db {
        Some(p) if p.is_file() => p,
        Some(p) => bail!("{} does not exist; run `nomd init`", p.display()),
        None => location::find(cwd).with_context(|| {
            format!(
                "no nomd database for {}; run `nomd init` (or remove the nomd hooks)",
                cwd.display()
            )
        })?,
    };
    let (branch, worktree) = crate::location_of(cwd);
    let actor = Actor {
        session_id: None,
        branch,
        worktree,
    };
    Store::open(&path, actor).with_context(|| format!("opening {}", path.display()))
}

fn context_output(event: Event, text: &str) -> Option<String> {
    (!text.is_empty()).then(|| {
        json!({
            "hookSpecificOutput": {
                "hookEventName": event.name(),
                "additionalContext": text,
            }
        })
        .to_string()
    })
}

/// Hook settings for Claude Code, merged into the JSON object `settings`.
/// Existing nomd hooks are left alone; other hooks are kept. Returns how
/// many events were added.
pub fn install(settings: &mut serde_json::Value) -> Result<usize> {
    let Some(root) = settings.as_object_mut() else {
        bail!("the settings file is not a JSON object");
    };
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("\"hooks\" in the settings file is not a JSON object")?;
    let mut added = 0;
    for event in Event::ALL {
        let command = format!("nomd hook {}", event.arg());
        let groups = hooks
            .entry(event.name())
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .with_context(|| format!("hooks.{} is not a JSON array", event.name()))?;
        let present = groups.iter().any(|g| {
            g["hooks"].as_array().is_some_and(|hs| {
                hs.iter()
                    .any(|h| h["command"].as_str().is_some_and(|c| c.trim() == command))
            })
        });
        if !present {
            groups.push(json!({
                "hooks": [{ "type": "command", "command": command, "timeout": 30 }]
            }));
            added += 1;
        }
    }
    Ok(added)
}
