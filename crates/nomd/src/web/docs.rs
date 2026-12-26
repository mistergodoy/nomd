//! `/docs`: every command of this binary, each with a short and a detailed
//! explanation and examples. The command line comes from the clap
//! definition (what `nomd --help` prints) and the MCP tools from the
//! server's tool router (name, description, input schema), so the page says
//! what the running binary does. The examples and the Portuguese summaries
//! come from `usage.rs`, whose tests hold them to the same definitions
//! (#115, #116); under `/pt/` the details and arguments stay in English,
//! and a note at the top says so.
//!
//! Each command is a `<details>`: closed, its name and summary (the first
//! paragraph of its help, or the first sentence of a tool's description);
//! open, the whole text, the usage line, the examples and a table of
//! arguments (help, default, accepted values, required, repeatable).
//! `/docs?open=1` renders them all open, to read through or search with the
//! browser. A command group (`rule`, `topic`, `round`...) lists its
//! subcommands, with the same summaries as theirs, and they follow as
//! entries of their own. Hidden commands (the hooks' entry point and what
//! the hooks start in the background) are left out, and so is the global
//! `--db`, said once at the top.

use std::fmt::Write as _;

use clap::{ArgAction, CommandFactory};
use nomd_core::Store;
use serde_json::Value;

use super::Res;
use super::i18n::{self, Lang, t, tf};
use super::layout::layout;
use super::markdown::inline_code;
use super::pieces::{code, esc, note, table, th};
use super::query::Params;
use crate::usage::{self, Entry};

pub(super) fn docs(store: &Store, q: &Params) -> Res {
    let open = q.flag("open");
    let mut cli = crate::Cli::command();
    cli.build();
    let commands = commands(&cli);
    let tools = crate::mcp::tools();
    let (href, label) = if open {
        ("/docs", t("Collapse all"))
    } else {
        ("/docs?open=1", t("Expand all"))
    };
    let mut c = format!(
        "<p class=\"more\"><a href=\"#cli\">{}</a> ({}) · \
         <a href=\"#mcp\">{}</a> ({}) · <a href=\"{href}\">{label}</a></p>",
        t("Command line"),
        commands.len(),
        t("MCP tools"),
        tools.len()
    );
    if i18n::lang() == Lang::Pt {
        // The summaries and examples are translated (`usage.rs`); the
        // details come from the binary's definitions, in English (#115).
        c.push_str(&note(t(
            "The summary and the examples of each command are translated; \
             its details and arguments are in English, as the binary defines them.",
        )));
    }
    let _ = write!(c, "<h2 id=\"cli\">{}</h2>", t("Command line"));
    if let Some(db) = cli.get_arguments().find(|a| a.is_global_set()) {
        c.push_str(&note(&tf(
            "Every command also takes {}: {} ({}).",
            &[
                &code(&arg_name(db)),
                &paragraphs(&help_of(db)).join(" "),
                &arg_facts(db).join(" · "),
            ],
        )));
    }
    for (path, cmd) in &commands {
        c.push_str(&cli_entry(path, cmd, open));
    }

    let _ = write!(
        c,
        "<h2 id=\"mcp\">{}</h2>{}",
        t("MCP tools"),
        note(t("What the agent calls through <code>nomd mcp</code>; \
             most have a command-line twin above."))
    );
    for tool in &tools {
        c.push_str(&mcp_entry(tool, open));
    }

    Ok(layout(
        store,
        t("Docs"),
        "docs",
        t(
            "Every command of this binary, read from its own definitions: click one for the details.",
        ),
        &c,
    ))
}

/// The subcommands of `cmd` the page shows: not the hidden ones, nor the
/// generated `help`.
fn visible(cmd: &clap::Command) -> impl Iterator<Item = &clap::Command> {
    cmd.get_subcommands()
        .filter(|c| !c.is_hide_set() && c.get_name() != "help")
}

/// The path of `sub`, a subcommand of the command at `parent`:
/// `["rule", "add"]`.
fn under(parent: &[String], sub: &clap::Command) -> Vec<String> {
    [parent, &[sub.get_name().to_owned()]].concat()
}

