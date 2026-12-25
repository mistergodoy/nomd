//! What every page is made of: the frame with its menu, badges, selects, and
//! the style sheet.

use std::fmt::Write as _;

use nomd_core::{Item, Kind, Status, Store};

use super::i18n::{self, Lang, t, tf};
use super::query::encode;

/// An item's due date, with its period if it recurs (#122).
pub(super) fn due_text(i: &Item) -> Option<String> {
    let due = esc(i.due.as_deref()?);
    Some(match i.every {
        Some(n) => tf("{}, every {} days", &[&due, &n]),
        None => due,
    })
}

// ---------------------------------------------------------------- fragments

pub(super) fn layout(store: &Store, title: &str, nav: &str, intro: &str, content: &str) -> String {
    const NAV: &[(&str, &str, &str)] = &[
        ("start", "/", "Start"),
        ("owner", "/owner", "Waiting on you"),
        ("rules", "/rules", "Rules"),
        ("handoff", "/handoff", "Handoff"),
        ("sessions", "/sessions", "Sessions"),
        ("items", "/items", "Items"),
        ("rounds", "/rounds", "Rounds"),
        ("topics", "/topics", "Topics"),
        ("docs", "/docs", "Docs"),
    ];
    // Views of the items: tabs under Items, not menu entries of their own.
    const ITEM_TABS: &[(&str, &str, &str)] = &[
        ("items", "/items", "All"),
        ("todo", "/todo", "TODO"),
        ("review", "/items?status=review", "In review"),
        ("task", "/items?kind=task", "Tasks"),
        ("bug", "/items?kind=bug", "Bugs"),
        ("debt", "/items?kind=debt", "Debts"),
        ("decision", "/items?kind=decision", "Decisions"),
        ("note", "/items?kind=note", "Notes"),
    ];
    let in_items = nav == "item" || ITEM_TABS.iter().any(|(k, _, _)| *k == nav);
    let mut out = String::with_capacity(content.len() + 4096);
    let _ = write!(
        out,
        "<!DOCTYPE html><html lang=\"{}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{} · nomd</title><style>{CSS}</style></head><body><header><nav>\
         <a class=\"brand\" href=\"/\">nomd</a>",
        match i18n::lang() {
            Lang::En => "en",
            Lang::Pt => "pt-BR",
        },
        esc(title)
    );
    // How many wait on the owner (#554), by the menu entry.
    let asked = store.awaiting_owner().map_or(0, |v| v.len());
    for (key, href, label) in NAV {
        let active = *key == nav || (*key == "items" && in_items);
        let class = if active { " class=\"active\"" } else { "" };
        let count = if *key == "owner" && asked > 0 {
            format!(" <span class=\"count\">{asked}</span>")
        } else {
            String::new()
        };
        let _ = write!(
            out,
            "<a href=\"{}\"{class}>{}{count}</a>",
            esc(href),
            t(label)
        );
    }
    let _ = write!(
        out,
        "<form method=\"get\" action=\"/items\" class=\"quick\">\
         <input type=\"search\" name=\"q\" placeholder=\"{0}\" aria-label=\"{0}\">\
         <input type=\"hidden\" name=\"closed\" value=\"1\"></form>{LANG_LINK}</nav>",
        t("Search items")
    );
    if in_items {
        let _ = write!(
            out,
            "<nav class=\"tabs\" aria-label=\"{}\">",
            t("Item views")
        );
        for (key, href, label) in ITEM_TABS {
            let class = if *key == nav { " class=\"active\"" } else { "" };
            let _ = write!(out, "<a href=\"{}\"{class}>{}</a>", esc(href), t(label));
        }
        out.push_str("</nav>");
    }
    out.push_str("</header><main>");
    let _ = write!(out, "<h1>{}</h1>", esc(title));
    if !intro.is_empty() {
        let _ = write!(out, "<p class=\"intro\">{}</p>", esc(intro));
    }
    out.push_str(content);
    let db = store.connection().path().unwrap_or("(in memory)");
    let _ = write!(
        out,
        "</main><footer>nomd web · {} · {} · {}</footer></body></html>",
        t("context manager for AI coding agents"),
        t("writes only through its forms"),
        esc(db)
    );
    // Every link of the page stays in its language: the pages build them
    // from `/`, and in Portuguese they move under `/pt/`. Database text is
    // escaped, so these are only the page's own. Then the language link,
    // which goes out of it.
    if i18n::lang() == Lang::Pt {
        out = out
            .replace("href=\"/", "href=\"/pt/")
            .replace("action=\"/", "action=\"/pt/");
    }
    let (href, code, name) = i18n::other();
    out.replacen(
        LANG_LINK,
        &format!(
            "<a class=\"lang\" href=\"{}\" hreflang=\"{code}\" lang=\"{code}\">{name}</a>",
            esc(&href)
        ),
        1,
    )
}

