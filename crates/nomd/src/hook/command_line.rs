//! The command line of a hook that clap refused: which hook it is, and for which
//! harness, so that it fails as its event does.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::ValueEnum;

use super::input::read_input;
use super::outcome::{Pending, failure, finished, respond};
use super::{Event, handle};
use crate::harness::Harness;

/// Whether a command line is `nomd hook ...`, and its event as written
/// (`Some(None)`: none). Only for a command line clap refused (#289), which
/// therefore cannot be read with clap: the words that are not options,
/// `--db` (the one global option with a value) and `--harness` taking the
/// next word, unless that word is a `--harness` ([`words`]).
pub fn invoked(args: impl IntoIterator<Item = OsString>) -> Option<Option<String>> {
    let (words, _) = words(args);
    let mut words = words.into_iter();
    (words.next()? == "hook").then(|| words.next())
}

/// How a `nomd hook` command line names its harness ([`invoked_harness`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedHarness {
    /// The word after `--harness` (or `--harness=`); `None` when it has
    /// none.
    pub name: Option<String>,
    /// Whether it comes after the event (`hook <event> --harness <h>`),
    /// which is refused ([`misplaced_harness`]).
    pub after_event: bool,
}

/// The harness a `nomd hook` command line names (`--harness <h>` or
/// `--harness=<h>`; the last, if more than one), as [`invoked`] reads it,
/// so with or without clap: `None` when it names none.
pub fn invoked_harness(args: impl IntoIterator<Item = OsString>) -> Option<NamedHarness> {
    words(args).1
}

/// The words of a command line that are not options, and the harness it
/// names ([`invoked_harness`]). The first word is the command (`hook`) and
/// the second its event: a `--harness` once two are read comes after it.
/// A `--harness` (or `--harness=<h>`) is one wherever it comes, never the
/// value of the option before it (#648, review of 9fab4ef): in `nomd hook
/// prompt --db --harness=codex`, which clap refuses for the `--db` with no
/// value, the harness is codex, after the event, not the `--db`'s file.
pub(super) fn words(
    args: impl IntoIterator<Item = OsString>,
) -> (Vec<String>, Option<NamedHarness>) {
    /// The word after an option, as its value: none if it is a `--harness`.
    fn value(args: &mut std::iter::Peekable<impl Iterator<Item = OsString>>) -> Option<OsString> {
        args.next_if(|w| w != "--harness" && !w.to_string_lossy().starts_with("--harness="))
    }
    let mut words = Vec::new();
    let mut harness = None;
    let mut args = args.into_iter().skip(1).peekable();
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        let name = if arg == "--harness" {
            Some(value(&mut args).map(|w| w.to_string_lossy().into_owned()))
        } else {
            text.strip_prefix("--harness=").map(|h| Some(h.to_owned()))
        };
        if let Some(name) = name {
            harness = Some(NamedHarness {
                name,
                after_event: words.len() >= 2,
            });
        } else if arg == "--db" {
            value(&mut args);
        } else if !text.starts_with('-') {
            words.push(text.into_owned());
        }
    }
    (words, harness)
}

/// `nomd hook <event> --harness <h>`, the harness after the event (#648),
/// refused whatever the event, without blocking: clap takes it, but a nomd
/// from before `--harness` reads it as that event's hook with an option it
/// does not take, which fails as the event fails ([`refused`], #289), and
/// the message's blocks (2). So a hook written so fails from the first run
/// of this nomd too, before an older one can bar a message with it, and
/// gets written as `hook --harness <h> <event>` ([`Harness::hook_args`]),
/// which an older nomd reads as an event it does not know.
pub fn misplaced_harness() -> ExitCode {
    eprintln!(
        "nomd: write --harness before the event, as `nomd hook --harness <harness> <event>`: a \
         nomd from before --harness reads `nomd hook <event> --harness <harness>` as that \
         event's hook, and on the message's it fails blocking the message"
    );
    failure(None)
}

