//! What each event of a session's does in its database, once open: a method of
//! [`Run`] for each. What `handle` does before (which database, the
//! compactions marked) and after (the log, the checks of a start) is the same
//! for all.

use std::path::PathBuf;
use std::time::{Instant, SystemTime};

use anyhow::Result;
use nomd_core::context::{DEFAULT_COUNTER, PROMPT_BUDGET, Piece, START_BUDGET, START_CHARS};
use nomd_core::draft::Activity;
use nomd_core::session_log::{COMMITS_MAX, CallMark, CallVia, JudgeRun, NewCall};
use nomd_core::{Store, git, secrets};
use serde_json::json;

use super::Event;
use super::input::Input;
use super::notes::{
    STOP_REASON, attention, judge_failed, maintenance, owner_notice, subagent_guide,
};
use super::outcome::{GIT_CUT_SHORT, context_output};
use super::start_marks::{Decided, StartMark};
use super::starts::{LATE_START, TOLD_START, UNDECIDED_START, gate, missed_start, wait_for_start};
use crate::harness::Harness;
use crate::relevance;
use crate::summary;

/// A hook of `event` at work in the database of its session.
pub(super) struct Run<'a> {
    pub(super) event: Event,
    pub(super) harness: Harness,
    /// The harness's id of the session.
    pub(super) session: &'a str,
    pub(super) input: &'a Input,
    pub(super) store: Store,
    /// The database's path, and whether it was given with --db/NOMD_DB.
    pub(super) db: PathBuf,
    pub(super) explicit: bool,
    /// The folder git is read in (#261).
    pub(super) dir: PathBuf,
    /// The token of the compaction the hook runs after.
    pub(super) compaction: Option<String>,
    /// When the hook started, and the same by the clock the session's hooks
    /// share (#700).
    pub(super) began: Instant,
    pub(super) began_at: SystemTime,
    pub(super) entry: Entry,
    /// Whether the message says that the session's start did not come (#707).
    pub(super) missed_start: bool,
}

/// The hook's entry in the session's log (#499): its name, what it was given,
/// the commits it saw and what the relevance judge did.
pub(super) struct Entry {
    name: String,
    args: Option<String>,
    commits: Option<String>,
    judge: Option<JudgeRun>,
}

impl Entry {
    /// That of a hook of `event`, with nothing more to say of it yet.
    pub(super) fn of(event: Event) -> Self {
        Entry {
            name: event.name().to_owned(),
            args: None,
            commits: None,
            judge: None,
        }
    }
}