/// Where the language link goes in the menu (`layout`).
const LANG_LINK: &str = "<!--lang-->";

pub(super) fn select<'a>(
    name: &str,
    label: &str,
    any: &str,
    current: Option<&str>,
    options: impl Iterator<Item = (&'a str, &'a str)>,
) -> String {
    let mut s = format!(
        "<label>{label} <select name=\"{name}\"><option value=\"\">{}</option>",
        esc(any)
    );
    for (value, shown) in options {
        let sel = if current == Some(value) {
            " selected"
        } else {
            ""
        };
        let _ = write!(
            s,
            "<option value=\"{}\"{sel}>{}</option>",
            esc(value),
            esc(shown)
        );
    }
    s.push_str("</select></label>");
    s
}

pub(super) fn tag_link(tag: &str) -> String {
    format!(
        "<a class=\"tag\" href=\"/items?tag={}\">{}</a>",
        encode(tag),
        esc(tag)
    )
}

pub(super) fn kind_badge(k: Kind) -> String {
    format!("<span class=\"badge k-{k}\">{}</span>", kind_label(k))
}

/// The kind as shown; the value in URLs and forms stays `k.as_str()`.
pub(super) fn kind_label(k: Kind) -> &'static str {
    t(k.as_str())
}

pub(super) fn status_badge(s: Status) -> String {
    format!(
        "<span class=\"badge st-{}\">{}</span>",
        s.as_str(),
        status_label(s)
    )
}

pub(super) fn status_label(s: Status) -> &'static str {
    t(match s {
        Status::InProgress => "in progress",
        Status::Review => "in review",
        Status::AwaitingOwner => "waiting on the owner",
        s => s.as_str(),
    })
}

pub(super) fn checked(on: bool) -> &'static str {
    if on { " checked" } else { "" }
}

/// HTML-escaped.
pub(super) fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

