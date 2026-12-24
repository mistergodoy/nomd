//! The two READMEs say the same thing (#135, #398): README.pt-BR.md is the
//! translation of README.md, and a change to one goes with the other. What a
//! translation keeps is compared: the headings, list items and table rows,
//! in order, the commands of the code blocks and the names in inline code.
//! A paragraph of prose alone, with none of these, is not seen.
//! The diagrams they show go in pairs, one per language (#669).
//! What the READMEs say of the MCP tools is read against the server (#396).

#[path = "../../nomd-core/tests/common/mod.rs"]
mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::process::Stdio;

use regex::Regex;
use serde_json::Value;

/// What the Portuguese README translates inside code.
const TRANSLATED: [(&str, &str); 4] = [
    ("cd seu-repo", "cd your-repo"),
    ("achado.md", "found.md"),
    ("tela.png", "screen.png"),
    ("![alt](nome)", "![alt](name)"),
];

struct Readme {
    /// The marker of each heading, list item, table row and quote, in order.
    shape: Vec<String>,
    /// The lines of the code blocks, without comments and quoted text (both
    /// translated).
    commands: Vec<String>,
    /// How many times each name comes in inline code.
    names: BTreeMap<String, usize>,
}

fn read(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    TRANSLATED
        .iter()
        .fold(text.replace("\r\n", "\n"), |t, (pt, en)| t.replace(pt, en))
}