/// The visible commands in definition order, depth first, with their path.
fn commands(root: &clap::Command) -> Vec<(Vec<String>, &clap::Command)> {
    fn walk<'a>(
        cmd: &'a clap::Command,
        path: &[String],
        out: &mut Vec<(Vec<String>, &'a clap::Command)>,
    ) {
        for sub in visible(cmd) {
            let path = under(path, sub);
            out.push((path.clone(), sub));
            walk(sub, &path, out);
        }
    }
    let mut out = Vec::new();
    walk(root, &[], &mut out);
    out
}

fn anchor(prefix: &str, path: &[String]) -> String {
    format!("{prefix}-{}", path.join("-"))
}

fn entry_head(id: &str, name: &str, summary: &str, open: bool) -> String {
    format!(
        "<details class=\"cmd\" id=\"{}\"{}><summary><code>{}</code> <span class=\"sum\">{}</span></summary>",
        esc(id),
        if open { " open" } else { "" },
        esc(name),
        summary
    )
}

/// A command, or a group with its subcommands.
fn cli_entry(path: &[String], cmd: &clap::Command, open: bool) -> String {
    let name = path.join(" ");
    let summary = summary_of(cmd);
    let entry = usage::cli(&name);
    let mut s = entry_head(
        &anchor("cli", path),
        &format!("nomd {name}"),
        &summary_in_lang(entry, &summary),
        open,
    );
    // clap's long help starts with the summary (with its period); the
    // detail shows only what comes after it.
    if let Some(long) = cmd.get_long_about() {
        let long = paragraphs(&long.to_string());
        let skip = usize::from(
            long.first()
                .is_some_and(|p| p.trim_end_matches('.') == summary),
        );
        for p in &long[skip..] {
            let _ = write!(s, "<p>{p}</p>");
        }
    }
    if let Some(subs) = subcommands(path, cmd) {
        s.push_str(&subs);
    } else {
        let usage_line = cmd.clone().render_usage().to_string();
        let usage_line = usage_line.trim().trim_start_matches("Usage:").trim();
        let _ = write!(s, "<p class=\"usage\">{}</p>", code(usage_line));
        s.push_str(&examples(entry, None));
        s.push_str(&arguments(cmd));
    }
    s.push_str("</details>");
    s
}

/// The summary of `cmd`: the first paragraph of its help.
fn summary_of(cmd: &clap::Command) -> String {
    let about = cmd.get_about().map(|a| a.to_string()).unwrap_or_default();
    paragraphs(&about).into_iter().next().unwrap_or_default()
}

/// The subcommands of the group `cmd`, at `path`, each with the summary its
/// own entry has, in the page's language (#407); `None` for a command that has
/// none.
fn subcommands(path: &[String], cmd: &clap::Command) -> Option<String> {
    let subs: String = visible(cmd)
        .map(|sub| {
            let path = under(path, sub);
            let name = path.join(" ");
            format!(
                "<li><a href=\"#{}\"><code>nomd {}</code></a> {}</li>",
                esc(&anchor("cli", &path)),
                esc(&name),
                summary_in_lang(usage::cli(&name), &summary_of(sub))
            )
        })
        .collect();
    (!subs.is_empty()).then(|| format!("<p>{}</p><ul>{subs}</ul>", t("Subcommands:")))
}

/// The table of the arguments of `cmd`.
fn arguments(cmd: &clap::Command) -> String {
    let rows: String = cmd
        .get_arguments()
        .filter(|a| {
            !a.is_hide_set()
                && !a.is_global_set()
                && !matches!(a.get_id().as_str(), "help" | "version")
        })
        .map(|a| {
            format!(
                "<tr><td>{}</td><td>{}</td></tr>",
                code(&arg_name(a)),
                what_it_is(&help_of(a), &arg_facts(a))
            )
        })
        .collect();
    if rows.is_empty() {
        return format!("<p class=\"muted\">{}</p>", t("No arguments."));
    }
    table("args", &[th(t("Argument")), th(t("What it is"))], &rows)
}

/// The cell of an argument that says what it is: its help, and its facts
/// under it.
fn what_it_is(help: &str, facts: &[String]) -> String {
    let mut c = paragraphs(help).join("<br>");
    if !facts.is_empty() {
        let _ = write!(c, "<div class=\"note\">{}</div>", facts.join(" · "));
    }
    c
}

