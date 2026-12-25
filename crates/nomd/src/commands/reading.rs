//! Reading the items: the lists, the search and one item.

use anyhow::Result;
use nomd_core::render::{self, History};
use nomd_core::{ItemFilter, Kind, Status, Store};

use super::recorded;
use crate::output::{out, outln};

/// `nomd ls`; `all` is every status, archived included.
pub(super) fn list(
    store: &Store,
    statuses: Vec<Status>,
    kinds: Vec<Kind>,
    tags: Vec<String>,
    all_tags: bool,
    all: bool,
) -> Result<()> {
    let filter = ItemFilter {
        statuses: if all { Status::ALL.to_vec() } else { statuses },
        kinds,
        tags,
        all_tags,
        include_archived: all,
    };
    out!("{}", render::item_list(&store.list_items(&filter)?));
    Ok(())
}

/// `nomd todo`: what is started or waits comes first (#591); the to-do list,
/// its first `count` items, has a heading when something came before it.
pub(super) fn todo(
    store: &Store,
    count: Option<usize>,
    tags: &[String],
    all_tags: bool,
    all_topics: bool,
) -> Result<()> {
    let sections = render::work_sections(&store.work_sections(tags, all_tags)?);
    let heading = if sections.is_empty() { "" } else { "todo:\n" };
    let list = render::todo_view(&store.todo_view(tags, all_tags, all_topics)?, count);
    let waiting = render::waiting_line(&store.waiting_on_items()?);
    out!("{sections}{heading}{list}{waiting}");
    Ok(())
}

/// `nomd show`: counts as a pull for the metrics, inside a session.
pub(super) fn show(store: &mut Store, id: i64, history: History, full: bool) -> Result<()> {
    let mark = store.event_mark()?;
    let text = store.show_text(id, history, full)?;
    out!("{text}");
    recorded(store.record_pull(id, "nomd show", &text, mark))
}

/// `nomd citations`: the live items whose text cites `#N` with no link (#240),
/// or only item `id`.
pub(super) fn citations(store: &Store, id: Option<i64>, limit: Option<usize>) -> Result<()> {
    let found = store.citations_without_links(id)?;
    let Some((first, cites)) = found.first() else {
        outln!("(every citation has a link)");
        return Ok(());
    };
    let total: usize = found.iter().map(|(_, c)| c.len()).sum();
    // 0 is the whole list, as in `todo` (#380), not none of it.
    let shown = limit
        .filter(|&n| n > 0)
        .unwrap_or(found.len())
        .min(found.len());
    for (item, cited) in &found[..shown] {
        outln!(
            "#{} {}/{}: {}",
            item.id,
            item.kind,
            item.status,
            render::one_line(&item.title)
        );
        for c in cited {
            outln!(
                "  cites #{} {}/{}: {}",
                c.id,
                c.kind,
                c.status,
                render::one_line(&c.title)
            );
        }
    }
    if shown < found.len() {
        outln!("... and {} more item(s)", found.len() - shown);
    }
    outln!(
        "{total} citation(s) with no link in {} item(s). A suggestion: link the ones that bear \
         on each other (nomd link {} related {}); a passing mention needs nothing.",
        found.len(),
        first.id,
        cites[0].id
    );
    Ok(())
}

/// `nomd search`.
pub(super) fn search(
    store: &Store,
    query: &[String],
    limit: usize,
    tags: &[String],
    all_tags: bool,
) -> Result<()> {
    let (query, phrases) = search_query(query);
    let hits = store.search_tagged(&query, tags, all_tags, limit)?;
    if hits.is_empty() {
        outln!("(no matches)");
        if let Some(hint) = phrase_hint(&phrases) {
            outln!("{hint}");
        }
    }
    for item in &hits {
        outln!("{}", render::item_line(item));
    }
    Ok(())
}

/// The query `nomd search` runs, from its arguments, and the arguments it
/// made phrases (#365). The shell takes the quotes off (bash, PowerShell
/// and cmd alike), so `"relevance judge"` arrives as one argument with a
/// space and no quotes: only quotes put the space there, and the query
/// syntax reads quotes as a phrase. One with its own `"` keeps its syntax
/// (the whole query in one argument, as the MCP tool takes it); one with a
/// `*` stays words, since a phrase holds no prefix.
fn search_query(args: &[String]) -> (String, Vec<&str>) {
    let mut phrases = Vec::new();
    let query: Vec<String> = args
        .iter()
        .map(|a| {
            let t = a.trim();
            if t.contains(char::is_whitespace) && !t.contains(['"', '*']) {
                phrases.push(t);
                format!("\"{t}\"")
            } else {
                a.clone()
            }
        })
        .collect();
    (query.join(" "), phrases)
}

/// Under `(no matches)`, when arguments became phrases: how to search for
/// any of their words instead, the reading of `nomd search "a b c"` that
/// an agent used to quoting may have meant.
fn phrase_hint(phrases: &[&str]) -> Option<String> {
    let quoted: Vec<String> = phrases.iter().map(|p| format!("\"{p}\"")).collect();
    let (what, verb) = match quoted.len() {
        0 => return None,
        1 => ("a phrase", "was"),
        _ => ("phrases", "were"),
    };
    Some(format!(
        "{} {verb} searched as {what}: an argument with spaces is one, its words in that \
         order. For any of the words, pass them as separate arguments, without quotes.",
        quoted.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_argument_with_spaces_is_a_phrase() {
        let q = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
            let (query, phrases) = search_query(&args);
            let phrases: Vec<String> = phrases.into_iter().map(str::to_owned).collect();
            (query, phrases)
        };
        let none: Vec<String> = Vec::new();
        // Separate arguments: words, as before.
        assert_eq!(
            q(&["relevance", "judge"]),
            ("relevance judge".into(), none.clone())
        );
        // What the shell leaves of `"relevance judge"` (#365).
        assert_eq!(
            q(&["relevance judge"]),
            (
                "\"relevance judge\"".into(),
                vec!["relevance judge".to_owned()]
            )
        );
        assert_eq!(
            q(&[" banco de\tdados ", "lento"]),
            (
                "\"banco de\tdados\" lento".into(),
                vec!["banco de\tdados".to_owned()]
            )
        );
        // Spaces only around one word: still a word.
        assert_eq!(q(&[" parser "]), (" parser ".into(), none.clone()));
        // Its own quotes: the query syntax, whole, as the MCP tool takes it.
        assert_eq!(
            q(&["\"banco de dados\" lento"]),
            ("\"banco de dados\" lento".into(), none.clone())
        );
        // A prefix: words, since a phrase holds none.
        assert_eq!(q(&["config* parser"]), ("config* parser".into(), none));
    }

    #[test]
    fn the_hint_names_the_phrases() {
        assert_eq!(phrase_hint(&[]), None);
        let one = phrase_hint(&["relevance judge"]).unwrap();
        assert!(
            one.starts_with("\"relevance judge\" was searched as a phrase:"),
            "{one}"
        );
        let two = phrase_hint(&["a b", "c d"]).unwrap();
        assert!(
            two.starts_with("\"a b\", \"c d\" were searched as phrases:"),
            "{two}"
        );
        assert!(two.contains("separate arguments, without quotes"), "{two}");
    }
}
