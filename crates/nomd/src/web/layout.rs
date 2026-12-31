//! The frame every page goes in: the project's name (#902), the menu, the item views' tabs, the footer,
//! the links in the page's language, and the style sheet.

use std::fmt::Write as _;
use std::path::is_separator;

use nomd_core::{Store, secrets};

use super::i18n::{self, Lang, t};
use super::pieces::esc;

/// The menu: each entry's key, its address and its name.
const NAV: &[(&str, &str, &str)] = &[
    ("start", "/", "Start"),
    ("owner", "/owner", "Waiting on you"),
    ("rules", "/rules", "Rules"),
    ("workflows", "/workflows", "Workflows"),
    ("handoff", "/handoff", "Handoff"),
    ("sessions", "/sessions", "Sessions"),
    ("items", "/items", "Items"),
    ("rounds", "/rounds", "Rounds"),
    ("topics", "/topics", "Topics"),
    ("docs", "/docs", "Docs"),
];

/// Views of the items: tabs under Items, not menu entries of their own.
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

/// The page: `content` (HTML) in its frame, under its title and `intro`.
/// `nav`: its entry in the menu, or its tab among the items'. The project's
/// name comes first in the browser's title (#902): a narrow tab cuts its end.
pub(super) fn layout(store: &Store, title: &str, nav: &str, intro: &str, content: &str) -> String {
    let title = esc(title);
    // A name that cannot be read leaves the page without it, not unanswered.
    let project = store.shown_name().ok().flatten().map(|n| esc(&n));
    let of_project = project
        .as_ref()
        .map(|n| format!("{n} · "))
        .unwrap_or_default();
    let in_items = nav == "item" || ITEM_TABS.iter().any(|(k, _, _)| *k == nav);
    let mut out = String::with_capacity(content.len() + 4096);
    let _ = write!(
        out,
        "<!DOCTYPE html><html lang=\"{}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{of_project}{title} · nomd</title><style>{CSS}</style></head><body><header>",
        i18n::lang().code()
    );
    out.push_str(&menu(
        store,
        project.as_deref(),
        if in_items { "items" } else { nav },
    ));
    if in_items {
        out.push_str(&tabs(nav));
    }
    let _ = write!(out, "</header><main><h1>{title}</h1>");
    if !intro.is_empty() {
        let _ = write!(out, "<p class=\"intro\">{}</p>", esc(intro));
    }
    out.push_str(content);
    let _ = write!(
        out,
        "</main><footer>nomd web · {} · {} · {}</footer></body></html>",
        t("context manager for AI coding agents"),
        t("writes only through its forms"),
        esc(&masked_path(
            store.connection().path().unwrap_or("(in memory)")
        ))
    );
    in_language(out)
}

/// `path` with a secret in the name of a folder masked (#902), each name read
/// by itself: a value assigned in one (`token=…`) ends with it, and the rest
/// of the path shows. Only the system's separators end a name: outside
/// Windows a `\` is part of it, and may be of the value.
fn masked_path(path: &str) -> String {
    path.split_inclusive(is_separator)
        .map(|part| {
            let name = part.trim_end_matches(is_separator);
            format!("{}{}", secrets::mask(name), &part[name.len()..])
        })
        .collect()
}

/// The menu, after the name of the `project` (HTML), with the entry `nav` as
/// the page's.
fn menu(store: &Store, project: Option<&str>, nav: &str) -> String {
    let name = project
        .map(|n| format!(" <span class=\"project\" title=\"{n}\">{n}</span>"))
        .unwrap_or_default();
    let mut out = format!("<nav><a class=\"brand\" href=\"/\">nomd{name}</a>");
    // How many wait on the owner (#554), by the menu entry.
    let asked = store.awaiting_owner().map_or(0, |v| v.len());
    for (key, href, label) in NAV {
        let count = if *key == "owner" && asked > 0 {
            format!(" <span class=\"count\">{asked}</span>")
        } else {
            String::new()
        };
        out.push_str(&nav_link(
            href,
            &format!("{}{count}", t(label)),
            *key == nav,
        ));
    }
    let _ = write!(
        out,
        "<form method=\"get\" action=\"/items\" class=\"quick\">\
         <input type=\"search\" name=\"q\" placeholder=\"{0}\" aria-label=\"{0}\">\
         <input type=\"hidden\" name=\"closed\" value=\"1\">\
         <input type=\"hidden\" name=\"archived\" value=\"1\"></form>{LANG_LINK}</nav>",
        t("Search items")
    );
    out
}

/// The tabs of the views of the items, with `nav` as the page's.
fn tabs(nav: &str) -> String {
    let links: String = ITEM_TABS
        .iter()
        .map(|(key, href, label)| nav_link(href, t(label), *key == nav))
        .collect();
    format!(
        "<nav class=\"tabs\" aria-label=\"{}\">{links}</nav>",
        t("Item views")
    )
}