fn takes_value(a: &clap::Arg) -> bool {
    a.get_action().takes_values()
}

/// `<TITLE>`, `-k, --kind <KIND>`, `--apply`.
fn arg_name(a: &clap::Arg) -> String {
    let value = a
        .get_value_names()
        .and_then(|v| v.first())
        .map(|v| v.to_string())
        .unwrap_or_else(|| a.get_id().as_str().to_uppercase());
    if a.is_positional() {
        return format!("<{value}>");
    }
    let mut names = Vec::new();
    if let Some(short) = a.get_short() {
        names.push(format!("-{short}"));
    }
    if let Some(long) = a.get_long() {
        names.push(format!("--{long}"));
    }
    let mut out = names.join(", ");
    if takes_value(a) {
        let _ = write!(out, " <{value}>");
    }
    out
}

fn help_of(a: &clap::Arg) -> String {
    a.get_long_help()
        .or_else(|| a.get_help())
        .map(|h| h.to_string())
        .unwrap_or_default()
}

/// Required, repeatable, default, accepted values and environment variable.
fn arg_facts(a: &clap::Arg) -> Vec<String> {
    let mut facts = Vec::new();
    if a.is_required_set() {
        facts.push(t("required").to_owned());
    }
    let many = a.get_num_args().is_some_and(|n| n.max_values() > 1);
    if matches!(a.get_action(), ArgAction::Append) || many {
        facts.push(t("repeatable").to_owned());
    }
    if takes_value(a) {
        let defaults: Vec<_> = a
            .get_default_values()
            .iter()
            .map(|d| d.to_string_lossy().into_owned())
            .collect();
        if !defaults.is_empty() {
            facts.push(default_fact(&defaults.join(" ")));
        }
        let values: Vec<_> = a
            .get_possible_values()
            .iter()
            .filter(|v| !v.is_hide_set())
            .map(|v| code(v.get_name()))
            .collect();
        if !values.is_empty() {
            facts.push(tf("one of {}", &[&values.join(", ")]));
        }
    }
    if let Some(env) = a.get_env() {
        facts.push(tf(
            "environment variable {}",
            &[&code(&env.to_string_lossy())],
        ));
    }
    facts
}

fn default_fact(value: &str) -> String {
    tf("default {}", &[&code(value)])
}

fn mcp_entry(tool: &rmcp::model::Tool, open: bool) -> String {
    let description = tool.description.as_deref().unwrap_or_default();
    let summary = first_sentence(description);
    let entry = usage::mcp(&tool.name);
    let mut s = entry_head(
        &format!("mcp-{}", tool.name),
        &tool.name,
        &summary_in_lang(entry, &esc_code(summary.trim_end_matches('.'))),
        open,
    );
    if summary.len() < description.trim().len() {
        for p in paragraphs(description) {
            let _ = write!(s, "<p>{p}</p>");
        }
    }
    s.push_str(&parameters(tool));
    s.push_str(&examples(entry, Some(&tool.name)));
    s.push_str("</details>");
    s
}

/// The table of the parameters of `tool`, from its input schema.
fn parameters(tool: &rmcp::model::Tool) -> String {
    let props = tool
        .input_schema
        .get("properties")
        .and_then(Value::as_object)
        .filter(|p| !p.is_empty());
    let Some(props) = props else {
        return format!("<p class=\"muted\">{}</p>", t("No parameters."));
    };
    let required: Vec<&str> = tool
        .input_schema
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let rows: String = props
        .iter()
        .map(|(name, p)| {
            let help = p.get("description").and_then(Value::as_str).unwrap_or("");
            let facts = param_facts(p, required.contains(&name.as_str()));
            format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td></tr>",
                code(name),
                esc(&schema_type(p)),
                what_it_is(help, &facts)
            )
        })
        .collect();
    let heads = [th(t("Parameter")), th(t("Type")), th(t("What it is"))];
    table("args", &heads, &rows)
}

