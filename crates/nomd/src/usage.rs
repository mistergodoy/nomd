//! What the Docs page (`web/docs.rs`) and `--help` add to the binary's own
//! definitions: for every command and MCP tool, its summary in Portuguese
//! (#115) and examples of use in English and Portuguese (#116).
//!
//! The rest of each command's text (details, arguments) is read from the
//! clap definition and the tool router, in English, and is not repeated
//! here: a second copy of every help text would drift. The summary is the
//! line one scans, and the examples are what shows how a command is used.
//!
//! The tests hold this table to the binary: every visible command and tool
//! has an entry with a summary and at least one example (a command group
//! only its summary), no entry names something that does not exist, every
//! command example parses with the real clap definition, and every tool
//! example is a JSON object with the tool's required parameters and no
//! unknown one. A new command or tool without its entry fails the build's
//! tests.
//!
//! The commands are in `commands`, the tools in `tools`.

mod commands;
mod tools;

use commands::CLI;
use tools::MCP;

/// One example: the code, and what it does in each language.
pub struct Example {
    /// A command line starting with `nomd`, or a tool's JSON arguments.
    pub code: &'static str,
    pub en: &'static str,
    pub pt: &'static str,
}

/// One command (by path, `rule add`) or tool (by name).
pub struct Entry {
    pub name: &'static str,
    /// The summary in Portuguese; the English one is the definition's.
    pub pt: &'static str,
    pub examples: &'static [Example],
}

const fn ex(code: &'static str, en: &'static str, pt: &'static str) -> Example {
    Example { code, en, pt }
}

pub fn cli(path: &str) -> Option<&'static Entry> {
    CLI.iter().find(|e| e.name == path)
}

pub fn mcp(name: &str) -> Option<&'static Entry> {
    MCP.iter().find(|e| e.name == name)
}

/// The clap command with each subcommand's examples as its `after_help`,
/// so `nomd add --help` shows them as the Docs page does.
pub fn with_examples(cmd: clap::Command) -> clap::Command {
    fn add(mut cmd: clap::Command, path: &str) -> clap::Command {
        let names: Vec<String> = cmd
            .get_subcommands()
            .map(|s| s.get_name().to_owned())
            .collect();
        for name in names {
            let p = if path.is_empty() {
                name.clone()
            } else {
                format!("{path} {name}")
            };
            cmd = cmd.mut_subcommand(&name, |sub| {
                let sub = add(sub, &p);
                match cli(&p).filter(|e| !e.examples.is_empty()) {
                    Some(e) => sub.after_help(help_text(e)),
                    None => sub,
                }
            });
        }
        cmd
    }
    add(cmd, "")
}

