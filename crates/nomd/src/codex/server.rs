//! nomd's MCP server in the `config.toml` of Codex's.

use anyhow::{Context as _, Result, bail};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value};

use crate::hook::PROGRAM;

/// The MCP server's name, which nomd's tools take in Codex
/// (`mcp__nomd__<tool>`, the PreToolUse matcher's).
pub(super) const SERVER: &str = "nomd";

/// What the MCP server runs: `nomd mcp --harness codex`.
const SERVER_ARGS: [&str; 3] = ["mcp", "--harness", "codex"];

/// The variables Codex passes on to nomd's MCP server (`env_vars`), the
/// ones set: where the database is, nomd's state folder and its judges'
/// settings, and where the judges' key and the state folder may come from.
/// Its hooks get the whole environment.
const FORWARDED_ENV: [&str; 17] = [
    "NOMD_DB",
    "NOMD_STATE_DIR",
    "NOMD_JUDGE",
    "NOMD_JUDGE_CMD",
    "NOMD_JUDGE_MODEL",
    "NOMD_JUDGE_URL",
    "NOMD_KIND_JUDGE",
    "NOMD_KIND_JUDGE_MODEL",
    "NOMD_KIND_JUDGE_URL",
    "NOMD_RELEVANCE",
    "NOMD_RELEVANCE_MODEL",
    "NOMD_RELEVANCE_URL",
    "NOMD_SUMMARY",
    "NOMD_SUMMARY_CMD",
    "NOMD_SUMMARY_MODEL",
    "TYPESAFE_API_KEY",
    "XDG_STATE_HOME",
];

/// What [`add_server`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Server {
    /// `[mcp_servers.nomd]` added.
    Added,
    /// Already there, running `nomd mcp --harness codex`, with every
    /// variable of [`FORWARDED_ENV`] in its `env_vars`.
    Present,
    /// Already there, running `nomd mcp --harness codex`, without these
    /// variables of [`FORWARDED_ENV`] in its `env_vars`: added, after the
    /// ones it had.
    Completed(Vec<&'static str>),
    /// A server named nomd that runs something else: left as it is.
    Other,
}

/// Whether the server table `server` runs `nomd mcp --harness codex`.
fn runs_server(server: &Item) -> bool {
    let Some(t) = server.as_table_like() else {
        return false;
    };
    let args: Option<Vec<&str>> = t
        .get("args")
        .and_then(Item::as_array)
        .map(|a| a.iter().map(Value::as_str).collect::<Option<_>>())
        .unwrap_or_default();
    t.get("command").and_then(Item::as_str) == Some(PROGRAM)
        && args.as_deref() == Some(&SERVER_ARGS[..])
}

/// The server's settings, in `[mcp_servers.nomd]`.
fn server_table() -> Table {
    let mut t = Table::new();
    t.insert("command", toml_edit::value(PROGRAM));
    t.insert("args", toml_edit::value(Array::from_iter(SERVER_ARGS)));
    t.insert(
        "env_vars",
        toml_edit::value(Array::from_iter(FORWARDED_ENV)),
    );
    t
}

/// The variables of [`FORWARDED_ENV`] the server table `server` does not
/// pass on, added to its `env_vars` (made if missing), after the ones
/// there, which stay as they are; the ones added. Codex takes an entry as
/// a name or as a table with a `name` (and a `source`): either counts. An
/// `env_vars` that is not an array is refused.
fn complete_env_vars(server: &mut Item) -> Result<Vec<&'static str>> {
    let t = server
        .as_table_like_mut()
        .context("its mcp_servers.nomd is not a table")?;
    let missing = |names: &[&str]| -> Vec<&'static str> {
        FORWARDED_ENV
            .into_iter()
            .filter(|n| !names.contains(n))
            .collect()
    };
    let added = match t.get_mut("env_vars") {
        None => {
            t.insert(
                "env_vars",
                toml_edit::value(Array::from_iter(FORWARDED_ENV)),
            );
            FORWARDED_ENV.to_vec()
        }
        Some(Item::Value(Value::Array(vars))) => {
            let added = missing(
                &vars
                    .iter()
                    .filter_map(|v| {
                        v.as_str().or_else(|| {
                            v.as_inline_table()
                                .and_then(|t| t.get("name"))
                                .and_then(Value::as_str)
                        })
                    })
                    .collect::<Vec<_>>(),
            );
            for name in &added {
                vars.push(*name);
            }
            added
        }
        Some(Item::ArrayOfTables(vars)) => {
            let added = missing(
                &vars
                    .iter()
                    .filter_map(|t| t.get("name").and_then(Item::as_str))
                    .collect::<Vec<_>>(),
            );
            for name in &added {
                let mut var = Table::new();
                var.insert("name", toml_edit::value(*name));
                vars.push(var);
            }
            added
        }
        Some(_) => bail!("its mcp_servers.nomd.env_vars is not an array"),
    };
    Ok(added)
}