/// Required, and the default.
fn param_facts(p: &Value, required: bool) -> Vec<String> {
    let mut facts = Vec::new();
    if required {
        facts.push(t("required").to_owned());
    }
    match p.get("default") {
        None | Some(Value::Null) => {}
        Some(Value::Array(a)) if a.is_empty() => {}
        Some(Value::String(d)) => facts.push(default_fact(d)),
        Some(d) => facts.push(default_fact(&d.to_string())),
    }
    facts
}

/// The summary in the page's language: the definition's in English, the
/// table's (`usage.rs`) in Portuguese.
fn summary_in_lang(entry: Option<&Entry>, en: &str) -> String {
    match (i18n::lang(), entry) {
        (Lang::Pt, Some(e)) => esc_code(e.pt),
        _ => en.to_owned(),
    }
}

/// The examples of a command or tool (`usage.rs`, #116): the code, then
/// what it does in the page's language. A tool's arguments are shown as the
/// call: `create_item {"title": ...}`.
fn examples(entry: Option<&Entry>, tool: Option<&str>) -> String {
    let Some(e) = entry.filter(|e| !e.examples.is_empty()) else {
        return String::new();
    };
    let mut s = format!(
        "<p class=\"ex-title\">{}</p><dl class=\"examples\">",
        t("Examples")
    );
    for x in e.examples {
        let call = match tool {
            Some(name) => format!("{name} {}", x.code),
            None => x.code.to_owned(),
        };
        let what = match i18n::lang() {
            Lang::En => x.en,
            Lang::Pt => x.pt,
        };
        let _ = write!(s, "<dt>{}</dt><dd>{}</dd>", code(&call), esc_code(what));
    }
    s.push_str("</dl>");
    s
}

/// `string`, `integer or null` → `integer`, `array of string`.
fn schema_type(p: &Value) -> String {
    fn types(v: &Value) -> Vec<String> {
        match v.get("type") {
            Some(Value::String(t)) => vec![t.clone()],
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            _ => v
                .get("anyOf")
                .or_else(|| v.get("oneOf"))
                .and_then(Value::as_array)
                .map(|alts| alts.iter().flat_map(types).collect())
                .unwrap_or_default(),
        }
    }
    let named: Vec<String> = types(p)
        .into_iter()
        .filter(|t| t != "null")
        .map(|t| match (t.as_str(), p.get("items")) {
            ("array", Some(items)) => match types(items).first() {
                Some(inner) => format!("array of {inner}"),
                None => t,
            },
            _ => t,
        })
        .collect();
    if named.is_empty() {
        "any".to_owned()
    } else {
        named.join(" or ")
    }
}

/// Up to the first ". ", period included (the summary of a tool's
/// description, shown without it like clap's).
fn first_sentence(text: &str) -> &str {
    let text = text.trim();
    match text.find(". ") {
        Some(i) => &text[..=i],
        None => text,
    }
}

fn esc_code(text: &str) -> String {
    inline_code(&esc(text))
}

