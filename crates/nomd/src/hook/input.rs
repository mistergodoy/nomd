//! The event's JSON on stdin, read leniently.

use std::io::Read as _;
use std::path::PathBuf;

use anyhow::{Context as _, Result};
use serde::Deserialize;

use crate::harness::{CallIdField, Harness};

/// The fields nomd reads; Claude Code sends more. Each one is read on its
/// own ([`lenient`]): a field in a shape nomd does not expect is absent.
#[derive(Debug, Default, Deserialize)]
pub(super) struct Input {
    /// The event, as Claude Code names it (`UserPromptSubmit`): what
    /// [`bare`](super::command_line::bare) runs.
    #[serde(default, deserialize_with = "lenient")]
    pub(super) hook_event_name: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub(super) session_id: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub(super) cwd: Option<PathBuf>,
    /// SessionStart: startup, resume, clear, compact, fork.
    #[serde(default, deserialize_with = "lenient")]
    pub(super) source: Option<String>,
    /// UserPromptSubmit: a string, or a list of parts ([`prompt_text`]).
    #[serde(default, deserialize_with = "prompt_text")]
    pub(super) prompt: Option<String>,
    /// Stop: already continuing because of a stop hook.
    #[serde(default, deserialize_with = "lenient")]
    pub(super) stop_hook_active: bool,
    /// Claude Code's transcript (JSON lines).
    #[serde(default, deserialize_with = "lenient")]
    pub(super) transcript_path: Option<String>,
    /// PreToolUse: the call's id, which the MCP server gets in `_meta`.
    #[serde(default, deserialize_with = "lenient")]
    tool_use_id: Option<String>,
    /// PreToolUse: the call's id where Kimi Code puts it
    /// ([`Harness::call_id_field`]).
    #[serde(default, deserialize_with = "lenient")]
    tool_call_id: Option<String>,
    /// PreToolUse: the tool called (`Bash`, `PowerShell`, `mcp__nomd__show`).
    #[serde(default, deserialize_with = "lenient")]
    pub(super) tool_name: Option<String>,
    /// PreToolUse: the call's arguments; for a shell tool, its `command`.
    #[serde(default, deserialize_with = "lenient")]
    pub(super) tool_input: Option<serde_json::Value>,
    /// Set when a subagent made the call (PreToolUse and other events).
    #[serde(default, deserialize_with = "lenient")]
    pub(super) agent_id: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub(super) agent_type: Option<String>,
}

/// A field of the input in a shape nomd does not expect reads as absent
/// (its default), not as input the hook cannot read (#334):
/// `"stop_hook_active": null`, or a type a newer Claude Code changed. One
/// such field would otherwise fail the whole hook, and bar the message.
fn lenient<'de, D, T>(d: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// The message of UserPromptSubmit: a string (Claude Code, Codex), or a
/// list of parts (Kimi Code: `[{"type": "text", "text": "..."}]`, with an
/// image as a part of its own), whose text parts are the message, one
/// line apart. A list with no text part, or another shape, reads as absent
/// ([`lenient`]).
fn prompt_text<'de, D>(d: D) -> std::result::Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::String(s) => Some(s),
        serde_json::Value::Array(parts) => {
            let texts: Vec<&str> = parts
                .iter()
                .filter(|p| p["type"] == "text")
                .filter_map(|p| p["text"].as_str())
                .collect();
            (!texts.is_empty()).then(|| texts.join("\n"))
        }
        _ => None,
    })
}

impl Input {
    /// The PreToolUse call's id, from the field `harness` puts it in.
    pub(super) fn call_id(&self, harness: Harness) -> Option<&str> {
        match harness.call_id_field() {
            CallIdField::ToolUseId => self.tool_use_id.as_deref(),
            CallIdField::ToolCallId => self.tool_call_id.as_deref(),
        }
    }
}

/// Claude Code's input on stdin, which is the same each time the event
/// comes again ([`BadInput`]). Bytes that are not UTF-8 become U+FFFD.
pub(super) fn read_input() -> Result<Input> {
    let mut raw = Vec::new();
    std::io::stdin().read_to_end(&mut raw).context(BadInput)?;
    let raw = String::from_utf8(raw)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    parse_input(&raw)
}

