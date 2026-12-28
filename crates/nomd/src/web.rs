//! `nomd web`: a local page over the database, laid out like the files
//! nomd replaces (rules, handoff, TODO, decisions...), with filters. It
//! reads, and writes only through its forms: the owner's answers to what
//! waits on them, the changes to an item on its page (#667), to a rule
//! on `/rules` (#717) and to a workflow on `/workflows` (#906).
//!
//! | Page | Stands for | Content |
//! |---|---|---|
//! | `/` (Start) | what was read at start | the usage guide built into the binary, the project's name, brief, objective (#668), `always` rules, pending handoffs, open sessions; items in progress, in review, waiting on the owner and blocked from outside, and the first of the to-do list, one title line each (#92), with how many wait on another item. The start's other lines are left out, and the page says so: the time, what is due, the Markdown files to convert, the index of the other rules (#201, on `/rules`) |
//! | `/owner` (Waiting on you) | — | the items waiting on the owner (#554), each with its question and alternatives in a form, then the ones the owner told to wait (#664), each with a form to release it: the answer or the release is written to the database (see below) |
//! | `/rules` | AGENTS.md / CLAUDE.md | rules grouped: always, `project`/`global`, by path; each with what brings it (the words of a message and the commands of its triggers, #408); inactive ones marked, each with the form that changes it (#717, see below) |
//! | `/workflows` | the prompt written at every session | the workflows (#906), the built-in ones marked, each with the form that changes it and the one that removes it; and a form for a new one |
//! | `/handoff` | HANDOFF.md | pending handoffs (automatic ones marked), open sessions with their draft, taken-over ones; filter by branch |
//! | `/items` | the rest | every item, filtered |
//! | `/todo` | TODO.md | the `todo` view (open items only), then the items in progress (#233), in review (#553) and waiting on the owner (#554), then what waits on another item (an open blocker or child) with what holds it (#120), and what waits on something outside (status blocked) with its reason (#199) |
//! | `/items?kind=…` | decisions, debts, notes… | the list filtered by kind |
//! | `/items?status=review` | — | the work in review (#553), of any kind: the list filtered by that status, with its tab right of TODO (#666) |
//! | `/item/N` | — | the whole item and its event history (newest first; reverted ones struck through; a link, file or topic by what it is about, #498), with the forms that change it (#667, see below) |
//! | `/topics` | — | topics with description, aliases and counts by status |
//! | `/rounds` | — | the review rounds by agents (#431) and the refactoring ones (#904), each with its candidates by state; `/round/N`: its batches with who holds them, and its candidates with severity, verdict and the item each became. Candidates are no items: only these pages show them |
//! | `/sessions` | `nomd stats` | every session that got context or wrote, newest first: tokens at start, by messages, pulled by the agent and from the Stop hook and compactions (their sum is that of the main conversation's entries in the session's log, #212), items given and what became of them (hit, read, noise, miss), handoff by the agent or automatic |
//! | `/session/N` | — | the session's handoff (or draft, if open), its numbers by signal, and its log (#499, `nomd_core::session_log`), in order: every call (an MCP tool with its arguments, a CLI command, a hook with the message and the commits it saw; read-only ones included; what it failed with, what its answer weighed), everything nomd put into the conversation (the guide, headings, notes, the Stop request, the MCP instructions and the MCP tools' one-line hints included, #103, #406) with what brought it, signals, score, tokens and outcome, every change the session wrote (and the claims nomd let go at its end), and where a compaction started a new context window. Filtered by kind (`show`: calls, context, changes), item (`item`) and conversation (`who`: main or a subagent), 300 entries a page (`page`) |
//! | `/docs` | `nomd --help` | every command (CLI and MCP tools), each with a summary and, opened, its details: read from the binary's own definitions, see [`docs`] |
//! | `/files/<name>` | — | an image attached to an item (`nomd attach`, see `nomd_core::images`); 404 for any name no item has |
//!
//! Item bodies and what an item was closed with are rendered from the Markdown
//! agents already write in them ([`markdown`](markdown::markdown): paragraphs,
//! lists, tables, fences, headings, code, bold, http(s) links, `![alt](name)`
//! for attached images), escaped throughout; other texts (rules, handoffs)
//! stay plain with line breaks kept. The context injected into the agent is
//! never rendered: it carries the text.
//!
//! Every page also exists in Portuguese under `/pt/` (`/pt/items?kind=bug`),
//! with a link in the menu to the same page in the other language: see
//! [`i18n`].
//!
//! Every page has the project's name in its header and first in the
//! browser's title (#902), to tell the tabs of several projects apart: the one
//! given with `nomd name` or its folder's (`Store::shown_name`).
//!
//! The menu has Start, Waiting on you (with how many), Rules, Workflows,
//! Handoff, Sessions, Items, Rounds, Topics and Docs; TODO, In review and the
//! kinds show as tabs under it on the item pages. Filters of `/items`:
//! text (the search, by relevance), kind, status, priority, topic (read
//! as `ls` reads it: an alias or another spelling finds it), origin branch,
//! closed, archived and order. They are applied in Rust over the core's
//! list. `#N` in any text links to the item.
//!
//! **Reads read-only for real**: the database is opened with
//! `SQLITE_OPEN_READ_ONLY` for every page, so the page does not migrate or
//! reindex (it refuses and says which command to run), joins no session
//! and records nothing in `injections`. Each request opens it anew: a page
//! slow to draw holds no other up (#623), and a database that a newer nomd
//! migrated or reindexed meanwhile is refused, with word to start `nomd
//! web` again (#429), not read by rules it no longer follows.
//!
//! **Writes only through its forms** (decision #670, which widens #592,
//! the exception to #63): a form is a POST to the page it is on, and only
//! there a second connection opens the database for writing, for that
//! change, through the store's one write path (an event per field, as the
//! CLI writes, as the person at the terminal that started the page, with
//! no session: what an agent's session holds does not stop it, as it does
//! not stop the CLI). Four pages take them:
//! - `/owner`: the owner's answer to each question, and the go-ahead on an
//!   item they told to wait (`owner`);
//! - `/item/N` (#667): the fields of the item (`item_edit`), its status
//!   (`item_status`), its links, the archive and the claim of a session that
//!   left it;
//! - `/rules` (#717): a rule's text, scope, always, triggers and whether it is
//!   active (`rules`);
//! - `/workflows` (#906): a workflow's text, a new one, one removed
//!   (`workflows`).
//!
//! What a form carries is in `form`, what is done with one sent in `post`, and
//! the HTTP side in `http`: the standard library only, bound to 127.0.0.1.
//! Pages are HTML built here, with no JavaScript (the frame in `layout`, what
//! they share in `pieces`, the text of items in `markdown`); filters are GET
//! forms, so every view is a URL.
//!
//! Each page of the table is in the file of its name: `/` in `start`,
//! `/item/N` in `item` (its forms in `item_edit` and `item_status`),
//! `/session/N` in `session` (its log in `session_log`); `/files/<name>` is
//! here. `history` draws the events of an item and of a session's log, and
//! `query` reads and writes addresses.