/// `nomd hook` with a command line clap refused: an event this nomd does
/// not know (hooks installed by a newer one, #165), an empty `--db`, an
/// option it does not take. Clap's message on stderr and the exit code of
/// the event's other failures ([`failure`]), not clap's 2: an unknown
/// event is never the message's, which every nomd knows. A harness this
/// nomd does not know (`harness`, as [`invoked_harness`] reads it), or a
/// `--harness` with none, fails without blocking whatever the event (#648):
/// hooks a newer nomd installed for a harness this one cannot serve, which
/// must not bar the message or the stop. So does a harness after the
/// event ([`misplaced_harness`]), and any line clap refused that names a
/// harness, one this nomd knows before the event included (review of
/// 9fab4ef): the hooks of the other harnesses are written whole by `init`
/// ([`Harness::hook_args`]), so a line of theirs clap refuses is one this
/// nomd did not write, nor can read for sure, which must not bar the
/// message either. A line clap takes is no refused line, with a harness
/// or not: `nomd hook --harness codex prompt --db <missing>` runs the
/// hook, which fails as Claude Code's does ([`respond`], review of
/// 83e0bb5): a `--db` (or `NOMD_DB`) that does not exist is an error
/// someone fixes on the spot, and the message's hook blocks on it, as on
/// a broken database (decision #200).
pub fn refused(e: &clap::Error, event: Option<&str>, harness: Option<&NamedHarness>) -> ExitCode {
    let _ = e.print();
    if let Some(named) = harness {
        match named.name.as_deref() {
            Some(word) if Harness::from_str(word, false).is_err() => {
                eprintln!(
                    "nomd: nomd {} has no harness `{word}`; if a newer nomd installed these \
                     hooks, install that version",
                    env!("CARGO_PKG_VERSION")
                );
                return failure(None);
            }
            Some(_) if named.after_event => return misplaced_harness(),
            _ => {}
        }
    }
    let known = event.and_then(|w| Event::from_str(w, false).ok());
    if let (Some(word), None) = (event, known) {
        eprintln!(
            "nomd: nomd {} has no hook event `{word}`; if a newer nomd installed these hooks, \
             install that version",
            env!("CARGO_PKG_VERSION")
        );
    }
    failure(known.filter(|_| harness.is_none()))
}

