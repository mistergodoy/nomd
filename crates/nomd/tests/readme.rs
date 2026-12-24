//! The two READMEs say the same thing (#135, #398): README.pt-BR.md is the
//! translation of README.md, and a change to one goes with the other. What a
//! translation keeps is compared: the headings, list items and table rows,
//! in order, the commands of the code blocks and the names in inline code.
//! A paragraph of prose alone, with none of these, is not seen.

use std::collections::BTreeMap;
use std::path::Path;

use regex::Regex;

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
