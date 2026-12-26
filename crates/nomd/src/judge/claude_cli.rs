//! The Claude Code CLI already installed and signed in, asked one thing
//! (`claude -p`): by the judges that run on a Claude model and by the
//! session summary (`summary.rs`).
//!
//! The model runs isolated: no tools, no MCP servers, no settings (so no
//! hooks, nomd's included), no saved session, and without the caller's
//! Claude Code session id. It reads the prompt and nothing else, and is
//! asked for JSON, which [`answer_json`] takes out of what the CLI prints.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

pub(crate) const DEFAULT_MODEL: &str = "haiku";

/// The CLI, as one judge or the session summary runs it.
pub(crate) struct ClaudeCli {
    pub(crate) program: PathBuf,
    pub(crate) model: String,
}

impl ClaudeCli {
    /// The program the variable `cmd` names, or `claude` from the PATH,
    /// `None` without either; `model`, or the default one.
    pub(crate) fn from_env(cmd: &str, model: Option<String>) -> Option<Self> {
        Some(Self {
            program: std::env::var_os(cmd)
                .map(PathBuf::from)
                .or_else(find_claude)?,
            model: model.unwrap_or_else(|| DEFAULT_MODEL.to_owned()),
        })
    }

    /// The command that asks once, isolated: no tools, no MCP, no settings
    /// (so no hooks), no saved session, out of every project (the temporary
    /// folder), and in no session of the one that runs it
    /// (`harness::without_session`): a nomd it ran would join it. Its
    /// endpoint, key and models are the caller's environment's, so in a
    /// Claude Code that runs DeepSeek or GLM it asks that provider (#653);
    /// not the caller's effort: DeepSeek's recipe sets
    /// `CLAUDE_CODE_EFFORT_LEVEL=max`, which would have the short answers of
    /// a judge, with seconds to give them, thought over at length. The model
    /// then has its default.
    fn command(&self) -> Command {
        let mut cmd = nomd_core::process::command(&self.program);
        cmd.args([
            "-p",
            "--model",
            &self.model,
            "--output-format",
            "json",
            "--tools",
            "",
            "--strict-mcp-config",
            "--setting-sources",
            "",
            "--no-session-persistence",
        ]);
        crate::harness::without_session(&mut cmd)
            .env("NOMD_JUDGE", "off")
            .env_remove("CLAUDE_CODE_EFFORT_LEVEL")
            .current_dir(std::env::temp_dir());
        cmd
    }

    /// What the CLI prints when asked `prompt` ([`answer_json`] reads it).
    /// `timeout` counts from the start of the child: writing the prompt is
    /// inside it.
    ///
    /// The prompt goes on a thread of its own, after the threads that read
    /// stdout and stderr (#385). A child that stops reading it (stuck before
    /// it, or gone without it, as with an expired login) never blocks the
    /// caller: past the limit it is killed, and one that exits says why with
    /// its status and the end of its stderr, not with the failed write.
    pub(crate) fn ask(&self, prompt: &str, timeout: Duration) -> Result<String, String> {
        let start = Instant::now();
        let mut child = self
            .command()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("could not start {}: {e}", self.program.display()))?;
        // Read both pipes on threads so a full pipe never blocks the child.
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        let out = std::thread::spawn(move || read_lossy(stdout));
        let err = std::thread::spawn(move || read_lossy(stderr));
        // The prompt on a thread too: a child that does not read it blocks
        // only that thread. Closing stdin when done is the child's EOF.
        let mut stdin = child.stdin.take().expect("piped");
        let prompt = prompt.to_owned();
        let written = std::thread::spawn(move || stdin.write_all(prompt.as_bytes()));
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if start.elapsed() > timeout => {
                    // The threads are not waited for: on Windows the child of
                    // a `claude.cmd` may outlive it holding the pipes (#335).
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("no answer in {} s", timeout.as_secs()));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                Err(e) => return Err(format!("waiting for claude: {e}")),
            }
        };
        let out = out.join().unwrap_or_default();
        let err = err.join().unwrap_or_default();
        let written = written
            .join()
            .unwrap_or_else(|_| Err(std::io::Error::other("the writing thread panicked")));
        // A child that failed says why on stderr, whether it read the prompt
        // or not.
        if !status.success() {
            let tail: String = err
                .trim()
                .chars()
                .rev()
                .take(200)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            return Err(format!("claude exited with {status}: {tail}"));
        }
        // One that succeeded without reading it all answered another prompt.
        written.map_err(|e| format!("claude did not read the whole prompt: {e}"))?;
        Ok(out)
    }
}

/// `claude` in the PATH. On Windows npm installs `claude.cmd`; a native
/// install is `claude.exe`.
fn find_claude() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["claude.exe", "claude.cmd"]
    } else {
        &["claude"]
    };
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .flat_map(|dir| names.iter().map(move |n| dir.join(n)))
        .find(|p| p.is_file())
}