/// Help text as HTML paragraphs: blank lines split them, single line breaks
/// (wrapped doc comments) become spaces, backticks become `<code>`.
fn paragraphs(text: &str) -> Vec<String> {
    text.split("\n\n")
        .map(nomd_core::text::flat)
        .filter(|p| !p.is_empty())
        .map(|p| esc_code(&p))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Params, route};
    use super::*;
    use nomd_core::Actor;

    fn page(target: &str) -> String {
        let s = Store::open_in_memory(Actor::default()).unwrap();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let p = route(&s, path, &Params::parse(query));
        assert_eq!(p.status, 200);
        p.body
    }

    #[test]
    fn lists_every_visible_command_and_tool() {
        let body = page("/docs");
        let mut cli = crate::Cli::command();
        cli.build();
        let all = commands(&cli);
        assert!(all.len() > 20);
        for (path, _) in &all {
            assert!(
                body.contains(&format!("id=\"{}\"", anchor("cli", path))),
                "missing nomd {}",
                path.join(" ")
            );
        }
        // Groups bring their subcommands.
        assert!(body.contains("id=\"cli-rule-add\""));
        assert!(body.contains("<a href=\"#cli-topic-merge\"><code>nomd topic merge</code></a>"));
        // Hidden entry points and the generated help stay out.
        assert!(!body.contains("id=\"cli-hook\""));
        assert!(!body.contains("id=\"cli-summarize-session\""));
        assert!(!body.contains("id=\"cli-upkeep\""));
        assert!(!body.contains("id=\"cli-help\""));

        let tools = crate::mcp::tools();
        assert!(tools.len() > 15);
        for t in &tools {
            assert!(
                body.contains(&format!("id=\"mcp-{}\"", t.name)),
                "missing {}",
                t.name
            );
        }
    }

    #[test]
    fn details_hold_usage_arguments_and_parameters() {
        let body = page("/docs");
        // Short and detailed: the summary line, then the long help.
        assert!(body.contains(
            "<details class=\"cmd\" id=\"cli-search\"><summary><code>nomd search</code> \
             <span class=\"sum\">Full-text search over titles, bodies and resolutions</span></summary>\
             <p>Words are matched by stem"
        ));
        assert!(body.contains(
            "<span class=\"sum\">Link two items (src blocks/related/supersedes/duplicates dst), \
             or remove a link</span></summary><table"
        ));
        assert!(body.contains("<code>word*</code> searches by prefix"));
        assert!(body.contains("<code>-k, --kind &lt;KIND&gt;</code>"));
        assert!(body.contains("default <code>task</code>"));
        assert!(body.contains("one of <code>jev</code>, <code>claude</code>"));
        assert!(body.contains("environment variable <code>NOMD_DB</code>"));
        // The global --db is said once, not in every table.
        assert_eq!(body.matches("--db").count(), 1);
        // MCP: parameters from the input schema.
        assert!(body.contains("<td><code>status</code></td><td>string</td>"));
        assert!(body.contains("<td><code>tags</code></td><td>array of string</td>"));
        assert!(!body.contains("<details class=\"cmd\" id=\"cli-add\" open>"));
        assert!(page("/docs?open=1").contains("<details class=\"cmd\" id=\"cli-add\" open>"));
    }

    #[test]
    fn examples_and_portuguese_summaries() {
        let en = page("/docs");
        // A command's examples, with what each does (#116).
        assert!(en.contains(
            "<dt><code>nomd link 3 blocks 5</code></dt>\
             <dd>5 leaves the to-do list until 3 is done.</dd>"
        ));
        // A tool's, as the call.
        assert!(en.contains("<code>start {&quot;id&quot;: 12}</code>"));
        assert!(!en.contains("are in English, as the binary defines them"));

        // In Portuguese (#115): the summary and the examples translated,
        // the details in English, and a note that says so.
        let s = Store::open_in_memory(Actor::default()).unwrap();
        let pt = route(&s, "/pt/docs", &Params::parse("")).body;
        assert!(
            pt.contains("os detalhes e os argumentos estão em inglês"),
            "{pt}"
        );
        assert!(pt.contains("<code>nomd link</code> <span class=\"sum\">Liga dois itens</span>"));
        assert!(pt.contains("<dd>O 5 sai da lista A Fazer até o 3 terminar.</dd>"));
        assert!(pt.contains("<span class=\"sum\">Move um item para open"));
        // A group's list of subcommands has the same summaries as their
        // own entries (#407).
        let listed = "<a href=\"#cli-branch-ls\"><code>nomd branch ls</code></a> ";
        assert!(en.contains(&format!(
            "{listed}Branches known to the database and what the repository says</li>"
        )));
        assert!(pt.contains(&format!(
            "{listed}As branches que o banco conhece e o que o repositório diz delas</li>"
        )));
        assert!(!pt.contains("Branches known to the database"));
        assert!(
            pt.contains("Words are matched by stem"),
            "details stay in English"
        );
    }

    #[test]
    fn helpers() {
        assert_eq!(first_sentence("One. Two."), "One.");
        assert_eq!(first_sentence("Only one."), "Only one.");
        assert_eq!(
            paragraphs("a `b`\nc\n\nd <e>"),
            vec!["a <code>b</code> c", "d &lt;e&gt;"]
        );
        let t: Value = serde_json::json!({"type": ["integer", "null"]});
        assert_eq!(schema_type(&t), "integer");
        let t: Value = serde_json::json!({"type": "array", "items": {"type": "string"}});
        assert_eq!(schema_type(&t), "array of string");
    }
}
