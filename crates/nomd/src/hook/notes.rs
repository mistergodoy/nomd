//! What the hooks say besides the context they build: to a subagent, to the
//! owner, at a start that found something to attend to.

use std::path::Path;

use nomd_core::Store;
use nomd_core::context::utf16_len;
use nomd_core::rounds::{Round, RoundKind};
use nomd_core::verify::Finding;

use super::compactions::take_compactions;

/// The most characters of the judge's error that go into
/// [`judge_failed`]'s line: a server's answer can be a whole page.
const JUDGE_ERROR_CHARS: usize = 300;

/// What the message hook says, after the message's context, the first
/// time in the conversation's epoch that the relevance judge fails (#291):
/// that nothing was filtered, why, and that every message waits for it to fail
/// until it is fixed or turned off. Without it the failure went unseen:
/// the mechanical selection looked like the judge's. Later failures go to
/// stderr and mark the entries (`judge_failed`), which `nomd stats`
/// counts. The reason is masked (#169) and kept to one line.
pub(super) fn judge_failed(error: &str) -> String {
    let reason = nomd_core::secrets::mask_cut(error, JUDGE_ERROR_CHARS);
    format!(
        "nomd: the relevance judge failed on this message ({reason}), so nothing was left out: \
         what only a text match or a changed file brought went in unfiltered. Tell the user: \
         until the judge is fixed or turned off (NOMD_RELEVANCE=off), every message it should \
         read waits for it to fail and gets the unfiltered selection; `nomd stats` counts the \
         messages it failed on.\n"
    )
}

/// What a subagent's conversation starts with (#150): where the memory
/// is, and what differs for a subagent. Short: a subagent often lives for
/// one task, and the agent that started it says what the task needs.
pub(super) const SUBAGENT_GUIDE: &str = "\
nomd: this project's memory (tasks, bugs, debts, decisions, notes, rules) lives in the nomd \
database. Use the nomd MCP tools (without them, the `nomd` CLI). You are a subagent: this \
conversation starts without the session's nomd context.
- `show` an item for its body; `search` before creating one: one already about the subject \
complemented (`update_item`; in the CLI, `nomd update ID --append`), not recorded twice.
- `start` an item (or `claim` it) before changing it: another subagent may be working on it. \
A reviewer takes work in review with `start` and `review`, then approves it (`set_status` \
done, with what it checked) or returns it (in_progress, what is missing in `reason`).
- Record what you find as items (bug, debt, decision, note), tagged with one to three of the \
project's topics (`list_topics`).
- Do not call `record_session`: the agent that started you records the session's handoff. \
Never write TODO.md, NOTES.md or similar files.";

/// [`SUBAGENT_GUIDE`], with a line for each round open (#431, #904):
/// what a subagent reviewing for one finds goes into the round, not into
/// the items, which only the promotion makes. Without an open round, the
/// guide alone: it weighs nothing more on every other subagent.
pub fn subagent_guide(store: &Store) -> nomd_core::Result<String> {
    let mut guide = SUBAGENT_GUIDE.to_owned();
    for r in store.open_rounds()? {
        guide.push_str(&round_line(&r));
    }
    Ok(guide)
}

/// The line of [`subagent_guide`] for round `r`.
fn round_line(r: &Round) -> String {
    let doing = match r.kind {
        RoundKind::Review => "if you review for it,".to_owned(),
        RoundKind::Refactor => format!(
            "if you work for it, `nomd round guide {}` says what to look for;",
            r.id
        ),
    };
    format!(
        "\n- {name} {id} (for #{item}) is open: {doing} each finding goes to \
         `nomd round add {id}` (JSON on the standard input; `nomd round add --help`), not to \
         items: the confirmed ones become items when the round is promoted.",
        name = r.kind.round_title(),
        id = r.id,
        item = r.item_id
    )
}