/// `Examples:` and each one, code then what it does, for `--help`.
fn help_text(e: &Entry) -> String {
    let mut out = String::from("Examples:");
    for x in e.examples {
        out.push_str(&format!("\n  {}\n      {}", x.code, x.en));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    use serde_json::Value;

    /// Splits an example command line into its arguments: spaces separate,
    /// double quotes group (no escapes inside: the examples need none).
    fn split(line: &str) -> Vec<String> {
        let mut args = Vec::new();
        let mut cur = String::new();
        let (mut quoted, mut any) = (false, false);
        for c in line.chars() {
            match c {
                '"' => {
                    quoted = !quoted;
                    any = true;
                }
                ' ' if !quoted => {
                    if any {
                        args.push(std::mem::take(&mut cur));
                        any = false;
                    }
                }
                c => {
                    cur.push(c);
                    any = true;
                }
            }
        }
        if any {
            args.push(cur);
        }
        args
    }

    /// Every visible command path, groups included.
    fn paths() -> Vec<(String, bool)> {
        fn walk(cmd: &clap::Command, path: &str, out: &mut Vec<(String, bool)>) {
            for sub in cmd.get_subcommands() {
                if sub.is_hide_set() || sub.get_name() == "help" {
                    continue;
                }
                let p = if path.is_empty() {
                    sub.get_name().to_owned()
                } else {
                    format!("{path} {}", sub.get_name())
                };
                let group = sub.get_subcommands().any(|s| s.get_name() != "help");
                out.push((p.clone(), group));
                walk(sub, &p, out);
            }
        }
        let mut out = Vec::new();
        walk(&crate::Cli::command(), "", &mut out);
        out
    }

    #[test]
    fn every_command_has_its_summary_and_examples() {
        let paths = paths();
        for (path, group) in &paths {
            let e = cli(path).unwrap_or_else(|| panic!("no entry for nomd {path}"));
            assert!(!e.pt.is_empty(), "nomd {path}: no Portuguese summary");
            assert!(*group || !e.examples.is_empty(), "nomd {path}: no example");
        }
        for e in CLI {
            assert!(
                paths.iter().any(|(p, _)| p == e.name),
                "entry for a command that does not exist: {}",
                e.name
            );
        }
    }

    #[test]
    fn every_command_example_parses() {
        let cmd = with_examples(crate::Cli::command());
        for e in CLI {
            for x in e.examples {
                let args = split(x.code);
                assert_eq!(args[0], "nomd", "{}", x.code);
                // The example runs the command it is listed under.
                let words: Vec<&str> = e.name.split(' ').collect();
                assert_eq!(&args[1..=words.len()], words.as_slice(), "{}", x.code);
                if let Err(err) = cmd.clone().try_get_matches_from(&args) {
                    panic!("{}: {err}", x.code);
                }
            }
        }
        assert_eq!(
            split(r#"nomd add "a b" -k bug"#),
            vec!["nomd", "add", "a b", "-k", "bug"]
        );
    }

    #[test]
    fn every_tool_has_its_summary_and_valid_examples() {
        let tools = crate::mcp::tools();
        for t in &tools {
            let e = mcp(&t.name).unwrap_or_else(|| panic!("no entry for tool {}", t.name));
            assert!(!e.pt.is_empty() && !e.examples.is_empty(), "{}", t.name);
            let props = t.input_schema.get("properties").and_then(Value::as_object);
            let required: Vec<&str> = t
                .input_schema
                .get("required")
                .and_then(Value::as_array)
                .map(|r| r.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            for x in e.examples {
                let args: Value =
                    serde_json::from_str(x.code).unwrap_or_else(|err| panic!("{}: {err}", x.code));
                let args = args.as_object().expect("an object");
                for k in args.keys() {
                    assert!(
                        props.is_some_and(|p| p.contains_key(k)),
                        "{}: unknown parameter {k}",
                        t.name
                    );
                }
                for r in &required {
                    assert!(args.contains_key(*r), "{}: missing {r}", t.name);
                }
            }
        }
        for e in MCP {
            assert!(
                tools.iter().any(|t| t.name == e.name),
                "entry for a tool that does not exist: {}",
                e.name
            );
        }
    }

    #[test]
    fn help_shows_the_examples() {
        let mut cmd = with_examples(crate::Cli::command());
        let help = cmd
            .find_subcommand_mut("rule")
            .and_then(|r| r.find_subcommand_mut("add"))
            .unwrap()
            .render_help()
            .to_string();
        assert!(help.contains("Examples:"), "{help}");
        assert!(help.contains("nomd rule add \"Run cargo test before every commit\" --always"));
    }

    /// #842: the help of `nomd ls --status` missed the statuses added later.
    #[test]
    fn the_status_filter_names_every_status() {
        let cmd = crate::Cli::command();
        let help = cmd
            .find_subcommand("ls")
            .and_then(|ls| ls.get_arguments().find(|a| a.get_id() == "status"))
            .and_then(|a| a.get_help())
            .unwrap()
            .to_string();
        let listed: Vec<&str> = help
            .split_once(": ")
            .unwrap()
            .1
            .trim_end_matches('.')
            .split(", ")
            .collect();
        for status in nomd_core::Status::ALL {
            assert!(listed.contains(&status.as_str()), "{status}: {help}");
        }
        assert_eq!(listed.len(), nomd_core::Status::ALL.len(), "{help}");
    }
}