/// A link of the menu or of the tabs: `label` (HTML), and whether it is the
/// page's.
fn nav_link(href: &str, label: &str, active: bool) -> String {
    let class = if active { " class=\"active\"" } else { "" };
    format!("<a href=\"{}\"{class}>{label}</a>", esc(href))
}

/// The page with every link in its language: the pages build them from `/`,
/// and in Portuguese they move under `/pt/`. Database text is escaped, so
/// these are only the page's own. Then the language link, which goes out of
/// it.
fn in_language(mut page: String) -> String {
    if i18n::lang() == Lang::Pt {
        page = page
            .replace("href=\"/", "href=\"/pt/")
            .replace("action=\"/", "action=\"/pt/");
    }
    let (href, code, name) = i18n::other();
    page.replacen(
        LANG_LINK,
        &format!(
            "<a class=\"lang\" href=\"{}\" hreflang=\"{code}\" lang=\"{code}\">{name}</a>",
            esc(&href)
        ),
        1,
    )
}

/// Where the language link goes in the [`menu`].
const LANG_LINK: &str = "<!--lang-->";

/// The style of every page. The header stays on top: `scroll-padding-top` is
/// the room it takes with the menu in two lines and the tabs, plus some, so
/// what a link jumps to shows below it (#922).
const CSS: &str = r#"
:root{--bg:#fbfbfa;--fg:#1f2328;--muted:#6a737d;--line:#e3e3e0;--card:#fff;--accent:#2f6fde;--soft:#f1f3f5}
@media (prefers-color-scheme:dark){:root{--bg:#17191c;--fg:#e6e6e3;--muted:#9aa1a9;--line:#30343a;--card:#1f2226;--accent:#6ea2ff;--soft:#262a30}}
*{box-sizing:border-box}
html{scroll-padding-top:8.5rem}
body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.5 system-ui,-apple-system,"Segoe UI",sans-serif}
a{color:var(--accent);text-decoration:none}a:hover{text-decoration:underline}
header{position:sticky;top:0;background:var(--card);border-bottom:1px solid var(--line);z-index:1}
nav{display:flex;flex-wrap:wrap;align-items:center;gap:.15rem .25rem;max-width:1200px;margin:0 auto;padding:.5rem 1rem}
nav a{padding:.25rem .55rem;border-radius:6px;color:var(--fg)}
nav a.active{background:var(--soft);font-weight:600}
nav a.brand{font-weight:700;margin-right:.5rem}
nav .project{display:inline-block;max-width:16rem;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;vertical-align:bottom;color:var(--accent)}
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
.card.inactive{opacity:.6}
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
details.cmd:target{border-color:var(--accent)}table.args{margin:.4rem 0}table.args td:first-child{white-space:nowrap}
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

#[cfg(test)]
mod tests {
    use super::{CSS, masked_path};

    /// #922: what a link jumps to clears the header that stays on top, by
    /// one rule for every anchor, not one for each kind.
    #[test]
    fn every_anchor_clears_the_header() {
        assert!(CSS.contains("\nhtml{scroll-padding-top:"));
        assert!(!CSS.contains("scroll-margin"));
    }

    /// #902: a token as a folder's name does not show in the footer, with
    /// the separators of either system; the rest of the path does.
    #[test]
    fn the_path_of_the_database_shows_no_secret() {
        let token = "ghp_1234567890abcdefghijABCDEFGHIJ123456";
        for sep in ["/", "\\"] {
            let path = |folder: &str| ["C:", "work", folder, ".nomd", "state.db"].join(sep);
            let shown = masked_path(&path(token));
            assert!(!shown.contains("ghp_"), "{shown}");
            assert!(shown.starts_with(&format!("C:{sep}work{sep}[secret: ")));
            assert!(shown.ends_with(&format!("]{sep}.nomd{sep}state.db")));
            assert_eq!(masked_path(&path("shop.git")), path("shop.git"));
        }
    }

    /// #902: a value assigned in a folder's name is masked up to the end of
    /// the name, past a `\` where it separates nothing.
    #[test]
    fn a_value_in_a_folder_is_masked_to_the_end_of_its_name() {
        let shown = masked_path("/work/password=Xk29fQvW/.nomd/state.db");
        assert!(!shown.contains("Xk29"), "{shown}");
        assert!(shown.ends_with("]/.nomd/state.db"), "{shown}");
        if !super::is_separator('\\') {
            let shown = masked_path("/work/password=Xk29fQvW\\Lm47Rt8z/.nomd/state.db");
            assert!(
                !shown.contains("Xk29") && !shown.contains("Lm47"),
                "{shown}"
            );
            assert!(shown.ends_with("]/.nomd/state.db"), "{shown}");
        }
    }
}