/// The event's JSON (empty: no field). An escaped UTF-16 surrogate that is
/// not half of a pair is read as U+FFFD ([`mend_surrogates`]). Kimi Code
/// gives the main conversation the `agent_id` "main": no subagent's (#745).
fn parse_input(raw: &str) -> Result<Input> {
    if raw.trim().is_empty() {
        return Ok(Input::default());
    }
    let mut input: Input = serde_json::from_str(&mend_surrogates(raw)).context(BadInput)?;
    input.agent_id = input.agent_id.filter(|a| a != "main");
    Ok(input)
}

/// `raw` (JSON) with every escaped UTF-16 surrogate that is not half of a
/// pair written as the escape of U+FFFD: serde_json refuses the whole input
/// with one (#334). A text cut in the middle of an emoji by whoever
/// truncated it in UTF-16 keeps half of the pair, which `JSON.stringify`
/// writes as `\ud83d`, alone. Unchanged (borrowed) when there is none.
fn mend_surrogates(raw: &str) -> std::borrow::Cow<'_, str> {
    /// The UTF-16 unit of the four hex digits at `at`.
    fn unit(b: &[u8], at: usize) -> Option<u16> {
        let digits = b.get(at..at + 4)?;
        if !digits.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        u16::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
    }
    let b = raw.as_bytes();
    let mut mended = String::new();
    // Up to where `raw` is already in `mended`; 0: nothing mended.
    let mut kept = 0;
    let mut i = 0;
    // A backslash only begins an escape: outside a string it is not JSON.
    // `i` passes the end after a backslash that ends the input.
    while let Some(at) = b
        .get(i..)
        .and_then(|rest| rest.iter().position(|&c| c == b'\\'))
        .map(|p| p + i)
    {
        // Past the escape's two characters (`\\` is one escape, whose
        // second backslash begins none); the hex digits hold none.
        i = at + 2;
        let lone = match (b.get(at + 1) == Some(&b'u'))
            .then(|| unit(b, at + 2))
            .flatten()
        {
            Some(0xD800..=0xDBFF) => {
                let paired = b.get(at + 6..at + 8) == Some(b"\\u".as_slice())
                    && matches!(unit(b, at + 8), Some(0xDC00..=0xDFFF));
                if paired {
                    i = at + 12;
                }
                !paired
            }
            Some(0xDC00..=0xDFFF) => true,
            _ => false,
        };
        if lone {
            mended.push_str(&raw[kept..at]);
            mended.push_str("\\ufffd");
            kept = at + 6;
            i = kept;
        }
    }
    if kept == 0 {
        return std::borrow::Cow::Borrowed(raw);
    }
    mended.push_str(&raw[kept..]);
    std::borrow::Cow::Owned(mended)
}

/// Claude Code's input that the hook cannot read (#334): not JSON, not the
/// event's object, no `session_id`. It comes the same again when the event
/// does (the message sent again, the next stop): no one can fix it on the
/// spot, so it fails without blocking (#200), even the message's.
#[derive(Debug)]
pub(super) struct BadInput;

