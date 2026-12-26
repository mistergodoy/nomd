//! `/topics`: the topics, with their counts.

use std::fmt::Write as _;

use nomd_core::topics::Topic;
use nomd_core::{Status, Store};

use super::Res;
use super::i18n::{t, tf};
use super::layout::layout;
use super::pieces::{esc, status_label, table, th, th_num};
use super::query::encode;

pub(super) fn topics(store: &Store) -> Res {
    let (version, topics) = store.list_topics()?;
    let mut heads = vec![
        th(t("Topic")),
        th(t("What belongs under it")),
        th(t("Aliases")),
    ];
    heads.extend(Status::ALL.iter().map(|s| th_num(status_label(*s))));
    let rows: String = topics.iter().map(topic_row).collect();
    let c = format!(
        "<p class=\"count-line\">{} · topics_version {version}</p>{}",
        tf("{} topic(s)", &[&topics.len()]),
        table("", &heads, &rows)
    );
    Ok(layout(
        store,
        t("Topics"),
        "topics",
        t("The project's vocabulary: the only values item tags take."),
        &c,
    ))
}

fn topic_row(t: &Topic) -> String {
    let mut row = format!(
        "<tr><td><a href=\"/items?tag={}&amp;closed=1\">{}</a></td><td>{}</td><td>{}</td>",
        encode(&t.name),
        esc(&t.name),
        esc(&t.description),
        esc(&t.aliases.join(", "))
    );
    for s in Status::ALL {
        let n = t.counts.get(s).copied().unwrap_or(0);
        if n == 0 {
            row.push_str("<td class=\"num muted\">·</td>");
        } else {
            let _ = write!(
                row,
                "<td class=\"num\"><a href=\"/items?tag={}&amp;status={s}\">{n}</a></td>",
                encode(&t.name)
            );
        }
    }
    row.push_str("</tr>");
    row
}

#[cfg(test)]
mod tests {
    use crate::web::tests::{get, store};

    #[test]
    fn topics_page_counts_items() {
        let s = store();
        let p = get(&s, "/topics");
        assert!(p.body.contains("Reading source files into a tree."));
        assert!(p.body.contains("/items?tag=parser&amp;status=open\">1</a>"));
    }
}