use std::borrow::Borrow;
use std::collections::BTreeMap;
use std::io::Write;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use i18n::{t, tf};
use nomd_core::{Actor, Error, Store, images};

use crate::output::outln;

mod docs;
mod form;
mod handoff;
mod history;
mod http;
mod i18n;
mod item;
mod item_edit;
mod item_status;
mod items;
mod layout;
mod markdown;
mod owner;
mod pieces;
mod post;
mod query;
mod rounds;
mod rules;
mod session;
mod session_log;
mod sessions;
mod start;
#[cfg(test)]
mod tests;
mod todo;
mod topics;
mod workflows;

use form::Refused;
use handoff::handoff;
use http::{handle, host_ok};
use item::item;
use items::items;
use layout::layout;
use owner::owner;
use pieces::esc;
use post::ONLY_FORMS;
use query::{Params, decode, link_path};
use rounds::{round, rounds};
use rules::rules;
use session::session;
use sessions::sessions;
use start::start;
use todo::todo;
use topics::topics;
use workflows::workflows;

pub const DEFAULT_PORT: u16 = 7700;

/// Where the page's forms write (#591, #667): the database, opened for
/// writing only for a form sent, as `actor` (the person at the terminal
/// that started the page: no session).
pub struct Writes {
    pub db: PathBuf,
    pub actor: Actor,
}