const CSS: &str = r#"
:root{--bg:#fbfbfa;--fg:#1f2328;--muted:#6a737d;--line:#e3e3e0;--card:#fff;--accent:#2f6fde;--soft:#f1f3f5}
@media (prefers-color-scheme:dark){:root{--bg:#17191c;--fg:#e6e6e3;--muted:#9aa1a9;--line:#30343a;--card:#1f2226;--accent:#6ea2ff;--soft:#262a30}}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.5 system-ui,-apple-system,"Segoe UI",sans-serif}
a{color:var(--accent);text-decoration:none}a:hover{text-decoration:underline}
header{position:sticky;top:0;background:var(--card);border-bottom:1px solid var(--line);z-index:1}
nav{display:flex;flex-wrap:wrap;align-items:center;gap:.15rem .25rem;max-width:1200px;margin:0 auto;padding:.5rem 1rem}
nav a{padding:.25rem .55rem;border-radius:6px;color:var(--fg)}
nav a.active{background:var(--soft);font-weight:600}
nav a.brand{font-weight:700;margin-right:.5rem}
nav.tabs{padding:0 1rem;gap:0;border-top:1px solid var(--line);flex-wrap:nowrap;overflow-x:auto;white-space:nowrap}
nav.tabs a{border-radius:0;padding:.4rem .8rem;border-bottom:2px solid transparent;color:var(--muted)}
nav.tabs a.active{background:none;color:var(--fg);border-bottom-color:var(--accent)}
nav .quick{margin-left:auto}
main{max-width:1200px;margin:0 auto;padding:1rem 1rem 3rem}
h1{font-size:1.5rem;margin:.5rem 0 .25rem}h2{font-size:1.1rem;margin:1.5rem 0 .5rem}h3{font-size:.8rem;text-transform:uppercase;letter-spacing:.04em;color:var(--muted);margin:.75rem 0 .25rem}
.intro{color:var(--muted);margin:0 0 1rem}
.count{font-weight:400;color:var(--muted);font-size:.9rem}.count-line{color:var(--muted);margin:.5rem 0}
.empty,.muted{color:var(--muted)}.more{margin:.25rem 0 0;font-size:.9rem}
table{width:100%;border-collapse:collapse;background:var(--card);border:1px solid var(--line);border-radius:8px;overflow:hidden}
th,td{text-align:left;padding:.4rem .6rem;border-bottom:1px solid var(--line);vertical-align:top}
th{font-size:.8rem;color:var(--muted);font-weight:600;background:var(--soft)}
td.num,th.num{text-align:right;white-space:nowrap}td.when{white-space:nowrap;color:var(--muted);font-size:.85rem}
tr.closed td{opacity:.65}tr.reverted td{text-decoration:line-through;opacity:.6}
.note{font-size:.85rem;color:var(--muted)}
.badge{display:inline-block;padding:0 .45rem;border-radius:999px;font-size:.78rem;background:var(--soft);border:1px solid var(--line);white-space:nowrap}
.tag{display:inline-block;padding:0 .45rem;border-radius:4px;font-size:.78rem;background:var(--soft)}
.st-open{background:#e7f0ff;color:#1d4fae;border-color:#c7dafc}.st-in_progress{background:#fff4d6;color:#7a5300;border-color:#f3dc9b}
.st-blocked{background:#ffe3e3;color:#a11d1d;border-color:#f5bcbc}.st-review{background:#e6f7f5;color:#0f5f56;border-color:#b5e3dc}.st-awaiting_owner{background:#fde8f4;color:#8a1f5c;border-color:#f3c2de}.st-auto{background:#f1e8ff;color:#5b2a9e;border-color:#dcc8f7}.st-done{background:#e2f5e6;color:#1e6b31;border-color:#b9e3c3}.st-discarded{background:#eee;color:#666}
.owner .question{font-weight:600}.answer fieldset{border:0;padding:0;margin:.5em 0}
.answer .choice{display:block;margin:.25em 0}.answer textarea{width:100%;box-sizing:border-box}
.answer button{margin-top:.5em}p.done{background:#e2f5e6;color:#1e6b31;padding:.5em}
.k-bug{color:#a11d1d}.k-debt{color:#8a4b00}.k-decision{color:#5b3cc4}.k-note{color:#2d6a6a}
.card{background:var(--card);border:1px solid var(--line);border-radius:8px;padding:.75rem 1rem;margin:.5rem 0}
.card header{position:static;border:0;background:none}.card.pending{border-color:var(--accent);box-shadow:0 0 0 1px var(--accent)}.badge a{color:inherit}
.card.inactive{opacity:.6}.card.rule{scroll-margin-top:4.5rem}
.body{white-space:pre-wrap;overflow-wrap:anywhere;margin-top:.35rem}
.md{overflow-wrap:anywhere;margin-top:.35rem}.md>:first-child{margin-top:0}.md>:last-child{margin-bottom:0}
.md p{margin:.4rem 0}.md ul,.md ol{margin:.4rem 0;padding-left:1.4rem}.md h4{margin:.75rem 0 .25rem;font-size:1rem}
.md pre{background:var(--soft);padding:.5rem .75rem;border-radius:6px;overflow-x:auto}
.md-table{overflow-x:auto;margin:.5rem 0}.md table{width:auto;min-width:50%}.md td,.md th{overflow-wrap:normal}.md .al-r{text-align:right}.md .al-c{text-align:center}
.md img,figure img{max-width:100%;height:auto;border:1px solid var(--line);border-radius:6px}
figure{margin:.5rem 0}figcaption{font-size:.8rem;color:var(--muted)}
tr.reset td{background:var(--soft);color:var(--muted);font-size:.85rem}
tr.message td{color:var(--muted);font-size:.85rem;padding-top:.6rem}
tr.call td{background:var(--soft)}tr.call code{overflow-wrap:anywhere}.commits{margin-top:.25rem;font-size:.85rem;color:var(--muted)}
nav.pager{margin:.5rem 0;font-size:.9rem;color:var(--muted)}nav.pager a,nav.pager strong{padding:0 .2rem}
.oc-hit{background:#e2f5e6;color:#1e6b31;border-color:#b9e3c3}.oc-read{background:#e7f0ff;color:#1d4fae;border-color:#c7dafc}.oc-noise{color:var(--muted)}.oc-miss{background:#ffe3e3;color:#a11d1d;border-color:#f5bcbc}
table.signals{width:auto;margin-top:.5rem}
main>.md{background:var(--card);border:1px solid var(--line);border-radius:8px;padding:.75rem 1rem}
.old{color:var(--muted)}
.meta{display:flex;flex-wrap:wrap;gap:.35rem;margin:.25rem 0 .75rem}
dl.facts{display:grid;grid-template-columns:max-content 1fr;gap:.15rem 1rem;margin:0 0 1rem;font-size:.9rem}dl.facts dt{color:var(--muted)}dl.facts dd{margin:0}
main>.body{background:var(--card);border:1px solid var(--line);border-radius:8px;padding:.75rem 1rem}
form.filters{display:flex;flex-wrap:wrap;gap:.5rem 1rem;align-items:flex-end;background:var(--card);border:1px solid var(--line);border-radius:8px;padding:.75rem 1rem;margin:0 0 .75rem}
form.filters fieldset{border:0;margin:0;padding:0;display:flex;flex-wrap:wrap;gap:.1rem .6rem}form.filters legend{font-size:.8rem;color:var(--muted);padding:0}
form.filters label{font-size:.9rem;white-space:nowrap}form.filters label.wide{flex:1 1 100%}form.filters label.wide input{width:100%}
input,select,button{font:inherit;color:inherit;background:var(--bg);border:1px solid var(--line);border-radius:6px;padding:.2rem .45rem}
input[type=checkbox]{padding:0}button{cursor:pointer;background:var(--accent);color:#fff;border-color:var(--accent)}
input[type=number]{width:5em}
code{font:.85em ui-monospace,Consolas,monospace;background:var(--soft);padding:0 .25rem;border-radius:4px}
details summary{cursor:pointer;color:var(--muted)}
details.cmd{background:var(--card);border:1px solid var(--line);border-radius:8px;padding:.45rem .9rem;margin:.35rem 0}
details.cmd>summary{color:var(--fg)}details.cmd>summary code{font-weight:600}details.cmd>summary .sum{color:var(--muted)}
details.cmd[open]>summary{margin-bottom:.35rem}details.cmd p{margin:.4rem 0}details.cmd ul{margin:.25rem 0;padding-left:1.4rem}
details.cmd .ex-title{font-weight:600;margin-bottom:.2rem}dl.examples{margin:.2rem 0 .5rem}dl.examples dt{margin-top:.35rem}dl.examples dd{margin:.1rem 0 0 1.2rem;color:var(--muted)}
details.cmd:target{border-color:var(--accent)}details.cmd,h2[id]{scroll-margin-top:4.5rem}table.args{margin:.4rem 0}table.args td:first-child{white-space:nowrap}
pre.sent{margin:.2rem 0 0;white-space:pre-wrap;overflow-wrap:anywhere;font:.8rem ui-monospace,Consolas,monospace;background:var(--soft);padding:.3rem .5rem;border-radius:4px}
.error{color:#a11d1d}
section.actions{background:var(--card);border:1px solid var(--line);border-radius:8px;padding:.5rem 1rem;margin:0 0 1rem}
.actions .buttons{display:flex;flex-wrap:wrap;gap:.4rem}.actions .note{margin:.4rem 0 0}
form.inline{display:inline;margin:0}li form.inline{margin-left:.25rem}
details.act{margin:.4rem 0}details.act>summary{color:var(--fg)}
form.act,form.edit{display:flex;flex-wrap:wrap;gap:.5rem 1rem;align-items:flex-end;margin:.5rem 0}
form.act .wide,form.edit .wide{flex:1 1 100%}form.act label.wide input,form.edit label.wide input,form.act textarea,form.edit textarea{width:100%}
form.edit fieldset{border:0;margin:0;padding:0;display:flex;flex-wrap:wrap;gap:.2rem .6rem}form.edit legend{font-size:.8rem;color:var(--muted);padding:0}
form.edit label.tag{white-space:nowrap}form.edit textarea[name=body]{font:.85rem ui-monospace,Consolas,monospace}
textarea{font:inherit;color:inherit;background:var(--bg);border:1px solid var(--line);border-radius:6px;padding:.3rem .45rem}
button.quiet{background:var(--bg);color:var(--fg);border-color:var(--line)}
p.error{background:#ffe3e3;padding:.5em}
footer{max-width:1200px;margin:0 auto;padding:1rem;color:var(--muted);font-size:.8rem;border-top:1px solid var(--line)}
"#;