impl Run<'_> {
    /// Records the hook in the session's log, as started at `mark`.
    pub(super) fn log(&mut self, mark: &CallMark) {
        let mut call = NewCall::new(CallVia::Hook, &self.entry.name);
        call.args = self.entry.args.as_deref();
        call.commits = self.entry.commits.as_deref();
        call.judge = self.entry.judge.as_ref();
        if let Err(e) = self.store.log_call(mark, &call) {
            eprintln!("nomd: recording the hook in the session's log: {e}");
        }
    }

    /// Puts what the hook sees in the session's draft, and says which files
    /// changed: the message's context takes them from here instead of a second
    /// `git status` (#420). The commits HEAD moved by since the session's
    /// previous hook go into the entry of the log (#499). `between`: the hook
    /// can run between the session's turns, so what moved since its last hook
    /// with no turn open is left out (#222, #262); the Stop hook ends a turn,
    /// and what moved before it is the session's.
    fn note(&mut self, prompt: Option<&str>, between: bool) -> Result<Vec<String>> {
        // Only one the summarizer can read (`summary.rs`): another harness's
        // session that ends without a handoff keeps its draft as one.
        let transcript = self
            .input
            .transcript_path
            .as_deref()
            .filter(|_| self.harness.claude_transcript());
        let dir = &self.dir;
        // Three git processes, side by side (#706): most of the Stop hook.
        // The branch too: HEAD counts for the session's branch only while
        // it is on it (#266).
        let (files, head, amended) = std::thread::scope(|s| {
            let files = s.spawn(|| git::changed_files(dir));
            let amended = s.spawn(|| git::amended_from(dir));
            let head = git::head_and_branch(dir);
            let done = "reading git does not panic";
            (files.join().expect(done), head, amended.join().expect(done))
        });
        if git::cut_short() {
            eprintln!("nomd: {GIT_CUT_SHORT}");
            self.store.note_without_git(prompt, transcript)?;
            return Ok(Vec::new());
        }
        let before = match self.store.actor().session_id {
            Some(id) => self.store.get_session(id)?.and_then(|s| s.commit_hash),
            None => None,
        };
        if let (Some(before), Some((head, _))) = (&before, &head)
            && before != head
        {
            let moves = git::head_moves(dir, before, head, COMMITS_MAX);
            self.entry.commits = Some(moves.join("\n"));
        }
        let seen = Activity {
            prompt,
            files: &files,
            head: head.as_ref().map(|(c, _)| c.as_str()),
            branch: head.as_ref().and_then(|(_, b)| b.as_deref()),
            transcript,
        };
        if between {
            self.store.note_idle(&seen)?;
        }
        self.store.note_activity(&seen)?;
        if let Some((h, _)) = &head {
            self.store.note_amend(h, &amended)?;
        }
        Ok(files)
    }

    /// SessionStart: the session opened, or gone on with, and its start,
    /// unless the first message waited for it no more; `mark` says that it
    /// runs (#700).
    pub(super) fn session_start(&mut self, mark: Option<&StartMark>) -> Result<Option<String>> {
        let opener = self.harness.hook_opener();
        self.store.open_session(Some(self.session), opener)?;
        let source = self.input.source.as_deref();
        if let Some(s) = source {
            self.entry.name = format!("SessionStart {s}");
        }
        self.store.set_context_via(&self.entry.name);
        // This compaction's window: opened on opening the database,
        // by its mark, or before by another hook that took it; here
        // when the mark could not be made, or the session did not
        // exist yet. Once whichever (`Store::take_compaction`).
        if let Some(token) = &self.compaction {
            self.store.take_compaction(self.session, token)?;
        }
        // A session or a window that is new had no message before
        // this start's process.
        let new_session = matches!(source, Some("startup" | "clear" | "fork"));
        self.note(None, true)?;
        // First: it closes dead sessions, whose drafts become handoffs
        // this start then shows. What it writes is signed by no session:
        // not this one's work (#285).
        let mut notes = maintenance(&mut self.store, &self.db, &self.dir);
        if git::cut_short() {
            notes.push(GIT_CUT_SHORT.to_owned());
        }
        let attention = attention(&notes);
        // Sessions that ended without a handoff and were never summarized
        // (dead ones, or the summary did not start). Before the context: once
        // it is recorded, only its output is left to the hook (and its log).
        if let Ok(due) = self.store.sessions_to_summarize() {
            summary::spawn(&self.db, &due);
        }
        // A new process: the turn an earlier one left open ended. Not one
        // opened since this start began: its message came while it ran, and
        // its turn is that message's and the Stop hook's to open and end,
        // whatever this start decides below (#700, #716). In a new session any
        // turn is of such a message, even one that ran before this hook did. A
        // compaction can come in the middle of a turn.
        if !new_session && self.compaction.is_none() {
            self.store.close_turn_before(self.began_at)?;
        }
        // Whether it gives its context, decided against the session's message
        // hook waiting for it (#700): the first to make the start's decision
        // decides. Late, the message hook waits no more, and Claude Code would
        // hold this start back to the next turn, when what it says is old:
        // nothing is built, recorded as given or given, its notes included,
        // and `todo` brings the start as it is then.
        gate("start-decides", true);
        let decided = mark.map_or(Decided::Give, StartMark::decide);
        let text = match decided {
            Decided::Give => self.start_text(new_session, &attention)?,
            Decided::Late | Decided::Failed => None,
        };
        let Some(text) = text else {
            if !attention.is_empty() {
                eprintln!("nomd: this start gave nothing, so not this either:\n{attention}");
            }
            let why = match decided {
                Decided::Late => LATE_START,
                Decided::Failed => UNDECIDED_START,
                Decided::Give => TOLD_START,
            };
            self.entry.args = Some(why.to_owned());
            return Ok(None);
        };
        Ok(context_output(self.event, &text))
    }

    /// The start's context and, after it, what needs `attention`, recorded as
    /// given in one transaction (#700): both, or nothing, if any of it fails;
    /// and nothing goes out then either. A start that recorded its guide and
    /// never wrote it would keep the next message from saying it did not come.
    /// `None` when a message already said so (#707).
    fn start_text(&mut self, new_session: bool, attention: &str) -> Result<Option<String>> {
        let compact = self.compaction.is_some();
        let began_at = self.began_at;
        // The notes go in the same text as the context, which must stay
        // under the harness's limit, in its measure (#244, #649): the
        // context gets what they leave.
        let limit = self.harness.hook_limit();
        let chars = START_CHARS.saturating_sub(limit.len(attention) + "nomd:\n".len());
        let text = self.store.atomically(|store| {
            // The message hook found no start running (this one had no mark,
            // or had not made it yet) and told the conversation it did not
            // come, sending it to `todo` (#707): late as one it waited for no
            // more. In the same transaction as what it records, and the
            // message hook tells it in one too: either this start records its
            // guide first, and the message does not tell, or the message tells
            // first, and this start records nothing as given, which `todo`
            // then brings as it is. In a new session (startup, clear, Codex's
            // fork) or a compaction's new window any notice was told while
            // this start ran, however long it took to get here. A resumed one
            // (or one that does not say what it is) may have been told by a
            // message of an earlier run: only a notice since this start began
            // is about it.
            let told = if new_session || compact {
                store.text_given(Piece::MissedStart)?
            } else {
                store.missed_start_since(began_at)?
            };
            if told {
                return Ok(None);
            }
            // The session started before and its conversation still has that
            // start (a resume): its guide in the current epoch. Not after a
            // compaction, this one or one whose start failed, which the marks
            // taken on opening already counted (#449). Read in the transaction
            // that records this start: another of the session's that ran
            // beside it may have given its own since this one opened the
            // session (#740).
            let again = !compact && store.guide_given()?;
            let counter = &DEFAULT_COUNTER;
            let mut text = store
                .context_start_within(again, START_BUDGET, chars, limit, counter)?
                .text;
            if !attention.is_empty() {
                let mut more = String::new();
                if text.is_empty() {
                    more.push_str("nomd:\n");
                }
                more.push_str(attention);
                store.record_text("start", Piece::Verify, None, &more, counter)?;
                text.push_str(&more);
            }
            Ok(Some(text))
        })?;
        Ok(text)
    }

    /// UserPromptSubmit: what the message points at, after the start or the
    /// guide its conversation lacks.
    pub(super) fn message(&mut self) -> Result<Option<String>> {
        let harness = self.harness;
        self.store
            .open_session(Some(self.session), harness.hook_opener())?;
        self.store.set_context_via(self.event.name());
        // A key the user pasted goes nowhere from here: not into the
        // database, not to the relevance judge (#169; the context
        // masks again for callers that give it raw, #389).
        let prompt = self.input.prompt.as_deref().unwrap_or_default();
        let prompt = secrets::mask(prompt).into_owned();
        // In a subagent's conversation, the message is what the agent that
        // started it wrote: its context goes to that conversation, which
        // SubagentStart opened, and it is not the session's last request.
        let subagent = self
            .input
            .agent_id
            .clone()
            .filter(|_| harness.runs_for_subagents(self.event));
        let of_subagent = subagent.is_some();
        if of_subagent {
            self.store.set_agent(subagent);
        }
        let auto = harness.automatic(&prompt);
        let request = !auto && !of_subagent;
        // When the relevance judge must have answered, by the clock
        // from the hook's start, whatever came before it (#700).
        let judge_by = relevance::deadline(self.began);
        // The session's starts still running are waited for (#700). The wait
        // leaves the judge its least. A subagent's conversation starts with
        // SubagentStart's guide, not the session's start.
        let latest = judge_by.checked_sub(relevance::JUDGE_MIN);
        let giving = request && wait_for_start(self.session, latest.unwrap_or(self.began));
        // A turn starts, or goes on if the last one never reached the
        // Stop hook (#263): what moved before it, with none open, is
        // not the session's (#222).
        let changed = self.note(request.then_some(prompt.as_str()), true)?;
        self.entry.args = Some(prompt.clone());
        self.store.set_turn_open(true)?;
        if auto {
            return Ok(None);
        }
        // Recorded before the message's context, as it goes before it.
        let mut text = if of_subagent {
            self.missing_guide()?
        } else {
            self.missing_start(giving)?
        };
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        let judge = relevance::from_env_by(judge_by);
        let ctx = self.store.context_prompt_with(
            &prompt,
            &changed,
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
            judge.as_deref(),
        )?;
        text.push_str(&ctx.text);
        self.entry.judge = Some(JudgeRun::of(&ctx, judge.is_some()));
        if let Some(why) = &ctx.judge_declined {
            eprintln!("nomd: {why}, so it went without it and nothing was left out");
        }
        // The judge failed: the conversation is told once, and the
        // failure is recorded (#291).
        if let Some(e) = &ctx.judge_error {
            eprintln!("nomd: the relevance judge failed, nothing was left out: {e}");
            if !self.store.text_given(Piece::JudgeFailed)? {
                let line = judge_failed(e);
                let piece = Piece::JudgeFailed;
                self.store
                    .record_text("prompt", piece, None, &line, &DEFAULT_COUNTER)?;
                text.push_str(&line);
            }
        }
        Ok(context_output(self.event, &text))
    }

    /// The guide a subagent's message brings its conversation, if it lacks it
    /// ([`Harness::message_brings_guide`]).
    fn missing_guide(&mut self) -> Result<String> {
        if !self.harness.message_brings_guide() || self.store.guide_given()? {
            return Ok(String::new());
        }
        self.give_subagent_guide()
    }

    /// The start a message brings its conversation, if it lacks it, or the
    /// notice that it did not come ([`missed_start`]). `giving`: a start still
    /// runs that decided to give its context.
    fn missing_start(&mut self, giving: bool) -> Result<String> {
        // That start still builds it and records it as given, and Claude Code
        // gives it a turn late. Told now that it did not come, the
        // conversation would find in `todo` what it records as given (#707).
        if giving {
            eprintln!(
                "nomd: this session's start was still giving its context when the message \
                 stopped waiting for it: it comes a turn late"
            );
            return Ok(String::new());
        }
        // No start runs after a compaction (Kimi Code, #650): the message
        // brings it, whole. Read and recorded in one transaction, as below:
        // a start that comes after finds its guide given.
        if self.harness.message_brings_start() {
            let limit = self.harness.hook_limit();
            return Ok(self.store.atomically(|store| {
                if store.guide_given()? {
                    return Ok(String::new());
                }
                let counter = &DEFAULT_COUNTER;
                Ok(store
                    .context_start_within(false, START_BUDGET, START_CHARS, limit, counter)?
                    .text)
            })?);
        }
        // Read and recorded in one transaction (#707): a start that records
        // its guide between the two would count as given what the notice says
        // did not come. A start that gets to record its context after the
        // notice finds it there and records nothing.
        let (dir, harness) = (&self.dir, self.harness);
        let found = (!self.explicit).then_some(self.db.as_path());
        let notice = self.store.atomically(|store| {
            let notice = missed_start(store, dir, found, harness)?;
            if let Some(line) = notice {
                store.tell_missed_start(line, &DEFAULT_COUNTER)?;
            }
            Ok(notice)
        })?;
        self.missed_start = notice.is_some();
        Ok(notice.unwrap_or_default().to_owned())
    }

    /// Stop: the turn ends, or goes on for the session's handoff.
    pub(super) fn stop(&mut self) -> Result<Option<String>> {
        if self.store.attach_session(self.session)?.is_none() {
            return Ok(None);
        }
        self.note(None, false)?;
        // What the turn left waiting on the owner (#554): shown to
        // them, without holding the turn.
        let asked = owner_notice(&self.store.asked_since_stop()?);
        if self.input.stop_hook_active || !self.store.needs_handoff()? {
            // The turn ends. Asking for the handoff keeps it open: the
            // agent goes on, and the Stop hook runs again.
            self.store.set_turn_open(false)?;
            return Ok(asked.map(|m| json!({ "systemMessage": m }).to_string()));
        }
        self.give("stop", Piece::Stop, STOP_REASON)?;
        let mut out = self.harness.keep_turn_open(STOP_REASON);
        if let Some(m) = asked {
            out["systemMessage"] = json!(m);
        }
        Ok(Some(out.to_string()))
    }

    /// PreCompact: what the compaction's summary is told. Plain stdout: Claude
    /// Code adds it to the summary's instructions.
    pub(super) fn pre_compact(&mut self) -> Result<Option<String>> {
        if self.store.attach_session(self.session)?.is_none() {
            return Ok(None);
        }
        // Manual between turns, automatic in the middle of one.
        self.note(None, true)?;
        let Some(text) = self.store.compact_instructions()? else {
            return Ok(None);
        };
        self.give("compact", Piece::Compact, &text)?;
        Ok(Some(text.trim_end().to_owned()))
    }

    /// SubagentStart: the guide a subagent's conversation starts with.
    pub(super) fn subagent_start(&mut self) -> Result<Option<String>> {
        if self.store.attach_session(self.session)?.is_none() {
            return Ok(None);
        }
        let (agent, kind) = (&self.input.agent_id, &self.input.agent_type);
        self.store.set_agent(agent.clone());
        self.entry.args.clone_from(kind);
        // Its id recorded as the origin of its calls, in the folder it works
        // in (#651).
        if let Some(agent) = agent
            && self.harness.subagent_is_session()
        {
            let dir = self.dir.to_string_lossy();
            self.store
                .record_call(agent, Some(agent), kind.as_deref(), Some(&dir))?;
        }
        let guide = self.give_subagent_guide()?;
        Ok(context_output(self.event, &guide))
    }

    /// SubagentStop: the claims the subagent still holds, released.
    pub(super) fn subagent_stop(&mut self) -> Result<Option<String>> {
        if self.store.attach_session(self.session)?.is_none() {
            return Ok(None);
        }
        let (agent, kind) = (&self.input.agent_id, &self.input.agent_type);
        if let Some(agent) = agent {
            self.store.end_agent(agent)?;
        }
        self.store.set_agent(agent.clone());
        self.entry.args.clone_from(kind);
        Ok(None)
    }

    /// SessionEnd: the session ended, and its draft summarized if it left no
    /// handoff.
    pub(super) fn session_end(&mut self) -> Result<Option<String>> {
        let Some(id) = self.store.attach_session(self.session)? else {
            return Ok(None);
        };
        self.note(None, true)?;
        self.store.set_turn_open(false)?;
        // Kept as the hooks' end: an MCP server that found the session open an
        // instant before does not reopen it (review of 650dd97, #644).
        let head = git::head_commit(&self.dir);
        self.store.end_session_by_hook(head.as_deref())?;
        if self.store.sessions_to_summarize()?.contains(&id) {
            summary::spawn(&self.db, &[id]);
        }
        Ok(None)
    }

    /// PostCompact: the new context window, taken on opening the database, by
    /// its mark, or here when the mark could not be made.
    pub(super) fn post_compact(&mut self) -> Result<Option<String>> {
        if self.store.attach_session(self.session)?.is_none() {
            return Ok(None);
        }
        if let Some(token) = &self.compaction {
            self.store.take_compaction(self.session, token)?;
        }
        Ok(None)
    }

    /// Records `text`, the piece `piece`, as given to the conversation by this
    /// hook.
    fn give(&mut self, origin: &str, piece: Piece, text: &str) -> Result<()> {
        let via = Some(self.event.name());
        self.store
            .record_text(origin, piece, via, text, &DEFAULT_COUNTER)?;
        Ok(())
    }

    /// The guide of the subagent whose conversation this is, recorded as given
    /// to it.
    fn give_subagent_guide(&mut self) -> Result<String> {
        let guide = subagent_guide(&self.store)?;
        self.give("start", Piece::Guide, &guide)?;
        Ok(guide)
    }
}