fn parse(text: &str) -> Readme {
    let marker = Regex::new(r"^\s*(#+ |- |\d+\. |\||>)").unwrap();
    let quoted = Regex::new(r#""[^"]*""#).unwrap();
    let comment = Regex::new(r"\s+#.*").unwrap();
    let span = Regex::new(r"`([^`]+)`").unwrap();
    let placeholder = Regex::new(r"<[^>]*>").unwrap();

    let (mut shape, mut commands, mut prose) = (Vec::new(), Vec::new(), String::new());
    // The language of the code block the line is in.
    let mut block: Option<String> = None;
    for line in text.lines() {
        if let Some(fence) = line.trim_start().strip_prefix("```") {
            block = match block {
                Some(_) => None,
                None => Some(fence.to_owned()),
            };
        } else if let Some(language) = &block {
            // A block with no language is a drawing or an output.
            if language == "sh" {
                let line = quoted.replace_all(line, "\"\"");
                commands.push(comment.replace(&line, "").trim().to_owned());
            }
        } else {
            if let Some(m) = marker.captures(line) {
                shape.push(m[1].trim().to_owned());
            }
            prose.push_str(line);
            prose.push('\n');
        }
    }
    let mut names = BTreeMap::new();
    for m in span.captures_iter(&prose) {
        let name = m[1].split_whitespace().collect::<Vec<_>>().join(" ");
        let name = placeholder.replace_all(&name, "<>").into_owned();
        *names.entry(name).or_default() += 1;
    }
    Readme {
        shape,
        commands,
        names,
    }
}

#[test]
fn the_portuguese_readme_follows_the_english_one() {
    let (en, pt) = (parse(&read("README.md")), parse(&read("README.pt-BR.md")));
    let count = |r: &Readme, name: &String| r.names.get(name).copied().unwrap_or(0);
    let differ: Vec<String> = en
        .names
        .keys()
        .chain(pt.names.keys().filter(|n| !en.names.contains_key(*n)))
        .filter(|n| count(&en, n) != count(&pt, n))
        .map(|n| {
            format!(
                "`{n}`: {} in English, {} in Portuguese",
                count(&en, n),
                count(&pt, n)
            )
        })
        .collect();
    assert!(
        differ.is_empty(),
        "README.md and README.pt-BR.md name different things (#135: a change goes into both):\n{}",
        differ.join("\n")
    );
    assert_eq!(en.commands, pt.commands, "the commands of the two READMEs");
    assert_eq!(
        en.shape, pt.shape,
        "the headings, lists and tables of the two READMEs"
    );
    assert!(
        en.commands.len() > 50 && en.shape.len() > 100,
        "nothing read"
    );
}

/// The diagrams (#669): each README shows its own language's, the same ones
/// in the same order, each a file of the repository, with a text for who does
/// not see it; no file of `docs/images` is left without a README showing it.
#[test]
fn the_readmes_show_the_same_diagrams() {
    let image = Regex::new(r"!\[([^\]]*)\]\(docs/images/([\w.-]+)\)").unwrap();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/images");
    let shown = |name: &str| -> Vec<String> {
        image
            .captures_iter(&read(name))
            .map(|m| {
                assert!(m[1].len() > 40, "{name}: {} says too little", &m[2]);
                m[2].to_owned()
            })
            .collect()
    };
    let (en, pt) = (shown("README.md"), shown("README.pt-BR.md"));
    assert!(!en.is_empty(), "nothing read");
    let translated: Vec<String> = en.iter().map(|f| f.replace(".svg", ".pt-BR.svg")).collect();
    assert_eq!(translated, pt, "the diagrams of the two READMEs");
    let files: BTreeSet<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(files, en.into_iter().chain(pt).collect(), "{dir:?}");
}

/// The answer of `nomd mcp` to `tools/list`.
fn tools_list() -> Value {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    drop(nomd_core::Store::open(&db, nomd_core::Actor::default()).unwrap());
    let mut child = common::command(env!("CARGO_BIN_EXE_nomd"))
        .arg("--db")
        .arg(&db)
        .arg("mcp")
        .current_dir(dir.path())
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env("NOMD_KIND_JUDGE", "off")
        .env("NOMD_JUDGE", "off")
        .env("NOMD_RELEVANCE", "off")
        .env("USERPROFILE", dir.path())
        .env("HOME", dir.path())
        .env("NOMD_STATE_DIR", dir.path().join("state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(
            br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}
"#,
        )
        .unwrap();
    // The server stops when its input ends, and may do so before it answers:
    // the input stays open until the answer comes.
    let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
    let answer = std::iter::from_fn(|| {
        let mut line = String::new();
        let read = std::io::BufRead::read_line(&mut out, &mut line).unwrap();
        (read > 0).then(|| serde_json::from_str::<Value>(&line).unwrap())
    })
    .find(|v| v["id"] == 2);
    drop(stdin);
    child.wait().unwrap();
    answer.expect("no answer to tools/list")["result"].clone()
}

#[test]
fn the_readmes_list_the_tools_of_the_server() {
    let answer = tools_list();
    println!(
        "SIZE {}",
        serde_json::to_string(&answer).unwrap().chars().count()
    );
    let tools: BTreeSet<&str> = answer["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    let list = Regex::new(r"(\d+) (?:MCP tools|ferramentas MCP):\n\n((?:(?:- |  ).*\n)+)").unwrap();
    let span = Regex::new(r"`([^`]+)`").unwrap();
    for name in ["README.md", "README.pt-BR.md"] {
        let text = read(name);
        let found = list.captures(&text).expect(name);
        let listed: BTreeSet<&str> = span
            .captures_iter(&found[2])
            .map(|m| m.get(1).unwrap().as_str())
            .collect();
        assert_eq!(listed, tools, "the tools {name} lists");
        assert_eq!(found[1], tools.len().to_string(), "how many, in {name}");
    }
}

/// The fixed cost of the tool list aged unseen in the READMEs, from 11 KB to
/// 32 KB (#397): more than a fifth away, it is to be measured again (its
/// tokens and its date with it).
#[test]
fn the_readmes_give_the_size_of_the_tool_list() {
    let size = tools_list().to_string().chars().count() as f64 / 1000.0;
    let given = Regex::new(r"~(\d+) KB (?:per session|por\s+sessão)").unwrap();
    for name in ["README.md", "README.pt-BR.md"] {
        let text = read(name);
        let given: f64 = given.captures(&text).expect(name)[1].parse().unwrap();
        assert!(
            (given / size - 1.0).abs() <= 0.2,
            "{name} gives the MCP tool list as ~{given} KB; it is {size:.1} KB"
        );
    }
}