/// `nomd` with no word at all, which clap refuses for lacking a command,
/// run as a hook: the hook `init --hooks` writes in exec form (`args`,
/// #519) as a Claude Code older than 2.1.139 would run it, `command` alone
/// through the shell, since it does not know `args`. Clap's 2 would bar
/// the message and keep the agent from stopping; instead it is the hook of
/// the event the input names (`hook_event_name`, sent since Claude Code
/// 1.0.41), as if `nomd hook <event>` had run. A hook is told by
/// `CLAUDE_PROJECT_DIR`, which Claude Code gives hooks (since 1.0.58) and
/// the agent's commands do not have, and by its input on stdin, which is
/// read only then: `nomd` typed in a terminal, or run from a script, gets
/// clap's help as before (`None`). Input that names no event of nomd's, or
/// that cannot be read ([`BadInput`](super::input::BadInput)), gets clap's message and the exit
/// code of a failure that does not block (1). Claude Code's only: the other
/// harnesses' hooks are written with `hook --harness <h> <event>` whole
/// ([`Harness::hook_args`]).
pub fn bare(e: &clap::Error, db: Option<PathBuf>) -> Option<ExitCode> {
    use std::io::IsTerminal as _;
    if std::env::args_os().len() != 1
        || std::env::var_os("CLAUDE_PROJECT_DIR").is_none()
        || std::io::stdin().is_terminal()
    {
        return None;
    }
    let input = read_input();
    let event = input
        .as_ref()
        .ok()
        .and_then(|i| i.hook_event_name.as_deref())
        .and_then(|name| Event::ALL.into_iter().find(|e| e.name() == name));
    let Some(event) = event else {
        let _ = e.print();
        if let Err(e) = &input {
            eprintln!("nomd: {e:#}");
        }
        return Some(failure(None));
    };
    let mut pending = Pending::default();
    let code = respond(
        event,
        input.and_then(|i| handle(event, Harness::ClaudeCode, db, i, &mut pending)),
    );
    finished(pending);
    Some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_hook_is_told_by_the_words_of_its_command_line() {
        let words = |line: &str| invoked(line.split(' ').map(OsString::from));
        let event = |e: &str| Some(Some(e.to_owned()));
        assert_eq!(words("nomd hook stop"), event("stop"));
        assert_eq!(words("nomd --db x.db hook new --flag"), event("new"));
        assert_eq!(words("nomd hook --db= stop"), event("stop"));
        assert_eq!(words("nomd hook --db hook"), Some(None));
        assert_eq!(words("nomd hook"), Some(None));
        assert_eq!(words("nomd --db hook stop"), None);
        assert_eq!(words("nomd add hook"), None);
        assert_eq!(words("nomd"), None);
    }

    /// #648: `--harness` takes its word, before the event or after it (the
    /// last one given, if more than one), and the word is what [`refused`]
    /// reads; whether it comes after the event, which is refused.
    #[test]
    fn a_refused_hook_names_its_harness() {
        let line = |line: &str| line.split(' ').map(OsString::from).collect::<Vec<_>>();
        let event = |e: &str| Some(Some(e.to_owned()));
        let named = |h: Option<&str>, after_event: bool| {
            Some(NamedHarness {
                name: h.map(str::to_owned),
                after_event,
            })
        };
        for (args, e, h) in [
            (
                "nomd hook --harness foo prompt",
                "prompt",
                named(Some("foo"), false),
            ),
            (
                "nomd hook prompt --harness foo",
                "prompt",
                named(Some("foo"), true),
            ),
            (
                "nomd hook --harness=kimi stop",
                "stop",
                named(Some("kimi"), false),
            ),
            (
                "nomd hook stop --harness=kimi",
                "stop",
                named(Some("kimi"), true),
            ),
            (
                "nomd --db x.db hook --harness codex new",
                "new",
                named(Some("codex"), false),
            ),
            (
                "nomd hook --db x.db --harness codex prompt",
                "prompt",
                named(Some("codex"), false),
            ),
            (
                "nomd hook --harness kimi prompt --harness codex",
                "prompt",
                named(Some("codex"), true),
            ),
            ("nomd hook prompt --harness", "prompt", named(None, true)),
            ("nomd hook stop", "stop", None),
            // A `--harness` is never the value of the option before it
            // (review of 9fab4ef), in either form, before the event or
            // after it.
            (
                "nomd hook prompt --db --harness=codex",
                "prompt",
                named(Some("codex"), true),
            ),
            (
                "nomd hook prompt --db --harness codex",
                "prompt",
                named(Some("codex"), true),
            ),
            (
                "nomd hook --db --harness=codex prompt",
                "prompt",
                named(Some("codex"), false),
            ),
            (
                "nomd hook --db --harness codex prompt",
                "prompt",
                named(Some("codex"), false),
            ),
            (
                "nomd --db --harness=kimi hook stop",
                "stop",
                named(Some("kimi"), false),
            ),
            (
                "nomd hook --harness --harness=kimi prompt",
                "prompt",
                named(Some("kimi"), false),
            ),
        ] {
            assert_eq!(invoked(line(args)), event(e), "{args}");
            assert_eq!(invoked_harness(line(args)), h, "{args}");
        }
        assert_eq!(invoked(line("nomd hook --harness")), Some(None));
        assert_eq!(
            invoked_harness(line("nomd hook --harness")),
            named(None, false)
        );
    }
}