impl Writes {
    fn open(&self) -> nomd_core::Result<Store> {
        Store::open(&self.db, self.actor.clone())
    }
}

/// Serves until the process is stopped. `store` is the database opened
/// before anything is served, for what keeps it from opening to be said on
/// the terminal; the requests open their own ([`read`]).
pub fn serve(store: Store, port: u16, writes: Writes) -> Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).with_context(|| {
        format!("listening on 127.0.0.1:{port} (another port: nomd web --port N)")
    })?;
    let port = listener.local_addr()?.port();
    outln!("nomd web: http://127.0.0.1:{port}/  (writes only through its forms; Ctrl+C stops it)");
    std::io::stdout().flush()?;
    let writes = Arc::new(writes);
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let writes = Arc::clone(&writes);
        std::thread::spawn(move || {
            if let Err(e) = handle(&writes, &stream, port) {
                eprintln!("nomd web: {e}");
            }
        });
    }
    drop(store);
    Ok(())
}

/// The database at `path`, read-only, for one request; or the page that
/// says why not. Opened by the time the page was started, what a request
/// finds otherwise is most often a newer nomd's doing (#429). Why goes to
/// the terminal too, as an image that cannot be read does (#783).
fn read(path: &Path) -> std::result::Result<Store, Page> {
    Store::open_read_only(path).map_err(|e| {
        eprintln!("nomd web: opening the database: {e}");
        let restart = match e {
            Error::SchemaTooNew { .. } | Error::Invalid(_) => {
                "\nIf nomd was updated since this page was started, stop nomd web (Ctrl+C) and \
                 start it again: it is still the older one."
            }
            _ => "",
        };
        Page::plain(500, &format!("{e}{restart}"))
    })
}

/// The page for one request, read from `store` or the one it refuses with;
/// `head`: send headers only.
fn answer<S: Borrow<Store>>(
    request_line: &str,
    host: Option<&str>,
    port: u16,
    store: impl FnOnce() -> std::result::Result<S, Page>,
) -> (Page, bool) {
    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return (Page::plain(400, "bad request"), false);
    };
    let head = method == "HEAD";
    if method != "GET" && !head {
        return (Page::plain(405, ONLY_FORMS), false);
    }
    // Another site's page can point a name of its own at 127.0.0.1 (DNS
    // rebinding); only the names of this machine are served.
    if !host_ok(host, port) {
        return (Page::plain(403, "unexpected Host header"), head);
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let store = match store() {
        Ok(store) => store,
        Err(refused) => return (refused, head),
    };
    (
        route(store.borrow(), &decode(path), &Params::parse(query)),
        head,
    )
}

/// What a request is answered with.
#[derive(Debug)]
struct Page {
    status: u16,
    content_type: &'static str,
    body: String,
    /// An attached image: sent in place of `body`.
    image: Option<Vec<u8>>,
    /// Where a redirect (303) goes.
    location: Option<String>,
}

impl Page {
    fn html(status: u16, body: String) -> Self {
        Page {
            status,
            content_type: "text/html",
            body,
            image: None,
            location: None,
        }
    }

    fn plain(status: u16, text: &str) -> Self {
        Page {
            status,
            content_type: "text/plain",
            body: format!("{text}\n"),
            image: None,
            location: None,
        }
    }

    /// After a form was taken (#591, #667, #717): the browser goes to `to`,
    /// the page the form was on.
    fn redirect(to: &str) -> Self {
        Page {
            location: Some(to.to_owned()),
            ..Page::plain(303, "answered")
        }
    }
}

