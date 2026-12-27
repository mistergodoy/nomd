//! What the judges share. A judge is a language model asked about what is
//! being recorded or brought to a conversation:
//!
//! - whether a topic repeats another (`topic_judge.rs`);
//! - what kind of item a new one is (`kind_judge.rs`);
//! - whether it is already recorded, and what it bears on or contradicts
//!   (`similar.rs`);
//! - what priority the work a review returns has (`priority_judge.rs`);
//! - which entries a message needs (`relevance.rs`).
//!
//! Each has its own questions and time to answer in. The one that answers
//! ([`Which`]) is Jev, TypeSafe AI's decision model ([`jev`]), or a Claude
//! model, through the Claude Code CLI ([`claude_cli`]). Three switches pick
//! it, each with a model and an endpoint of its own: `NOMD_JUDGE` for the
//! topics, `NOMD_RELEVANCE` for the entries of a message, and
//! `NOMD_KIND_JUDGE` for the other three questions, of which a Claude model
//! answers only the kind: what is already recorded and the priority are asked
//! of Jev alone.

pub(crate) mod claude_cli;
pub(crate) mod jev;

pub(crate) use claude_cli::{ClaudeCli, answer_json, fill};

/// Who answers for a judge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    /// TypeSafe AI's Jev ([`jev::Client`]).
    Jev,
    /// A Claude model, by the Claude Code CLI ([`ClaudeCli`]).
    Claude,
}

/// The longest unknown value of a switch that is quoted: room for a judge's
/// name mistyped. A key is longer.
const VALUE_CHARS: usize = 20;

/// What is said of an unknown `value` of the switch `var`, which takes
/// `takes` (#390). A key pasted in the wrong variable does not go into an
/// answer (#829): a long value is not quoted, as TypeSafe's key has no shape
/// the detector of secrets knows, and a short one is quoted masked.
pub(crate) fn unknown(var: &str, value: &str, takes: &str) -> String {
    let value = value.trim();
    let chars = value.chars().count();
    if chars > VALUE_CHARS {
        return format!("unknown value of {var}, {chars} characters, not shown (use {takes})");
    }
    let value = nomd_core::secrets::mask(value);
    format!("unknown {var}={value:?} (use {takes})")
}

/// Who the `value` of the switch `var` picks: unset or `jev`, Jev; `claude`
/// or `haiku`, the CLI; `off`, no one. `Err`, an unknown value, with what to
/// say of it ([`unknown`]).
pub(crate) fn picked(var: &str, value: &str) -> Result<Option<Which>, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "jev" => Ok(Some(Which::Jev)),
        "claude" | "haiku" => Ok(Some(Which::Claude)),
        "off" => Ok(None),
        _ => Err(unknown(var, value, "jev, claude or off")),
    }
}

/// Why a judge asked to run on the Claude Code CLI does not ([`claude`]).
pub(crate) const CLAUDE_MISSING: &str =
    "the claude command was not found in the PATH (nor NOMD_JUDGE_CMD)";

/// The Claude Code CLI as the judges run it: the program `NOMD_JUDGE_CMD`
/// names, or `claude` from the PATH, with `model` or its default; `None`
/// without a program.
pub(crate) fn claude(model: Option<String>) -> Option<ClaudeCli> {
    ClaudeCli::from_env("NOMD_JUDGE_CMD", model)
}

/// A judge asked for that cannot run, and why: it fails with that reason,
/// which is told as any failure's (#390).
pub(crate) struct Unavailable(pub(crate) String);

#[cfg(test)]
mod tests {
    use super::*;

    /// #390: an unknown value is not `off`: it says so, without a key in it
    /// (#829: one of no known shape neither).
    #[test]
    fn an_unknown_value_of_the_switch_is_said() {
        let picked = |value: &str| picked("NOMD_KIND_JUDGE", value);
        for v in ["", " JEV "] {
            assert_eq!(picked(v), Ok(Some(Which::Jev)), "{v:?}");
        }
        for v in ["claude", "Haiku"] {
            assert_eq!(picked(v), Ok(Some(Which::Claude)), "{v:?}");
        }
        assert_eq!(picked("off"), Ok(None));
        assert_eq!(
            picked(" On "),
            Err("unknown NOMD_KIND_JUDGE=\"On\" (use jev, claude or off)".to_owned())
        );
        let github = format!("ghp_{}", "aB3dE6gH9".repeat(4));
        for key in [github.as_str(), "tsk-riverstone-meadowlark-quartz-91"] {
            assert_eq!(
                picked(key).unwrap_err(),
                format!(
                    "unknown value of NOMD_KIND_JUDGE, {} characters, not shown \
                     (use jev, claude or off)",
                    key.len()
                )
            );
        }
        let said = picked("password=hunter22").unwrap_err();
        assert!(!said.contains("hunter22"), "{said}");
    }
}