/// nomd's MCP server added to the Codex configuration `doc`, unless one
/// named nomd is there: in the `mcp_servers` table, made if missing, or
/// in the inline table it may be. One there that runs `nomd mcp --harness
/// codex` gets the variables of [`FORWARDED_ENV`] its `env_vars` lacks
/// ([`complete_env_vars`]); one that runs something else is left as it is.
pub(super) fn add_server(doc: &mut DocumentMut) -> Result<Server> {
    let root = doc.as_table_mut();
    if !root.contains_key("mcp_servers") {
        let mut servers = Table::new();
        servers.set_implicit(true);
        root.insert("mcp_servers", Item::Table(servers));
    }
    let servers = root
        .get_mut("mcp_servers")
        .context("mcp_servers was just made")?;
    if let Some(found) = servers.as_table_like_mut().and_then(|t| t.get_mut(SERVER)) {
        if !runs_server(found) {
            return Ok(Server::Other);
        }
        let added = complete_env_vars(found)?;
        return Ok(if added.is_empty() {
            Server::Present
        } else {
            Server::Completed(added)
        });
    }
    match servers {
        Item::Table(t) => {
            t.insert(SERVER, Item::Table(server_table()));
        }
        Item::Value(Value::InlineTable(t)) => {
            t.insert(
                SERVER,
                Value::InlineTable(InlineTable::from_iter(
                    server_table()
                        .iter()
                        .filter_map(|(k, v)| Some((k.to_owned(), v.as_value()?.clone()))),
                )),
            );
        }
        _ => bail!("its mcp_servers is not a table"),
    }
    Ok(Server::Added)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The server goes in the `mcp_servers` table, inline or not, keeping
    /// comments and the other servers; one named nomd is never replaced.
    #[test]
    fn the_server_merges_into_the_config() {
        let mut doc: DocumentMut =
            "# mine\nmodel = \"gpt-5\"\n\n[mcp_servers.other]\ncommand = \"x\"\n"
                .parse()
                .unwrap();
        assert_eq!(add_server(&mut doc).unwrap(), Server::Added);
        let text = doc.to_string();
        assert!(text.starts_with("# mine\nmodel = \"gpt-5\"\n"), "{text}");
        assert!(
            text.contains("[mcp_servers.other]\ncommand = \"x\"\n"),
            "{text}"
        );
        assert!(
            text.contains(
                "[mcp_servers.nomd]\ncommand = \"nomd\"\nargs = [\"mcp\", \"--harness\", \"codex\"]\n"
            ),
            "{text}"
        );
        assert!(text.contains("env_vars = [\"NOMD_DB\", "), "{text}");
        assert_eq!(add_server(&mut doc).unwrap(), Server::Present);
        assert_eq!(doc.to_string(), text);

        let mut empty = DocumentMut::new();
        assert_eq!(add_server(&mut empty).unwrap(), Server::Added);
        assert!(
            empty.to_string().starts_with("[mcp_servers.nomd]\n"),
            "{empty}"
        );

        let mut inline: DocumentMut = "mcp_servers = { a = { command = \"a\" } }\n"
            .parse()
            .unwrap();
        assert_eq!(add_server(&mut inline).unwrap(), Server::Added);
        let reread: DocumentMut = inline.to_string().parse().unwrap();
        assert!(runs_server(&reread["mcp_servers"]["nomd"]), "{inline}");
        assert_eq!(reread["mcp_servers"]["a"]["command"].as_str(), Some("a"));

        let mut theirs: DocumentMut = "[mcp_servers.nomd]\ncommand = \"nomd\"\nargs = [\"mcp\"]\n"
            .parse()
            .unwrap();
        let before = theirs.to_string();
        assert_eq!(add_server(&mut theirs).unwrap(), Server::Other);
        assert_eq!(theirs.to_string(), before);

        let mut bad: DocumentMut = "mcp_servers = 1\n".parse().unwrap();
        assert!(add_server(&mut bad).is_err());
    }

    /// Review of f1a6e3e (#649): a server that runs `nomd mcp --harness
    /// codex` and does not pass on nomd's variables is not taken as
    /// registered: its `env_vars` get the ones missing, after its own,
    /// which stay, by name or as a table; written by hand without
    /// `env_vars`, inline, or as an array of tables. Then it is.
    #[test]
    fn a_servers_env_vars_get_nomds() {
        let all = |doc: &DocumentMut| -> Vec<String> {
            let reread: DocumentMut = doc.to_string().parse().unwrap();
            let vars = &reread["mcp_servers"]["nomd"]["env_vars"];
            match vars {
                Item::ArrayOfTables(t) => t
                    .iter()
                    .map(|t| t["name"].as_str().unwrap().to_owned())
                    .collect(),
                _ => vars
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .or_else(|| v.as_inline_table()?.get("name")?.as_str())
                            .unwrap()
                            .to_owned()
                    })
                    .collect(),
            }
        };
        let args = "args = [\"mcp\", \"--harness\", \"codex\"]";

        // By hand, none: all of them.
        let mut none: DocumentMut = format!(
            "# mine\n[mcp_servers.nomd]\ncommand = \"nomd\"\n{args}\nenv = {{ A = \"1\" }}\n"
        )
        .parse()
        .unwrap();
        assert_eq!(
            add_server(&mut none).unwrap(),
            Server::Completed(FORWARDED_ENV.to_vec())
        );
        assert_eq!(all(&none), FORWARDED_ENV);
        assert!(none.to_string().starts_with("# mine\n"), "{none}");
        assert_eq!(none["mcp_servers"]["nomd"]["env"]["A"].as_str(), Some("1"));
        assert_eq!(add_server(&mut none).unwrap(), Server::Present);

        // Some, the user's own among them, one as a table.
        let mut some: DocumentMut = format!(
            "[mcp_servers.nomd]\ncommand = \"nomd\"\n{args}\n\
             env_vars = [\"MINE\", {{ name = \"NOMD_DB\", source = \"local\" }}, \"NOMD_JUDGE\"]\n"
        )
        .parse()
        .unwrap();
        let Server::Completed(added) = add_server(&mut some).unwrap() else {
            panic!("{some}");
        };
        assert_eq!(added.len(), FORWARDED_ENV.len() - 2);
        assert!(!added.contains(&"NOMD_DB") && !added.contains(&"NOMD_JUDGE"));
        let names = all(&some);
        assert_eq!(names[..3], ["MINE", "NOMD_DB", "NOMD_JUDGE"]);
        for name in FORWARDED_ENV {
            assert_eq!(names.iter().filter(|n| *n == name).count(), 1, "{name}");
        }
        assert!(
            some.to_string()
                .contains("{ name = \"NOMD_DB\", source = \"local\" }"),
            "{some}"
        );
        assert_eq!(add_server(&mut some).unwrap(), Server::Present);

        // Inline, and as an array of tables.
        let mut inline: DocumentMut =
            "mcp_servers = { nomd = { command = \"nomd\", args = [\"mcp\", \"--harness\", \"codex\"] } }\n"
                .parse()
                .unwrap();
        assert!(matches!(
            add_server(&mut inline).unwrap(),
            Server::Completed(_)
        ));
        assert_eq!(all(&inline), FORWARDED_ENV);
        let mut tables: DocumentMut = format!(
            "[mcp_servers.nomd]\ncommand = \"nomd\"\n{args}\n\n\
             [[mcp_servers.nomd.env_vars]]\nname = \"MINE\"\n"
        )
        .parse()
        .unwrap();
        assert!(matches!(
            add_server(&mut tables).unwrap(),
            Server::Completed(_)
        ));
        let names = all(&tables);
        assert_eq!(names[0], "MINE");
        assert_eq!(names[1..], FORWARDED_ENV);

        // Not an array: refused.
        let mut odd: DocumentMut =
            format!("[mcp_servers.nomd]\ncommand = \"nomd\"\n{args}\nenv_vars = \"NOMD_DB\"\n")
                .parse()
                .unwrap();
        assert!(add_server(&mut odd).is_err());
    }
}