/// The HTML of a page, or of a part of one.
type Res = nomd_core::Result<String>;

/// The topics of each item that has any ([`Store::tags_by_item`]).
type Tags = BTreeMap<i64, Vec<String>>;

/// What a page gives for an address with nothing behind it: an error that
/// says nothing, which [`route_with`] answers with 404.
fn no_page() -> Error {
    Error::Invalid(String::new())
}

/// Whether `e` is [`no_page`]'s.
fn is_no_page(e: &Error) -> bool {
    matches!(e, Error::Invalid(msg) if msg.is_empty())
}

/// `/files/<name>`: an image attached to some item. Any other name, or a
/// file gone from `files/`, is 404; a database that cannot say, or a file
/// that is there and cannot be read, is 500 and a line on the terminal
/// (#409).
fn image(store: &Store, name: &str) -> Page {
    let failed = |why: String| {
        eprintln!("nomd web: /files/{name}: {why}");
        Page::plain(500, &why)
    };
    let found = match store.image_path(name) {
        Ok(found) => found.zip(images::mime(name)),
        Err(e) => return failed(e.to_string()),
    };
    let Some((path, mime)) = found else {
        return Page::plain(404, "no such image");
    };
    match std::fs::read(path) {
        Ok(bytes) => Page {
            status: 200,
            content_type: mime,
            body: String::new(),
            image: Some(bytes),
            location: None,
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Page::plain(404, "no such image"),
        Err(e) => failed(format!("reading the image: {e}")),
    }
}

fn route(store: &Store, path: &str, q: &Params) -> Page {
    route_with(store, path, q, None)
}

/// [`route`], with the form refused (#591, #667) for its page to show:
/// `/owner` says why, an item's page, `/rules` and `/workflows` also keep what
/// the edit form carried.
fn route_with(store: &Store, path: &str, q: &Params, refused: Option<&Refused>) -> Page {
    // `/pt/…`: the same page in Portuguese (#94).
    let (lang, path) = i18n::of_path(path);
    let path = path.trim_end_matches('/');
    // The language link goes to this page (#400: as a link, never to
    // another site).
    let base = link_path(path);
    let here = match q.encoded() {
        query if query.is_empty() => base,
        query => format!("{base}?{query}"),
    };
    i18n::set(lang, here);
    if let Some(name) = path.strip_prefix("/files/") {
        return image(store, name);
    }
    let result = match path {
        "" => start(store),
        "/owner" => owner(store, q, refused.map(|r| r.why.as_str())),
        "/rules" => rules(store, q, refused),
        "/workflows" => workflows(store, q, refused),
        "/handoff" => handoff(store, q),
        "/todo" => todo(store),
        "/items" => items(store, q),
        "/topics" => topics(store),
        "/rounds" => rounds(store),
        "/sessions" => sessions(store, q),
        "/docs" => docs::docs(store, q),
        _ => {
            let id = |prefix: &str| {
                path.strip_prefix(prefix)
                    .and_then(|n| n.trim_start_matches('#').parse::<i64>().ok())
            };
            match (id("/item/"), id("/session/"), id("/round/")) {
                (Some(id), _, _) => item(store, id, q, refused),
                (_, Some(id), _) => session(store, id, q),
                (_, _, Some(id)) => round(store, id),
                _ => Err(no_page()),
            }
        }
    };
    let failed = |status, title, why: &str| Page::html(status, layout(store, title, "", "", why));
    match result {
        Ok(body) => Page::html(200, body),
        Err(Error::NotFound(id)) => failed(
            404,
            t("Not found"),
            &format!("<p>{}</p>", tf("There is no item #{}.", &[&id])),
        ),
        Err(e) if is_no_page(&e) => failed(
            404,
            t("Not found"),
            &format!(
                "<p>{}</p>",
                tf("No page at {}.", &[&format!("<code>{}</code>", esc(path))])
            ),
        ),
        Err(e) => failed(
            500,
            t("Error"),
            &format!("<p class=\"error\">{}</p>", esc(&e.to_string())),
        ),
    }
}