/// All a pipe of the child brought, as text. Bytes that are not UTF-8
/// become U+FFFD instead of emptying it (#386): on Windows the messages of
/// `cmd.exe` and of the system come in the OEM code page (`ã` is 0xC6 in
/// CP850), and with `read_to_string` a broken `claude.cmd` said nothing on
/// stderr, and one such byte on stdout lost the whole answer. Valid UTF-8,
/// what the CLI writes, comes as it was.
fn read_lossy(mut pipe: impl Read) -> String {
    let mut bytes = Vec::new();
    let _ = pipe.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The model's JSON answer inside the CLI's JSON result (`result`,
/// sometimes inside a code fence): what the three judges that run the
/// `claude` CLI and the session summary (`summary.rs`) read.
pub(crate) fn answer_json(stdout: &str) -> Result<Value, String> {
    let outer: Value =
        serde_json::from_str(stdout.trim()).map_err(|e| format!("unexpected output: {e}"))?;
    if outer["is_error"].as_bool() == Some(true) {
        return Err(format!(
            "claude reported an error: {}",
            outer["result"].as_str().unwrap_or("?")
        ));
    }
    let text = outer["result"].as_str().ok_or("no result in the output")?;
    json_object(text)
}

/// The JSON object in a model's text: from its first `{` to the last `}`
/// after it, so a code fence or a sentence around it does not matter. A
/// `}` only before the first `{` (`} see {`) is no JSON, not a slice that
/// ends before it starts and panics (#384).
fn json_object(text: &str) -> Result<Value, String> {
    let object = text
        .find('{')
        .and_then(|a| text[a..].rfind('}').map(|b| &text[a..=a + b]))
        .ok_or("the answer had no JSON")?;
    serde_json::from_str(object).map_err(|e| format!("unreadable answer: {e}"))
}

/// `template` with each `{key}` of `values` in place of its value, in one
/// pass over the template: a value is never searched for keys (#391).
/// Replaced one key after another, a key written in an earlier value (a
/// `{name}` in a topic's description, a `{conversation}` in the summary's
/// draft) became the later value. Braces that do not hold a key, as the
/// JSON of the answer's shape, stay as they are. Used by the prompts kept
/// as templates (the topic judge's, the summary's).
pub(crate) fn fill(template: &str, values: &[(&str, &str)]) -> String {
    debug_assert!(
        values
            .iter()
            .all(|(k, _)| template.contains(&format!("{{{k}}}"))),
        "a key that is not in the template"
    );
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        let open = &rest[at + 1..];
        let hit = values.iter().find_map(|(k, v)| {
            let after = open.strip_prefix(k)?.strip_prefix('}')?;
            Some((v, after))
        });
        match hit {
            Some((value, after)) => {
                out.push_str(value);
                rest = after;
            }
            None => {
                out.push('{');
                rest = open;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::Path;

    /// #384: braces out of order in the model's text are an error the
    /// caller reports, never a panic; the object after a stray `}` is read.
    #[test]
    fn braces_out_of_order_are_no_json_not_a_panic() {
        let answer = |text: &str| answer_json(&serde_json::json!({"result": text}).to_string());
        for text in ["} see {", "}{", "} {\"kind\": \"bug\"", "no braces", "{"] {
            assert_eq!(
                answer(text),
                Err("the answer had no JSON".to_owned()),
                "{text:?}"
            );
        }
        assert!(
            answer("{not json}")
                .unwrap_err()
                .starts_with("unreadable answer")
        );
        assert_eq!(
            answer("A } from a quote, then {\"kind\": \"bug\"} and prose.").unwrap(),
            serde_json::json!({"kind": "bug"})
        );
    }

    /// #391: only the template is searched for keys. A key inside a value
    /// stays as written, whatever its order; other braces stay.
    #[test]
    fn fill_searches_only_the_template() {
        let values = [("a", "1 {b} {a}"), ("b", "2 {a}")];
        assert_eq!(
            fill("{a}|{b}|{c}|{\"x\": {a}}|{{b}}|{", &values),
            "1 {b} {a}|2 {a}|{c}|{\"x\": 1 {b} {a}}|{2 {a}}|{"
        );
        assert_eq!(fill("ã {a} é", &[("a", "ç")]), "ã ç é");
        assert_eq!(fill("no keys", &[]), "no keys");
    }

    /// A stand-in for the `claude` CLI running `windows` (batch lines) or
    /// `unix` (shell lines). The topic judge's tests use it too.
    pub(crate) fn fake_claude(dir: &Path, windows: &str, unix: &str) -> ClaudeCli {
        let program = if cfg!(windows) {
            let p = dir.join("fake-claude.cmd");
            std::fs::write(&p, format!("@echo off\r\n{windows}\r\n")).unwrap();
            p
        } else {
            let p = dir.join("fake-claude");
            std::fs::write(&p, format!("#!/bin/sh\n{unix}\n")).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            p
        };
        ClaudeCli {
            program,
            model: DEFAULT_MODEL.to_owned(),
        }
    }

    /// #648: the judge's `claude -p` goes without the session of whoever
    /// asks, whichever harness's variable gives it.
    #[test]
    fn the_judge_runs_in_no_session() {
        let cmd = ClaudeCli {
            program: "claude".into(),
            model: DEFAULT_MODEL.to_owned(),
        }
        .command();
        crate::harness::tests::assert_removed(&cmd);
    }

    /// #653: nor with the effort of whoever asks, which DeepSeek's recipe
    /// sets to the most; the endpoint and its key stay, so the judge asks
    /// the provider the user's Claude Code does.
    #[test]
    fn the_judge_has_its_own_effort_and_the_callers_endpoint() {
        let cmd = ClaudeCli {
            program: "claude".into(),
            model: DEFAULT_MODEL.to_owned(),
        }
        .command();
        let set: Vec<_> = cmd.get_envs().collect();
        assert!(set.contains(&("CLAUDE_CODE_EFFORT_LEVEL".as_ref(), None)));
        assert!(
            !set.iter()
                .any(|(k, _)| k.to_string_lossy().starts_with("ANTHROPIC_"))
        );
    }

    /// A prompt far past a pipe's buffer (64 KiB on Linux; on Windows 60 KB
    /// went and 90 KB did not), in lines, as a long item body comes.
    fn long_prompt() -> String {
        (0..16_000)
            .map(|i| format!("line {i:05} of a long item body\n"))
            .collect()
    }

    /// The prompt goes whole to a claude that reads it, and its answer
    /// comes back.
    #[test]
    fn a_long_prompt_reaches_claude_whole() {
        let dir = tempfile::tempdir().unwrap();
        let fake = fake_claude(
            dir.path(),
            "findstr \"^\" > \"%~dp0prompt.txt\"\r\necho {\"result\": \"ok\"}",
            "cat > \"$(dirname \"$0\")/prompt.txt\"\necho '{\"result\": \"ok\"}'",
        );
        let prompt = long_prompt();
        let out = fake.ask(&prompt, Duration::from_secs(30)).unwrap();
        assert_eq!(out.trim(), r#"{"result": "ok"}"#);
        let got = std::fs::read_to_string(dir.path().join("prompt.txt")).unwrap();
        assert!(got.replace("\r\n", "\n") == prompt, "{} bytes", got.len());
    }

    /// #385: a claude that exits without reading a prompt longer than the
    /// pipe's buffer (expired login, refused flag) says why, with its
    /// status and stderr, instead of `writing the prompt: ...`.
    #[test]
    fn a_claude_that_exits_without_reading_the_prompt_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let fake = fake_claude(
            dir.path(),
            "echo Invalid API key. Please run /login 1>&2\r\nexit /b 3",
            "echo 'Invalid API key. Please run /login' >&2\nexit 3",
        );
        let err = fake
            .ask(&long_prompt(), Duration::from_secs(30))
            .unwrap_err();
        assert!(
            err.starts_with("claude exited with ")
                && err.ends_with(": Invalid API key. Please run /login"),
            "{err}"
        );
    }

    /// #386: what the pipes bring that is not UTF-8 (`ã` in CP850, as
    /// `cmd.exe` writes it) is read with losses, not dropped: the failure
    /// says why, and an answer with such a byte is still read. `type` and
    /// `cat` copy the file byte for byte, whatever the console's code page.
    #[test]
    fn output_that_is_not_utf8_is_read_with_losses() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, bytes: &[u8]| std::fs::write(dir.path().join(name), bytes).unwrap();
        let run = |windows: &str, unix: &str| {
            fake_claude(dir.path(), windows, unix).ask("a prompt", Duration::from_secs(30))
        };

        file(
            "reason.bin",
            b"O sistema n\xc6o pode encontrar o caminho especificado.\r\n",
        );
        let err = run(
            "type \"%~dp0reason.bin\" 1>&2\r\nexit /b 1",
            "cat \"$(dirname \"$0\")/reason.bin\" >&2\nexit 1",
        )
        .unwrap_err();
        assert!(
            err.starts_with("claude exited with ")
                && err.ends_with(": O sistema n\u{FFFD}o pode encontrar o caminho especificado."),
            "{err}"
        );

        file(
            "answer.bin",
            b"{\"is_error\": false, \"result\": \"N\xc6o: {\\\"same_as\\\": \\\"busca\\\", \\\"close\\\": []}\"}\r\n",
        );
        let out = run(
            "findstr \"^\" > nul\r\ntype \"%~dp0answer.bin\"",
            "cat > /dev/null\ncat \"$(dirname \"$0\")/answer.bin\"",
        )
        .unwrap();
        assert_eq!(
            answer_json(&out).unwrap(),
            serde_json::json!({"same_as": "busca", "close": []})
        );
    }

    /// #385: a claude stuck before reading the prompt gets the time limit,
    /// counted from its start, instead of a write that blocks until it
    /// ends.
    #[test]
    fn a_claude_stuck_before_reading_the_prompt_gets_the_time_limit() {
        let dir = tempfile::tempdir().unwrap();
        // About 5 s without reading stdin.
        let fake = fake_claude(dir.path(), "ping -n 6 127.0.0.1 > nul", "exec sleep 5");
        let start = Instant::now();
        let got = fake.ask(&long_prompt(), Duration::from_secs(1));
        let took = start.elapsed();
        assert_eq!(got, Err("no answer in 1 s".to_owned()));
        assert!(took < Duration::from_secs(4), "{took:?}");
    }
}