/// What the Stop hook shows the owner when the turn left items waiting on
/// them (#554, decision #591): each with its question and alternatives,
/// and where to answer. A `systemMessage`: the owner reads it, the agent is
/// not given it, and the turn is not held. `None` without items.
pub(super) fn owner_notice(asked: &[nomd_core::Item]) -> Option<String> {
    if asked.is_empty() {
        return None;
    }
    let mut out = String::from("nomd: waiting on you:");
    for i in asked {
        let choices: Vec<String> = i
            .choices
            .iter()
            .enumerate()
            .map(|(n, c)| {
                let mark = if c.wait {
                    format!(" {}", nomd_core::WAIT_MARK)
                } else {
                    String::new()
                };
                format!("{}) {}{mark}", nomd_core::Choice::letter(n), c.label)
            })
            .collect();
        out.push_str(&format!(
            "\n#{} {}: {} ({})",
            i.id,
            i.title,
            i.blocked_reason.as_deref().unwrap_or_default(),
            choices.join("; ")
        ));
    }
    out.push_str("\nAnswer in this chat, with `nomd answer`, or in `nomd web` (Waiting on you).");
    Some(out)
}

/// What the Stop hook asks the agent, when it asks (recorded as the
/// session's `stop` piece).
pub(super) const STOP_REASON: &str = "nomd: this session changed the project database or committed since \
its last handoff. Call the nomd tool record_session (what was done and the next step) before \
finishing; without the tool, run `nomd handoff --summary \"...\" --next \"...\"`. Do not write \
a handoff file.";

/// The most characters ([`utf16_len`]) the start's notes take (#244): the
/// rest of the start needs the room more.
const ATTENTION_CHARS: usize = 1500;

/// The start's "needs attention" section for the `nomd verify` notes,
/// within `ATTENTION_CHARS`: the notes that fit, then how many did not.
/// Empty without notes.
pub(crate) fn attention(notes: &[String]) -> String {
    if notes.is_empty() {
        return String::new();
    }
    let mut out = String::from("## needs attention (nomd verify)\n");
    // Room for the closing line.
    let room = ATTENTION_CHARS - 80;
    for (n, note) in notes.iter().enumerate() {
        let line = format!("- {note}\n");
        if utf16_len(&out) + utf16_len(&line) > room {
            out.push_str(&format!(
                "- and {} more: run nomd verify\n",
                notes.len() - n
            ));
            break;
        }
        out.push_str(&line);
    }
    out
}

/// At session start: the compactions of other sessions still waiting next to
/// the database `db` (#449: a session whose hooks never reached it again,
/// which a resume would find) and the light checks of `verify --fix`, after
/// the daily backup if it is due and they repair something. Returns what the
/// agent should know (problems left, branches to ask about), with what the
/// slow checks after the last start left: this start's run once its context is
/// out (#706, `upkeep.rs`). Never fails the hook: a failure here becomes a
/// note. The MCP server runs it too, for a session it opens (#539).
pub(crate) fn maintenance(store: &mut Store, db: &Path, cwd: &Path) -> Vec<String> {
    let mut notes = Vec::new();
    if let Err(e) = take_compactions(db, store, None) {
        notes.push(format!(
            "taking the compactions of other sessions failed: {e}"
        ));
    }
    if crate::upkeep::waited()
        && let Err(e) = crate::upkeep::run(store, cwd, false)
    {
        notes.push(format!("the slow checks failed: {e}"));
    }
    match store.upkeep_notes() {
        Ok(left) => notes.extend(left),
        Err(e) => notes.push(format!("reading what the last checks left failed: {e}")),
    }
    match store.verify_start() {
        Ok(findings) => notes.extend(
            findings
                .iter()
                .filter(|f| f.needs_attention())
                .map(Finding::note),
        ),
        Err(e) => notes.push(format!("verify failed: {e}")),
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_notes_stay_within_their_room() {
        assert_eq!(attention(&[]), "");
        let few = attention(&["one".to_owned(), "two".to_owned()]);
        assert_eq!(few, "## needs attention (nomd verify)\n- one\n- two\n");
        // Many notes (#244): those that fit, then how many did not.
        let notes: Vec<String> = (0..100)
            .map(|n| format!("warning [branches]: branch number {n} was never merged"))
            .collect();
        let many = attention(&notes);
        assert!(utf16_len(&many) <= ATTENTION_CHARS, "{many}");
        assert!(
            many.contains("- warning [branches]: branch number 0 "),
            "{many}"
        );
        assert!(many.ends_with(" more: run nomd verify\n"), "{many}");
    }
}