impl std::fmt::Display for BadInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("reading the hook input")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #648: the message as Kimi Code sends it, a list of parts: its text
    /// parts, one line apart; the call's id in `tool_call_id`, read for
    /// Kimi Code only.
    #[test]
    fn the_input_of_kimi_code_is_read() {
        let input = parse_input(
            r#"{"hook_event_name":"UserPromptSubmit","session_id":"session_abc",
                "session_title":"Fix the login page","client_type":"kimi_code_cli",
                "cwd":"/p","agent_id":"main",
                "prompt":[{"type":"text","text":"see #12"},{"type":"image","url":"x.png"},
                          {"type":"text","text":"and #13"}]}"#,
        )
        .unwrap();
        assert_eq!(input.prompt.as_deref(), Some("see #12\nand #13"));
        assert_eq!(input.agent_id, None, "the main conversation (#745)");
        assert_eq!(input.session_id.as_deref(), Some("session_abc"));
        for (prompt, read) in [
            (r#""plain""#, Some("plain")),
            (r#"[{"type":"image","url":"x.png"}]"#, None),
            ("[]", None),
            (r#"{"type":"text","text":"x"}"#, None),
            (r#"[{"type":"text","text":7}]"#, None),
            ("null", None),
        ] {
            let input = parse_input(&format!(r#"{{"session_id":"s","prompt":{prompt}}}"#)).unwrap();
            assert_eq!(input.prompt.as_deref(), read, "{prompt}");
        }
        let call = parse_input(
            r#"{"session_id":"s","tool_name":"mcp__nomd__show","tool_call_id":"call_1"}"#,
        )
        .unwrap();
        assert_eq!(call.call_id(Harness::Kimi), Some("call_1"));
        assert_eq!(call.call_id(Harness::ClaudeCode), None);
        let call = parse_input(r#"{"session_id":"s","tool_use_id":"toolu_1","tool_call_id":"c"}"#)
            .unwrap();
        assert_eq!(call.call_id(Harness::ClaudeCode), Some("toolu_1"));
        assert_eq!(call.call_id(Harness::Codex), Some("toolu_1"));
        assert_eq!(call.call_id(Harness::Kimi), Some("c"));
    }

    /// #334: half of a UTF-16 pair, escaped alone, is U+FFFD; a whole pair,
    /// an escaped backslash before `u` and other escapes stay as they are.
    #[test]
    fn a_lone_surrogate_is_mended_and_nothing_else() {
        // `U+` for a backslash and `u`, so that no tool reading this file
        // takes the escapes for the characters they stand for.
        let json = |s: &str| s.replace("U+", "\\u");
        let mend = |s: &str| mend_surrogates(&json(s)).into_owned();
        for kept in [
            r#"{"prompt":"oi U+d83dU+de00 fim"}"#,
            r#"{"prompt":"\\ud83d is text"}"#,
            r#"{"prompt":"U+00e9 \n \"x\" \/"}"#,
            r#"{"prompt":"U+D83DU+DE00"}"#,
            r#"{"prompt":"U+12"}"#,
            "{\"prompt\":\"não 😀\"}",
            r#""ends in \"#,
            r#""ends in U+d8"#,
            "",
        ] {
            let kept = json(kept);
            let same = mend_surrogates(&kept);
            assert!(matches!(same, std::borrow::Cow::Borrowed(_)), "{kept}");
        }
        assert_eq!(mend(r#""\"U+d83d\"""#), json(r#""\"U+fffd\"""#));
        assert_eq!(mend(r#""U+d83dU+0041""#), json(r#""U+fffdU+0041""#));
        assert_eq!(mend(r#""oi U+d83d fim""#), json(r#""oi U+fffd fim""#));
        assert_eq!(mend(r#""U+de00 é U+D83D""#), json(r#""U+fffd é U+fffd""#));
        assert_eq!(
            mend(r#""U+d83dU+d83dU+de00""#),
            json(r#""U+fffdU+d83dU+de00""#)
        );
        assert_eq!(mend(r#""U+d83d\n""#), json(r#""U+fffd\n""#));
        assert_eq!(mend(r#""\\U+d83d""#), json(r#""\\U+fffd""#));
        assert_eq!(mend(r#""U+d83d"#), json(r#""U+fffd"#));
    }

    /// #334: input serde_json refused, or one field in another shape,
    /// failed the whole hook; only what cannot be read at all is refused.
    #[test]
    fn the_hook_input_is_read_field_by_field() {
        let lone = r#"{"session_id":"s1","prompt":"oi U+d83d fim"}"#.replace("U+", "\\u");
        let input = parse_input(&lone).unwrap();
        assert_eq!(input.prompt.as_deref(), Some("oi \u{fffd} fim"));
        assert_eq!(input.session_id.as_deref(), Some("s1"));
        let input = parse_input(
            r#"{"session_id":"s1","stop_hook_active":null,"prompt":["a"],"cwd":7,"more":{}}"#,
        )
        .unwrap();
        assert!(!input.stop_hook_active);
        assert_eq!((input.prompt, input.cwd), (None, None));
        assert!(
            parse_input(r#"{"stop_hook_active":true}"#)
                .unwrap()
                .stop_hook_active
        );
        assert!(parse_input(" \n").unwrap().session_id.is_none());
        for bad in [
            "not json",
            r#"{"session_id":"s1""#,
            "\"text\"",
            "12",
            r#"{"a":"\"#,
        ] {
            let e = parse_input(bad).unwrap_err();
            assert!(e.downcast_ref::<BadInput>().is_some(), "{bad}: {e:#}");
        }
    }
}
