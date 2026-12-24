//! `nomd web`: a local page over the database, laid out like the files
//! nomd replaces (rules, handoff, TODO, decisions...), with filters. It
//! reads, and writes only through its forms: the owner's answers to what
//! waits on them, the changes to an item on its page (#667) and to a rule
//! on `/rules` (#717).
//!
//! | Page | Stands for | Content |
//! |---|---|---|
//! | `/` (Start) | what was read at start | the usage guide built into the binary, brief, objective (#668), `always` rules, pending handoffs, open sessions; items in progress, in review, waiting on the owner and blocked from outside, and the first of the to-do list, one title line each (#92), with how many wait on another item. The start's other lines are left out, and the page says so: the time, what is due, the Markdown files to convert, the index of the other rules (#201, on `/rules`) |
//! | `/owner` (Waiting on you) | — | the items waiting on the owner (#554), each with its question and alternatives in a form, then the ones the owner told to wait (#664), each with a form to release it: the answer or the release is written to the database (see below) |
//! | `/rules` | AGENTS.md / CLAUDE.md | rules grouped: always, `project`/`global`, by path; each with what brings it (the words of a message and the commands of its triggers, #408); inactive ones marked, each with the form that changes it (#717, see below) |
//! | `/handoff` | HANDOFF.md | pending handoffs (automatic ones marked), open sessions with their draft, taken-over ones; filter by branch |
//! | `/items` | the rest | every item, filtered |
//! | `/todo` | TODO.md | the `todo` view (open items only), then the items in progress (#233), in review (#553) and waiting on the owner (#554), then what waits on another item (an open blocker or child) with what holds it (#120), and what waits on something outside (status blocked) with its reason (#199) |
//! | `/items?kind=…` | decisions, debts, notes… | the list filtered by kind |
//! | `/items?status=review` | — | the work in review (#553), of any kind: the list filtered by that status, with its tab right of TODO (#666) |
//! | `/item/N` | — | the whole item and its event history (newest first; reverted ones struck through; a link, file or topic by what it is about, #498), with the forms that change it (#667, see below) |
//! | `/topics` | — | topics with description, aliases and counts by status |
//! | `/rounds` | — | the review rounds by agents (#431), each with its candidates by state; `/round/N`: its batches with who holds them, and its candidates with severity, verdict and the item each became. Candidates are no items: only these pages show them |
//! | `/sessions` | `nomd stats` | every session that got context or wrote, newest first: tokens at start, by messages, pulled by the agent and from the Stop hook and compactions (their sum is the history's, #212), items given and what became of them (hit, read, noise, miss), handoff by the agent or automatic |
//! | `/session/N` | — | the session's handoff (or draft, if open), its numbers by signal, and its log (#499, `nomd_core::session_log`), in order: every call (an MCP tool with its arguments, a CLI command, a hook with the message and the commits it saw; read-only ones included; what it failed with, what its answer weighed), everything nomd put into the conversation (the guide, headings, notes, the Stop request, the MCP instructions and the MCP tools' one-line hints included, #103, #406) with what brought it, signals, score, tokens and outcome, every change the session wrote (and the claims nomd let go at its end), and where a compaction started a new context window. Filtered by kind (`show`: calls, context, changes), item (`item`) and conversation (`who`: main or a subagent), 300 entries a page (`page`) |
//! | `/docs` | `nomd --help` | every command (CLI and MCP tools), each with a summary and, opened, its details: read from the binary's own definitions, see [`docs`] |
//! | `/files/<name>` | — | an image attached to an item (`nomd attach`, see `nomd_core::images`); 404 for any name no item has |
//!
//! Item bodies are rendered from the Markdown agents already write in them
//! ([`markdown`]: paragraphs, lists, tables, fences, headings, code, bold,
//! http(s) links, `![alt](name)` for attached images), escaped throughout; other
//! texts (rules, handoffs) stay plain with line breaks kept. The context
//! injected into the agent is never rendered: it carries the text.
//!
//! Every page also exists in Portuguese under `/pt/` (`/pt/items?kind=bug`),
//! with a link in the menu to the same page in the other language: see
//! [`i18n`].
//!
//! The menu has Start, Waiting on you (with how many), Rules, Handoff,
//! Sessions, Items, Rounds, Topics and Docs; TODO, In review and the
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
//! not stop the CLI). Three pages take them:
//!
//! - `/owner`: the owner's answer to each question (`Store::answer_owner`),
//!   and the go-ahead on an item the owner told to wait (#664, an
//!   alternative that keeps it waiting), through the same path.
//! - `/item/N` (#667): what the CLI's `update`, `status`, `link`, `unlink`
//!   and `release` do to one item, chosen from the commands for what a
//!   person does by hand: its fields (title, body, kind, priority, parent,
//!   due date and period, permanent, topics, files: [`edit_patch`]); its
//!   status, with the moves that fit the one it is in ([`status_forms`]:
//!   unblock, back to the to-do list, block with what it waits on, close as
//!   done, approve or return work in review, reopen, discard); its links;
//!   and the claim of a session that left it. What only an agent does
//!   (start, submit for review, ask the owner, create with the judge) stays
//!   out. A form carries what it was made from: the status it saw, the
//!   holder of the claim, a fingerprint of each field (of what it shows,
//!   and of what it holds: a file with a secret is shown masked, #498, and
//!   a form refused shows what was typed masked too). A change to what
//!   someone else changed since the page was loaded is refused and says
//!   what; the fields the owner did not touch are not written, so an
//!   agent's change to them stays. The item is read, checked against the
//!   form and written in one transaction (`Store::atomically`), so no
//!   other writer lands between the check and the write; only the moves
//!   the page offers from the status the item is in then are taken (the
//!   go-ahead on what the owner told to wait stays `/owner`'s), and only
//!   the claim of the holder the page showed, exactly, is let go.
//! - `/rules` (#717): each rule's text, scope, always, triggers and
//!   whether it is active ([`rule_patch`], `Store::update_rule`), checked
//!   against what the form was made from as an item's fields are. A new
//!   rule comes from the CLI or an agent.
//!
//! A form is refused unless the
//! `Host` is this machine's, an `Origin` (if sent) is this page's, a
//! `Sec-Fetch-Site` (if sent) is same-origin, the body is a urlencoded
//! form, and the form's token is the one this process put in the page
//! (random per process: another site cannot read it). A good one
//! redirects to the page again (303), which says what it did; a refused
//! one shows the page with why, an item's or a rule's edit form with what was
//! typed; a secret in it comes back masked, and the mask, sent again, is
//! refused, not written (#725).
//!
//! The HTTP side is the standard library only: GET and HEAD, and POST on
//! `/owner`, `/rules` and `/item/N` alone; one thread per connection (browsers open
//! idle connections ahead, and one must not hold up the others), bound to
//! 127.0.0.1. The request line and headers are up to 16 KiB, a form's
//! body up to 256 KiB (an item's body goes whole in it, percent-encoded):
//! longer headers are refused with 431, a longer form with 413, and what
//! the client still sends is read and thrown away for a moment, so the
//! refusal is not cut short by a reset. It all has to arrive within 10 s
//! of the connection, however it is spread out (#401); a connection that
//! sends nothing in that time (one opened ahead and not used) is closed
//! with nothing printed, and only a request begun and not ended is an
//! error on the terminal (#403). Pages are HTML
//! built here, with no JavaScript; filters are GET forms, so every view is
//! a URL. Only `Host` `127.0.0.1:<port>` or `localhost:<port>` is served
//! (DNS rebinding); all database text is escaped; responses carry a
//! script-less `Content-Security-Policy` (images from this server only,
//! forms to it only), `frame-ancestors 'none'`, `nosniff`, `no-referrer`
//! and `no-store`.

use std::borrow::{Borrow, Cow};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Read, Take, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use nomd_core::context::GUIDE;
use nomd_core::markdown::{Fenced, Fences};
use nomd_core::metrics::{Injection, MissEntry, SessionStats};
use nomd_core::session_log::{Call, CallVia, Change, Entry};
use nomd_core::topics::Topic;
use nomd_core::{
    Actor, Choice, Error, Event, Item, ItemDetail, ItemFilter, ItemPatch, Kind, LinkKind,
    OwnerAnswer, PriorityBy, RefKind, ReturnPriority, ReturnedPriority, Rule, RulePatch,
    RuleTrigger, Session, Status, Store, images, render, secrets,
};

use crate::output::outln;

mod docs;
mod i18n;

use i18n::{Lang, t, tf};

pub const DEFAULT_PORT: u16 = 7700;

/// Request line and headers; anything longer is refused (431).
const MAX_REQUEST: u64 = 16 * 1024;
/// A form's body, after the headers (#667: an item's body goes whole in
/// the form that edits it, percent-encoded); longer is refused (413).
const MAX_FORM: u64 = 256 * 1024;
/// The whole request, from the connection on: each read waits only for
/// what is left of it, so a byte every few seconds does not stretch it
/// (#401).
const TIMEOUT: Duration = Duration::from_secs(10);
/// After a refusal, how long and how much of the rest of the request is
/// read and thrown away (see [`linger`]).
const LINGER: Duration = Duration::from_secs(2);
const LINGER_MAX: u64 = 1024 * 1024;
/// Sessions shown on the handoff page unless `limit` says otherwise.
const HANDOFF_LIMIT: usize = 30;
/// Longer event values fold into a `<details>`.
const EVENT_VALUE_MAX: usize = 160;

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

/// The headers a request is answered by.
#[derive(Debug, Default)]
struct Headers {
    host: Option<String>,
    origin: Option<String>,
    fetch_site: Option<String>,
    content_type: Option<String>,
    /// As it was sent: [`body_len`] reads it.
    content_length: Option<String>,
}

fn handle(writes: &Writes, stream: &TcpStream, port: u16) -> std::io::Result<()> {
    stream.set_write_timeout(Some(TIMEOUT))?;
    let until = Instant::now() + TIMEOUT;
    let mut reader = BufReader::new(Read::take(Until { stream, until }, MAX_REQUEST));
    let mut request_line = Vec::new();
    let received = read_head(&mut reader, &mut request_line)?;
    // A refusal answers a HEAD with its headers alone too (#618).
    let head = request_line.starts_with(b"HEAD ");
    let h = match received {
        Received::Whole(h) => h,
        Received::Nothing => return Ok(()), // opened and closed without a request
        Received::Cut => return write_page(stream, &Page::plain(400, CUT), head),
        Received::TooLarge => return refuse(stream, &Page::plain(431, HEADERS_TOO_LARGE), head),
    };
    // Not knowing the method, a body may still be coming.
    let Ok(request_line) = String::from_utf8(request_line) else {
        return refuse(stream, &Page::plain(400, NOT_UTF8), head);
    };
    let store = || read(&writes.db);
    let (page, head) = if request_line.starts_with("POST ") {
        let Some(len) = body_len(h.content_length.as_deref()) else {
            return refuse(stream, &Page::plain(400, BAD_LENGTH), false);
        };
        let body = match read_body(&mut reader, len)? {
            Received::Whole(body) => body,
            Received::Nothing | Received::Cut => {
                return write_page(stream, &Page::plain(400, CUT), false);
            }
            Received::TooLarge => return refuse(stream, &Page::plain(413, BODY_TOO_LARGE), false),
        };
        let body = String::from_utf8_lossy(&body);
        let page = post(&request_line, &h, &body, port, store, || writes.open());
        (page, false)
    } else {
        answer(&request_line, h.host.as_deref(), port, store)
    };
    write_page(stream, &page, head)
}

const CUT: &str = "the request ended before it was whole";
const HEADERS_TOO_LARGE: &str = "the request's headers pass 16 KiB (cookies set by other servers \
                                 on localhost count: a cookie is sent to every port)";
const BODY_TOO_LARGE: &str = "the form passes 256 KiB";
const BAD_LENGTH: &str = "the Content-Length is not a number";
const NOT_UTF8: &str = "the request line is not UTF-8 (a link's address goes percent-encoded)";

/// What came of reading a request, or the body of one.
#[derive(Debug)]
enum Received<T> {
    Whole(T),
    /// Closed, or silent for the request's whole time (#403), without a
    /// byte: a connection opened ahead and not used. Not an error: it is
    /// closed with nothing sent or printed.
    Nothing,
    /// The client stopped sending before the end: the blank line after the
    /// headers, or the `Content-Length` bytes of the body.
    Cut,
    /// Past [`MAX_REQUEST`] before the end, the rest of it unread.
    TooLarge,
}

/// The request line and the headers, up to the blank line after them, out
/// of what is left of [`MAX_REQUEST`] in `reader`. Running out of it is
/// [`Received::TooLarge`], not the end of the headers (#401). The request
/// line goes in `request_line`, what came of it when it is refused too.
///
/// Lines are read as bytes (#402): a header is bytes, and one this server
/// does not read (a cookie in Latin-1 that another server on localhost
/// set) must not drop the request. The request line comes as it was sent,
/// for [`handle`] to refuse it if it is not UTF-8; the headers are read
/// with what is not UTF-8 replaced, so a `Host` with such a byte is not
/// this machine's (403).
fn read_head<R: Read>(
    reader: &mut BufReader<Take<R>>,
    request_line: &mut Vec<u8>,
) -> std::io::Result<Received<Headers>> {
    // A line with no line break: the reader came to its end.
    let ended = |reader: &BufReader<Take<R>>| {
        if reader.get_ref().limit() == 0 {
            Received::TooLarge
        } else {
            Received::Cut
        }
    };
    if let Err(e) = reader.read_until(b'\n', request_line) {
        // Silent until the deadline, not a byte sent: a connection opened
        // ahead and not used, as one that closes (#403). A request begun
        // and not ended in time is still an error.
        if e.kind() != std::io::ErrorKind::TimedOut || !request_line.is_empty() {
            return Err(e);
        }
    }
    if request_line.is_empty() {
        return Ok(Received::Nothing);
    }
    if !request_line.ends_with(b"\n") {
        return Ok(ended(reader));
    }
    let mut h = Headers::default();
    loop {
        let mut line = Vec::new();
        reader.read_until(b'\n', &mut line)?;
        if !line.ends_with(b"\n") {
            return Ok(ended(reader));
        }
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_end();
        if line.is_empty() {
            return Ok(Received::Whole(h));
        }
        if let Some((name, value)) = line.split_once(':') {
            let value = Some(value.trim().to_owned());
            match name.trim().to_ascii_lowercase().as_str() {
                "host" => h.host = value,
                "origin" => h.origin = value,
                "sec-fetch-site" => h.fetch_site = value,
                "content-type" => h.content_type = value,
                "content-length" => h.content_length = value,
                _ => {}
            }
        }
    }
}

/// The bytes of body a `Content-Length` says: none without one, and `None`
/// when it is not a number (#618: it was read as no body, and the form
/// came empty). A number past `u64` is the largest one: too large.
fn body_len(content_length: Option<&str>) -> Option<u64> {
    let Some(v) = content_length else {
        return Some(0);
    };
    (!v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())).then(|| v.parse().unwrap_or(u64::MAX))
}

/// A form's body of `len` bytes, up to [`MAX_FORM`] (#667), a limit of
/// its own after the headers': more than that is [`Received::TooLarge`]
/// before a byte of it is read.
fn read_body<R: Read>(
    reader: &mut BufReader<Take<R>>,
    len: u64,
) -> std::io::Result<Received<Vec<u8>>> {
    if len > MAX_FORM {
        return Ok(Received::TooLarge);
    }
    // What the buffer holds was already taken from the stream: no more
    // than the rest of the body is.
    let buffered = reader.buffer().len() as u64;
    reader.get_mut().set_limit(len.saturating_sub(buffered));
    let mut body = Vec::new();
    reader.by_ref().take(len).read_to_end(&mut body)?;
    Ok(if (body.len() as u64) < len {
        Received::Cut
    } else {
        Received::Whole(body)
    })
}

/// A stream read up to a moment: each read waits only for the time left,
/// so the deadline holds for the whole request and not for each read
/// (#401). Past it, a read fails with `TimedOut`.
struct Until<'a> {
    stream: &'a TcpStream,
    until: Instant,
}

impl Read for Until<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let left = self.until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "the request came too slowly",
                ));
            }
            self.stream.set_read_timeout(Some(left))?;
            match self.stream.read(buf) {
                // The OS's timeout (`TimedOut` on Windows, `WouldBlock`
                // elsewhere), maybe a tick early: the deadline decides.
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                    ) => {}
                read => return read,
            }
        }
    }
}

/// Refuses a request whose rest is still coming: the answer, then
/// [`linger`]. `head`: headers only.
fn refuse(stream: &TcpStream, page: &Page, head: bool) -> std::io::Result<()> {
    write_page(stream, page, head)?;
    linger(stream);
    Ok(())
}

/// After an answer to a request not read to its end: nothing more is sent
/// (the client sees the answer end), and what it still sends is read and
/// thrown away, for [`LINGER`] or [`LINGER_MAX`] bytes at most. A socket
/// closed with bytes unread is reset, and the reset can throw away the
/// answer before the client reads it (#401).
fn linger(stream: &TcpStream) {
    let _ = stream.shutdown(Shutdown::Write);
    let rest = Until {
        stream,
        until: Instant::now() + LINGER,
    };
    let _ = std::io::copy(&mut rest.take(LINGER_MAX), &mut std::io::sink());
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
        route(store.borrow(), &decode(path), &Query::parse(query)),
        head,
    )
}

/// What a POST is refused with on any other path, and a method other
/// than GET, HEAD and POST anywhere.
const ONLY_FORMS: &str =
    "nomd web reads (GET), and writes only through the forms of /owner, /rules and /item/N (POST)";

/// The pages that take a POST, their forms' (#591, #667).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// `/owner`: the owner's answers.
    Owner,
    /// `/rules`: a change to a rule (#717).
    Rules,
    /// `/item/N`: a change to the item.
    Item(i64),
}

impl Form {
    /// The page `path` names, in either language, if it takes a POST.
    fn of(path: &str) -> Option<Form> {
        let path = match path.strip_prefix("/pt") {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => rest,
            _ => path,
        };
        match path.trim_end_matches('/') {
            "/owner" => Some(Form::Owner),
            "/rules" => Some(Form::Rules),
            p => p
                .strip_prefix("/item/")
                .and_then(|n| n.parse().ok())
                .map(Form::Item),
        }
    }
}

/// A form sent and refused (#667): why, and what it carried, for the page
/// to show again with it.
struct Refused<'a> {
    why: String,
    form: &'a Query,
}

/// A POST (#591, #667): a form of `/owner`, `/rules` or an item's page, written
/// through a store `writes` opens for it. Anything else is refused:
/// another path (405), another host, origin or site (403), a body that
/// is not the form, or a token that is not this process's (the page is
/// reloaded and the form sent again). So is a database `store` does not
/// open for reading: opened for writing, one a newer nomd reindexed would
/// be reindexed back (#429).
fn post<S: Borrow<Store>>(
    request_line: &str,
    h: &Headers,
    body: &str,
    port: u16,
    store: impl FnOnce() -> std::result::Result<S, Page>,
    writes: impl FnOnce() -> nomd_core::Result<Store>,
) -> Page {
    let target = request_line.split_whitespace().nth(1).unwrap_or("");
    let (path, _) = target.split_once('?').unwrap_or((target, ""));
    let path = decode(path);
    let Some(to) = Form::of(&path) else {
        return Page::plain(405, ONLY_FORMS);
    };
    if !host_ok(h.host.as_deref(), port) {
        return Page::plain(403, "unexpected Host header");
    }
    let host = h.host.as_deref().unwrap_or_default().to_ascii_lowercase();
    // What the browser says of where the form was: this page's site, or
    // typed in (`none`); unsaid by an older browser.
    let same_site = h
        .fetch_site
        .as_deref()
        .map(|s| matches!(s.to_ascii_lowercase().as_str(), "same-origin" | "none"));
    // Pages go out with `no-referrer`, so a browser sends `Origin: null`
    // for the page's own form: taken only when the browser says it is
    // from this site.
    let origin_ok = match h.origin.as_deref() {
        None => true,
        Some("null") => same_site == Some(true),
        Some(o) => o.eq_ignore_ascii_case(&format!("http://{host}")),
    };
    if same_site == Some(false) || !origin_ok {
        return Page::plain(403, "the form comes from another site");
    }
    if !h.content_type.as_deref().is_some_and(is_form) {
        return Page::plain(400, "expected the page's form");
    }
    let form = Query::parse(body);
    if form.get("token") != Some(form_token()) {
        return Page::plain(
            403,
            "the form is from an earlier nomd web: reload the page and send it again",
        );
    }
    let store = match store() {
        Ok(store) => store,
        Err(refused) => return refused,
    };
    let lang = if path.starts_with("/pt/") { "/pt" } else { "" };
    let written = match to {
        Form::Owner => owner_answer(&form).and_then(|(id, given)| {
            let mut w = writes()?;
            w.answer_owner(id, &given, "web", false)?;
            Ok(if matches!(given, OwnerAnswer::Release(_)) {
                format!("{lang}/owner?released={id}")
            } else {
                format!("{lang}/owner?answered={id}#i{id}")
            })
        }),
        Form::Rules => writes()
            .and_then(|mut w| w.atomically(|w| rule_change(w, &form)))
            .map(|to| format!("{lang}{to}")),
        // Read, checked against what the form was made from and written
        // in one transaction: no other writer lands in between.
        Form::Item(id) => writes()
            .and_then(|mut w| {
                w.set_on_web();
                w.atomically(|w| item_change(w, id, &form))
            })
            .map(|done| format!("{lang}/item/{id}?{done}")),
    };
    match written {
        Ok(to) => Page::redirect(&to),
        Err(e) => {
            // Why, masked: an error may quote what the form carried (a
            // value it could not read), and the page shows no secret (#498).
            let refused = Refused {
                why: masked_why(&e.to_string(), &form),
                form: &form,
            };
            let mut page = route_with(store.borrow(), &path, &Query::default(), Some(&refused));
            if page.status == 200 {
                page.status = 400;
            }
            page
        }
    }
}

/// Whether a `Content-Type` is a urlencoded form: that media type, any
/// case, with parameters after a `;` or none, and nothing else glued to
/// it.
fn is_form(content_type: &str) -> bool {
    content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .eq_ignore_ascii_case("application/x-www-form-urlencoded")
}

/// The item and the answer of the form of `/owner`: `choice` is a letter,
/// or `other` with `text` (what the owner wants instead); with a letter,
/// `text` is what they add. `release`: the go-ahead on an item the owner
/// told to wait (#664), with what they add in `text`, if anything.
fn owner_answer(form: &Query) -> nomd_core::Result<(i64, OwnerAnswer)> {
    let id = form
        .get("id")
        .and_then(|v| v.parse::<i64>().ok())
        .ok_or_else(|| Error::Invalid("the form names no item".into()))?;
    let text = form.get("text").map(str::to_owned);
    if form.get("release").is_some() {
        return Ok((id, OwnerAnswer::Release(text)));
    }
    let given = match form.get("choice") {
        Some("other") | None => match text {
            Some(t) => OwnerAnswer::Other(t),
            None => {
                return Err(Error::Invalid(
                    "pick an alternative, or write what you want instead".into(),
                ));
            }
        },
        Some(letter) => match Choice::index(letter) {
            Some(i) => OwnerAnswer::Choice(i, text),
            None => return Err(Error::Invalid(format!("no alternative {letter:?}"))),
        },
    };
    Ok((id, given))
}

/// The token the forms of this process carry (#591): random, so a page of
/// another site cannot send an answer it could not read.
fn form_token() -> &'static str {
    static TOKEN: OnceLock<String> = OnceLock::new();
    TOKEN.get_or_init(|| {
        use std::hash::{BuildHasher, Hasher};
        let mut out = String::new();
        for n in 0..2u8 {
            // A fresh random key each time (std's hash seed).
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u8(n);
            h.write_u32(std::process::id());
            h.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or_default(),
            );
            let _ = write!(out, "{:016x}", h.finish());
        }
        out
    })
}

fn host_ok(host: Option<&str>, port: u16) -> bool {
    let Some(host) = host else { return false };
    let host = host.to_ascii_lowercase();
    ["127.0.0.1", "localhost"]
        .iter()
        .any(|name| host == format!("{name}:{port}") || (port == 80 && host == *name))
}

fn write_page(mut out: &TcpStream, page: &Page, head: bool) -> std::io::Result<()> {
    let reason = match page.status {
        200 => "OK",
        303 => "See Other",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Content Too Large",
        431 => "Request Header Fields Too Large",
        _ => "Internal Server Error",
    };
    let allow = if page.status == 405 {
        "Allow: GET, HEAD\r\n".to_owned()
    } else if let Some(to) = &page.location {
        format!("Location: {to}\r\n")
    } else {
        String::new()
    };
    let (bytes, charset) = match &page.image {
        Some(b) => (b.as_slice(), ""),
        None => (page.body.as_bytes(), "; charset=utf-8"),
    };
    let header = format!(
        "HTTP/1.1 {} {reason}\r\n\
         Content-Type: {}{charset}\r\n\
         Content-Length: {}\r\n\
         {allow}\
         Cache-Control: no-store\r\n\
         Content-Security-Policy: {CSP}\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Referrer-Policy: no-referrer\r\n\
         Connection: close\r\n\r\n",
        page.status,
        page.content_type,
        bytes.len()
    );
    out.write_all(header.as_bytes())?;
    if !head {
        out.write_all(bytes)?;
    }
    out.flush()
}

/// No scripts, no frames; styles inline and images from this server only.
const CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src 'self'; \
                   form-action 'self'; frame-ancestors 'none'";

// ------------------------------------------------------------------ routing

#[derive(Debug)]
pub struct Page {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
    /// An attached image: sent in place of `body`.
    pub image: Option<Vec<u8>>,
    /// Where a redirect (303) goes.
    pub location: Option<String>,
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

    /// After an answer (#591): the browser asks for `to` again.
    fn redirect(to: &str) -> Self {
        Page {
            location: Some(to.to_owned()),
            ..Page::plain(303, "answered")
        }
    }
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

/// Decoded query string; repeated keys keep every value (checkboxes).
#[derive(Debug, Default)]
pub struct Query(Vec<(String, String)>);

impl Query {
    pub fn parse(raw: &str) -> Self {
        Query(
            raw.split('&')
                .filter(|p| !p.is_empty())
                .map(|p| {
                    let (k, v) = p.split_once('=').unwrap_or((p, ""));
                    (decode(k), decode(v))
                })
                .collect(),
        )
    }

    /// First non-blank value of `key`, trimmed.
    fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.trim())
            .find(|v| !v.is_empty())
    }

    /// Non-blank values of `key`, trimmed.
    fn all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.0
            .iter()
            .filter(move |(k, _)| k == key)
            .map(|(_, v)| v.trim())
            .filter(|v| !v.is_empty())
    }

    fn flag(&self, key: &str) -> bool {
        self.get(key).is_some_and(|v| v != "0")
    }

    /// Back to a query string, every value kept (the language link).
    fn encoded(&self) -> String {
        self.0
            .iter()
            .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
            .collect::<Vec<_>>()
            .join("&")
    }
}

/// `application/x-www-form-urlencoded` decoding: `+` is a space, `%XX` a byte.
fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 3 <= bytes.len()
                && bytes[i + 1].is_ascii_hexdigit()
                && bytes[i + 2].is_ascii_hexdigit() =>
            {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("00");
                out.push(u8::from_str_radix(hex, 16).unwrap_or(0));
                i += 3;
                continue;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Percent-encoding for a query value.
fn encode(s: &str) -> String {
    percent(s, b"-_.~")
}

/// `s` percent-encoded, but for ASCII letters, digits and the bytes in
/// `keep`.
fn percent(s: &str, keep: &[u8]) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || keep.contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// A path of this server as the `href` of a link (#400): one slash in
/// front, and percent-encoded but for its slashes and `-_.~`. The path
/// comes decoded, and as it was it could take the link out of the site:
/// to the browser `//host/…` is another host, a `\` is a `/`, and a tab
/// or a line break is dropped anywhere (`/<tab>/host`).
fn link_path(path: &str) -> String {
    format!("/{}", percent(path.trim_start_matches('/'), b"-_.~/"))
}

pub fn route(store: &Store, path: &str, q: &Query) -> Page {
    route_with(store, path, q, None)
}

/// [`route`], with the form refused (#591, #667) for its page to show:
/// `/owner` says why, an item's page and `/rules` also keep what the edit
/// form carried.
fn route_with(store: &Store, path: &str, q: &Query, refused: Option<&Refused>) -> Page {
    // `/pt/…`: the same page in Portuguese (#94).
    let (lang, path) = match path.strip_prefix("/pt") {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => (Lang::Pt, rest),
        _ => (Lang::En, path),
    };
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
                _ => Err(Error::Invalid(String::new())),
            }
        }
    };
    match result {
        Ok(body) => Page::html(200, body),
        Err(Error::NotFound(id)) => Page::html(
            404,
            layout(
                store,
                t("Not found"),
                "",
                "",
                &format!("<p>{}</p>", tf("There is no item #{}.", &[&id])),
            ),
        ),
        Err(Error::Invalid(msg)) if msg.is_empty() => Page::html(
            404,
            layout(
                store,
                t("Not found"),
                "",
                "",
                &format!(
                    "<p>{}</p>",
                    tf("No page at {}.", &[&format!("<code>{}</code>", esc(path))])
                ),
            ),
        ),
        Err(e) => Page::html(
            500,
            layout(
                store,
                t("Error"),
                "",
                "",
                &format!("<p class=\"error\">{}</p>", esc(&e.to_string())),
            ),
        ),
    }
}

// -------------------------------------------------------------------- pages

type Res = nomd_core::Result<String>;

fn start(store: &Store) -> Res {
    let tags = store.tags_by_item()?;
    let mut c = String::new();

    // The same text opens every session, before the brief, and is the MCP
    // server's instructions. It lives in the binary, not in the database.
    let _ = write!(
        c,
        "<section><h2>{}</h2>\
         <article class=\"card guide\"><div class=\"body\">{}</div></article>\
         <p class=\"note\">{}</p></section>",
        t("Usage guide"),
        inline_code(&text(GUIDE)),
        t("Built into this nomd version, the same in every project: \
           it opens every session and is the MCP server's instructions.")
    );

    let _ = write!(c, "<section><h2>{}</h2>", t("Project"));
    match store.brief()? {
        Some(b) => {
            let _ = write!(
                c,
                "<article class=\"card brief\"><div class=\"body\">{}</div></article>",
                text(&b)
            );
        }
        None => {
            let _ = write!(
                c,
                "<p class=\"empty\">{}</p>",
                t("No project brief yet: <code>nomd brief --set \"…\"</code> \
                   or the MCP tool <code>set_brief</code>.")
            );
        }
    }
    // Below the brief, as the start of a session shows it (#668).
    let _ = write!(c, "<h3>{}</h3>", t("Objective"));
    match store.objective()? {
        Some(o) => {
            let _ = write!(
                c,
                "<article class=\"card objective\"><div class=\"body\">{}</div></article>\
                 <p class=\"note\">{}</p>",
                text(&o),
                t(
                    "Where the project wants to go. A new decision that diverges from it goes \
                   to you as a question (Waiting on you)."
                )
            );
        }
        None => {
            let _ = write!(
                c,
                "<p class=\"empty\">{}</p>",
                t("No objective yet: <code>nomd objective --set \"…\"</code> \
                   or the MCP tool <code>set_objective</code>. Where the project wants to go: \
                   a new decision that diverges from it goes to you as a question.")
            );
        }
    }
    c.push_str("</section>");

    let _ = write!(c, "<section><h2>{}</h2>", t("Always-on rules"));
    let always: Vec<Rule> = store
        .list_rules(false)?
        .into_iter()
        .filter(|r| r.always)
        .collect();
    if always.is_empty() {
        let _ = write!(c, "<p class=\"empty\">{}</p>", t("No always-on rule."));
    }
    for r in &always {
        c.push_str(&rule_card(r, ""));
    }
    let _ = write!(
        c,
        "<p class=\"more\"><a href=\"/rules\">{}</a></p></section>",
        t("All rules →")
    );

    let pending = store.pending_handoffs()?;
    let _ = write!(
        c,
        "<section><h2>{} <span class=\"count\">{}</span></h2>",
        t("Pending handoffs"),
        pending.len()
    );
    if pending.is_empty() {
        let _ = write!(c, "<p class=\"empty\">{}</p>", t("No pending handoff."));
    }
    for s in &pending {
        c.push_str(&session_card(s, false));
    }
    let _ = write!(
        c,
        "<p class=\"more\"><a href=\"/handoff\">{}</a></p></section>",
        t("Earlier sessions →")
    );
    if !store.open_sessions()?.is_empty() {
        c.push_str(&open_sessions_section(store, None)?);
    }

    let open = store.list_items(&ItemFilter::default())?;
    let in_progress: Vec<&Item> = open
        .iter()
        .filter(|i| i.status == Status::InProgress)
        .collect();
    // The agent gets one title line per item in these three lists (#92).
    let _ = write!(c, "<section><h2>{}</h2>", t("In progress"));
    if in_progress.is_empty() {
        let _ = write!(c, "<p class=\"empty\">{}</p>", t("Nothing in progress."));
    } else {
        c.push_str(&item_table(&in_progress, &tags, false));
    }
    c.push_str("</section>");

    // Then what waits on someone, in the order the session starts with
    // (#591): another conversation's review, the owner, something outside.
    for (status, title) in [
        (Status::Review, t("Awaiting review")),
        (Status::AwaitingOwner, t("Waiting on you")),
        (Status::Blocked, t("Waiting on something outside")),
    ] {
        let these: Vec<&Item> = open.iter().filter(|i| i.status == status).collect();
        if these.is_empty() {
            continue;
        }
        let _ = write!(c, "<section><h2>{title}</h2>");
        c.push_str(&item_table_noted(
            &these,
            &tags,
            false,
            &release_notes(&these),
        ));
        if status == Status::AwaitingOwner {
            let _ = write!(
                c,
                "<p class=\"more\"><a href=\"/owner\">{}</a></p>",
                t("Answer them →")
            );
        }
        c.push_str("</section>");
    }

    // The same selection the start of a session injects (#98).
    let (todo, total) = store.start_todo()?;
    let todo = todo.items;
    let count = if todo.len() == total {
        total.to_string()
    } else {
        format!("{}/{total}", todo.len())
    };
    let _ = write!(
        c,
        "<section><h2>{} <span class=\"count\">{count}</span></h2>",
        t("TODO")
    );
    if todo.is_empty() {
        let _ = write!(c, "<p class=\"empty\">{}</p>", t("Nothing to do."));
    } else {
        c.push_str(&item_table(&todo.iter().collect::<Vec<_>>(), &tags, false));
    }
    if todo.len() < total {
        let _ = write!(
            c,
            "<p class=\"more\"><a href=\"/todo\">{}</a></p>",
            tf("All {} to-do items →", &[&total])
        );
    }
    // The line the start of a session ends its to-do list with (#120).
    let waiting = store.waiting_on_items()?;
    if !waiting.is_empty() {
        let _ = write!(
            c,
            "<p class=\"more\"><a href=\"/todo#waiting\">{}</a></p>",
            tf("{} waiting on another item →", &[&waiting.len()])
        );
    }
    c.push_str("</section>");

    Ok(layout(
        store,
        t("Start"),
        "start",
        t(
            "What an agent gets when a session starts: the usage guide, the project brief and \
             objective, the always-on rules and the pending handoffs in full; the other open \
             sessions; the work in progress, in review, waiting on you or on something outside \
             and the first to-do items (at least 5, most urgent, then oldest) as one title line \
             each. Not shown here: the current time, what is due soon, the \"needs attention\" \
             section (what nomd verify found), the Markdown files to convert and one line for \
             each rule that is not always on (they are on Rules).",
        ),
        &c,
    ))
}

fn rules(store: &Store, q: &Query, refused: Option<&Refused>) -> Res {
    // After a refusal, the inactive ones too: the rule of the form may be
    // one, or have become one since.
    let all = q.flag("all") || refused.is_some();
    let rules = store.list_rules(all)?;
    let mut c = String::new();
    // What the form just sent did (#717), or why it was refused.
    if let Some(r) = refused {
        let _ = write!(
            c,
            "<p class=\"error\">{} {}</p>",
            t("Not changed:"),
            esc(&r.why)
        );
    }
    let rule = q.get("rule").and_then(|n| n.parse::<i64>().ok());
    if let Some(id) = rule {
        let said = match q.get("done") {
            Some("edit") => Some(tf("R{} saved.", &[&id])),
            Some("same") => Some(tf("Nothing changed: the form had R{} as it is.", &[&id])),
            _ => None,
        };
        if let Some(said) = said {
            let _ = write!(c, "<p class=\"done\">{said}</p>");
        }
    }
    let _ = write!(
        c,
        "<form class=\"filters\" method=\"get\" action=\"/rules\">\
         <label><input type=\"checkbox\" name=\"all\" value=\"1\"{}> {}</label>\
         <button>{}</button></form>",
        checked(all),
        t("Include inactive rules"),
        t("Apply")
    );
    // 0: always; 1: project and global, found by text or by their
    // triggers (#202, each card lists them); 2: by path.
    let group = |r: &Rule| match (r.always, r.scope.as_str()) {
        (true, _) => 0,
        (false, "project" | "global") => 1,
        _ => 2,
    };
    let titles = [
        "Every session (always)",
        "Project and global (found by text or by their triggers)",
        "By path (glob)",
    ];
    for (g, title) in titles.into_iter().enumerate() {
        let rs: Vec<&Rule> = rules.iter().filter(|r| group(r) == g).collect();
        if rs.is_empty() {
            continue;
        }
        let _ = write!(
            c,
            "<section><h2>{} <span class=\"count\">{}</span></h2>",
            t(title),
            rs.len()
        );
        for r in rs {
            c.push_str(&rule_card(r, &rule_form(r, q.flag("all"), refused)));
        }
        c.push_str("</section>");
    }
    if rules.is_empty() {
        let _ = write!(c, "<p class=\"empty\">{}</p>", t("No rules."));
    }
    Ok(layout(
        store,
        t("Rules"),
        "rules",
        t("Standing instructions for the agent: what AGENTS.md and CLAUDE.md used to hold."),
        &c,
    ))
}

/// The fields of a rule's edit form (#717), in its order.
const RULE_FIELDS: &[&str] = &["text", "scope", "words", "commands", "always", "active"];

/// Rule `r`'s fields as its edit form carries them (#717), a text each, as
/// [`item_fields`] does for an item: the triggers one per line, the words
/// of a message apart from the commands.
fn rule_fields(r: &Rule) -> BTreeMap<&'static str, String> {
    let on = |b: bool| if b { "1" } else { "" }.to_owned();
    let mut words = Vec::new();
    let mut commands = Vec::new();
    for tr in &r.triggers {
        match tr {
            RuleTrigger::Words(w) => words.push(w.as_str()),
            RuleTrigger::Command(p) => commands.push(p.as_str()),
        }
    }
    BTreeMap::from([
        ("text", form_text(&r.text)),
        ("scope", form_text(&r.scope)),
        ("words", words.join("\n")),
        ("commands", commands.join("\n")),
        ("always", on(r.always)),
        ("active", on(r.active)),
    ])
}

/// The fields of a rule its form changed (#717), as [`rule_fields`] makes
/// them: those whose text is no longer the one its `was_` fingerprint was
/// made from. One with no fingerprint was not in the form, and stays.
fn rule_typed(form: &Query) -> BTreeMap<&'static str, String> {
    RULE_FIELDS
        .iter()
        .filter_map(|&f| {
            let was = form.get(&format!("was_{f}"))?;
            let sent = form_text(form.get(f).unwrap_or_default());
            let value = match f {
                "always" | "active" => if form.flag(f) { "1" } else { "" }.to_owned(),
                "words" | "commands" => sent
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => sent,
            };
            (fingerprint(&value) != was).then_some((f, value))
        })
        .collect()
}

/// What rule `r`'s edit form changes (#717), as one patch
/// ([`Store::update_rule`]): the fields the owner changed in it. One that
/// someone else changed since the page was made is refused, named, as in
/// an item's form ([`edit_patch`]). `r` is the rule as the write finds it.
fn rule_patch(r: &Rule, form: &Query) -> nomd_core::Result<RulePatch> {
    let mut now = rule_fields(r);
    let mut patch = RulePatch::default();
    let mut changed_since = Vec::new();
    let mut triggers = false;
    for (field, value) in rule_typed(form) {
        if now[field] == value {
            continue;
        }
        if form.get(&format!("was_{field}")) != Some(&fingerprint(&now[field])) {
            changed_since.push(field);
            continue;
        }
        refuse_left_mask(field, &value, form)?;
        match field {
            "text" => patch.text = Some(value),
            "scope" => patch.scope = Some(value),
            "always" => patch.always = Some(value == "1"),
            "active" => patch.active = Some(value == "1"),
            _ => {
                triggers = true;
                now.insert(field, value);
            }
        }
    }
    if !changed_since.is_empty() {
        return Err(Error::Invalid(format!(
            "someone changed the {} of R{} since this page was loaded (an agent, or another \
             tab): the rule is shown as it is now, and what you typed is still in its form; \
             send it again to write yours over it",
            changed_since.join(", "),
            r.id
        )));
    }
    if triggers {
        let words = now["words"].lines().map(|l| RuleTrigger::Words(l.into()));
        let commands = now["commands"]
            .lines()
            .map(|l| RuleTrigger::Command(l.into()));
        patch.triggers = Some(words.chain(commands).collect());
    }
    Ok(patch)
}

/// Writes what a form of `/rules` sent (#717) through `w`, inside
/// [`Store::atomically`], and says the page to go back to, at the rule:
/// with the inactive ones if it showed them, or if the rule is one now.
fn rule_change(w: &mut Store, form: &Query) -> nomd_core::Result<String> {
    let id = form
        .get("rule")
        .and_then(|v| v.parse::<i64>().ok())
        .ok_or_else(|| Error::Invalid("the form names no rule".into()))?;
    let find = |w: &Store| -> nomd_core::Result<Rule> {
        w.list_rules(true)?
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| Error::Invalid(format!("rule {id} not found")))
    };
    let patch = rule_patch(&find(w)?, form)?;
    let done = if !patch.is_empty() && w.update_rule(id, patch)? {
        "edit"
    } else {
        "same"
    };
    let all = if form.flag("all") || !find(w)?.active {
        "all=1&"
    } else {
        ""
    };
    Ok(format!("/rules?{all}done={done}&rule={id}#r{id}"))
}

/// Rule `r`'s edit form (#717), closed until asked for. `all`: the page
/// shows the inactive rules, and does so again after the write. After a
/// refused edit of this rule, open, with what the owner typed, masked, as
/// [`edit_form`] does.
fn rule_form(r: &Rule, all: bool, refused: Option<&Refused>) -> String {
    let now = rule_fields(r);
    let typed = refused
        .map(|x| x.form)
        .filter(|f| f.get("rule") == Some(&r.id.to_string()));
    let mut shown = now.clone();
    let mut left_masks = String::new();
    if let Some(form) = typed {
        for (field, value) in rule_typed(form) {
            let masked = secrets::mask(&value).into_owned();
            left_masks.push_str(&left_mask_input(field, &value, &masked, form));
            shown.insert(field, masked);
        }
    }
    let all = all || typed.is_some_and(|f| f.flag("all"));
    let mut c = format!(
        "<details class=\"act\"{}><summary>{}</summary>\
         <form method=\"post\" action=\"/rules\" class=\"edit\">\
         <input type=\"hidden\" name=\"token\" value=\"{}\">\
         <input type=\"hidden\" name=\"do\" value=\"rule\">\
         <input type=\"hidden\" name=\"rule\" value=\"{}\">",
        if typed.is_some() { " open" } else { "" },
        t("Edit"),
        form_token(),
        r.id
    );
    if all {
        c.push_str("<input type=\"hidden\" name=\"all\" value=\"1\">");
    }
    c.push_str(&left_masks);
    for f in RULE_FIELDS {
        let _ = write!(
            c,
            "<input type=\"hidden\" name=\"was_{f}\" value=\"{}\">",
            fingerprint(&now[f])
        );
    }
    let _ = write!(
        c,
        "<label class=\"wide\">{} <textarea name=\"text\" rows=\"6\" required>\n{}</textarea></label>\
         <label class=\"wide\">{} <input name=\"scope\" required value=\"{}\"></label>\
         <label class=\"wide\">{} <textarea name=\"words\" rows=\"2\">\n{}</textarea></label>\
         <label class=\"wide\">{} <textarea name=\"commands\" rows=\"2\">\n{}</textarea></label>\
         <label><input type=\"checkbox\" name=\"always\" value=\"1\"{}> {}</label>\
         <label><input type=\"checkbox\" name=\"active\" value=\"1\"{}> {}</label>\
         <button type=\"submit\">{}</button></form></details>",
        t("Text"),
        esc(&shown["text"]),
        t("Scope: project, global or a path glob (src/parser/**)"),
        esc(&shown["scope"]),
        t("Words of a message that bring it, one per line"),
        esc(&shown["words"]),
        t(
            "Shell commands that bring it, one pattern per line (they need the hook on \
             shell commands, which this page does not install: nomd init --hooks does)"
        ),
        esc(&shown["commands"]),
        checked(shown["always"] == "1"),
        t("Always: goes into the start of every session"),
        checked(shown["active"] == "1"),
        t("Active"),
        t("Save")
    );
    c
}

fn handoff(store: &Store, q: &Query) -> Res {
    // 0 is read as not given, as text that is not a number (#380): it
    // showed no session, as if there were none.
    let limit = q
        .get("limit")
        .and_then(|l| l.parse().ok())
        .filter(|&n| n > 0)
        .unwrap_or(HANDOFF_LIMIT);
    let branch = q.get("branch");
    let sessions = store.handoffs(limit)?;
    // Every pending one, whatever the limit: they are what comes next.
    let pending = store.pending_handoffs()?;
    // Branches seen in the sessions shown, the pending and the open ones
    // (#427: theirs were left out, and a branch with only an open session
    // could not be picked), plus the one asked for.
    let open = store.open_sessions()?;
    let mut branches: BTreeSet<&str> = sessions
        .iter()
        .chain(&pending)
        .chain(&open)
        .filter_map(|s| s.branch.as_deref())
        .collect();
    branches.extend(branch);
    let mut c = String::new();
    c.push_str("<form class=\"filters\" method=\"get\" action=\"/handoff\">");
    c.push_str(&select(
        "branch",
        t("Branch"),
        t("any"),
        branch,
        branches.iter().map(|b| (*b, *b)),
    ));
    let _ = write!(
        c,
        "<label>{}</label><button>{}</button> <a href=\"/handoff\">{}</a></form>",
        tf(
            "Show {} sessions",
            &[&format!(
                "<input type=\"number\" name=\"limit\" min=\"1\" value=\"{limit}\">"
            )]
        ),
        t("Apply"),
        t("Clear")
    );
    let on_branch = |s: &&Session| branch.is_none_or(|b| s.branch.as_deref() == Some(b));
    let pending: Vec<&Session> = pending.iter().filter(on_branch).collect();
    let _ = write!(
        c,
        "<section><h2>{} <span class=\"count\">{}</span></h2><p class=\"note\">{}</p>",
        t("Pending"),
        pending.len(),
        t(
            "Given at the start of every session until a session that received \
           them records its own handoff, or they are closed (<code>nomd handoff --close N</code>)."
        )
    );
    if pending.is_empty() {
        let _ = write!(c, "<p class=\"empty\">{}</p>", t("No pending handoff."));
    }
    for s in pending {
        c.push_str(&session_card(s, false));
    }
    c.push_str("</section>");
    c.push_str(&open_sessions_section(store, branch)?);
    let taken: Vec<&Session> = sessions
        .iter()
        .filter(on_branch)
        .filter(|s| s.taken_over_at.is_some())
        .collect();
    let _ = write!(
        c,
        "<section><h2>{} <span class=\"count\">{}</span></h2>",
        t("Taken over"),
        taken.len()
    );
    if taken.is_empty() {
        let _ = write!(
            c,
            "<p class=\"empty\">{}</p>",
            t("None among the sessions shown.")
        );
    }
    let no_room = store.handoffs_without_room()?;
    for s in taken {
        c.push_str(&session_card(s, no_room.contains(&s.id)));
    }
    c.push_str("</section>");
    Ok(layout(
        store,
        t("Handoff"),
        "handoff",
        t("What each session did and the next step, newest first: what HANDOFF.md used to hold."),
        &c,
    ))
}

/// `/owner` (#554): what waits on the owner, each item with its question
/// and a form with its alternatives, "something else" and a text; sent, it
/// is written through the store (`post`). Then what the owner told to wait
/// (#664), each with a form to release it. `answered`: the item just
/// answered; `released`: the one just released; `refused`: why the last
/// answer was not taken.
fn owner(store: &Store, q: &Query, refused: Option<&str>) -> Res {
    let waiting = store.awaiting_owner()?;
    let told = store.owner_waits()?;
    let mut c = String::new();
    if let Some(why) = refused {
        let _ = write!(
            c,
            "<p class=\"error\">{} {}</p>",
            t("The answer was not recorded:"),
            esc(why)
        );
    }
    if let Some(id) = q.get("answered").and_then(|v| v.parse::<i64>().ok()) {
        let link = format!("<a href=\"/item/{id}\">#{id}</a>");
        // An alternative that keeps it waiting left it blocked (#595).
        let waits = store
            .get_item(id)
            .is_ok_and(|i| i.status == Status::Blocked);
        let said = if waits {
            tf(
                "Answer recorded: {} waits, out of the to-do list until you release it below, \
                 with your answer in its body.",
                &[&link],
            )
        } else {
            tf(
                "Answer recorded: {} goes back to the to-do list, with your answer in its body.",
                &[&link],
            )
        };
        let _ = write!(c, "<p class=\"done\">{said}</p>");
    }
    if let Some(id) = q.get("released").and_then(|v| v.parse::<i64>().ok()) {
        let _ = write!(
            c,
            "<p class=\"done\">{}</p>",
            tf(
                "Released: {} goes back to the to-do list, with your release in its body.",
                &[&format!("<a href=\"/item/{id}\">#{id}</a>")]
            )
        );
    }
    if waiting.is_empty() && told.is_empty() {
        let _ = write!(c, "<p class=\"empty\">{}</p>", t("Nothing waits on you."));
    }
    for i in &waiting {
        let _ = write!(
            c,
            "<article class=\"card owner\" id=\"i{0}\"><h3><a href=\"/item/{0}\">#{0}</a> {1}</h3>\
             <p class=\"question\">{2}</p>",
            i.id,
            esc(&i.title),
            esc(i.blocked_reason.as_deref().unwrap_or(""))
        );
        if let Some(by) = &i.claimed_by {
            let _ = write!(
                c,
                "<p class=\"note\">{}</p>",
                tf("asked by {}", &[&esc(by)])
            );
        }
        let _ = write!(
            c,
            "<form method=\"post\" action=\"/owner\" class=\"answer\">\
             <input type=\"hidden\" name=\"token\" value=\"{}\">\
             <input type=\"hidden\" name=\"id\" value=\"{}\"><fieldset>",
            form_token(),
            i.id
        );
        for (n, ch) in i.choices.iter().enumerate() {
            let letter = Choice::letter(n);
            let _ = write!(
                c,
                "<label class=\"choice\"><input type=\"radio\" name=\"choice\" value=\"{letter}\" \
                 required> <b>{letter}) {}</b>",
                esc(&ch.label)
            );
            if let Some(text) = &ch.text {
                let _ = write!(c, " {}", esc(text));
            }
            if ch.wait {
                let _ = write!(
                    c,
                    " <span class=\"badge\">{}</span>",
                    t("keeps it waiting, out of the to-do list")
                );
            }
            c.push_str("</label>");
        }
        let _ = write!(
            c,
            "<label class=\"choice\"><input type=\"radio\" name=\"choice\" value=\"other\"> \
             <b>{}</b></label></fieldset>\
             <textarea name=\"text\" rows=\"2\" placeholder=\"{}\" aria-label=\"{}\"></textarea>\
             <button type=\"submit\">{}</button></form></article>",
            t("Something else"),
            t("What you add to it, or what you want instead"),
            t("Your answer"),
            t("Answer")
        );
    }
    // What the owner told to wait (#664): out of the to-do list, held by
    // no one, until released here.
    if !told.is_empty() {
        let _ = write!(
            c,
            "<h2 id=\"told\">{}</h2><p class=\"note\">{}</p>",
            t("Told to wait"),
            t(
                "Items you told to wait, out of the to-do list until you release them. \
                 Released, an item goes back to the to-do list, with what you add in its body."
            )
        );
    }
    for i in &told {
        let _ = write!(
            c,
            "<article class=\"card owner\" id=\"i{0}\"><h3><a href=\"/item/{0}\">#{0}</a> {1}</h3>\
             <p class=\"question\">{2}</p>\
             <form method=\"post\" action=\"/owner\" class=\"answer\">\
             <input type=\"hidden\" name=\"token\" value=\"{3}\">\
             <input type=\"hidden\" name=\"id\" value=\"{0}\">\
             <input type=\"hidden\" name=\"release\" value=\"1\">\
             <textarea name=\"text\" rows=\"2\" placeholder=\"{4}\" aria-label=\"{5}\"></textarea>\
             <button type=\"submit\">{6}</button></form></article>",
            i.id,
            esc(&i.title),
            esc(i.blocked_reason.as_deref().unwrap_or("")),
            form_token(),
            t("What you add, for whoever takes it (optional)"),
            t("Your answer"),
            t("Release")
        );
    }
    Ok(layout(
        store,
        t("Waiting on you"),
        "owner",
        t(
            "Questions the agents left for you, each with its alternatives. Your answer is \
           written to the item, which goes back to the to-do list, or waits out of it with an \
           alternative that keeps it waiting, until you release it; something else sends the \
           proposal back to be made again.",
        ),
        &c,
    ))
}

/// Under each item the owner told to wait (#664), in the lists of what
/// waits on something outside: where to release it.
fn release_notes(items: &[&Item]) -> BTreeMap<i64, String> {
    items
        .iter()
        .filter(|i| i.waits_for_owner_release())
        .map(|i| {
            (
                i.id,
                format!(
                    "<a href=\"/owner#i{}\">{}</a>",
                    i.id,
                    t("Release it on Waiting on you →")
                ),
            )
        })
        .collect()
}

fn todo(store: &Store) -> Res {
    let tags = store.tags_by_item()?;
    let todo = store.todo()?;
    let mut c = format!(
        "<p class=\"count-line\">{}</p>",
        tf("{} item(s)", &[&todo.len()])
    );
    c.push_str(&item_table(&todo.iter().collect::<Vec<_>>(), &tags, false));

    // Work already started is not in the list (#233): it has its section.
    let in_progress = store.list_items(&ItemFilter {
        statuses: vec![Status::InProgress],
        ..ItemFilter::default()
    })?;
    if !in_progress.is_empty() {
        let _ = write!(
            c,
            "<h2 id=\"in-progress\">{}</h2><p class=\"note\">{}</p>",
            t("In progress"),
            tf(
                "{} item(s) already started: not in the list of what can be started.",
                &[&in_progress.len()]
            )
        );
        c.push_str(&item_table(
            &in_progress.iter().collect::<Vec<_>>(),
            &tags,
            false,
        ));
    }

    // Done and waiting for another conversation's review (#553), and
    // waiting on the owner's answer (#554).
    for (status, anchor, title, note) in [
        (
            Status::Review,
            "review",
            t("Awaiting review"),
            t(
                "Done and submitted: another conversation approves or returns each \
               (start with review).",
            ),
        ),
        (
            Status::AwaitingOwner,
            "owner",
            t("Waiting on you"),
            t("Each waits on a question only the owner answers: answer it on Waiting on you."),
        ),
    ] {
        let these = store.list_items(&ItemFilter {
            statuses: vec![status],
            ..ItemFilter::default()
        })?;
        if these.is_empty() {
            continue;
        }
        let _ = write!(
            c,
            "<h2 id=\"{anchor}\">{title}</h2><p class=\"note\">{note}</p>"
        );
        c.push_str(&item_table(&these.iter().collect::<Vec<_>>(), &tags, false));
    }

    // What would be here but waits on another item (#120): listed with
    // what holds it, so it is not invisible everywhere.
    let waiting = store.waiting_on_items()?;
    if !waiting.is_empty() {
        let link = |ids: &[i64]| {
            ids.iter()
                .map(|i| format!("<a href=\"/item/{i}\">#{i}</a>"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let notes: BTreeMap<i64, String> = waiting
            .iter()
            .map(|w| {
                let mut parts = Vec::new();
                if !w.blockers.is_empty() {
                    parts.push(tf("waits on {}", &[&link(&w.blockers)]));
                }
                if !w.children.is_empty() {
                    parts.push(tf("open children: {}", &[&link(&w.children)]));
                }
                (w.item.id, parts.join(" · "))
            })
            .collect();
        let items: Vec<&Item> = waiting.iter().map(|w| &w.item).collect();
        let _ = write!(
            c,
            "<h2 id=\"waiting\">{}</h2><p class=\"note\">{}</p>",
            t("Waiting on another item"),
            tf(
                "{} item(s) that will come into the list when what holds them is done: \
                 an open blocker (a blocks link) or an open child.",
                &[&waiting.len()]
            )
        );
        c.push_str(&item_table_noted(&items, &tags, false, &notes));
    }

    // What would be here but waits on something outside the project
    // (#199, status blocked, #15): each row says what, from its reason.
    let blocked = store.list_items(&ItemFilter {
        statuses: vec![Status::Blocked],
        kinds: vec![Kind::Task, Kind::Debt, Kind::Bug],
        ..ItemFilter::default()
    })?;
    if !blocked.is_empty() {
        let _ = write!(
            c,
            "<h2 id=\"blocked\">{}</h2><p class=\"note\">{}</p>",
            t("Waiting on something outside"),
            tf(
                "{} item(s) waiting on something outside the project; each says what.",
                &[&blocked.len()]
            )
        );
        let blocked: Vec<&Item> = blocked.iter().collect();
        c.push_str(&item_table_noted(
            &blocked,
            &tags,
            false,
            &release_notes(&blocked),
        ));
    }

    Ok(layout(
        store,
        t("TODO"),
        "todo",
        t(
            "What can be done now: open tasks, debts and bugs with no open blocker and \
           no open child. The to-do list.",
        ),
        &c,
    ))
}

/// The item filters, as read from the query string.
#[derive(Debug, Default)]
struct ItemQuery {
    text: Option<String>,
    kinds: Vec<Kind>,
    statuses: Vec<Status>,
    priorities: Vec<u8>,
    tag: Option<String>,
    branch: Option<String>,
    closed: bool,
    archived: bool,
    sort: Option<String>,
}

impl ItemQuery {
    fn from(q: &Query) -> Self {
        ItemQuery {
            text: q.get("q").map(str::to_owned),
            kinds: q.all("kind").filter_map(|k| k.parse().ok()).collect(),
            statuses: q.all("status").filter_map(|s| s.parse().ok()).collect(),
            priorities: q
                .all("p")
                .filter_map(|p| p.trim_start_matches(['P', 'p']).parse().ok())
                .filter(|p| *p <= 4)
                .collect(),
            tag: q.get("tag").map(str::to_owned),
            branch: q.get("branch").map(str::to_owned),
            closed: q.flag("closed"),
            archived: q.flag("archived"),
            sort: q.get("sort").map(str::to_owned),
        }
    }

    fn keeps(&self, i: &Item, tags: &BTreeMap<i64, Vec<String>>, tag: Option<&str>) -> bool {
        let status_ok = if self.statuses.is_empty() {
            self.closed || !i.status.is_closed()
        } else {
            self.statuses.contains(&i.status)
        };
        status_ok
            && (self.archived || !i.archived)
            && (self.kinds.is_empty() || self.kinds.contains(&i.kind))
            && (self.priorities.is_empty() || self.priorities.contains(&i.priority))
            && self
                .branch
                .as_deref()
                .is_none_or(|b| i.origin_branch.as_deref() == Some(b))
            && tag.is_none_or(|t| tags.get(&i.id).is_some_and(|ts| ts.iter().any(|x| x == t)))
    }
}

fn items(store: &Store, q: &Query) -> Res {
    let f = ItemQuery::from(q);
    let tags = store.tags_by_item()?;
    let (_, topics) = store.list_topics()?;
    // The filter of ls and search (#259): a topic's alias, or another
    // spelling of its name, finds the topic. A word that is neither a topic
    // nor a stored tag (typed in the address) stays as written and finds
    // nothing: the page's menu shows the topics there are.
    let tag = match f.tag.as_deref().map(|t| (t, store.filter_tag(t))) {
        None => None,
        Some((_, Ok(name))) => Some(name),
        Some((t, Err(Error::Invalid(_)))) => Some(t.to_owned()),
        Some((_, Err(e))) => return Err(e),
    };

    let mut found: Vec<Item> = match &f.text {
        Some(text) => store
            .search(text, 10_000)?
            .into_iter()
            .map(|h| h.item)
            .collect(),
        None => store.list_items(&ItemFilter {
            statuses: Status::ALL.to_vec(),
            include_archived: true,
            ..ItemFilter::default()
        })?,
    };
    // Branch choices come from every item, before filtering.
    let all_branches: BTreeSet<String> = store
        .list_items(&ItemFilter {
            statuses: Status::ALL.to_vec(),
            include_archived: true,
            ..ItemFilter::default()
        })?
        .into_iter()
        .filter_map(|i| i.origin_branch)
        .collect();
    found.retain(|i| f.keeps(i, &tags, tag.as_deref()));
    match f.sort.as_deref() {
        Some("updated") => {
            found.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(b.id.cmp(&a.id)))
        }
        Some("created") => {
            found.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)))
        }
        Some("id") => found.sort_by_key(|i| i.id),
        Some("priority") => found.sort_by(|a, b| {
            (a.priority, a.kind.rank(), &a.created_at, a.id).cmp(&(
                b.priority,
                b.kind.rank(),
                &b.created_at,
                b.id,
            ))
        }),
        _ => {} // search: relevance; otherwise already by priority
    }

    let mut c = String::new();
    c.push_str("<form class=\"filters\" method=\"get\" action=\"/items\">");
    let _ = write!(
        c,
        "<label class=\"wide\">{} <input type=\"search\" name=\"q\" value=\"{}\" \
         placeholder=\"{}\"></label>",
        t("Text"),
        esc(f.text.as_deref().unwrap_or("")),
        t("words, prefix*, &quot;a phrase&quot;")
    );
    let _ = write!(c, "<fieldset><legend>{}</legend>", t("Kind"));
    for k in Kind::ALL {
        let _ = write!(
            c,
            "<label><input type=\"checkbox\" name=\"kind\" value=\"{k}\"{}> {}</label>",
            checked(f.kinds.contains(k)),
            kind_label(*k)
        );
    }
    let _ = write!(c, "</fieldset><fieldset><legend>{}</legend>", t("Status"));
    for s in Status::ALL {
        let _ = write!(
            c,
            "<label><input type=\"checkbox\" name=\"status\" value=\"{s}\"{}> {}</label>",
            checked(f.statuses.contains(s)),
            status_label(*s)
        );
    }
    let _ = write!(c, "</fieldset><fieldset><legend>{}</legend>", t("Priority"));
    for p in 0..=4u8 {
        let _ = write!(
            c,
            "<label><input type=\"checkbox\" name=\"p\" value=\"{p}\"{}> P{p}</label>",
            checked(f.priorities.contains(&p))
        );
    }
    c.push_str("</fieldset>");
    // Topics, then tags in use that are not topics (from before them).
    let mut tag_options: Vec<(String, String)> = topics
        .iter()
        .map(|t| (t.name.clone(), t.name.clone()))
        .collect();
    let in_use: BTreeSet<&String> = tags.values().flatten().collect();
    for t in in_use {
        if !topics.iter().any(|tp| &tp.name == t) {
            tag_options.push((t.clone(), tf("{} (not a topic)", &[t])));
        }
    }
    c.push_str(&select(
        "tag",
        t("Topic"),
        t("any"),
        tag.as_deref(),
        tag_options.iter().map(|(v, l)| (v.as_str(), l.as_str())),
    ));
    c.push_str(&select(
        "branch",
        t("Branch"),
        t("any"),
        f.branch.as_deref(),
        all_branches.iter().map(|b| (b.as_str(), b.as_str())),
    ));
    let sorts = [
        ("priority", t("priority")),
        ("updated", t("last updated")),
        ("created", t("newest")),
        ("id", "id"),
    ];
    let default_sort = if f.text.is_some() {
        t("relevance")
    } else {
        t("priority")
    };
    c.push_str(&select(
        "sort",
        t("Order"),
        default_sort,
        f.sort.as_deref(),
        sorts
            .into_iter()
            .filter(|(v, _)| f.text.is_some() || *v != "priority"),
    ));
    let _ = write!(
        c,
        "<label><input type=\"checkbox\" name=\"closed\" value=\"1\"{}> {}</label>\
         <label><input type=\"checkbox\" name=\"archived\" value=\"1\"{}> {}</label>\
         <button>{}</button> <a href=\"/items\">{}</a></form>",
        checked(f.closed),
        t("Include closed"),
        checked(f.archived),
        t("Include archived"),
        t("Filter"),
        t("Clear")
    );
    let _ = write!(
        c,
        "<p class=\"count-line\">{}</p>",
        tf("{} item(s)", &[&found.len()])
    );
    c.push_str(&item_table(&found.iter().collect::<Vec<_>>(), &tags, true));

    let (title, nav, intro) = match (f.kinds.as_slice(), f.statuses.as_slice()) {
        // Its tab, right of TODO (#666): the work in review, of any kind.
        ([], [Status::Review]) => (
            "In review",
            "review",
            "Done and submitted: another conversation approves or returns each \
             (start with review).",
        ),
        ([Kind::Task], _) => ("Tasks", "task", "Work to do."),
        ([Kind::Bug], _) => ("Bugs", "bug", "Defects found."),
        ([Kind::Debt], _) => (
            "Debts",
            "debt",
            "Technical debt: what a TECH_DEBT.md used to hold.",
        ),
        ([Kind::Decision], _) => (
            "Decisions",
            "decision",
            "Decisions and their reasons: the decision log (ADRs).",
        ),
        ([Kind::Note], _) => (
            "Notes",
            "note",
            "Notes and lessons: what NOTES.md used to hold.",
        ),
        _ => ("Items", "items", "Every item, filtered."),
    };
    Ok(layout(store, t(title), nav, t(intro), &c))
}

fn topics(store: &Store) -> Res {
    let (version, topics) = store.list_topics()?;
    let mut c = format!(
        "<p class=\"count-line\">{} · topics_version {version}</p>",
        tf("{} topic(s)", &[&topics.len()])
    );
    let _ = write!(
        c,
        "<table><thead><tr><th>{}</th><th>{}</th><th>{}</th>",
        t("Topic"),
        t("What belongs under it"),
        t("Aliases")
    );
    for s in Status::ALL {
        let _ = write!(c, "<th class=\"num\">{}</th>", status_label(*s));
    }
    c.push_str("</tr></thead><tbody>");
    for t in &topics {
        c.push_str(&topic_row(t));
    }
    c.push_str("</tbody></table>");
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

/// `/rounds` (#431): the review rounds, each with where its candidates
/// stand. A round's candidates are not items until promoted: only here
/// and on `/round/N` does the owner see them.
fn rounds(store: &Store) -> Res {
    let rounds = store.rounds(false)?;
    if rounds.is_empty() {
        let c = format!(
            "<p class=\"empty\">{}</p>",
            t("No review round yet: an agent opens one with nomd round open.")
        );
        return Ok(layout(store, t("Review rounds"), "rounds", "", &c));
    }
    let mut c = format!(
        "<table><thead><tr><th>{}</th><th>{}</th><th>{}</th><th>{}</th>\
         <th class=\"num\">{}</th><th class=\"num\">{}</th><th class=\"num\">{}</th>\
         <th class=\"num\">{}</th></tr></thead><tbody>",
        t("Round"),
        t("For"),
        t("Title"),
        t("State"),
        t("Candidates"),
        t("To check"),
        t("Confirmed"),
        t("Promoted")
    );
    for r in rounds {
        let st = store.round_status(r.id)?;
        let state = match &r.closed_at {
            Some(at) => tf("closed {}", &[&esc(at)]),
            None => t("open").to_owned(),
        };
        let _ = write!(
            c,
            "<tr><td><a href=\"/round/{id}\">{id}</a></td><td>{}</td><td>{}</td><td>{state}</td>\
             <td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td>\
             <td class=\"num\">{}</td></tr>",
            text(&format!("#{}", r.item_id)),
            esc(&r.title),
            st.candidates,
            st.pending,
            st.verdicts
                .get(&nomd_core::rounds::Verdict::Confirmed)
                .copied()
                .unwrap_or(0),
            st.promoted,
            id = r.id
        );
    }
    c.push_str("</tbody></table>");
    Ok(layout(
        store,
        t("Review rounds"),
        "rounds",
        t("What review rounds by agents found: candidates out of the items until promoted."),
        &c,
    ))
}

/// `/round/N`: a round's batches and candidates, one row each.
fn round(store: &Store, id: i64) -> Res {
    // No such round: the page that is not there.
    let st = store.round_status(id).map_err(|e| match e {
        Error::Invalid(_) => Error::Invalid(String::new()),
        e => e,
    })?;
    let r = &st.round;
    let mut c = format!(
        "<p class=\"count-line\">{}</p>",
        tf(
            "For {}, opened {} by {}; {} candidate(s), {} to check, {} promoted, {} confirmed to \
             promote.",
            &[
                &text(&format!("#{}", r.item_id)),
                &esc(&r.opened_at),
                &esc(&r.opened_by),
                &st.candidates,
                &st.pending,
                &st.promoted,
                &st.to_promote
            ]
        )
    );
    if !st.batches.is_empty() {
        let _ = write!(
            c,
            "<h2>{}</h2><table><thead><tr><th>{}</th><th>{}</th><th>{}</th>\
             <th class=\"num\">{}</th><th class=\"num\">{}</th></tr></thead><tbody>",
            t("Batches"),
            t("Batch"),
            t("Units"),
            t("Held by"),
            t("Candidates"),
            t("To check")
        );
        for b in &st.batches {
            let _ = write!(
                c,
                "<tr><td>B{}</td><td>{}</td><td>{}</td><td class=\"num\">{}</td>\
                 <td class=\"num\">{}</td></tr>",
                b.id,
                esc(&b.label),
                esc(b.holder.as_deref().unwrap_or("")),
                b.candidates,
                b.pending
            );
        }
        c.push_str("</tbody></table>");
    }
    let _ = write!(
        c,
        "<h2>{}</h2><table><thead><tr><th>{}</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th>\
         <th>{}</th><th>{}</th></tr></thead><tbody>",
        t("Candidates"),
        t("Candidate"),
        t("Severity"),
        t("Kind"),
        t("Title"),
        t("Unit"),
        t("Verdict"),
        t("Item")
    );
    for k in store.candidates(id, None)? {
        let verdict = match (k.verdict, k.duplicate_of, k.duplicate_item) {
            (Some(v), Some(of), _) => format!("{} C{of}", esc(v.as_str())),
            (Some(v), _, Some(item)) => {
                format!("{} {}", esc(v.as_str()), text(&format!("#{item}")))
            }
            (Some(v), _, _) => esc(v.as_str()),
            (None, _, _) => format!("<span class=\"muted\">{}</span>", t("to check")),
        };
        let note = k
            .verdict_note
            .as_deref()
            .map(|n| format!("<br><span class=\"muted\">{}</span>", text(n)))
            .unwrap_or_default();
        let lead = if k.lead {
            format!(" <span class=\"muted\">({})</span>", t("lead"))
        } else {
            String::new()
        };
        let _ = write!(
            c,
            "<tr><td>C{}</td><td>{}</td><td>{}</td><td>{}{lead}</td><td>{}</td><td>{verdict}{note}</td>\
             <td>{}</td></tr>",
            k.id,
            esc(k.severity.as_str()),
            kind_label(k.kind),
            esc(&k.title),
            esc(k.unit_key()),
            k.item_id
                .map(|i| text(&format!("#{i}")))
                .unwrap_or_default()
        );
    }
    c.push_str("</tbody></table>");
    let title = tf("Review round {}: {}", &[&r.id, &r.title]);
    Ok(layout(store, &title, "rounds", "", &c))
}

fn item(store: &Store, id: i64, q: &Query, refused: Option<&Refused>) -> Res {
    let d = store.show(id)?;
    let i = &d.item;
    let mut c = String::new();
    // What the form just sent did (#667), or why it was refused.
    if let Some(r) = refused {
        let _ = write!(
            c,
            "<p class=\"error\">{} {}</p>",
            t("Not changed:"),
            esc(&r.why)
        );
    }
    let said = match q.get("done") {
        Some("edit") => Some(t("Saved.").to_owned()),
        Some("same") => Some(t("Nothing changed: the form had the item as it is.").to_owned()),
        Some("status") => Some(tf("Status changed: now {}.", &[&status_badge(i.status)])),
        Some("link") => Some(t("Link added.").to_owned()),
        Some("unlink") => Some(t("Link removed.").to_owned()),
        Some("release") => Some(t("Claim released: no one holds it.").to_owned()),
        _ => None,
    };
    if let Some(said) = said {
        let _ = write!(c, "<p class=\"done\">{said}</p>");
    }
    // A new text that cites items with no link (#239), as the CLI and the
    // MCP tools say.
    let cited: Vec<String> = q
        .get("cites")
        .unwrap_or_default()
        .split(',')
        .filter_map(|n| n.trim().parse::<i64>().ok())
        .map(|n| format!("<a href=\"/item/{n}\">#{n}</a>"))
        .collect();
    if !cited.is_empty() {
        let _ = write!(
            c,
            "<p class=\"note\">{}</p>",
            tf(
                "The new text cites {} with no link: link the ones it bears on, below.",
                &[&cited.join(", ")]
            )
        );
    }
    c.push_str("<div class=\"meta\">");
    let _ = write!(
        c,
        "{} {} <span class=\"badge\">P{}</span>",
        kind_badge(i.kind),
        status_badge(i.status),
        i.priority
    );
    if i.archived {
        let _ = write!(c, " <span class=\"badge\">{}</span>", t("archived"));
    }
    if i.permanent {
        let _ = write!(c, " <span class=\"badge\">{}</span>", t("permanent"));
    }
    for tag in &d.tags {
        let _ = write!(c, " {}", tag_link(tag));
    }
    c.push_str("</div><dl class=\"facts\">");
    if let Some(r) = &i.blocked_reason {
        if i.status == Status::AwaitingOwner {
            let mut asked = esc(r);
            for (n, ch) in i.choices.iter().enumerate() {
                let _ = write!(asked, "<br>{}", esc(&nomd_core::choice_line(n, ch)));
            }
            let _ = write!(
                asked,
                "<br><a href=\"/owner#i{}\">{}</a>",
                i.id,
                t("Answer it →")
            );
            let _ = write!(c, "<dt>{}</dt><dd>{asked}</dd>", t("Asks the owner"));
        } else {
            let mut waits = esc(r);
            // Released where the owner's answers are (#664).
            if i.waits_for_owner_release() {
                let _ = write!(
                    waits,
                    "<br><a href=\"/owner#i{}\">{}</a>",
                    i.id,
                    t("Release it on Waiting on you →")
                );
            }
            let _ = write!(c, "<dt>{}</dt><dd>{waits}</dd>", t("Waiting on"));
        }
    }
    if let Some(n) = &i.review_note {
        let _ = write!(
            c,
            "<dt>{}</dt><dd>{}</dd>",
            if i.status == Status::Discarded {
                t("Why discarded")
            } else {
                t("Returned from review")
            },
            esc(n)
        );
    }
    if let Some(due) = due_text(i) {
        let _ = write!(c, "<dt>{}</dt><dd>{due}</dd>", t("Due"));
    }
    if let Some(p) = i.parent_id {
        // As a link reads (#543), or the number alone if it cannot be read.
        let shown = store
            .get_item(p)
            .map(|p| linked_item(p.id, p.kind, &p.title))
            .unwrap_or_else(|_| format!("#{p}"));
        let _ = write!(
            c,
            "<dt>{}</dt><dd><a href=\"/item/{p}\">{}</a></dd>",
            t("Parent"),
            esc(&shown)
        );
    }
    if let Some(cl) = &i.claimed_by {
        let since = i
            .claimed_at
            .as_deref()
            .map(render::time)
            .unwrap_or_default();
        let _ = write!(
            c,
            "<dt>{}</dt><dd>{} {}</dd>",
            t("Claimed by"),
            esc(cl),
            esc(&since)
        );
    }
    if let Some(b) = &i.origin_branch {
        let _ = write!(c, "<dt>{}</dt><dd>{}</dd>", t("Created on"), esc(b));
    }
    let _ = write!(
        c,
        "<dt>{}</dt><dd>{}</dd><dt>{}</dt><dd>{}</dd>",
        t("Created"),
        esc(&render::time(&i.created_at)),
        t("Updated"),
        esc(&render::time(&i.updated_at))
    );
    if let Some(cl) = &i.closed_at {
        let _ = write!(
            c,
            "<dt>{}</dt><dd>{}</dd>",
            t("Closed"),
            esc(&render::time(cl))
        );
    }
    c.push_str("</dl>");

    // What the owner changes on the page (#667).
    let review = store.review_kinds()?.contains(&i.kind);
    let (buttons, forms) = status_forms(i, review);
    let _ = write!(
        c,
        "<section class=\"actions\" id=\"change\"><div class=\"buttons\">{buttons}</div>{forms}\
         <details class=\"act\"{}><summary>{}</summary>{}</details>\
         <p class=\"note\">{}</p></section>",
        if refused.is_some_and(|r| r.form.get("do") == Some("edit")) {
            " open"
        } else {
            ""
        },
        t("Edit"),
        edit_form(store, &d, refused)?,
        t(
            "Written as you, with no session, as the CLI writes: each change goes in the \
             history below."
        )
    );

    match &i.body {
        Some(b) => {
            let _ = write!(c, "<div class=\"md\">{}</div>", markdown(b));
        }
        None => {
            let _ = write!(c, "<p class=\"empty\">{}</p>", t("No body."));
        }
    }
    // What was done (#225), from the resolution given when it closed. A
    // discarded item that carries one was done (or submitted) and then
    // discarded, not reopened (#405); one that left the review without
    // being approved never ended (#619).
    if let Some(r) = &i.resolution {
        let title = match i.status {
            Status::Done => t("How it ended"),
            Status::Review => t("Submitted for review"),
            Status::Discarded => t("What was done (before it was discarded)"),
            _ if i.unapproved => t("Submitted for review (not approved)"),
            _ => t("How it ended (before it was reopened)"),
        };
        let _ = write!(
            c,
            "<section><h2>{title}</h2><div class=\"md\">{}</div></section>",
            markdown(r)
        );
    }

    // Images the body does not show inline, below it; one whose name has a
    // secret only among the references, masked (#498).
    let body = i.body.as_deref().unwrap_or("");
    let loose: Vec<&String> = d
        .refs
        .iter()
        .filter(|(k, v)| {
            *k == RefKind::Image
                && !body.contains(&format!("]({v})"))
                && matches!(secrets::mask(v), Cow::Borrowed(_))
        })
        .map(|(_, v)| v)
        .collect();
    if !loose.is_empty() {
        let _ = write!(c, "<section><h2>{}</h2>", t("Images"));
        for name in loose {
            let _ = write!(
                c,
                "<figure><a href=\"/files/{0}\"><img src=\"/files/{0}\" alt=\"{0}\"></a>\
                 <figcaption><code>{0}</code></figcaption></figure>",
                esc(name)
            );
        }
        c.push_str("</section>");
    }

    if !d.refs.is_empty() {
        let _ = write!(c, "<section><h2>{}</h2><ul>", t("References"));
        for (kind, value) in &d.refs {
            let _ = write!(c, "<li>{}</li>", reference(*kind, value));
        }
        c.push_str("</ul></section>");
    }

    let _ = write!(c, "<section><h2 id=\"links\">{}</h2>", t("Links"));
    if !d.links.is_empty() {
        c.push_str("<ul>");
        for l in &d.links {
            let verb = link_verb(l.kind, l.outgoing);
            let (src, dst) = if l.outgoing {
                (i.id, l.other_id)
            } else {
                (l.other_id, i.id)
            };
            let _ = write!(
                c,
                "<li>{verb} <a href=\"/item/{other}\">{shown}</a> {badge} {form}\
                 <input type=\"hidden\" name=\"src\" value=\"{src}\">\
                 <input type=\"hidden\" name=\"kind\" value=\"{kind}\">\
                 <input type=\"hidden\" name=\"dst\" value=\"{dst}\">\
                 <button type=\"submit\" class=\"quiet\" title=\"{remove}\" \
                 aria-label=\"{remove}\">×</button></form></li>",
                other = l.other_id,
                shown = esc(&linked_item(l.other_id, l.other_kind, &l.other_title)),
                badge = status_badge(l.other_status),
                form = item_form(i.id, "unlink", "inline"),
                kind = l.kind.as_str(),
                remove = t("Remove this link")
            );
        }
        c.push_str("</ul>");
    }
    let _ = write!(
        c,
        "<details class=\"act\"><summary>{}</summary>{}<label>#{} <select name=\"rel\">",
        t("Add a link"),
        item_form(i.id, "link", "act"),
        i.id
    );
    for (value, label) in RELATIONS {
        let _ = write!(c, "<option value=\"{value}\">{}</option>", t(label));
    }
    let _ = write!(
        c,
        "</select></label><label>{} <input type=\"number\" name=\"other\" min=\"1\" required>\
         </label><button type=\"submit\">{}</button></form></details></section>",
        t("item #"),
        t("Add")
    );

    if !d.children.is_empty() {
        let tags = store.tags_by_item()?;
        let _ = write!(c, "<section><h2>{}</h2>", t("Children"));
        c.push_str(&item_table(
            &d.children.iter().collect::<Vec<_>>(),
            &tags,
            false,
        ));
        c.push_str("</section>");
    }

    let _ = write!(
        c,
        "<section><h2>{} <span class=\"count\">{}</span></h2>",
        t("History"),
        d.events.len()
    );
    c.push_str(&event_table(&d.events, i.id, &d.returns));
    c.push_str("</section>");

    Ok(layout(
        store,
        &format!("#{} {}", i.id, i.title),
        "item",
        "",
        &c,
    ))
}

// ------------------------------------------------------- an item's forms

/// The link the add form of an item's page makes (#667), by the words of
/// its links (`this blocks #N`, `this is blocked by #N`): the value it
/// sends and its label. [`item_change`] reads the value.
const RELATIONS: &[(&str, &str)] = &[
    ("related", "related to"),
    ("blocks", "blocks"),
    ("blocked_by", "blocked by"),
    ("supersedes", "supersedes"),
    ("superseded_by", "superseded by"),
    ("duplicates", "duplicates"),
    ("duplicated_by", "duplicated by"),
];

/// The start of a form of item `id`'s page (#667): a POST to the page,
/// with this process's token and what the form does (`what`, read by
/// [`item_change`]). The caller closes it.
fn item_form(id: i64, what: &str, class: &str) -> String {
    format!(
        "<form method=\"post\" action=\"/item/{id}\" class=\"{class}\">\
         <input type=\"hidden\" name=\"token\" value=\"{}\">\
         <input type=\"hidden\" name=\"do\" value=\"{what}\">",
        form_token()
    )
}

/// The statuses an item's page moves item `i` to (#667) from the one it
/// is in, as the CLI's `nomd status` makes them: [`status_forms`] shows
/// these, and [`status_change`] takes no other, worked out again from the
/// item as the write finds it. `review`: the item's kind needs review in
/// this project, so it is not closed as done from in progress (the agent
/// working on it submits it). What only an agent does (start, submit for
/// review, ask the owner) is not here, nor the answer to the owner's
/// question or the go-ahead on what they told to wait (#664), which
/// `/owner` takes: such an item is only discarded here.
fn status_moves(i: &Item, review: bool) -> Vec<Status> {
    let mut to = match (i.kind.is_work(), i.status) {
        (true, Status::Open) => vec![Status::Blocked],
        (true, Status::InProgress) if review => vec![Status::Open, Status::Blocked],
        (true, Status::InProgress) => vec![Status::Open, Status::Done, Status::Blocked],
        (true, Status::Blocked) if !i.waits_for_owner_release() => vec![Status::Open],
        (true, Status::Review) => vec![Status::Done, Status::InProgress, Status::Open],
        (_, Status::Done | Status::Discarded) => vec![Status::Open],
        _ => Vec::new(),
    };
    if !i.status.is_closed() {
        to.push(Status::Discarded);
    }
    to
}

/// The status moves of an item's page (#667), [`status_moves`], each a
/// form that says what status it saw (`from`): those with nothing to fill
/// in as buttons, the others each in a `<details>` with what goes with
/// them. Then the button that lets go of the claim, with the holder it
/// saw.
fn status_forms(i: &Item, review: bool) -> (String, String) {
    let id = i.id;
    let from = format!(
        "<input type=\"hidden\" name=\"from\" value=\"{}\">",
        i.status
    );
    let to_hidden = |s: Status| format!("<input type=\"hidden\" name=\"status\" value=\"{s}\">");
    let move_to = |s: Status, label: &str| {
        format!(
            "{}{from}{}<button type=\"submit\">{label}</button></form>",
            item_form(id, "status", "inline"),
            to_hidden(s)
        )
    };
    // The status goes in `fields`: a hidden one, or radios to pick it.
    let with = |label: &str, fields: &str| {
        format!(
            "<details class=\"act\"><summary>{label}</summary>{}{from}{fields}\
             <button type=\"submit\">{label}</button></form></details>",
            item_form(id, "status", "act")
        )
    };
    let input = |name: &str, placeholder: &str, required: bool| {
        format!(
            "<label class=\"wide\"><input name=\"{name}\"{} placeholder=\"{1}\" \
             aria-label=\"{1}\"></label>",
            if required { " required" } else { "" },
            esc(placeholder)
        )
    };
    let summary = |placeholder: &str| {
        format!(
            "<label class=\"wide\"><textarea name=\"summary\" rows=\"3\" required \
             placeholder=\"{0}\" aria-label=\"{0}\"></textarea></label>",
            esc(placeholder)
        )
    };
    let (mut buttons, mut forms) = (Vec::new(), Vec::new());
    for to in status_moves(i, review) {
        match (i.status, to) {
            (_, Status::Discarded) => buttons.push(move_to(to, t("Discard"))),
            (Status::Blocked, Status::Open) => buttons.push(move_to(to, t("Unblock"))),
            (Status::InProgress, Status::Open) => {
                buttons.push(move_to(to, t("Back to the to-do list")));
            }
            (Status::Done | Status::Discarded, Status::Open) => {
                buttons.push(move_to(to, t("Reopen")));
            }
            (_, Status::Blocked) => forms.push(with(
                t("Block"),
                &format!(
                    "{}{}",
                    to_hidden(to),
                    input(
                        "reason",
                        t("What it waits on, outside the project (one line)"),
                        true
                    )
                ),
            )),
            (Status::InProgress, Status::Done) => forms.push(with(
                t("Close as done"),
                &format!(
                    "{}{}{}{}",
                    to_hidden(to),
                    summary(t("What was done, fixed or implemented (commits, files)")),
                    input(
                        "notes",
                        t("Notes recorded from it, by number: 12 15"),
                        false
                    ),
                    input(
                        "no_notes",
                        t("Or why nothing in it is worth keeping"),
                        false
                    )
                ),
            )),
            (Status::Review, Status::Done) => forms.push(with(
                t("Approve"),
                &format!(
                    "{}{}{}",
                    to_hidden(to),
                    summary(t("What you checked")),
                    input(
                        "notes",
                        t("Notes the review leaves, by number (optional): 12 15"),
                        false
                    )
                ),
            )),
            // Returned to whoever submitted it or to the list: one form,
            // the status picked in it.
            (Status::Review, Status::InProgress) => {
                let mut keep = format!(
                    "<option value=\"\">{}</option>",
                    tf("keep P{}", &[&i.priority])
                );
                for p in 0..=4u8 {
                    let _ = write!(keep, "<option value=\"{p}\">P{p}</option>");
                }
                forms.push(with(
                    t("Return"),
                    &format!(
                        "{}<label class=\"choice\"><input type=\"radio\" name=\"status\" \
                         value=\"in_progress\" checked> {}</label>\
                         <label class=\"choice\"><input type=\"radio\" name=\"status\" \
                         value=\"open\"> {}</label>\
                         <label>{} <select name=\"priority\">{keep}</select></label>",
                        input(
                            "reason",
                            t("What the review found missing (one line)"),
                            true
                        ),
                        t("to whoever submitted it, if they are still on it"),
                        t("to the to-do list"),
                        t("Priority of what is left")
                    ),
                ));
            }
            _ => {}
        }
    }
    if let Some(holder) = &i.claimed_by {
        buttons.push(format!(
            "{}<input type=\"hidden\" name=\"holder\" value=\"{}\">\
             <button type=\"submit\" class=\"quiet\">{}</button></form>",
            item_form(id, "release", "inline"),
            esc(holder),
            t("Release the claim")
        ));
    }
    (buttons.concat(), forms.concat())
}

/// The fields of an item's edit form (#667), in its order, each carried
/// as the text [`item_fields`] makes of it.
const FIELDS: &[&str] = &[
    "title",
    "kind",
    "priority",
    "parent",
    "due",
    "every",
    "permanent",
    "tags",
    "files",
    "body",
];

/// A text of a form as the item's field reads (#667): a browser sends the
/// line breaks of a `<textarea>` as CRLF, and a value comes trimmed, as the
/// store keeps it.
fn form_text(s: &str) -> String {
    s.replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_owned()
}

/// Lines as a set: sorted, without repeats, one per line.
fn line_set<'a>(lines: impl Iterator<Item = &'a str>) -> String {
    lines
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
        .join("\n")
}

/// Item `d`'s fields as its edit form carries them (#667), a text each:
/// what the page puts in the form, and what a form sent is compared with.
/// Topics and files are sets, one per line; a file with a secret comes
/// masked (#498), as the page shows it ([`edit_patch`] takes off the file
/// a masked line stands for).
fn item_fields(d: &ItemDetail) -> BTreeMap<&'static str, String> {
    let i = &d.item;
    let num = |n: Option<i64>| n.map(|n| n.to_string()).unwrap_or_default();
    let files: Vec<Cow<str>> = d
        .refs
        .iter()
        .filter(|(k, _)| *k == RefKind::File)
        .map(|(_, v)| secrets::mask(v))
        .collect();
    BTreeMap::from([
        ("title", form_text(&i.title)),
        ("kind", i.kind.as_str().to_owned()),
        ("priority", i.priority.to_string()),
        ("parent", num(i.parent_id)),
        ("due", i.due.clone().unwrap_or_default()),
        ("every", num(i.every)),
        ("permanent", if i.permanent { "1" } else { "" }.to_owned()),
        ("tags", line_set(d.tags.iter().map(String::as_str))),
        ("files", line_set(files.iter().map(AsRef::as_ref))),
        ("body", form_text(i.body.as_deref().unwrap_or_default())),
    ])
}

/// Item `d`'s fields as it holds them (#498): [`item_fields`] with the
/// files as they are, not masked, to tell what someone else changed since
/// a form was made: another value under the same mask is a change.
fn held_fields(d: &ItemDetail) -> BTreeMap<&'static str, String> {
    let mut held = item_fields(d);
    let files = d.refs.iter().filter(|(k, _)| *k == RefKind::File);
    held.insert("files", line_set(files.map(|(_, v)| v.as_str())));
    held
}

/// What an edit form sent (`value`, of `field`), masked as the page shows
/// what the item holds (#498), for the form to show it again after a
/// refusal: a file with a secret typed there is not written back into the
/// page, nor is a secret in the text the store refused for it. The files
/// are given as they were typed, in their order: a secret may take many
/// lines (a private key), so they are masked together, then line by line, as
/// [`item_fields`] masks each. Those the form shows anyway (`shown`) stay:
/// a key left without its end would take them with it.
fn masked_typed(field: &str, value: &str, shown: &str) -> String {
    if field != "files" {
        return secrets::mask(value).into_owned();
    }
    let known: BTreeSet<&str> = shown.lines().collect();
    let (kept, typed): (Vec<&str>, Vec<&str>) = value
        .lines()
        .map(str::trim)
        .partition(|l| known.contains(l));
    let typed = typed.join("\n");
    let typed = secrets::mask(&typed);
    let lines: Vec<Cow<str>> = typed.lines().map(secrets::mask).collect();
    line_set(kept.into_iter().chain(lines.iter().map(AsRef::as_ref)))
}

/// How many masked secrets `text` shows.
fn masks_in(text: &str) -> usize {
    text.matches(secrets::MASK_PREFIX).count()
}

/// What a refused form carries beside a text field that comes back masked
/// (#725): how many of the masks in it the owner wrote themselves (a text
/// may quote one, or hold one from an import), for [`refuse_left_mask`] to
/// tell those that stand for a secret they typed. `value` is the field as
/// sent and `masked` as shown again. The number stays until the form is
/// taken: sent again as it came, the masks are plain text. Empty when no
/// secret was masked.
fn left_mask_input(field: &str, value: &str, masked: &str, form: &Query) -> String {
    let own = form
        .get(&format!("masked_{field}"))
        .and_then(|n| n.parse::<usize>().ok())
        .or_else(|| {
            // One that ran into a mask already there is masked with it.
            (value != masked).then(|| masks_in(value).min(masks_in(masked).saturating_sub(1)))
        });
    own.map_or_else(String::new, |n| {
        format!("<input type=\"hidden\" name=\"masked_{field}\" value=\"{n}\">")
    })
}

/// Refuses a text `field` sent again with the mask a refusal put in the
/// place of a secret ([`left_mask_input`], #725): it would be written as if
/// the owner had typed it. The files of an item have their own check
/// ([`edit_patch`]).
fn refuse_left_mask(field: &str, value: &str, form: &Query) -> nomd_core::Result<()> {
    let own = form
        .get(&format!("masked_{field}"))
        .and_then(|n| n.parse::<usize>().ok());
    if own.is_some_and(|own| masks_in(value) > own) {
        return Err(Error::Invalid(format!(
            "the {field} still has the mask ({}…]) shown in place of a secret you typed: write \
             it without the secret, and take the mask off",
            secrets::MASK_PREFIX
        )));
    }
    Ok(())
}

/// Why a form was refused, masked (#498): an error may quote what the form
/// carried. What it quotes with `{:?}` has its quotes escaped, where the
/// detector no longer reads the value whole, so each text of the form with
/// a secret, and each line of it, is masked first as it was typed.
fn masked_why(why: &str, form: &Query) -> String {
    let quoted = |s: &str| {
        let s = format!("{s:?}");
        s[1..s.len() - 1].to_owned()
    };
    let mut why = why.to_owned();
    for (_, value) in &form.0 {
        for text in std::iter::once(value.as_str()).chain(value.lines()) {
            let text = text.trim();
            if let Cow::Owned(masked) = secrets::mask(text) {
                why = why
                    .replace(&quoted(text), &quoted(&masked))
                    .replace(text, &masked);
            }
        }
    }
    secrets::mask(&why).into_owned()
}

/// The fields an edit form sent (#667), as [`item_fields`] makes them:
/// only those it carries, each with its `was_` fingerprint. A box left
/// unchecked is not sent, so the fingerprint says the field was in the
/// form; a field left out of it is never cleared.
fn sent_fields(form: &Query) -> BTreeMap<&'static str, String> {
    let text = |k: &str| form_text(form.get(k).unwrap_or_default());
    FIELDS
        .iter()
        .filter(|f| form.get(&format!("was_{f}")).is_some())
        .map(|&f| {
            let v = match f {
                "parent" => text(f).trim_start_matches('#').to_owned(),
                "every" => Some(text(f)).filter(|e| e != "0").unwrap_or_default(),
                "permanent" => if form.flag(f) { "1" } else { "" }.to_owned(),
                "tags" => line_set(form.all("tag")),
                "files" => line_set(text(f).lines()),
                _ => text(f),
            };
            (f, v)
        })
        .collect()
}

/// A text as the form carries it beside a field ([`was`]), 16 hex digits,
/// keyed at random once per process: a form is this process's (another's
/// is refused by its token), and what a field holds, a file with a secret
/// included (#498), cannot be tried against it outside the process.
fn fingerprint(text: &str) -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    static KEYS: OnceLock<RandomState> = OnceLock::new();
    let mut h = KEYS.get_or_init(RandomState::new).build_hasher();
    h.write(text.as_bytes());
    format!("{:016x}", h.finish())
}

/// What the form carries beside a field (`was_`, #667): the fingerprint of
/// the text it shows in the field, to tell what the owner changed, then
/// that of what the item holds there, to tell what someone else changed
/// since. They differ only for files with a secret, shown masked (#498).
fn was(shown: &str, held: &str) -> String {
    format!("{}{}", fingerprint(shown), fingerprint(held))
}

/// A `was_` sent back ([`was`]), as its two fingerprints: of what the
/// form showed and of what the item held. One that is not of this shape
/// (a form not made by the page) matches no text.
fn was_parts(was: &str) -> (&str, &str) {
    match (was.get(..16), was.get(16..)) {
        (Some(shown), Some(held)) if held.len() == 16 => (shown, held),
        _ => ("", ""),
    }
}

/// What item `d`'s edit form changes (#667), as one patch
/// ([`Store::update_item`], one write): each field the owner changed in
/// the form (its text no longer the one its fingerprint was made from),
/// unless it is already so. A field someone else changed since the page
/// was made is refused, named: what the owner typed would be written over
/// it unseen; so is Reviewed when the due date or its period changed
/// since. The fields the owner did not touch are left out, so a change an
/// agent made to them stays. A file with a secret is a masked line in the
/// form (#498): taken off, it takes off the file; a value of it someone
/// else changed since, under the same mask, is a change as any other. `d`
/// is the item as the write finds it, read in its transaction
/// ([`Store::atomically`]).
fn edit_patch(d: &ItemDetail, form: &Query) -> nomd_core::Result<ItemPatch> {
    let now = item_fields(d);
    let held = held_fields(d);
    let mut patch = ItemPatch {
        reviewed: form.flag("reviewed"),
        ..ItemPatch::default()
    };
    let mut changed_since = Vec::new();
    for (field, value) in sent_fields(form) {
        let (was_shown, was_held) =
            was_parts(form.get(&format!("was_{field}")).unwrap_or_default());
        let current = now.get(field).map(String::as_str).unwrap_or_default();
        if fingerprint(&value) == was_shown || value == current {
            continue;
        }
        let holds = held.get(field).map(String::as_str).unwrap_or_default();
        if fingerprint(holds) != was_held {
            changed_since.push(field);
            continue;
        }
        if field != "files" {
            refuse_left_mask(field, &value, form)?;
        }
        let number = |what: &str| -> nomd_core::Result<Option<i64>> {
            if value.is_empty() {
                return Ok(None);
            }
            value
                .parse()
                .map(Some)
                .map_err(|_| Error::Invalid(format!("{what} is a number, not {value:?}")))
        };
        // What leaves the set and what comes in: removals first.
        let set_change = || {
            let (old, new): (BTreeSet<&str>, BTreeSet<&str>) =
                (current.lines().collect(), value.lines().collect());
            let gone = old.difference(&new).map(|s| (*s).to_owned()).collect();
            let added = new.difference(&old).map(|s| (*s).to_owned()).collect();
            (gone, added)
        };
        match field {
            "title" => patch.title = Some(value.clone()),
            "kind" => patch.kind = Some(value.parse()?),
            "priority" => {
                patch.priority = Some(value.parse().map_err(|_| {
                    Error::Invalid(format!("the priority is 0 to 4, not {value:?}"))
                })?);
            }
            "parent" => patch.parent_id = Some(number("the parent")?),
            "due" => patch.due = Some(Some(value.clone()).filter(|v| !v.is_empty())),
            "every" => patch.every = Some(number("the period")?),
            "permanent" => patch.permanent = Some(value == "1"),
            "tags" => (patch.remove_tags, patch.add_tags) = set_change(),
            "files" => {
                let (gone, added): (Vec<String>, Vec<String>) = set_change();
                // A masked line that is no file of the item's (one typed
                // with a secret, shown masked after a refusal) would be
                // written as the mask: the file is typed again instead.
                if let Some(line) = added.iter().find(|f| f.contains(secrets::MASK_PREFIX)) {
                    return Err(Error::Invalid(format!(
                        "the file {line:?} is masked, and #{} has no file under that mask now: \
                         type the file again, or take the line off",
                        d.item.id
                    )));
                }
                // A line taken off is a file's as the form shows it, masked
                // if it has a secret (#498): what goes is the file.
                patch.remove_refs = d
                    .refs
                    .iter()
                    .filter(|(k, v)| {
                        *k == RefKind::File && gone.iter().any(|g| *g == secrets::mask(v))
                    })
                    .cloned()
                    .collect();
                patch.add_refs = added.into_iter().map(|f| (RefKind::File, f)).collect();
            }
            _ => patch.body = Some(Some(value.clone()).filter(|v| !v.is_empty())),
        }
    }
    // Reviewed moves the due date the item has by its period: from the
    // date and the period the page showed, or it would move on a date
    // someone else set (or moved on, reviewing it) since.
    if patch.reviewed {
        for field in ["due", "every"] {
            let Some(was) = form.get(&format!("was_{field}")) else {
                return Err(Error::Invalid(format!(
                    "the form does not say what {field} it saw: reload the page and send it again"
                )));
            };
            let holds = held.get(field).map(String::as_str).unwrap_or_default();
            if fingerprint(holds) != was_parts(was).1 && !changed_since.contains(&field) {
                changed_since.push(field);
            }
        }
    }
    if !changed_since.is_empty() {
        return Err(Error::Invalid(format!(
            "someone changed the {} of #{} since this page was loaded (an agent, or another \
             tab): it is shown as it is now, and what you typed is still in the form; send it \
             again to write yours over it",
            changed_since.join(", "),
            d.item.id
        )));
    }
    Ok(patch)
}

/// Item `d`'s edit form (#667): its fields, each with what it is now
/// ([`was`]). After a refused edit (`refused`), the fields the owner
/// changed come back as they typed them, masked (#498), the rest as they
/// are now: sent again, the form writes theirs over what changed in
/// between, and leaves the others.
fn edit_form(store: &Store, d: &ItemDetail, refused: Option<&Refused>) -> Res {
    let i = &d.item;
    let now = item_fields(d);
    let held = held_fields(d);
    let typed = refused
        .map(|r| r.form)
        .filter(|f| f.get("do") == Some("edit"));
    let mut shown = now.clone();
    let mut left_masks = String::new();
    if let Some(form) = typed {
        for (field, value) in sent_fields(form) {
            let was = form.get(&format!("was_{field}")).unwrap_or_default();
            if fingerprint(&value) != was_parts(was).0 {
                // The files as typed: `value` has them sorted, which takes
                // a private key apart.
                let typed = match field {
                    "files" => form.get(field).unwrap_or_default(),
                    _ => &value,
                };
                let masked = masked_typed(field, typed, &now[field]);
                if field != "files" {
                    left_masks.push_str(&left_mask_input(field, &value, &masked, form));
                }
                shown.insert(field, masked);
            }
        }
    }
    let v = |f: &str| esc(shown.get(f).map(String::as_str).unwrap_or_default());
    let mut c = item_form(i.id, "edit", "edit");
    c.push_str(&left_masks);
    for f in FIELDS {
        let text = |m: &BTreeMap<&str, String>| m.get(f).cloned().unwrap_or_default();
        let _ = write!(
            c,
            "<input type=\"hidden\" name=\"was_{f}\" value=\"{}\">",
            was(&text(&now), &text(&held))
        );
    }
    let _ = write!(
        c,
        "<label class=\"wide\">{} <input name=\"title\" required value=\"{}\"></label>\
         <label>{} <select name=\"kind\">",
        t("Title"),
        v("title"),
        t("Kind")
    );
    let selected = |on: bool| if on { " selected" } else { "" };
    for k in Kind::ALL {
        let _ = write!(
            c,
            "<option value=\"{k}\"{}>{}</option>",
            selected(shown["kind"] == k.as_str()),
            kind_label(*k)
        );
    }
    let _ = write!(
        c,
        "</select></label><label>{} <select name=\"priority\">",
        t("Priority")
    );
    for p in 0..=4u8 {
        let _ = write!(
            c,
            "<option value=\"{p}\"{}>P{p}</option>",
            selected(shown["priority"] == p.to_string())
        );
    }
    let _ = write!(
        c,
        "</select></label>\
         <label>{} <input type=\"number\" name=\"parent\" min=\"1\" value=\"{}\"></label>\
         <label>{} <input type=\"date\" name=\"due\" value=\"{}\"></label>\
         <label>{} <input type=\"number\" name=\"every\" min=\"0\" value=\"{}\"></label>\
         <label><input type=\"checkbox\" name=\"permanent\" value=\"1\"{}> {}</label>",
        t("Parent"),
        v("parent"),
        t("Due"),
        v("due"),
        t("Every (days)"),
        v("every"),
        checked(shown["permanent"] == "1"),
        t("Permanent: kept if its branch is discarded")
    );
    if i.every.is_some() {
        let _ = write!(
            c,
            "<label><input type=\"checkbox\" name=\"reviewed\" value=\"1\"{}> {}</label>",
            checked(typed.is_some_and(|f| f.flag("reviewed"))),
            t("Reviewed: the due date moves on by its period")
        );
    }
    // The project's topics, and any tag of the item that is not one.
    let (_, topics) = store.list_topics()?;
    let on: BTreeSet<&str> = shown["tags"].lines().collect();
    let mut names: BTreeSet<&str> = topics.iter().map(|t| t.name.as_str()).collect();
    names.extend(d.tags.iter().map(String::as_str));
    let _ = write!(
        c,
        "<fieldset class=\"wide\"><legend>{}</legend>",
        t("Topics")
    );
    for name in names {
        let _ = write!(
            c,
            "<label class=\"tag\"><input type=\"checkbox\" name=\"tag\" value=\"{0}\"{1}> \
             {0}</label>",
            esc(name),
            checked(on.contains(name))
        );
    }
    let _ = write!(
        c,
        "</fieldset>\
         <label class=\"wide\">{} <textarea name=\"files\" rows=\"2\">\n{}</textarea></label>\
         <label class=\"wide\">{} <textarea name=\"body\" rows=\"14\">\n{}</textarea></label>\
         <button type=\"submit\">{}</button></form>",
        t("Files, one path per line"),
        v("files"),
        t("Body (Markdown)"),
        v("body"),
        t("Save")
    );
    Ok(c)
}

/// Writes what a form of item `id`'s page sent (#667) through `w`, the
/// store opened for it, and says what it did as the query of the page it
/// goes back to (`done=…`). Each is what the CLI's command does, through
/// the same call of the store: `update` ([`edit_patch`]), `status`
/// ([`status_change`]), `link`, `unlink` and `release`. Run inside
/// [`Store::atomically`]: what it reads to check the form against is what
/// it writes over, and a refusal anywhere writes nothing.
fn item_change(w: &mut Store, id: i64, form: &Query) -> nomd_core::Result<String> {
    let number = |key: &str| {
        form.get(key)
            .map(|v| v.trim_start_matches('#'))
            .and_then(|v| v.parse::<i64>().ok())
            .ok_or_else(|| Error::Invalid(format!("the form gives no item number in {key}")))
    };
    match form.get("do").unwrap_or_default() {
        "edit" => {
            let d = w.show(id)?;
            let mut patch = edit_patch(&d, form)?;
            // The files as the CLI records them (#722), from the root of the
            // worktree the page was started in.
            let root = w.actor().worktree.clone().map(PathBuf::from);
            if let Some(root) = root.or_else(|| std::env::current_dir().ok()) {
                w.place_files(id, &mut patch, &root, None)?;
            }
            let text = patch.title.is_some() || patch.body.is_some();
            if patch.is_empty() || !w.update_item(id, patch)? {
                return Ok("done=same".to_owned());
            }
            if !text {
                return Ok("done=edit".to_owned());
            }
            // What the new text cites with no link (#239).
            let said = |i: &Item| format!("{}\n{}", i.title, i.body.as_deref().unwrap_or(""));
            let cited = w.unlinked_citations(id, &said(&w.get_item(id)?), &said(&d.item))?;
            Ok(if cited.is_empty() {
                "done=edit".to_owned()
            } else {
                let ids: Vec<String> = cited.iter().map(|i| i.id.to_string()).collect();
                format!("done=edit&cites={}", encode(&ids.join(",")))
            })
        }
        "status" => status_change(w, id, form).map(|()| "done=status".to_owned()),
        "link" => {
            let other = number("other")?;
            let (src, kind, dst) = match form.get("rel").unwrap_or_default() {
                "related" => (id, LinkKind::Related, other),
                "blocks" => (id, LinkKind::Blocks, other),
                "blocked_by" => (other, LinkKind::Blocks, id),
                "supersedes" => (id, LinkKind::Supersedes, other),
                "superseded_by" => (other, LinkKind::Supersedes, id),
                "duplicates" => (id, LinkKind::Duplicates, other),
                "duplicated_by" => (other, LinkKind::Duplicates, id),
                rel => return Err(Error::Invalid(format!("no link {rel:?}"))),
            };
            w.link(src, kind, dst)?;
            Ok("done=link#links".to_owned())
        }
        "unlink" => {
            let (src, dst) = (number("src")?, number("dst")?);
            let kind: LinkKind = form.get("kind").unwrap_or_default().parse()?;
            if src != id && dst != id {
                return Err(Error::Invalid(format!(
                    "the link {src} {kind} {dst} is not #{id}'s"
                )));
            }
            w.unlink(src, kind, dst)?;
            Ok("done=unlink#links".to_owned())
        }
        // The claim the page showed, that holder's exactly: refused if
        // another holds it now, a subagent of the same session included.
        "release" => {
            let Some(holder) = form.get("holder") else {
                return Err(Error::Invalid(
                    "the form does not say whose claim it saw: reload the page and send it \
                     again"
                        .into(),
                ));
            };
            match w.get_item(id)?.claimed_by {
                Some(now) if now == holder => {}
                Some(now) => {
                    return Err(Error::Invalid(format!(
                        "#{id} is claimed by {now} now, not {holder} as this page showed it: \
                         it is shown as it is now"
                    )));
                }
                None => return Err(Error::Invalid(format!("#{id} is not claimed now"))),
            }
            w.release(id, Some(holder))?;
            Ok("done=release".to_owned())
        }
        what => Err(Error::Invalid(format!(
            "the form asks for {what:?}, which this page does not do"
        ))),
    }
}

/// The status form of item `id`'s page (#667, [`status_forms`]): to
/// `status`, with what goes with it, as `nomd status` writes it. `from`,
/// the status the page showed, goes with it: a form made before someone
/// else moved the item is refused, not applied to what it is now. Only a
/// move the page offers from the status the item is in
/// ([`status_moves`]) is taken: the go-ahead on what the owner told to
/// wait is `/owner`'s. Run in the transaction of the write
/// ([`Store::atomically`]): the item checked is the one written.
fn status_change(w: &mut Store, id: i64, form: &Query) -> nomd_core::Result<()> {
    let to: Status = form.get("status").unwrap_or_default().parse()?;
    let Some(from) = form.get("from") else {
        return Err(Error::Invalid(
            "the form does not say what status it saw the item in: reload the page and send \
             it again"
                .into(),
        ));
    };
    let cur = w.get_item(id)?;
    if from != cur.status.as_str() {
        return Err(Error::Invalid(format!(
            "#{id} is {} now, not {from} as this page showed it: someone changed it since the \
             page was loaded; it is shown as it is now",
            cur.status
        )));
    }
    let review = w.review_kinds()?.contains(&cur.kind);
    if !status_moves(&cur, review).contains(&to) {
        return Err(Error::Invalid(if cur.waits_for_owner_release() {
            format!(
                "#{id} waits because the owner told it to: release it on Waiting on you \
                 (/owner), where the go-ahead goes in its body"
            )
        } else {
            format!(
                "this page does not move #{id} from {} to {to}: an agent does (nomd status \
                 {id} {to})",
                cur.status
            )
        }));
    }
    let reason = form.get("reason");
    match to {
        Status::Done => {
            let notes = form
                .get("notes")
                .unwrap_or_default()
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|n| !n.is_empty())
                .map(|n| {
                    n.trim_start_matches('#').parse::<i64>().map_err(|_| {
                        Error::Invalid(format!("the notes are item numbers, not {n:?}"))
                    })
                })
                .collect::<nomd_core::Result<Vec<_>>>()?;
            let kept = crate::mcp::kept(notes, form.get("no_notes").map(str::to_owned))?;
            w.finish_item(id, form.get("summary"), kept.as_ref())
        }
        // The priority of what is left is the owner's pick (#691): one of
        // the five, or "keep" for the one it has, a choice too. Jev picks
        // it only when an agent returns the work without one.
        Status::InProgress | Status::Open if cur.status == Status::Review => {
            let priority = form
                .get("priority")
                .map(|p| {
                    p.parse::<u8>()
                        .map_err(|_| Error::Invalid(format!("the priority is 0 to 4, not {p:?}")))
                })
                .transpose()?
                .unwrap_or(cur.priority);
            w.return_review(id, to, reason, ReturnPriority::Given(priority))
                .map(drop)
        }
        _ => w.set_status(id, to, reason),
    }
}

/// How many sessions `/sessions` shows unless `limit` says otherwise.
const SESSIONS_LIMIT: usize = 50;

/// `/sessions`: every session that got context or wrote to the database,
/// newest first, with what became of what it was given (`nomd stats`).
fn sessions(store: &Store, q: &Query) -> Res {
    let limit = q
        .get("limit")
        .and_then(|l| l.parse().ok())
        .filter(|&n| n > 0)
        .unwrap_or(SESSIONS_LIMIT);
    let stats = store.session_stats(limit)?;
    let mut c = format!(
        "<form class=\"filters\" method=\"get\" action=\"/sessions\">\
         <label>{}</label><button>{}</button></form>",
        tf(
            "Show {} sessions",
            &[&format!(
                "<input type=\"number\" name=\"limit\" min=\"1\" value=\"{limit}\">"
            )]
        ),
        t("Apply")
    );
    if stats.is_empty() {
        let _ = write!(
            c,
            "<p class=\"empty\">{}</p>",
            t("No session yet: they start with the hooks or the MCP server.")
        );
        return Ok(layout(store, t("Sessions"), "sessions", "", &c));
    }
    let n = stats.len() as i64;
    let tokens: i64 = stats.iter().map(|s| s.tokens()).sum();
    let given: i64 = stats.iter().map(|s| s.injected).sum();
    let sum = |f: fn(&nomd_core::metrics::SessionStats) -> i64| stats.iter().map(f).sum::<i64>();
    let pct = |x: i64| if given > 0 { x * 100 / given } else { 0 };
    let (hits, read, noise, misses) = (
        sum(|s| s.hits),
        sum(|s| s.read),
        sum(|s| s.noise),
        sum(|s| s.misses),
    );
    let _ = write!(
        c,
        "<p class=\"count-line\">{}</p>",
        tf(
            "{} session(s): ~{} tokens of context per session; of {} items given, {} changed \
             ({}%), {} read ({}%), {} noise ({}%); {} looked up without being given.",
            &[
                &n,
                &(tokens / n),
                &given,
                &hits,
                &pct(hits),
                &read,
                &pct(read),
                &noise,
                &pct(noise),
                &misses
            ]
        )
    );
    c.push_str("<table class=\"sessions\"><thead><tr>");
    for (label, num) in [
        ("Session", true),
        ("Started", false),
        ("Ended", false),
        ("Branch", false),
        ("Handoff", false),
        ("Start tokens", true),
        ("Message tokens", true),
        ("Pulled tokens", true),
        ("Other tokens", true),
        ("Messages", true),
        ("Items", true),
        ("Hit", true),
        ("Read", true),
        ("Noise", true),
        ("Miss", true),
    ] {
        let class = if num { " class=\"num\"" } else { "" };
        let _ = write!(c, "<th{class}>{}</th>", t(label));
    }
    c.push_str("</tr></thead><tbody>");
    for st in &stats {
        let s = store.get_session(st.session_id)?;
        let ended = match s.as_ref().and_then(|s| s.ended_at.as_deref()) {
            Some(e) => esc(&render::time(e)),
            None => format!("<span class=\"badge st-open\">{}</span>", t("open")),
        };
        let handoff = s.as_ref().map_or_else(String::new, handoff_badge);
        let _ = write!(
            c,
            "<tr><td class=\"num\"><a href=\"/session/{0}\">{0}</a></td><td class=\"when\">{1}</td>\
             <td class=\"when\">{ended}</td><td>{2}</td><td>{handoff}</td>\
             <td class=\"num\">{3}</td><td class=\"num\">{4}</td><td class=\"num\">{5}</td>\
             <td class=\"num\">{6}</td><td class=\"num\">{7}</td><td class=\"num\">{8}</td>\
             <td class=\"num\">{9}</td><td class=\"num\">{10}</td>\
             <td class=\"num\">{11}</td><td class=\"num\">{12}</td></tr>",
            st.session_id,
            esc(&render::time(&st.started_at)),
            esc(st.branch.as_deref().unwrap_or("")),
            st.start_tokens,
            st.prompt_tokens,
            st.pulled_tokens,
            st.other_tokens,
            st.prompts_with_context,
            st.injected,
            st.hits,
            st.read,
            st.noise,
            st.misses
        );
    }
    c.push_str("</tbody></table>");
    let intro = t(
        "What each session was given and what became of it: hit (changed), read (pulled \
         with show), noise (never touched), miss (looked up without being given). \
         Tokens are estimated.",
    );
    Ok(layout(store, t("Sessions"), "sessions", intro, &c))
}

/// The handoff of a session in one badge: by the agent, automatic, none.
fn handoff_badge(s: &Session) -> String {
    match (&s.summary, render::handoff_source(s)) {
        (None, _) => format!("<span class=\"muted\">{}</span>", t("none")),
        (Some(_), Some(src)) => format!(
            "<span class=\"badge st-auto\" title=\"{}\">{}</span>",
            esc(src),
            t("automatic")
        ),
        (Some(_), None) => format!("<span class=\"badge st-done\">{}</span>", t("by the agent")),
    }
}

/// `/session/N`: the session, its handoff, its numbers and every entry of
/// context it got, in order.
fn session(store: &Store, id: i64, q: &Query) -> Res {
    let (Some(s), Some(st)) = (store.get_session(id)?, store.session_stat(id)?) else {
        return Err(Error::Invalid(String::new()));
    };
    let mut c = String::new();
    c.push_str(&if s.ended_at.is_none() && s.summary.is_none() {
        open_session_card(store, &s)?
    } else {
        session_card(&s, store.handoffs_without_room()?.contains(&id))
    });

    let _ = write!(
        c,
        "<section><h2>{}</h2><dl class=\"facts\">\
         <dt>{}</dt><dd>{}</dd><dt>{}</dt><dd>{}</dd><dt>{}</dt><dd>{}</dd></dl>",
        t("Numbers"),
        t("Context"),
        {
            // The sum of the history's lines (#212), subagents' included.
            let mut line = tf(
                "~{} tokens: {} at start, {} over {} message(s), {} pulled by the agent, {} \
                 from the Stop hook and compactions",
                &[
                    &(st.tokens() + st.subagent_tokens),
                    &st.start_tokens,
                    &st.prompt_tokens,
                    &st.prompts_with_context,
                    &st.pulled_tokens,
                    &st.other_tokens,
                ],
            );
            if st.subagent_tokens > 0 {
                line.push_str(&tf("; {} to subagents", &[&st.subagent_tokens]));
            }
            // What the judge was to filter went in unfiltered (#291).
            if st.prompts_judge_failed > 0 {
                line.push_str(&tf(
                    "; the relevance judge failed on {} of the messages",
                    &[&st.prompts_judge_failed],
                ));
            }
            line
        },
        t("Items given"),
        tf(
            "{}: {} hit, {} read, {} noise",
            &[&st.injected, &st.hits, &st.read, &st.noise]
        ),
        t("Missed"),
        if st.missed.is_empty() {
            t("none").to_owned()
        } else {
            st.missed
                .iter()
                .map(|i| format!("<a href=\"/item/{i}\">#{i}</a>"))
                .collect::<Vec<_>>()
                .join(", ")
        }
    );
    if st.by_signal.keys().any(Option::is_some) {
        let _ = write!(
            c,
            "<table class=\"signals\"><thead><tr><th>{}</th><th class=\"num\">{}</th>\
             <th class=\"num\">{}</th><th class=\"num\">{}</th><th class=\"num\">{}</th>\
             </tr></thead><tbody>",
            t("Signal"),
            t("Items"),
            t("Hit"),
            t("Read"),
            t("Noise")
        );
        for (signal, o) in &st.by_signal {
            let _ = write!(
                c,
                "<tr><td>{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td>\
                 <td class=\"num\">{}</td><td class=\"num\">{}</td></tr>",
                signal.map_or(t("(not recorded)"), |s| s.as_str()),
                o.given,
                o.hits,
                o.read,
                o.noise
            );
        }
        c.push_str("</tbody></table>");
    }
    c.push_str("</section>");

    c.push_str(&log_section(store, id, &st, q)?);
    Ok(layout(store, &tf("Session {}", &[&id]), "sessions", "", &c))
}

/// Entries of the session's log on one page of `/session/N`.
const LOG_PAGE: usize = 300;

/// Which entries of the session's log the page shows: by kind (`show`:
/// `calls`, `context`, `changes`; none given, all), by item (`item`), by
/// conversation (`who`: `main` or a subagent's id), and the page.
struct LogFilter {
    calls: bool,
    context: bool,
    changes: bool,
    item: Option<i64>,
    who: Option<String>,
    page: usize,
}

impl LogFilter {
    fn from(q: &Query) -> Self {
        let show: Vec<&str> = q.all("show").collect();
        let all = show.is_empty();
        Self {
            calls: all || show.contains(&"calls"),
            context: all || show.contains(&"context"),
            changes: all || show.contains(&"changes"),
            item: q
                .get("item")
                .and_then(|i| i.trim_start_matches('#').parse().ok()),
            who: q.get("who").map(str::to_owned),
            page: q
                .get("page")
                .and_then(|p| p.parse().ok())
                .filter(|p| *p > 0)
                .unwrap_or(1),
        }
    }

    fn filtered(&self) -> bool {
        !(self.calls && self.context && self.changes) || self.item.is_some() || self.who.is_some()
    }

    fn keeps(&self, e: &Entry) -> bool {
        let kind = match e {
            Entry::Call(_) => self.calls,
            Entry::Context(_) => self.context,
            Entry::Change(_) => self.changes,
        };
        let who = match self.who.as_deref() {
            None => true,
            Some("main") => e.agent().is_none(),
            Some(a) => e.agent() == Some(a),
        };
        kind && who && self.item.is_none_or(|n| about_item(e, n))
    }

    /// The query string of this filter on page `page`.
    fn query(&self, page: usize) -> String {
        let mut q = Vec::new();
        if self.filtered() {
            for (on, name) in [
                (self.calls, "calls"),
                (self.context, "context"),
                (self.changes, "changes"),
            ] {
                if on {
                    q.push(format!("show={name}"));
                }
            }
        }
        if let Some(n) = self.item {
            q.push(format!("item={n}"));
        }
        if let Some(w) = &self.who {
            q.push(format!("who={}", encode(w)));
        }
        q.push(format!("page={page}"));
        q.join("&amp;")
    }
}

/// Whether a log entry is about item `n`: given or pulled, changed (its
/// links, files and topics included), or named in a call's arguments (an
/// id of a tool, a number of a command, `#n` in a message).
fn about_item(e: &Entry, n: i64) -> bool {
    match e {
        Entry::Context(j) => j.target_type == "item" && j.target_id == n,
        Entry::Change(c) => event_items(&c.event).contains(&n),
        Entry::Call(c) => c
            .args
            .as_deref()
            .is_some_and(|a| call_items(c.via, a).contains(&n)),
    }
}

/// The items an event is about (`events.target_id`: `N`, `src:dst:kind`,
/// `N:value`).
fn event_items(e: &Event) -> Vec<i64> {
    let id = &e.target_id;
    match e.target_type.as_str() {
        "item" => id.parse().ok().into_iter().collect(),
        "ref" | "tag" => id
            .split(':')
            .next()
            .and_then(|n| n.parse().ok())
            .into_iter()
            .collect(),
        "link" => id
            .split(':')
            .take(2)
            .filter_map(|n| n.parse().ok())
            .collect(),
        _ => Vec::new(),
    }
}

/// Keys of a tool's arguments that hold item ids.
const ID_KEYS: &[&str] = &[
    "id",
    "item",
    "item_id",
    "src",
    "dst",
    "parent_id",
    "ids",
    "notes",
];

/// The items a call's arguments name.
fn call_items(via: CallVia, args: &str) -> Vec<i64> {
    let number = |s: &str| s.trim().trim_start_matches('#').parse::<i64>().ok();
    match via {
        CallVia::Mcp => {
            fn ids(
                v: &serde_json::Value,
                number: &dyn Fn(&str) -> Option<i64>,
                out: &mut Vec<i64>,
            ) {
                match v {
                    serde_json::Value::Number(n) => out.extend(n.as_i64()),
                    serde_json::Value::String(s) => out.extend(number(s)),
                    serde_json::Value::Array(a) => a.iter().for_each(|v| ids(v, number, out)),
                    _ => {}
                }
            }
            let mut out = Vec::new();
            if let Ok(serde_json::Value::Object(o)) = serde_json::from_str(args) {
                for (k, v) in &o {
                    if ID_KEYS.contains(&k.as_str()) {
                        ids(v, &number, &mut out);
                    }
                }
            }
            out
        }
        // The numbers of the command line, but an option's value.
        CallVia::Cli => {
            let words: Vec<&str> = args.split_whitespace().collect();
            words
                .iter()
                .enumerate()
                .filter(|(i, _)| *i == 0 || !words[i - 1].starts_with('-'))
                .filter_map(|(_, w)| number(w))
                .collect()
        }
        // `#N` in the message.
        CallVia::Hook => args
            .split(|c: char| !(c.is_ascii_digit() || c == '#'))
            .filter(|w| w.starts_with('#'))
            .filter_map(number)
            .collect(),
    }
}

/// The session's log (#499): every call, every entry of context and every
/// change, in order, filtered and a page at a time.
fn log_section(store: &Store, id: i64, st: &SessionStats, q: &Query) -> Res {
    let log = store.session_log(id)?;
    let f = LogFilter::from(q);
    let mut c = format!(
        "<section id=\"log\"><h2>{} <span class=\"count\">{}</span></h2><p class=\"note\">{}</p>",
        t("Log"),
        log.len(),
        t(
            "Everything that happened in this session, in order. Calls: each nomd tool the \
           agent called over MCP (<code>MCP show</code>) with its arguments, each command it \
           ran (<code>nomd show</code>) and each hook (<code>SessionStart</code> with its \
           source, the message, <code>Stop</code> at the end of a turn, a compaction, a \
           subagent's start and end), with what it failed with, what its answer weighed and \
           the commits a hook saw; calls that only read are here too. Context: everything \
           nomd put into the conversation (entries, and pieces of text such as the guide, a \
           heading, the Stop request or the one-line hints the MCP tools give on starting \
           and closing work), under what brought it; What shows exactly the \
           text that went in (a title line only, or the whole entry: open it to read), and a \
           title line does not count as given, neither hit nor noise. An item is not given \
           twice in one context window; after a compaction the window starts over. \
           Changes: everything the session wrote, and the claims nomd let go when it or a \
           subagent ended. Calls are recorded from schema v24 on; entries of the \
           same second from two conversations may interleave."
        )
    );
    let (mut calls, mut context, mut changes) = (0, 0, 0);
    let mut agents: BTreeMap<&str, usize> = BTreeMap::new();
    for e in &log {
        match e {
            Entry::Call(_) => calls += 1,
            Entry::Context(_) => context += 1,
            Entry::Change(_) => changes += 1,
        }
        if let Some(a) = e.agent() {
            *agents.entry(a).or_default() += 1;
        }
    }
    let shown: Vec<&Entry> = log.iter().filter(|e| f.keeps(e)).collect();
    let pages = shown.len().div_ceil(LOG_PAGE).max(1);
    let page = f.page.min(pages);
    let _ = write!(
        c,
        "<p class=\"count-line\">{}",
        tf(
            "{} calls, {} context entries, {} changes",
            &[&calls, &context, &changes]
        )
    );
    if f.filtered() {
        let _ = write!(c, "; {}", tf("{} match the filter", &[&shown.len()]));
    }
    if pages > 1 {
        let _ = write!(c, "; {}", tf("page {} of {}", &[&page, &pages]));
    }
    c.push_str("</p>");

    // The filter.
    let _ = write!(
        c,
        "<form class=\"filters\" method=\"get\" action=\"/session/{id}#log\">\
         <fieldset><legend>{}</legend>",
        t("Show")
    );
    for (on, name, label) in [
        (f.calls, "calls", t("calls")),
        (f.context, "context", t("context")),
        (f.changes, "changes", t("changes")),
    ] {
        let _ = write!(
            c,
            "<label><input type=\"checkbox\" name=\"show\" value=\"{name}\"{}> {label}</label>",
            checked(on && f.filtered())
        );
    }
    c.push_str("</fieldset>");
    let _ = write!(
        c,
        "<label>{} <input type=\"text\" name=\"item\" size=\"6\" value=\"{}\" \
         placeholder=\"#N\"></label>",
        t("About item"),
        f.item.map(|n| n.to_string()).unwrap_or_default()
    );
    let mut whos: Vec<(String, String)> =
        vec![("main".to_owned(), t("main conversation").to_owned())];
    whos.extend(
        agents
            .iter()
            .map(|(a, n)| (a.to_string(), format!("{} ({n})", tf("subagent {}", &[a])))),
    );
    c.push_str(&select(
        "who",
        t("Conversation"),
        t("any"),
        f.who.as_deref(),
        whos.iter().map(|(v, l)| (v.as_str(), l.as_str())),
    ));
    let _ = write!(
        c,
        "<button>{}</button> <a href=\"/session/{id}#log\">{}</a></form>",
        t("Apply"),
        t("Clear")
    );

    let pager = if pages > 1 {
        let mut p = format!("<nav class=\"pager\">{} ", t("Page"));
        for n in 1..=pages {
            if n == page {
                let _ = write!(p, "<strong>{n}</strong> ");
            } else {
                let _ = write!(p, "<a href=\"/session/{id}?{}#log\">{n}</a> ", f.query(n));
            }
        }
        p.push_str("</nav>");
        p
    } else {
        String::new()
    };
    c.push_str(&pager);
    if shown.is_empty() {
        let _ = write!(
            c,
            "<p class=\"empty\">{}</p></section>",
            if log.is_empty() {
                t("Nothing was recorded in this session.")
            } else {
                t("Nothing in this session matches the filter.")
            }
        );
        return Ok(c);
    }
    let from = (page - 1) * LOG_PAGE;
    let rows = &shown[from..(from + LOG_PAGE).min(shown.len())];

    // What the agent went for without being given it, the first time,
    // whatever page shows it: the entry the metrics count as the miss
    // (#428), the main conversation's first pull of the item in full or its
    // first change of it, whichever came first by the order the metrics go
    // by (#441), which is not always the log's (by time first). A
    // subagent's pull or change and a title line are no miss.
    let mut misses: BTreeSet<i64> = BTreeSet::new();
    let mut missed_changes: BTreeSet<i64> = BTreeSet::new();
    for entry in st.miss_entries.values() {
        match *entry {
            MissEntry::Pull(j) => misses.insert(j),
            MissEntry::Change(event) => missed_changes.insert(event),
        };
    }
    // The context window the page starts in.
    let context_of = |e: &&Entry| match e {
        Entry::Context(j) => Some(j.epoch),
        _ => None,
    };
    let mut epoch = shown[..from]
        .iter()
        .rev()
        .find_map(context_of)
        .or_else(|| shown.iter().find_map(context_of))
        .unwrap_or_default();

    let rules: BTreeMap<i64, Rule> = store
        .list_rules(true)?
        .into_iter()
        .map(|r| (r.id, r))
        .collect();
    let mut titles: BTreeMap<i64, String> = BTreeMap::new();
    let _ = write!(
        c,
        "<table class=\"context log\"><thead><tr><th>{}</th><th>{}</th><th>{}</th>\
         <th>{}</th><th class=\"num\">{}</th><th class=\"num\">{}</th>\
         <th>{}</th></tr></thead><tbody>",
        t("When"),
        t("How"),
        t("What"),
        t("Signals"),
        t("Score"),
        t("Tokens"),
        t("Outcome")
    );
    let mut message: Option<&str> = None;
    // Right after the message hook's call, which shows the message.
    let mut after_message = false;
    for e in rows {
        match e {
            Entry::Call(call) => {
                after_message = call.via == CallVia::Hook && call.name == "UserPromptSubmit";
                c.push_str(&call_row(call));
            }
            Entry::Change(ch) => {
                c.push_str(&change_row(ch, missed_changes.contains(&ch.event.id)));
            }
            Entry::Context(j) => {
                // The message a run of prompt entries answered, once above
                // them, unless its hook's call just showed it.
                let m = j.message.as_deref();
                let shown_above = after_message && j.via.as_deref() == Some("UserPromptSubmit");
                if let Some(text) = m.filter(|_| m != message && !shown_above) {
                    let _ = write!(
                        c,
                        "<tr class=\"message\"><td colspan=\"7\">{}: <q>{}</q></td></tr>",
                        t("Message"),
                        esc(text)
                    );
                }
                message = m;
                if j.epoch != epoch {
                    epoch = j.epoch;
                    let _ = write!(
                        c,
                        "<tr class=\"reset\"><td colspan=\"7\">{}</td></tr>",
                        tf(
                            "Context window {}: the conversation was compacted, everything may \
                             come again",
                            &[&epoch]
                        )
                    );
                }
                c.push_str(&context_row(store, j, st, &misses, &rules, &mut titles));
            }
        }
    }
    c.push_str("</tbody></table>");
    c.push_str(&pager);
    c.push_str("</section>");
    Ok(c)
}

/// A call's row in the session's log. The message hook's shows the
/// message, as the line above what it brought.
fn call_row(call: &Call) -> String {
    let when = esc(&render::time(&call.at));
    let mut what = String::new();
    if call.via == CallVia::Hook && call.name == "UserPromptSubmit" {
        let text = call.args.as_deref().unwrap_or_default();
        let _ = write!(what, "{}: <q>{}</q>", t("Message"), esc(text));
        if crate::hook::automatic(text) {
            let _ = write!(
                what,
                " <span class=\"badge\">{}</span>",
                t("automatic message")
            );
        }
        what.push_str(&call_outcome(call));
        return format!(
            "<tr class=\"message call\"><td class=\"when\">{when}</td><td>UserPromptSubmit</td>\
             <td colspan=\"5\">{what}</td></tr>"
        );
    }
    let how = match call.via {
        CallVia::Mcp => format!("MCP {}", call.name),
        CallVia::Cli => format!("nomd {}", call.name),
        CallVia::Hook => call.name.clone(),
    };
    match (call.via, call.args.as_deref()) {
        (CallVia::Cli, Some(a)) => {
            let _ = write!(what, "<code>nomd {}</code>", esc(a));
        }
        (CallVia::Hook, Some(a)) => {
            let _ = write!(what, "<span class=\"muted\">{}</span>", esc(a));
        }
        (_, Some(a)) if a != "{}" => {
            let _ = write!(what, "<code>{}</code>", esc(a));
        }
        _ => {}
    }
    what.push_str(&call_outcome(call));
    format!(
        "<tr class=\"call\"><td class=\"when\">{when}</td><td>{}</td><td>{what}</td>\
         <td></td><td></td><td class=\"num\">{}</td><td></td></tr>",
        whose(esc(&how), call.agent.as_deref()),
        call.tokens.map_or_else(String::new, |t| t.to_string())
    )
}

/// What a call failed with, and the commits a hook saw.
fn call_outcome(call: &Call) -> String {
    let mut out = String::new();
    if let Some(e) = &call.error {
        let _ = write!(
            out,
            " <span class=\"badge oc-miss\">{}</span> <span class=\"muted\">{}</span>",
            t("failed"),
            esc(e)
        );
    }
    if let Some(commits) = &call.commits {
        let _ = write!(
            out,
            "<div class=\"commits\">{}<pre class=\"sent\">{}</pre></div>",
            t("Commits seen since the previous hook:"),
            esc(commits)
        );
    }
    out
}

/// A change's row in the session's log: what it was about, and the value
/// before and after. A claim nomd let go at the end says so. `miss`: the
/// change is the miss of its item, the main conversation working on it
/// before it was given (#428).
fn change_row(ch: &Change, miss: bool) -> String {
    let e = &ch.event;
    // A link, file or topic: what it is about, which says more than its
    // value before and after (#498). A link's goes in its name.
    let object = event_object(e, None);
    // A target shown as written, masked: a reference's or a topic's that
    // event_object could not read still holds its value (#498), masked
    // apart from the number and kind before it.
    let raw = || esc(&render::masked_target(&e.target_type, &e.target_id));
    let target = match e.target_type.as_str() {
        "item" => format!("<a href=\"/item/{0}\">#{0}</a>", esc(&e.target_id)),
        "link" => format!("{} {}", t("link"), object.clone().unwrap_or_else(raw)),
        // The number is the item's, read by event_object.
        "ref" | "tag" if object.is_some() => {
            let n = e.target_id.split(':').next().unwrap_or_default();
            format!("<a href=\"/item/{n}\">#{n}</a> {}", esc(&e.target_type))
        }
        "rule" => tf("rule R{}", &[&esc(&e.target_id)]),
        // A review round's writes (#431): the round has a page; a batch and
        // a candidate are named as the round's commands name them.
        "round" => format!(
            "<a href=\"/round/{0}\">{1}</a>",
            esc(&e.target_id),
            tf("review round {}", &[&esc(&e.target_id)])
        ),
        "round_batch" => tf("batch B{}", &[&esc(&e.target_id)]),
        "round_candidate" => tf("candidate C{}", &[&esc(&e.target_id)]),
        "session" => format!(
            "<a href=\"/session/{0}\">{1}</a>",
            esc(&e.target_id),
            tf("session {}", &[&esc(&e.target_id)])
        ),
        other => format!("{} {}", esc(other), raw()),
    };
    let action = match &e.field {
        Some(f) => format!("{} <code>{}</code>", esc(&e.action), esc(f)),
        None => esc(&e.action),
    };
    let how = if ch.by_nomd {
        format!(
            "<span class=\"muted\">{}</span>",
            t("released by nomd at the end")
        )
    } else {
        t("change").to_owned()
    };
    let reverted = if e.reverted_at.is_some() {
        " reverted"
    } else {
        ""
    };
    let outcome = if miss {
        format!("<span class=\"badge oc-miss\">{}</span>", t("miss"))
    } else {
        String::new()
    };
    format!(
        "<tr class=\"change{reverted}\"><td class=\"when\">{}</td><td>{}</td>\
         <td>{target} <span class=\"muted\">{action}</span> {}</td>\
         <td></td><td></td><td></td><td>{outcome}</td></tr>",
        esc(&render::time(&e.at)),
        whose(how, ch.agent.as_deref()),
        match object {
            Some(_) if e.target_type == "link" => String::new(),
            Some(o) => o,
            // What a topic merge keeps as the value before is the id of its
            // first event (#756), for the metrics: nothing to show (#779).
            None if e.target_type == "topic" && e.field.as_deref() == Some("merged_into") => {
                change(None, e.new_value.as_deref())
            }
            None => change(e.old_value.as_deref(), e.new_value.as_deref()),
        }
    )
}

/// An entry of context's row in the session's log.
fn context_row(
    store: &Store,
    j: &Injection,
    st: &SessionStats,
    misses: &BTreeSet<i64>,
    rules: &BTreeMap<i64, Rule>,
    titles: &mut BTreeMap<i64, String>,
) -> String {
    let what = what_cell(j, || match j.target_type.as_str() {
        "item" => {
            let title = titles.entry(j.target_id).or_insert_with(|| {
                store
                    .get_item(j.target_id)
                    .map(|i| i.title)
                    .unwrap_or_default()
            });
            format!(" {}", esc(title))
        }
        "rule" => rules.get(&j.target_id).map_or_else(String::new, |r| {
            format!(
                " <span class=\"muted\">{}</span>",
                esc(&nomd_core::draft::cut(&r.text, 90))
            )
        }),
        _ => String::new(),
    });
    let badge = |o: &'static str| format!("<span class=\"badge oc-{o}\">{}</span>", t(o));
    let outcome = match (j.target_type.as_str(), j.origin.as_str()) {
        // A missed item, the first time the agent went for it.
        ("item", "pulled") if misses.contains(&j.id) => badge("miss"),
        ("item", "pulled") => String::new(),
        // A title line is not given: no outcome of its own.
        ("item", _) if j.title_only => String::new(),
        ("item", _) => st
            .outcomes
            .get(&j.target_id)
            .map_or_else(String::new, |o| badge(o.as_str())),
        _ => String::new(),
    };
    let signals: Vec<&str> = j.signals.iter().map(|s| s.as_str()).collect();
    format!(
        "<tr><td class=\"when\">{}</td><td>{}</td><td>{what}</td><td>{}</td>\
         <td class=\"num\">{}</td><td class=\"num\">{}</td><td>{outcome}</td></tr>",
        esc(&render::time(&j.at)),
        how(j),
        esc(&signals.join(", ")),
        j.score.map_or_else(String::new, |s| format!("{s:.1}")),
        j.tokens.map_or_else(String::new, |t| t.to_string()),
    )
}

/// What made an entry, and the subagent whose it is (#150).
fn whose(how: String, agent: Option<&str>) -> String {
    match agent {
        Some(a) => format!(
            "{how} <span class=\"muted\">({} {})</span>",
            t("subagent"),
            esc(a)
        ),
        None => how,
    }
}

/// The What cell of the context history: what the entry is about and
/// exactly the text that went into the conversation (#92). `label` gives
/// the current title, for entries recorded before the text was kept.
fn what_cell(j: &Injection, label: impl FnOnce() -> String) -> String {
    let id = j.target_id;
    let target = match j.target_type.as_str() {
        "item" => format!("<a href=\"/item/{id}\">#{id}</a>"),
        "rule" => tf("rule R{}", &[&id]),
        "session" => tf(
            "handoff of {}",
            &[&format!(
                "<a href=\"/session/{id}\">{}</a>",
                tf("session {}", &[&id])
            )],
        ),
        "text" => format!(
            "<span class=\"piece\">{}</span>",
            piece_label(j.piece.as_deref().unwrap_or_default())
        ),
        other => format!("{} {id}", esc(other)),
    };
    let Some(text) = j.text.as_deref().map(str::trim_end) else {
        return format!(
            "{target}{} <span class=\"muted\">{}</span>",
            label(),
            t("(text not recorded)")
        );
    };
    let lines = text.lines().count();
    if j.title_only {
        format!(
            "{target} <span class=\"muted\">{}</span>\
             <pre class=\"sent\">{}</pre>",
            t("title line only"),
            esc(text)
        )
    } else if lines <= 1 {
        format!("{target}<pre class=\"sent\">{}</pre>", esc(text))
    } else {
        format!(
            "{target} <span class=\"muted\">{}</span>\
             <details><summary><code>{}</code></summary><pre class=\"sent\">{}</pre></details>",
            tf("{} lines, {} characters", &[&lines, &text.chars().count()]),
            esc(text.lines().next().unwrap_or_default()),
            esc(text)
        )
    }
}

/// An item's due date, with its period if it recurs (#122).
fn due_text(i: &Item) -> Option<String> {
    let due = esc(i.due.as_deref()?);
    Some(match i.every {
        Some(n) => tf("{}, every {} days", &[&due, &n]),
        None => due,
    })
}

/// What a piece of text about no entry is (`Injection::piece`): each
/// piece nomd records has its own name (#406); one this nomd does not
/// know (recorded by another version) is just text.
fn piece_label(piece: &str) -> &'static str {
    use nomd_core::context::Piece;
    let Ok(piece) = piece.parse::<Piece>() else {
        return t("text");
    };
    match piece {
        Piece::Guide => t("usage guide"),
        Piece::Preamble => t("opening line"),
        Piece::Heading => t("heading"),
        Piece::Index => t("index line"),
        Piece::Now => t("current time"),
        Piece::Due => t("due dates"),
        Piece::Md => t("markdown files to convert"),
        Piece::Project => t("project brief"),
        Piece::OpenSession => t("open session"),
        Piece::Waiting => t("waiting line"),
        Piece::Note => t("note"),
        Piece::Verify => t("nomd verify"),
        Piece::MissedStart => t("notice of a start that did not come"),
        Piece::JudgeFailed => t("notice that the relevance judge failed"),
        Piece::Stop => t("Stop hook request"),
        Piece::Compact => t("compaction instructions"),
        Piece::Instructions => t("MCP server instructions"),
        Piece::Claim => t("claim with nothing related"),
        Piece::HintStart => t("hint to start the work"),
        Piece::HintDone => t("hint to close the work"),
        Piece::HintReview => t("hint to review the work"),
    }
}

/// The How cell of the context history: what brought the entry. Entries
/// recorded before nomd kept it get the hook, or the tools that could
/// have pulled them, muted.
fn how(j: &Injection) -> String {
    if let Some(via) = &j.via {
        // A subagent's entry says whose it is (#150).
        return whose(esc(via), j.agent.as_deref());
    }
    let guess = match (j.origin.as_str(), j.target_type.as_str()) {
        ("start", _) => "SessionStart",
        ("stop", _) => "Stop",
        ("compact", _) => "PreCompact",
        ("prompt", _) => "UserPromptSubmit",
        ("pulled", "session") => t("MCP todo or nomd handoff"),
        ("pulled", _) => t("MCP show or nomd show"),
        (other, _) => other,
    };
    format!(
        "<span class=\"muted\" title=\"{}\">{}</span>",
        t("recorded before nomd kept the exact source"),
        esc(guess)
    )
}

// ---------------------------------------------------------------- fragments

fn layout(store: &Store, title: &str, nav: &str, intro: &str, content: &str) -> String {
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

fn item_table(items: &[&Item], tags: &BTreeMap<i64, Vec<String>>, with_branch: bool) -> String {
    item_table_noted(items, tags, with_branch, &BTreeMap::new())
}

/// [`item_table`] with a note (HTML) under some titles, by item id.
fn item_table_noted(
    items: &[&Item],
    tags: &BTreeMap<i64, Vec<String>>,
    with_branch: bool,
    notes: &BTreeMap<i64, String>,
) -> String {
    if items.is_empty() {
        return format!("<p class=\"empty\">{}</p>", t("Nothing here."));
    }
    let mut out = format!(
        "<table class=\"items\"><thead><tr><th>#</th><th>P</th><th>{}</th><th>{}</th>\
         <th>{}</th><th>{}</th>",
        t("Kind"),
        t("Status"),
        t("Title"),
        t("Topics")
    );
    if with_branch {
        let _ = write!(out, "<th>{}</th>", t("Branch"));
    }
    let _ = write!(out, "<th>{}</th></tr></thead><tbody>", t("Updated"));
    for i in items {
        let closed = if i.status.is_closed() {
            " class=\"closed\""
        } else {
            ""
        };
        let _ = write!(
            out,
            "<tr{closed}><td class=\"num\"><a href=\"/item/{0}\">#{0}</a></td><td>P{1}</td>\
             <td>{2}</td><td>{3}</td><td><a href=\"/item/{0}\">{4}</a>",
            i.id,
            i.priority,
            kind_badge(i.kind),
            status_badge(i.status),
            esc(&i.title)
        );
        if let Some(r) = &i.blocked_reason {
            let line = if i.status == Status::AwaitingOwner {
                tf("asks the owner: {}", &[&esc(r)])
            } else {
                tf("waiting on: {}", &[&esc(r)])
            };
            let _ = write!(out, "<div class=\"note\">{line}</div>");
        }
        if let Some(n) = &i.review_note {
            let _ = write!(
                out,
                "<div class=\"note\">{}</div>",
                if i.status == Status::Discarded {
                    tf("why discarded: {}", &[&esc(n)])
                } else {
                    tf("returned from review: {}", &[&esc(n)])
                }
            );
        }
        if let Some(n) = notes.get(&i.id) {
            let _ = write!(out, "<div class=\"note\">{n}</div>");
        }
        if let Some(due) = due_text(i)
            && !i.status.is_closed()
        {
            let _ = write!(out, "<div class=\"note\">{}</div>", tf("due: {}", &[&due]));
        }
        if let Some(c) = &i.claimed_by {
            let _ = write!(
                out,
                "<div class=\"note\">{}</div>",
                tf("claimed by {}", &[&esc(c)])
            );
        }
        if i.archived {
            let _ = write!(out, " <span class=\"badge\">{}</span>", t("archived"));
        }
        out.push_str("</td><td>");
        for tag in tags.get(&i.id).into_iter().flatten() {
            out.push_str(&tag_link(tag));
            out.push(' ');
        }
        out.push_str("</td>");
        if with_branch {
            let _ = write!(
                out,
                "<td>{}</td>",
                esc(i.origin_branch.as_deref().unwrap_or(""))
            );
        }
        let _ = write!(
            out,
            "<td class=\"when\">{}</td></tr>",
            esc(&render::time(&i.updated_at))
        );
    }
    out.push_str("</tbody></table>");
    out
}

/// Rule `r`, with `form` (its edit form on `/rules`, #717) at the end.
fn rule_card(r: &Rule, form: &str) -> String {
    let mut flags = vec![format!("<span class=\"badge\">{}</span>", esc(&r.scope))];
    if r.always {
        flags.push(format!("<span class=\"badge\">{}</span>", t("always")));
    }
    if !r.active {
        flags.push(format!(
            "<span class=\"badge st-discarded\">{}</span>",
            t("inactive")
        ));
    }
    if let Some(b) = &r.origin_branch {
        flags.push(format!(
            "<span class=\"muted\">{}</span>",
            tf("on {}", &[&esc(b)])
        ));
    }
    let inactive = if r.active { "" } else { " inactive" };
    format!(
        "<article class=\"card rule{inactive}\" id=\"r{0}\"><header><strong>R{0}</strong> {1} \
         <span class=\"muted\">{2}</span></header><div class=\"body\">{3}</div>{4}{form}</article>",
        r.id,
        flags.join(" "),
        tf("updated {}", &[&esc(&render::time(&r.updated_at))]),
        text(&r.text),
        rule_triggers(&r.triggers)
    )
}

/// What brings a rule besides its scope (#202, #408), as `nomd rule ls`
/// lists it under "comes with": the words of the owner's message, quoted,
/// and the patterns of the commands, as code. One line each; nothing for
/// a rule without triggers.
fn rule_triggers(triggers: &[RuleTrigger]) -> String {
    let mut words = Vec::new();
    let mut commands = Vec::new();
    for tr in triggers {
        match tr {
            RuleTrigger::Words(w) => words.push(format!("\"{}\"", esc(w))),
            RuleTrigger::Command(p) => commands.push(format!("<code>{}</code>", esc(p))),
        }
    }
    let mut out = String::new();
    if !words.is_empty() {
        let _ = write!(
            out,
            "<div class=\"note\">{}</div>",
            tf(
                "Comes with these words in a message: {}",
                &[&words.join(", ")]
            )
        );
    }
    if !commands.is_empty() {
        let _ = write!(
            out,
            "<div class=\"note\">{}</div>",
            tf(
                "Comes before these shell commands run: {}",
                &[&commands.join(", ")]
            )
        );
    }
    out
}

/// Session `s` and its handoff. `no_room`: nomd recorded it closed, with
/// no room at the start (#489), and it says so instead of "closed".
fn session_card(s: &Session, no_room: bool) -> String {
    let pending = s.taken_over_at.is_none();
    let mut head = format!(
        "<strong><a href=\"/session/{}\">{}</a></strong>",
        s.id,
        tf("Session {}", &[&s.id])
    );
    match (&s.taken_over_at, s.taken_over_by) {
        (None, _) if s.ended_at.is_none() && s.summary.is_none() => {
            let _ = write!(head, " <span class=\"badge st-open\">{}</span>", t("open"));
        }
        (None, _) => {
            let _ = write!(
                head,
                " <span class=\"badge st-in_progress\">{}</span>",
                t("pending")
            );
        }
        (Some(at), Some(by)) => {
            // To that session's own page, as the card's title does: an
            // anchor (#s-N) only works where its card is drawn on the same
            // page, never on /session/N (#404).
            let _ = write!(
                head,
                " <span class=\"badge st-done\">{}</span>",
                tf(
                    "taken over by {} {}",
                    &[
                        &format!("<a href=\"/session/{by}\">{}</a>", tf("session {}", &[&by])),
                        &esc(&render::time(at))
                    ]
                )
            );
        }
        (Some(at), None) => {
            let at = esc(&render::time(at));
            let _ = write!(
                head,
                " <span class=\"badge st-done\">{}</span>",
                if no_room {
                    tf("left out {}: no room at the start", &[&at])
                } else {
                    tf("closed {}", &[&at])
                }
            );
        }
    }
    let _ = write!(
        head,
        " <span class=\"muted\">{}",
        esc(&render::time(&s.started_at))
    );
    if let Some(e) = &s.ended_at {
        let _ = write!(head, " → {}", esc(&render::time(e)));
    }
    head.push_str("</span>");
    if let Some(src) = render::handoff_source(s) {
        let _ = write!(
            head,
            " <span class=\"badge st-auto\" title=\"{}\">{}</span>",
            esc(src),
            t("automatic")
        );
    }
    if let Some(b) = &s.branch {
        let _ = write!(head, " <span class=\"badge\">{}</span>", esc(b));
    }
    if let Some(c) = &s.commit_hash {
        let _ = write!(head, " <code>{}</code>", esc(&c[..c.len().min(10)]));
    }
    let class = if pending {
        "card session pending"
    } else {
        "card session"
    };
    let mut out = format!(
        "<article class=\"{class}\" id=\"s-{}\"><header>{head}</header>",
        s.id
    );
    if let Some(sum) = &s.summary {
        let _ = write!(
            out,
            "<h3>{}</h3><div class=\"body\">{}</div>",
            t("Done"),
            text(sum)
        );
    }
    if let Some(n) = &s.next_step {
        let _ = write!(
            out,
            "<h3>{}</h3><div class=\"body\">{}</div>",
            t("Next"),
            text(n)
        );
    }
    out.push_str("</article>");
    out
}

/// A session still open: what its draft says so far.
fn open_session_card(store: &Store, s: &Session) -> Res {
    let d = store.draft(s.id)?;
    let mut out = session_card(s, false);
    out.truncate(out.len() - "</article>".len());
    let _ = write!(
        out,
        "<h3>{} <span class=\"muted\">{}</span></h3>\
         <div class=\"body\">{}</div></article>",
        t("So far"),
        tf(
            "(nomd's draft, last seen {})",
            &[&esc(&render::time(&d.seen))]
        ),
        text(&d.summary())
    );
    Ok(out)
}

/// The "Open sessions" section: sessions running in parallel, or dead
/// before SessionEnd (closed by `verify` after a quiet day). `branch`:
/// only those on it, as `/handoff?branch=` filters the page (#427); the
/// Start page gives none.
fn open_sessions_section(store: &Store, branch: Option<&str>) -> Res {
    let open: Vec<Session> = store
        .open_sessions()?
        .into_iter()
        .filter(|s| branch.is_none_or(|b| s.branch.as_deref() == Some(b)))
        .collect();
    let mut c = format!(
        "<section><h2>{} <span class=\"count\">{}</span></h2><p class=\"note\">{}</p>",
        t("Open sessions"),
        open.len(),
        t(
            "No handoff yet. One that ends without recording it gets an automatic \
           handoff from this draft."
        )
    );
    if open.is_empty() {
        let _ = write!(c, "<p class=\"empty\">{}</p>", t("No open session."));
    }
    for s in &open {
        c.push_str(&open_session_card(store, s)?);
    }
    c.push_str("</section>");
    Ok(c)
}

/// Item `item`'s history (`events`, oldest first), newest first. A link,
/// file or topic event shows what it is about in the Change column, as the
/// item's links and references read it (#498): those events carry it in
/// `events.target_id`, and a link's has no value before and after (it read
/// ∅ → ∅), a file's only the bare value (without its kind).
fn event_table(events: &[Event], item: i64, returns: &[(i64, ReturnedPriority)]) -> String {
    if events.is_empty() {
        return format!("<p class=\"empty\">{}</p>", t("No events."));
    }
    let mut out = format!(
        "<table class=\"events\"><thead><tr><th>{}</th><th>{}</th><th>{}</th>\
         <th>{}</th><th>{}</th></tr></thead><tbody>",
        t("When"),
        t("What"),
        t("Change"),
        t("Session"),
        t("Branch")
    );
    // Newest first, as a log is read.
    for e in events.iter().rev() {
        let reverted = if e.reverted_at.is_some() {
            " class=\"reverted\""
        } else {
            ""
        };
        let what = match &e.field {
            Some(f) => format!(
                "{} {} <code>{}</code>",
                esc(&e.target_type),
                esc(&e.action),
                esc(f)
            ),
            None => format!("{} {}", esc(&e.target_type), esc(&e.action)),
        };
        let mut changed = event_object(e, Some(item))
            .unwrap_or_else(|| change(e.old_value.as_deref(), e.new_value.as_deref()));
        // A return from review says what it did to the priority, and who
        // decided it (#691), with its status.
        if let Some((_, r)) = returns.iter().find(|(event, _)| *event == e.id) {
            let _ = write!(
                changed,
                " <span class=\"muted\">({})</span>",
                return_said(r)
            );
        }
        // An approval or answer of the owner's from a terminal with no
        // session (#593).
        if let Some(a) = e.at_terminal(events) {
            let _ = write!(changed, " <span class=\"muted\">({})</span>", t(a.said()));
        }
        let _ = write!(
            out,
            "<tr{reverted}><td class=\"when\">{}</td><td>{what}</td><td>{changed}</td><td>{}</td><td>{}</td></tr>",
            esc(&render::time(&e.at)),
            e.session_id.map(|s| s.to_string()).unwrap_or_default(),
            esc(e.branch.as_deref().unwrap_or(""))
        );
    }
    out.push_str("</tbody></table>");
    out
}

/// What a return from review did to the priority (#659), and who decided
/// it (#691), as the history of an item's page says it with the return's
/// status: `ReturnedPriority::said`, in the page's language; why no one
/// decided stays as the return recorded it.
fn return_said(r: &ReturnedPriority) -> String {
    let change = if r.before == r.given {
        tf("priority of what is left: P{} kept", &[&r.given])
    } else {
        tf(
            "priority of what is left: P{} -> P{}",
            &[&r.before, &r.given],
        )
    };
    let by = match &r.by {
        None | Some(PriorityBy::Kept(None)) => String::new(),
        Some(PriorityBy::Given) => t(", given with the return").to_owned(),
        Some(PriorityBy::Jev(p)) => tf(", Jev's pick ({})", &[&format!("{p:.2}")]),
        Some(PriorityBy::Kept(Some(why))) => format!(": {}", esc(why)),
    };
    format!("{}{by}", esc(&change))
}

/// What a link, file or topic event is about (#498), from its
/// `events.target_id` as the store writes it (`src:dst:kind`,
/// `N:kind:value`, `N:topic`): the link as the links of item `item`'s page
/// read it (`blocked by #3`), or `#src kind #dst` with no item or one at
/// neither end; the file, commit, address or image with its kind; the
/// topic. A reference or topic with a secret comes masked, as text
/// ([`masked_value`]). `None` for an event of another kind, or a target
/// written otherwise.
fn event_object(e: &Event, item: Option<i64>) -> Option<String> {
    let number = |n: i64| format!("<a href=\"/item/{n}\">#{n}</a>");
    match e.target_type.as_str() {
        "link" => {
            let mut parts = e.target_id.splitn(3, ':');
            let src: i64 = parts.next()?.parse().ok()?;
            let dst: i64 = parts.next()?.parse().ok()?;
            let kind: LinkKind = parts.next()?.parse().ok()?;
            Some(match item {
                Some(i) if i == src => format!("{} {}", link_verb(kind, true), number(dst)),
                Some(i) if i == dst => format!("{} {}", link_verb(kind, false), number(src)),
                _ => format!("{} {} {}", number(src), esc(kind.as_str()), number(dst)),
            })
        }
        "ref" => {
            let mut parts = e.target_id.splitn(3, ':');
            parts.next()?.parse::<i64>().ok()?;
            let kind: RefKind = parts.next()?.parse().ok()?;
            Some(reference(kind, parts.next()?))
        }
        "tag" => {
            let (n, topic) = e.target_id.split_once(':')?;
            n.parse::<i64>().ok()?;
            Some(match secrets::mask(topic) {
                Cow::Borrowed(_) => tag_link(topic),
                Cow::Owned(masked) => masked_value(&masked),
            })
        }
        _ => None,
    }
}

/// A value of the history that held a secret, masked (`[secret: <kind>]`),
/// as text and never as a link: the history keeps no secret (#169). An
/// event's target written before #325 may hold a reference with one, so a
/// reference or a topic read from the target is masked where it is shown
/// (#498).
fn masked_value(masked: &str) -> String {
    format!("<code>{}</code>", esc(masked))
}

/// How item `i`'s page reads a link of kind `kind` (#667): from its source
/// (`outgoing`), `blocks`; from its target, `blocked by`.
fn link_verb(kind: LinkKind, outgoing: bool) -> &'static str {
    t(match (kind, outgoing) {
        (LinkKind::Blocks, true) => "blocks",
        (LinkKind::Blocks, false) => "blocked by",
        (LinkKind::Related, _) => "related to",
        (LinkKind::Supersedes, true) => "supersedes",
        (LinkKind::Supersedes, false) => "superseded by",
        (LinkKind::Duplicates, true) => "duplicates",
        (LinkKind::Duplicates, false) => "duplicated by",
    })
}

/// A reference of an item, its kind first: a web address as a link out, a
/// stored image as a link to the file, anything else as code. One with a
/// secret, stored before they were refused (#325), comes masked, as text
/// ([`masked_value`]), and so does one the history already has masked: the
/// page shows none (#498).
fn reference(kind: RefKind, value: &str) -> String {
    let shown = if let Cow::Owned(masked) = secrets::mask(value) {
        masked_value(&masked)
    } else if value.contains(secrets::MASK_PREFIX) {
        masked_value(value)
    } else if kind == RefKind::Url
        && (value.starts_with("https://") || value.starts_with("http://"))
    {
        format!(
            "<a href=\"{0}\" rel=\"noreferrer noopener\">{0}</a>",
            esc(value)
        )
    } else if kind == RefKind::Image && images::is_stored_name(value) {
        format!("<a href=\"/files/{0}\"><code>{0}</code></a>", esc(value))
    } else {
        format!("<code>{}</code>", esc(value))
    };
    format!("<span class=\"muted\">{kind}</span> {shown}")
}

fn change(old: Option<&str>, new: Option<&str>) -> String {
    let long = old.is_some_and(|o| o.chars().count() > EVENT_VALUE_MAX)
        || new.is_some_and(|n| n.chars().count() > EVENT_VALUE_MAX);
    let side =
        |v: Option<&str>| v.map_or_else(|| "<span class=\"muted\">∅</span>".to_owned(), text);
    if long {
        let mut s = format!("<details><summary>{}</summary>", t("long text changed"));
        if let Some(o) = old {
            let _ = write!(s, "<div class=\"old body\">{}</div>", text(o));
        }
        if let Some(n) = new {
            let _ = write!(s, "<div class=\"body\">{}</div>", text(n));
        }
        s.push_str("</details>");
        return s;
    }
    match (old, new) {
        (None, Some(n)) => format!("<span class=\"body\">{}</span>", text(n)),
        _ => format!(
            "<span class=\"old\">{}</span> → <span>{}</span>",
            side(old),
            side(new)
        ),
    }
}

fn select<'a>(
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

fn tag_link(tag: &str) -> String {
    format!(
        "<a class=\"tag\" href=\"/items?tag={}\">{}</a>",
        encode(tag),
        esc(tag)
    )
}

fn kind_badge(k: Kind) -> String {
    format!("<span class=\"badge k-{k}\">{}</span>", kind_label(k))
}

/// The kind as shown; the value in URLs and forms stays `k.as_str()`.
fn kind_label(k: Kind) -> &'static str {
    t(k.as_str())
}

/// A linked item as its link reads (#543): `#508 Note: title`, the kind
/// capitalized after the number. The text only: the caller escapes it.
fn linked_item(id: i64, kind: Kind, title: &str) -> String {
    let kind = match kind {
        Kind::Task => t("Task"),
        Kind::Bug => t("Bug"),
        Kind::Debt => t("Debt"),
        Kind::Decision => t("Decision"),
        Kind::Note => t("Note"),
    };
    format!("#{id} {kind}: {title}")
}

fn status_badge(s: Status) -> String {
    format!(
        "<span class=\"badge st-{}\">{}</span>",
        s.as_str(),
        status_label(s)
    )
}

fn status_label(s: Status) -> &'static str {
    t(match s {
        Status::InProgress => "in progress",
        Status::Review => "in review",
        Status::AwaitingOwner => "waiting on the owner",
        s => s.as_str(),
    })
}

fn checked(on: bool) -> &'static str {
    if on { " checked" } else { "" }
}

/// HTML-escaped.
fn esc(s: &str) -> String {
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

/// Free text (bodies, summaries, rules): escaped, with `#N` linking to
/// the item. Line breaks are kept by the stylesheet.
fn text(s: &str) -> String {
    let escaped = esc(s);
    let mut out = String::with_capacity(escaped.len());
    let mut rest = escaped.as_str();
    let mut prev: Option<char> = None;
    while let Some(pos) = rest.find('#') {
        let (before, after) = rest.split_at(pos);
        out.push_str(before);
        prev = before.chars().last().or(prev);
        let digits: String = after[1..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        // `&#39;` is an escaped quote, and `a#1` is not a reference.
        let standalone = prev.is_none_or(|c| !(c.is_alphanumeric() || c == '&'));
        if !digits.is_empty() && standalone {
            let _ = write!(out, "<a href=\"/item/{digits}\">#{digits}</a>");
            rest = &after[1 + digits.len()..];
            prev = digits.chars().last();
        } else {
            out.push('#');
            rest = &after[1..];
            prev = Some('#');
        }
    }
    out.push_str(rest);
    out
}

/// Text already escaped by [`text`], with each pair of backticks turned
/// into `<code>`. An unpaired backtick stays as it is.
fn inline_code(html: &str) -> String {
    let parts: Vec<&str> = html.split('`').collect();
    let mut out = String::with_capacity(html.len());
    for (i, part) in parts.iter().enumerate() {
        let closed = i + 1 < parts.len();
        match (i % 2, closed) {
            (1, true) => {
                let _ = write!(out, "<code>{part}</code>");
            }
            (1, false) => {
                out.push('`');
                out.push_str(part);
            }
            _ => out.push_str(part),
        }
    }
    out
}

/// Item bodies as HTML: the Markdown agents and people already write in
/// them, a small subset, everything escaped. Paragraphs keep their line
/// breaks; `- `, `* ` and `1. ` lists (an indented line continues the
/// item); code fences of backticks or tildes, as CommonMark reads them
/// ([`nomd_core::markdown`]); `#`, `##` or `###` and a space start a
/// heading; GitHub-style tables ([`table_start`]); and [`inline`] inside.
/// Anything else is plain text.
fn markdown(src: &str) -> String {
    let lines: Vec<&str> = src.lines().collect();
    let fenced: Vec<Fenced> = {
        let mut fences = Fences::default();
        lines.iter().map(|l| fences.read(l).fenced).collect()
    };
    let mut out = String::new();
    let mut para: Vec<&str> = Vec::new();
    let flush = |para: &mut Vec<&str>, out: &mut String| {
        if !para.is_empty() {
            let _ = write!(out, "<p>{}</p>", inline_lines(&para.join("\n")));
            para.clear();
        }
    };
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();
        if fenced[i] == Fenced::Open {
            flush(&mut para, &mut out);
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() && fenced[i] == Fenced::Inside {
                code.push(lines[i]);
                i += 1;
            }
            // Past the closing fence, if there is one.
            i += 1;
            let _ = write!(out, "<pre><code>{}</code></pre>", esc(&code.join("\n")));
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut para, &mut out);
            i += 1;
            continue;
        }
        if let Some(aligns) = lines.get(i + 1).and_then(|next| table_start(line, next)) {
            flush(&mut para, &mut out);
            let mut rows = vec![table_cells(line)];
            i += 2;
            while i < lines.len() && !lines[i].trim().is_empty() && lines[i].contains('|') {
                rows.push(table_cells(lines[i]));
                i += 1;
            }
            out.push_str(&table_html(&rows, &aligns));
            continue;
        }
        if let Some(h) = heading(line) {
            flush(&mut para, &mut out);
            let _ = write!(out, "<h4>{}</h4>", inline(h));
            i += 1;
            continue;
        }
        if let Some((ordered, first)) = list_item(line) {
            flush(&mut para, &mut out);
            let mut entries = vec![first.to_owned()];
            i += 1;
            while i < lines.len() {
                let next = lines[i];
                match list_item(next) {
                    Some((o, text)) if o == ordered => entries.push(text.to_owned()),
                    Some(_) => break,
                    None if next.starts_with([' ', '\t']) && !next.trim().is_empty() => {
                        let last = entries.last_mut().expect("one entry at least");
                        last.push('\n');
                        last.push_str(next.trim());
                    }
                    None => break,
                }
                i += 1;
            }
            let tag = if ordered { "ol" } else { "ul" };
            let _ = write!(out, "<{tag}>");
            for e in entries {
                let _ = write!(out, "<li>{}</li>", inline_lines(&e));
            }
            let _ = write!(out, "</{tag}>");
            continue;
        }
        para.push(line);
        i += 1;
    }
    flush(&mut para, &mut out);
    out
}

/// Column alignment of a table, from its delimiter row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Center,
    Right,
}

/// A GitHub-style table starts with a header line holding a `|` and, right
/// under it, a delimiter row with as many cells (`---`, `:--`, `--:`,
/// `:-:`): the alignment of each column. Without that row, lines with `|`
/// are plain text.
fn table_start(header: &str, delimiter: &str) -> Option<Vec<Align>> {
    if !header.contains('|') || !delimiter.contains('-') {
        return None;
    }
    let aligns = table_cells(delimiter)
        .iter()
        .map(|c| {
            let dashes = c.trim_start_matches(':').trim_end_matches(':');
            if dashes.is_empty() || !dashes.chars().all(|ch| ch == '-') {
                return None;
            }
            Some(match (c.starts_with(':'), c.ends_with(':')) {
                (true, true) => Align::Center,
                (false, true) => Align::Right,
                _ => Align::Left,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    (aligns.len() == table_cells(header).len()).then_some(aligns)
}

/// The cells of a table line: split on `|` outside backticks (`\|` is a
/// literal bar), outer bars optional, each cell trimmed.
fn table_cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = match line.strip_suffix('|') {
        Some(l) if !l.ends_with('\\') => l,
        _ => line,
    };
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut in_code = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                cell.push('|');
                chars.next();
            }
            '`' => {
                in_code = !in_code;
                cell.push(c);
            }
            '|' if !in_code => cells.push(std::mem::take(&mut cell).trim().to_owned()),
            _ => cell.push(c),
        }
    }
    cells.push(cell.trim().to_owned());
    cells
}

/// The table: the first row as the header, every row cut or padded to the
/// header's width, cells through [`inline`].
fn table_html(rows: &[Vec<String>], aligns: &[Align]) -> String {
    let mut out = String::from("<div class=\"md-table\"><table><thead><tr>");
    let cell = |out: &mut String, tag: &str, text: &str, align: Align| {
        let class = match align {
            Align::Left => "",
            Align::Center => " class=\"al-c\"",
            Align::Right => " class=\"al-r\"",
        };
        let _ = write!(out, "<{tag}{class}>{}</{tag}>", inline(text));
    };
    for (j, &a) in aligns.iter().enumerate() {
        cell(&mut out, "th", &rows[0][j], a);
    }
    out.push_str("</tr></thead><tbody>");
    for row in &rows[1..] {
        out.push_str("<tr>");
        for (j, &a) in aligns.iter().enumerate() {
            cell(&mut out, "td", row.get(j).map_or("", String::as_str), a);
        }
        out.push_str("</tr>");
    }
    out.push_str("</tbody></table></div>");
    out
}

/// A heading line's text: `#` to `###` and a space (`#12` is a reference).
fn heading(line: &str) -> Option<&str> {
    let hashes = line.len() - line.trim_start_matches('#').len();
    let rest = line[hashes..].strip_prefix(' ')?;
    ((1..=3).contains(&hashes) && !rest.trim().is_empty()).then(|| rest.trim())
}

/// A list line at the margin: whether it is numbered, and its text.
fn list_item(line: &str) -> Option<(bool, &str)> {
    if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
        return Some((false, rest));
    }
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let rest = line[digits..].strip_prefix(". ")?;
    (digits > 0).then_some((true, rest))
}

fn inline_lines(text: &str) -> String {
    text.split('\n')
        .map(inline)
        .collect::<Vec<_>>()
        .join("<br>")
}

/// One line of a body: escaped, with `` `code` ``, `**bold**`,
/// `[text](https://…)`, `![alt](name)` for an image attached to an item
/// (`nomd attach`), and `#N` linking to the item. A link goes only to
/// http(s) and an image only to `/files/`; anything else stays as text.
fn inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    let mut prev: Option<char> = None;
    let mut scan = LineScan::default();
    while let Some(c) = rest.chars().next() {
        let at = s.len() - rest.len();
        if c == '`'
            && let Some(end) = rest[1..].find('`')
            && end > 0
        {
            let _ = write!(out, "<code>{}</code>", esc(&rest[1..1 + end]));
            rest = &rest[end + 2..];
            prev = Some('`');
            continue;
        }
        if c == '!'
            && let Some(image) = link_parts(s, at + 1, &mut scan)
        {
            // Not an attached image (an outside address, a path): text.
            if images::is_stored_name(image.target) {
                let _ = write!(
                    out,
                    "<img src=\"/files/{}\" alt=\"{}\">",
                    esc(image.target),
                    esc(image.label)
                );
            } else {
                out.push_str(&esc(&rest[..1 + image.len]));
            }
            rest = &rest[1 + image.len..];
            prev = Some(')');
            continue;
        }
        if c == '['
            && let Some(link) = link_parts(s, at, &mut scan)
            && (link.target.starts_with("https://") || link.target.starts_with("http://"))
            && !link.spaced
        {
            let _ = write!(
                out,
                "<a href=\"{}\" rel=\"noreferrer noopener\">{}</a>",
                esc(link.target),
                inline(link.label)
            );
            rest = &rest[link.len..];
            prev = Some(')');
            continue;
        }
        if let Some(after) = rest.strip_prefix("**")
            && let Some(end) = after.find("**")
            && end > 0
        {
            let _ = write!(out, "<strong>{}</strong>", inline(&after[..end]));
            rest = &after[end + 2..];
            prev = Some('*');
            continue;
        }
        if c == '#' && prev.is_none_or(|p| !p.is_alphanumeric()) {
            let digits: String = rest[1..].chars().take_while(char::is_ascii_digit).collect();
            if !digits.is_empty() {
                let _ = write!(out, "<a href=\"/item/{digits}\">#{digits}</a>");
                rest = &rest[1 + digits.len()..];
                prev = Some('0');
                continue;
            }
        }
        out.push_str(&esc(&rest[..c.len_utf8()]));
        prev = Some(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// A `[label](target)` of a line, as [`link_parts`] reads it.
struct LinkParts<'a> {
    /// Between the brackets: a link's text, an image's alt.
    label: &'a str,
    /// Between the parentheses: an address, an attached image's name.
    target: &'a str,
    /// Whether the target holds whitespace: a link to it stays text.
    spaced: bool,
    /// The bytes taken, from the `[` to the `)`.
    len: usize,
}

/// `[label](target)` at byte `at` of the line `s`. A label holds no
/// bracket, so it ends at the first one after the `[`, which must open
/// `](`: a line of `[` without `](` (minified JSON) is read once, not to its
/// end at each `[` (#412). The target ends at the next `)`, and whether it
/// holds whitespace comes from the next whitespace, both remembered in
/// `scan` between the links of the line.
fn link_parts<'a>(s: &'a str, at: usize, scan: &mut LineScan) -> Option<LinkParts<'a>> {
    let s2 = s[at..].strip_prefix('[')?;
    let close = s2.find(['[', ']'])?;
    if !s2[close..].starts_with("](") {
        return None;
    }
    let label = &s2[..close];
    let from = at + 1 + close + 2;
    let end = scan.paren.find(s, from)?;
    let target = &s[from..end];
    if label.is_empty() || target.is_empty() {
        return None;
    }
    // The target holds whitespace when the first one after `](` comes
    // before its `)`: read from the cache, not the whole target at each
    // `[` (a line of `[a](http://x` ending in ` )`, #412).
    let spaced = scan.space.find(s, from).is_some_and(|w| w < end);
    Some(LinkParts {
        label,
        target,
        spaced,
        len: end + 1 - at,
    })
}

/// The searches [`link_parts`] makes along one line. The targets of a
/// line are looked for in order, so each search answers until the match it
/// found is passed and the line is read a bounded number of times, not to
/// its end at each `](` (#412).
struct LineScan {
    /// The next `)`: where a target ends.
    paren: NextMatch,
    /// The next whitespace: a target holding one is no link.
    space: NextMatch,
}

impl Default for LineScan {
    fn default() -> Self {
        Self {
            paren: NextMatch::new(|t| t.find(')')),
            space: NextMatch::new(|t| t.find(char::is_whitespace)),
        }
    }
}

/// The next match of one search in a line from a byte on. It keeps the
/// last search, which still answers for any later byte up to the match it
/// found (or for any byte, when it found none).
struct NextMatch {
    /// The search: the byte of the first match in the text given.
    search: fn(&str) -> Option<usize>,
    /// Where the last search started and the match it found, if any.
    last: Option<(usize, Option<usize>)>,
}

impl NextMatch {
    fn new(search: fn(&str) -> Option<usize>) -> Self {
        Self { search, last: None }
    }

    /// The byte of the first match in `s` at or after `from`.
    fn find(&mut self, s: &str, from: usize) -> Option<usize> {
        if let Some((start, found)) = self.last
            && start <= from
            && found.is_none_or(|f| f >= from)
        {
            return found;
        }
        let found = (self.search)(&s[from..]).map(|i| from + i);
        self.last = Some((from, found));
        found
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use nomd_core::{Actor, Kept, NewItem, topics::NewTopic, topics::NoJudge};

    fn store() -> Store {
        let mut s = Store::open_in_memory(Actor {
            branch: Some("main".into()),
            ..Actor::default()
        })
        .unwrap();
        s.set_base_branch("main").unwrap();
        let (v, _) = s.list_topics().unwrap();
        s.create_topic(
            NewTopic {
                name: "parser".into(),
                description: "Reading source files into a tree.".into(),
                aliases: vec!["parsing".into()],
                seen_version: Some(v),
                ..NewTopic::default()
            },
            &NoJudge,
        )
        .unwrap();
        let mut a = NewItem::new(Kind::Task, "Write the <parser>");
        a.priority = 1;
        a.body = Some("Needs #2 first.\nSecond line".into());
        a.tags = vec!["parser".into()];
        s.create_item(a).unwrap();
        s.create_item(NewItem::new(Kind::Decision, "Use SQLite for state"))
            .unwrap();
        let mut n = NewItem::new(Kind::Note, "Old note about parsing");
        n.priority = 3;
        let n = s.create_item(n).unwrap();
        s.set_status(n, Status::Discarded, None).unwrap();
        s.create_rule("project", "Answer in Portuguese", true)
            .unwrap();
        s.create_rule("src/**", "Every parser change needs a test", false)
            .unwrap();
        s.start_session(Some("ext-1")).unwrap();
        s.record_session("Did the first part", "Write the rest")
            .unwrap();
        s
    }

    fn get(s: &Store, target: &str) -> Page {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        route(s, path, &Query::parse(query))
    }

    /// Every page in Portuguese (#94): no text of the page left without
    /// a translation, links kept under /pt/, the way back to English.
    #[test]
    fn every_page_in_portuguese() {
        let mut s = store();
        // A bit of everything the pages show.
        let blocked = s
            .create_item(NewItem::new(Kind::Bug, "Waits for the vendor"))
            .unwrap();
        s.set_status(blocked, Status::Blocked, Some("the vendor"))
            .unwrap();
        // In progress, held by another session.
        s.set_status(1, Status::InProgress, None).unwrap();
        s.release(1, None).unwrap();
        s.claim(1, "session-9").unwrap();
        s.link(2, LinkKind::Related, 1).unwrap();
        s.link(blocked, LinkKind::Blocks, 1).unwrap();
        s.create_rule("project", "Inactive one", false).unwrap();
        s.set_rule_active(3, false).unwrap();
        s.create_rule_with(
            "project",
            "Tag only from main",
            false,
            &[
                RuleTrigger::Words("release".into()),
                RuleTrigger::Command("git tag*".into()),
            ],
        )
        .unwrap();
        s.start_session(Some("ext-2")).unwrap();
        s.set_context_via(Some("SessionStart startup".into()));
        s.context_start(2500, &nomd_core::context::DEFAULT_COUNTER)
            .unwrap();
        s.context_prompt(
            "fix #1 and the parser",
            &[],
            2000,
            &nomd_core::context::DEFAULT_COUNTER,
        )
        .unwrap();
        s.record_pull(2, "MCP show", "#2 decision").unwrap();
        s.reset_context().unwrap();
        s.context_start(2500, &nomd_core::context::DEFAULT_COUNTER)
            .unwrap();
        let sid = s.actor().session_id.unwrap();
        // In review, returned from it, and waiting on the owner (#591).
        let holder = s.actor().holder();
        let mut submitted = Vec::new();
        for title in ["Reviewed one", "Returned one"] {
            let id = s.create_item(NewItem::new(Kind::Task, title)).unwrap();
            s.start_item(Some(id), &holder).unwrap();
            s.submit_review(id, Some("Written"), Some(&Kept::Nothing("x".into())))
                .unwrap();
            submitted.push(id);
        }
        s.set_status(submitted[1], Status::Open, Some("no test"))
            .unwrap();
        let asked = s.create_item(NewItem::new(Kind::Task, "Pick one")).unwrap();
        s.start_item(Some(asked), &holder).unwrap();
        s.ask_owner(
            asked,
            "Which?",
            &[
                Choice::new("This", Some("why".into())),
                Choice::new("That", None),
            ],
        )
        .unwrap();
        // A review round (#431): a batch held, verdicts of each sort.
        let round = s.open_round(1, None, "orchestrator").unwrap();
        let found = |title: &str| nomd_core::rounds::NewCandidate {
            title: title.into(),
            lead: title.starts_with("Look"),
            unit: Some("src/parser.rs".into()),
            ..Default::default()
        };
        let ids = s
            .add_candidates(
                round,
                &[
                    found("Off by one"),
                    found("Look at the lexer"),
                    found("Same off by one"),
                ],
                "finder",
            )
            .unwrap();
        s.make_batches(round, 2, true).unwrap();
        s.next_batch(round, "checker", None).unwrap();
        let mut v =
            nomd_core::rounds::VerdictGiven::new(nomd_core::rounds::Verdict::Confirmed, "checker");
        v.note = Some("Reproduced, see #2".into());
        s.give_verdict(ids[0], &v).unwrap();
        let mut v =
            nomd_core::rounds::VerdictGiven::new(nomd_core::rounds::Verdict::Duplicate, "checker");
        v.duplicate_of = Some(ids[0]);
        s.give_verdict(ids[2], &v).unwrap();
        let c = s.candidate(ids[0]).unwrap();
        let item = s.promotion_item(&c).unwrap();
        s.promote_candidate(&c, item).unwrap();
        let owner_pages = [
            format!("/pt/round/{round}"),
            format!("/pt/item/{}", submitted[0]),
            format!("/pt/item/{}", submitted[1]),
            format!("/pt/item/{asked}"),
            format!("/pt/owner?answered={asked}"),
        ];
        for target in [
            "/pt",
            "/pt/owner",
            "/pt/rules?all=1&done=edit&rule=1",
            "/pt/rules?done=same&rule=1",
            "/pt/handoff",
            "/pt/todo",
            "/pt/items?closed=1&archived=1",
            "/pt/items?kind=task",
            "/pt/items?status=review",
            "/pt/items?kind=bug",
            "/pt/items?kind=debt",
            "/pt/items?kind=decision",
            "/pt/items?kind=note",
            "/pt/items?q=parser",
            "/pt/topics",
            "/pt/rounds",
            "/pt/sessions",
            "/pt/session/1",
            &format!("/pt/session/{sid}"),
            "/pt/item/1",
            "/pt/item/3",
            "/pt/docs?open=1",
            "/pt/nowhere",
            "/pt/item/999",
        ]
        .into_iter()
        .chain(owner_pages.iter().map(String::as_str))
        {
            let p = get(&s, target);
            assert!(p.body.contains("<html lang=\"pt-BR\">"), "{target}");
            // Only the language link leaves /pt/.
            assert_eq!(
                p.body.matches("href=\"/").count(),
                p.body.matches("href=\"/pt/").count() + 1,
                "{target}: a link out of /pt/"
            );
        }
        assert_eq!(i18n::missing(), Vec::<String>::new());

        let p = get(&s, "/pt/items?kind=task&closed=1");
        assert!(p.body.contains("<a href=\"/pt/\">Início</a>"));
        assert!(p.body.contains("action=\"/pt/items\""));
        assert!(p.body.contains(
            "<a class=\"lang\" href=\"/items?kind=task&amp;closed=1\" hreflang=\"en\" \
             lang=\"en\">English</a>"
        ));
        // English is untouched, and links to the same page in Portuguese.
        let p = get(&s, "/rules");
        assert!(p.body.contains("<html lang=\"en\">") && p.body.contains(">Rules</a>"));
        assert!(
            p.body
                .contains("<a class=\"lang\" href=\"/pt/rules\" hreflang=\"pt-BR\"")
        );
        assert!(get(&s, "/pt/").body.contains("<html lang=\"pt-BR\">"));
        assert_eq!(get(&s, "/ptx").status, 404);
    }

    /// The language link stays on this server whatever the path (#400):
    /// one the browser would read as another host (`//host`, `\host`, or
    /// with a tab or a line break, which it drops) goes to a path of this
    /// one, the query kept; `%2F` comes to the route already decoded.
    #[test]
    fn the_language_link_stays_on_this_server() {
        let s = store();
        let lang_href = |p: &Page| {
            p.body
                .split("<a class=\"lang\" href=\"")
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .unwrap()
                .to_owned()
        };
        for (path, href) in [
            ("/pt//evil.example/x", "/evil.example/x"),
            ("/pt///evil.example/x", "/evil.example/x"),
            ("/pt/\\evil.example/x", "/%5Cevil.example/x"),
            ("/pt/\t/evil.example/x", "/%09/evil.example/x"),
            ("/pt/\n/evil.example/x", "/%0A/evil.example/x"),
            ("//evil.example/x", "/pt/evil.example/x"),
        ] {
            let p = route(&s, path, &Query::parse("a=1"));
            assert_eq!(p.status, 404, "{path:?}");
            assert_eq!(lang_href(&p), format!("{href}?a=1"), "{path:?}");
        }
        let (p, _) = answer(
            "GET /pt/%2F%2Fevil.example/x HTTP/1.1",
            Some("127.0.0.1:7700"),
            7700,
            || Ok(&s),
        );
        assert_eq!(p.status, 404);
        assert_eq!(lang_href(&p), "/evil.example/x");
        // The page's own paths keep their link.
        assert_eq!(lang_href(&get(&s, "/pt/item/1")), "/item/1");
        assert_eq!(lang_href(&get(&s, "/pt")), "/");
        assert_eq!(lang_href(&get(&s, "/item/1")), "/pt/item/1");
        assert_eq!(lang_href(&get(&s, "/pt/sessões")), "/sess%C3%B5es");
    }

    /// Table rows of an item list, by item id.
    fn ids(page: &Page) -> Vec<i64> {
        page.body
            .split("<td class=\"num\"><a href=\"/item/")
            .skip(1)
            .map(|p| p.split('"').next().unwrap().parse().unwrap())
            .collect()
    }

    #[test]
    fn start_shows_rules_handoff_and_todo() {
        let s = store();
        let p = get(&s, "/");
        assert_eq!(p.status, 200);
        assert!(p.body.contains("Answer in Portuguese"));
        assert!(
            !p.body.contains("Every parser change"),
            "path rules are not always-on"
        );
        assert!(p.body.contains("Did the first part"));
        assert!(p.body.contains("Write the rest"));
        assert_eq!(ids(&p), vec![1]);
        // What a start brings and this page leaves out is said (#410).
        assert!(
            p.body
                .contains("one line for each rule that is not always on")
        );
    }

    #[test]
    fn start_lists_the_to_do_items_the_session_start_injects() {
        let mut s = store();
        // #1 (P1) is already to do; seven more P2, the last one in progress.
        let more: Vec<i64> = (0..7)
            .map(|n| {
                s.create_item(NewItem::new(Kind::Task, format!("Step {n}")))
                    .unwrap()
            })
            .collect();
        s.set_status(more[6], Status::InProgress, None).unwrap();
        let (shown, total) = s.start_todo().unwrap();
        let shown = shown.items;
        assert_eq!(total, 7);
        let p = get(&s, "/");
        assert!(p.body.contains("<span class=\"count\">5/7</span>"));
        assert!(p.body.contains("All 7 to-do items →"));
        let mut want = vec![more[6]];
        want.extend(shown.iter().map(|i| i.id));
        assert_eq!(ids(&p), want, "in progress first, then the same five");
        assert_eq!(&want[1..], &[1, more[0], more[1], more[2], more[3]]);
    }

    #[test]
    fn rules_group_by_scope() {
        let s = store();
        let p = get(&s, "/rules");
        assert!(p.body.contains("Every session (always)"));
        assert!(p.body.contains("By path (glob)"));
        assert!(p.body.contains("src/**"));
        assert!(!p.body.contains("Comes with"), "no rule has triggers");
    }

    /// A rule's card says what brings it, as `nomd rule ls` does (#408):
    /// the words of a message and the commands, escaped.
    #[test]
    fn rules_show_their_triggers() {
        let mut s = store();
        let id = s
            .create_rule_with(
                "project",
                "Tag releases only from main",
                false,
                &[
                    RuleTrigger::Words("release".into()),
                    RuleTrigger::Words("nova <versão>".into()),
                    RuleTrigger::Command("git tag*".into()),
                    // `&&` in quotes: a separator outside them never
                    // matches, and is refused (#332).
                    RuleTrigger::Command("gh release* '&& <x>'".into()),
                ],
            )
            .unwrap();
        let p = get(&s, "/rules");
        let card = p
            .body
            .split(&format!("<strong>R{id}</strong>"))
            .nth(1)
            .unwrap()
            .split("</article>")
            .next()
            .unwrap();
        assert!(
            card.contains(
                "Comes with these words in a message: \"release\", \"nova &lt;versão&gt;\""
            ),
            "{card}"
        );
        assert!(
            card.contains(
                "Comes before these shell commands run: <code>git tag*</code>, \
                 <code>gh release* &#39;&amp;&amp; &lt;x&gt;&#39;</code>"
            ),
            "{card}"
        );
        assert!(
            p.body
                .contains("Project and global (found by text or by their triggers)")
        );
        // The other cards say nothing of triggers, and the Start page's
        // always-on rules use the same card.
        assert_eq!(p.body.matches("Comes with").count(), 1);
        s.set_rule_triggers(1, &[RuleTrigger::Command("cargo publish*".into())])
            .unwrap();
        let p = get(&s, "/");
        assert!(
            p.body
                .contains("Comes before these shell commands run: <code>cargo publish*</code>")
        );
        let p = get(&s, "/pt/rules");
        assert!(p.body.contains(
            "Vem com estas palavras numa mensagem: \"release\", \"nova &lt;versão&gt;\""
        ));
        assert!(
            p.body
                .contains("Projeto e globais (achadas pelo texto ou pelos gatilhos)")
        );
    }

    #[test]
    fn handoff_shows_open_sessions_and_automatic_handoffs() {
        use nomd_core::draft::Activity;
        let mut s = store();
        s.start_session(Some("ext-open")).unwrap();
        s.note_activity(&Activity {
            prompt: Some("halfway through <the parser>"),
            ..Activity::default()
        })
        .unwrap();
        s.create_item(NewItem::new(Kind::Bug, "Found while parsing"))
            .unwrap();
        let auto = s.start_session(Some("ext-auto")).unwrap();
        s.create_item(NewItem::new(Kind::Task, "Left behind"))
            .unwrap();
        s.end_session(None).unwrap();

        let p = get(&s, "/handoff");
        let (pending, rest) = p.body.split_once("Open sessions").unwrap();
        assert!(
            pending.contains(&format!("id=\"s-{auto}\"")),
            "auto is pending"
        );
        assert!(pending.contains("st-auto"), "marked automatic");
        assert!(
            rest.contains("halfway through &lt;the parser&gt;"),
            "escaped draft"
        );
        assert!(rest.contains("badge st-open"));
        assert!(get(&s, "/").body.contains("Open sessions"));
    }

    /// A handoff nomd recorded closed, with no room at the start, says so
    /// (#489): "closed" read as someone having closed it.
    #[test]
    fn a_handoff_left_out_of_the_start_says_why() {
        let mut s = store();
        let by_hand = s.handoffs(1).unwrap()[0].id;
        s.set_session(None);
        s.close_handoff(by_hand).unwrap();
        // Handoffs until none fits, however short.
        for words in [1000, 100, 10, 1] {
            loop {
                s.start_session(None).unwrap();
                let full = s.record_session(&"word ".repeat(words), "go on").is_err();
                s.end_session(None).unwrap();
                if full {
                    break;
                }
            }
        }
        let left = s.start_session(Some("ext-left")).unwrap();
        s.create_item(NewItem::new(Kind::Task, "Left behind"))
            .unwrap();
        s.end_session(None).unwrap();
        assert!(s.handoffs_without_room().unwrap().contains(&left));

        for target in ["/handoff?limit=1000".to_owned(), format!("/session/{left}")] {
            let body = get(&s, &target).body;
            let card = body.split(&format!("id=\"s-{left}\"")).nth(1).unwrap();
            let card = card.split("</header>").next().unwrap();
            assert!(card.contains(": no room at the start</span>"), "{card}");
        }
        let body = get(&s, &format!("/session/{by_hand}")).body;
        assert!(body.contains("badge st-done\">closed "), "{body}");
        assert!(!body.contains("no room at the start"), "{body}");
        let pt = get(&s, &format!("/pt/session/{left}")).body;
        assert!(pt.contains(": sem espaço no início</span>"), "{pt}");
    }

    #[test]
    fn handoff_splits_pending_and_taken_over() {
        let mut s = store();
        let first = s.handoffs(1).unwrap()[0].id;
        s.start_session(Some("ext-2")).unwrap();
        let second = s.record_session("Did the second part", "Ship it").unwrap();
        s.close_handoff(first).unwrap();

        let p = get(&s, "/handoff");
        let (pending, taken) = p.body.split_once("Taken over").unwrap();
        assert!(pending.contains("Did the second part"));
        assert!(!pending.contains("Did the first part"));
        assert!(taken.contains("Did the first part"));
        let link = format!("taken over by <a href=\"/session/{second}\">");
        assert!(taken.contains(&link));
        // On the first session's own page too, where the card of the one
        // that took over is not drawn: a link, not a dead anchor (#404).
        let own = get(&s, &format!("/session/{first}")).body;
        assert!(own.contains(&link), "{own}");
        assert!(!own.contains("href=\"#s-"), "{own}");
        assert!(
            get(&s, &format!("/pt/session/{first}"))
                .body
                .contains(&format!(
                    "<a href=\"/pt/session/{second}\">sessão {second}</a>"
                )),
            "kept under /pt/"
        );
        assert!(
            !get(&s, "/").body.contains("Did the first part"),
            "start: pending only"
        );
        let p = get(&s, "/handoff?branch=other");
        assert!(!p.body.contains("Did the second part"));
        // A limit of 0 is not given (#380): not a page with no session.
        let p = get(&s, "/handoff?limit=0");
        assert!(p.body.contains("Did the first part"), "{}", p.body);
        assert!(p.body.contains(&format!("value=\"{HANDOFF_LIMIT}\"")));
    }

    /// The text of the page's "Open sessions" section, title included.
    fn open_section(body: &str) -> &str {
        let (_, rest) = body.split_once("Open sessions").unwrap();
        rest.split_once("</section>").unwrap().0
    }

    /// `/handoff?branch=` filters the open sessions as it does the
    /// handoffs, and the branches of the open and pending sessions are
    /// in the selector, whatever the limit (#427).
    #[test]
    fn handoff_branch_filter_reaches_open_sessions_and_the_selector() {
        // The store's handoff, on main, is pending; one on feat/y too,
        // older than the newest one, on main.
        let mut s = store();
        s.set_location(Some("feat/y".into()), None);
        s.start_session(Some("ext-y")).unwrap();
        s.record_session("Did the y part", "Finish y").unwrap();
        s.set_location(Some("main".into()), None);
        s.start_session(Some("ext-m")).unwrap();
        s.record_session("Did the main part", "Ship main").unwrap();
        // Two open sessions, on main and on feat/x; the page is read from
        // a third one, which open_sessions leaves out as the current one.
        let on_main = s.start_session(Some("ext-open-main")).unwrap();
        s.set_location(Some("feat/x".into()), None);
        let on_x = s.start_session(Some("ext-open-x")).unwrap();
        s.set_location(Some("main".into()), None);
        s.start_session(Some("ext-viewer")).unwrap();
        let card = |id: i64| format!("id=\"s-{id}\"");

        let all = get(&s, "/handoff").body;
        let open = open_section(&all);
        assert!(open.contains("<span class=\"count\">2</span>"), "{open}");
        assert!(open.contains(&card(on_main)) && open.contains(&card(on_x)));

        let x = get(&s, "/handoff?branch=feat/x").body;
        let open = open_section(&x);
        assert!(open.contains("<span class=\"count\">1</span>"), "{open}");
        assert!(open.contains(&card(on_x)), "{open}");
        assert!(!open.contains(&card(on_main)), "{open}");
        assert!(x.contains("<option value=\"feat/x\" selected>feat/x</option>"));

        let y = get(&s, "/handoff?branch=feat/y").body;
        let open = open_section(&y);
        assert!(open.contains("<span class=\"count\">0</span>"), "{open}");
        assert!(open.contains("No open session."), "{open}");
        assert!(y.contains("Did the y part"));
        assert!(!y.contains("Did the main part"));

        // With a limit of 1 the sessions shown are only the newest
        // handoff, on main: feat/x (open) and feat/y (pending) still
        // come from the other lists.
        let one = get(&s, "/handoff?limit=1").body;
        for b in ["main", "feat/x", "feat/y"] {
            assert!(
                one.contains(&format!("<option value=\"{b}\">{b}</option>")),
                "{b}: {one}"
            );
        }

        // The Start page shows every open session, on any branch.
        let start = get(&s, "/").body;
        let open = open_section(&start);
        assert!(open.contains(&card(on_main)) && open.contains(&card(on_x)));
    }

    #[test]
    fn start_shows_the_brief_first() {
        let mut s = store();
        assert!(get(&s, "/").body.contains("No project brief yet"));
        s.set_brief("A tracker for agents.\nRust, SQLite.").unwrap();
        let body = get(&s, "/").body;
        let brief = body.find("A tracker for agents.").unwrap();
        assert!(brief < body.find("Answer in Portuguese").unwrap());
    }

    /// #668: the objective, below the brief, with what it is for.
    #[test]
    fn start_shows_the_objective_below_the_brief() {
        let mut s = store();
        s.set_brief("A tracker for agents.").unwrap();
        assert!(get(&s, "/").body.contains("No objective yet"));
        s.set_objective("A local memory for any harness.\nEasy to leave.")
            .unwrap();
        let body = get(&s, "/").body;
        let brief = body.find("A tracker for agents.").unwrap();
        let objective = body.find("A local memory for any harness.").unwrap();
        assert!(brief < objective, "{body}");
        assert!(objective < body.find("Answer in Portuguese").unwrap());
        // Review of 39a57ad: not that every decision is checked, which an
        // import with no judge does not do before it records one.
        assert!(body.contains("A new decision that diverges from it goes to you as a question"));
        assert!(!body.contains("Every new decision is checked"));
        assert!(!body.contains("No objective yet"));
        let pt = get(&s, "/pt/").body;
        assert!(pt.contains("<h3>Objetivo</h3>"), "{pt}");
        assert!(
            pt.contains("Uma decisão nova que diverge dele vai para você como pergunta"),
            "{pt}"
        );
    }

    #[test]
    fn start_shows_the_usage_guide_before_the_brief() {
        let mut s = store();
        s.set_brief("A tracker for agents.").unwrap();
        let body = get(&s, "/").body;
        let guide = body.find("Usage guide").unwrap();
        assert!(guide < body.find("A tracker for agents.").unwrap());
        assert!(body.contains("<code>record_session</code>"), "{body}");
        assert!(!body.contains("`record_session`"));
    }

    #[test]
    fn sessions_and_their_context_history() {
        use nomd_core::context::DEFAULT_COUNTER;
        let mut s = store();
        let sid = s.actor().session_id.unwrap();
        // Start gives the always rule; a message citing #1 gives the item,
        // the agent then changes it (hit) and pulls #2 before it was given
        // (miss).
        s.context_start(2500, &DEFAULT_COUNTER).unwrap();
        s.context_prompt("look at #1", &[], 2000, &DEFAULT_COUNTER)
            .unwrap();
        s.set_status(1, Status::InProgress, None).unwrap();
        s.record_pull(2, "MCP show", "").unwrap();
        s.connection()
            .execute(
                "UPDATE injections SET text = NULL WHERE origin = 'pulled'",
                [],
            )
            .unwrap();

        let list = get(&s, "/sessions");
        assert_eq!(list.status, 200);
        assert!(list.body.contains("class=\"active\">Sessions</a>"));
        assert!(
            list.body
                .contains(&format!("<a href=\"/session/{sid}\">{sid}</a>")),
            "{}",
            list.body
        );
        assert!(list.body.contains("by the agent"));
        // A limit of 0 is not given (#380): not "no sessions".
        let none = get(&s, "/sessions?limit=0").body;
        assert!(
            none.contains(&format!("<a href=\"/session/{sid}\">{sid}</a>")),
            "{none}"
        );

        let p = get(&s, &format!("/session/{sid}"));
        assert_eq!(p.status, 200);
        assert!(p.body.contains("Did the first part"), "the handoff");
        assert!(p.body.contains("<section id=\"log\">"));
        assert!(p.body.contains("rule R1"), "{}", p.body);
        // What: exactly the text that went in.
        // #1 is to do at P1: a title line at start, then in full for the
        // message (two lines of body, folded).
        assert!(
            p.body.contains(
                "<a href=\"/item/1\">#1</a> <span class=\"muted\">title line only</span>\
                 <pre class=\"sent\">#1"
            ),
            "{}",
            p.body
        );
        assert!(p.body.contains("Write the &lt;parser&gt;</code></summary>"));
        assert!(p.body.contains("Second line</pre></details>"));
        assert!(p.body.contains("(text not recorded)"), "the empty pull");
        assert!(p.body.contains("cited"));
        assert!(p.body.contains("oc-hit"));
        assert!(p.body.contains("oc-miss"), "#2 pulled before given");
        // How: the message above what it brought, the tool that pulled,
        // and a muted guess where the source was not recorded.
        assert!(p.body.contains("Message: <q>look at #1</q>"), "{}", p.body);
        assert!(p.body.contains("<td>MCP show</td>"), "{}", p.body);
        assert!(
            p.body.contains("exact source\">SessionStart</span>"),
            "{}",
            p.body
        );
        assert!(p.body.contains("Missed</dt><dd><a href=\"/item/2\">#2</a>"));

        assert_eq!(get(&s, "/session/999").status, 404);
        // The handoff page links each session to its page.
        assert!(
            get(&s, "/handoff")
                .body
                .contains(&format!("<a href=\"/session/{sid}\">Session {sid}</a>"))
        );
    }

    /// The rows of the session's log about item `id`, in order.
    fn log_rows(body: &str, id: i64) -> Vec<&str> {
        let log = &body[body.find("<section id=\"log\">").expect(body)..];
        log.split("<tr")
            .skip(1)
            .map(|r| &r[..r.find("</tr>").unwrap_or(r.len())])
            .filter(|r| r.contains(&format!("href=\"/item/{id}\"")))
            .collect()
    }

    const MISS: &str = "<span class=\"badge oc-miss\">miss</span>";

    /// The miss badge goes on the main conversation's pull (#428): a
    /// subagent's pull before it is no miss, as in the metrics, and an item
    /// only a subagent pulled is not missed at all.
    #[test]
    fn miss_badge_skips_a_subagents_pull() {
        let mut s = store();
        let sid = s.actor().session_id.unwrap();
        s.set_agent(Some("a1".into()));
        s.record_pull(2, "MCP show", "#2 Use SQLite for state")
            .unwrap();
        s.record_pull(1, "MCP show", "#1 Write the parser").unwrap();
        s.set_agent(None);
        s.record_pull(2, "MCP show", "#2 Use SQLite for state")
            .unwrap();

        let b = get(&s, &format!("/session/{sid}")).body;
        assert!(
            b.contains("Missed</dt><dd><a href=\"/item/2\">#2</a></dd>"),
            "{b}"
        );
        let rows = log_rows(&b, 2);
        assert_eq!(rows.len(), 2, "{rows:#?}");
        assert!(rows[0].contains("(subagent a1)"), "{}", rows[0]);
        assert!(!rows[0].contains(MISS), "the subagent's: {}", rows[0]);
        assert!(rows[1].contains("<td>MCP show</td>"), "{}", rows[1]);
        assert!(rows[1].contains(MISS), "the main one's: {}", rows[1]);
        // #1: a subagent's pull only.
        let rows = log_rows(&b, 1);
        assert_eq!(rows.len(), 1, "{rows:#?}");
        assert!(!rows[0].contains(MISS), "{}", rows[0]);
        assert_eq!(b.matches(MISS).count(), 1, "{b}");
    }

    /// A miss that is a change (the main conversation worked on the item
    /// before it was given) has the badge on the change's row (#428): not on
    /// the title line a later claim listed the item in, nor on a pull of it
    /// after the change.
    #[test]
    fn miss_badge_goes_on_the_change_not_a_later_title_line() {
        let mut s = store();
        let sid = s.actor().session_id.unwrap();
        let patch = nomd_core::ItemPatch {
            priority: Some(1),
            ..nomd_core::ItemPatch::default()
        };
        assert!(s.update_item(2, patch).unwrap());
        // A claim of another item lists #2 by its title; the agent then
        // pulls it whole.
        s.record_pull(2, "MCP claim", "#2 Use SQLite for state")
            .unwrap();
        s.record_pull(2, "MCP show", "#2 Use SQLite for state")
            .unwrap();
        // Both in the second of the change: they read it (`seen_event`),
        // so they come after it, in the metrics too (#441).
        let c = s.connection();
        c.execute(
            "UPDATE injections SET title_only = (via = 'MCP claim'),
                                   at = (SELECT max(at) FROM events
                                          WHERE target_type = 'item' AND target_id = '2')
              WHERE via IN ('MCP claim', 'MCP show')",
            [],
        )
        .unwrap();

        let b = get(&s, &format!("/session/{sid}")).body;
        assert!(
            b.contains("Missed</dt><dd><a href=\"/item/2\">#2</a></dd>"),
            "{b}"
        );
        let rows = log_rows(&b, 2);
        assert_eq!(rows.len(), 3, "{rows:#?}");
        assert!(rows[0].contains("class=\"change\""), "{}", rows[0]);
        assert!(rows[0].contains(MISS), "the change: {}", rows[0]);
        assert!(rows[1].contains("title line only"), "{}", rows[1]);
        assert!(!rows[1].contains(MISS), "the title line: {}", rows[1]);
        assert!(rows[2].contains("<td>MCP show</td>"), "{}", rows[2]);
        assert!(!rows[2].contains(MISS), "the pull after: {}", rows[2]);
        assert_eq!(b.matches(MISS).count(), 1, "{b}");
    }

    /// The miss badge goes by the order the metrics go by (#441), not the
    /// log's, which sorts by time first: a pull that read the event before
    /// the change came before the change, although it was recorded in the
    /// next second and the log shows it after. A pull recorded before
    /// `seen_event` was kept, in the change's second, counts as before it
    /// too, as in the metrics.
    #[test]
    fn miss_badge_goes_by_the_event_the_pull_read() {
        let mut s = store();
        let sid = s.actor().session_id.unwrap();
        s.record_pull(2, "MCP show", "#2 Use SQLite for state")
            .unwrap();
        let patch = nomd_core::ItemPatch {
            priority: Some(1),
            ..nomd_core::ItemPatch::default()
        };
        assert!(s.update_item(2, patch).unwrap());
        let check = |s: &Store| {
            let b = get(s, &format!("/session/{sid}")).body;
            assert!(
                b.contains("Missed</dt><dd><a href=\"/item/2\">#2</a></dd>"),
                "{b}"
            );
            let rows = log_rows(&b, 2);
            assert_eq!(rows.len(), 2, "{rows:#?}");
            assert!(rows[0].contains("class=\"change\""), "{}", rows[0]);
            assert!(!rows[0].contains(MISS), "the change: {}", rows[0]);
            assert!(rows[1].contains("<td>MCP show</td>"), "{}", rows[1]);
            assert!(rows[1].contains(MISS), "the pull: {}", rows[1]);
            assert_eq!(b.matches(MISS).count(), 1, "{b}");
        };
        let change_at =
            "(SELECT max(at) FROM events WHERE target_type = 'item' AND target_id = '2')";
        // The pull recorded in the second after the change.
        s.connection()
            .execute(
                &format!(
                    "UPDATE injections SET at = strftime('%Y-%m-%dT%H:%M:%SZ', {change_at}, \
                     '+1 second') WHERE via = 'MCP show'"
                ),
                [],
            )
            .unwrap();
        check(&s);
        // Recorded before `seen_event` was kept, in the change's second.
        s.connection()
            .execute(
                &format!(
                    "UPDATE injections SET seen_event = NULL, at = {change_at} \
                     WHERE via = 'MCP show'"
                ),
                [],
            )
            .unwrap();
        check(&s);
    }

    /// The session's log (#499): calls, context and changes in order,
    /// filtered by kind, item and conversation, a page at a time.
    #[test]
    fn session_log_has_calls_changes_and_context_in_order() {
        use nomd_core::session_log::{CallVia, NewCall};
        let mut s = store();
        let sid = s.actor().session_id.unwrap();
        // The message hook, with the commit it saw.
        let mark = s.call_mark().unwrap();
        let mut hook = NewCall::new(CallVia::Hook, "UserPromptSubmit");
        hook.args = Some("look at #1");
        hook.commits = Some("abc1234 Parse the header");
        s.log_call(&mark, &hook).unwrap();
        // A show over MCP and what it gave.
        let mark = s.call_mark().unwrap();
        s.record_pull(1, "MCP show", "#1 Write the parser").unwrap();
        let mut show = NewCall::new(CallVia::Mcp, "show");
        show.args = Some(r#"{"id":1}"#);
        show.answer = Some("#1 Write the parser");
        s.log_call(&mark, &show).unwrap();
        // A search by a subagent, which only read, and a command that
        // failed.
        s.set_agent(Some("agent-a".into()));
        let mark = s.call_mark().unwrap();
        let mut search = NewCall::new(CallVia::Mcp, "search");
        search.args = Some(r#"{"query":"parser","limit":2}"#);
        search.answer = Some("#1 Write the parser");
        s.log_call(&mark, &search).unwrap();
        s.set_agent(None);
        let mark = s.call_mark().unwrap();
        let mut cli = NewCall::new(CallVia::Cli, "status");
        cli.args = Some("status 2 nonsense");
        cli.error = Some("unknown status: nonsense");
        s.log_call(&mark, &cli).unwrap();
        // The agent starts #1; the session ends and nomd lets the claim go.
        let mark = s.call_mark().unwrap();
        let holder = s.actor().holder();
        s.start_item(Some(1), &holder).unwrap();
        let mut start = NewCall::new(CallVia::Mcp, "start");
        start.args = Some(r#"{"id":1}"#);
        s.log_call(&mark, &start).unwrap();
        s.end_session(None).unwrap();

        let b = get(&s, &format!("/session/{sid}")).body;
        assert!(b.contains("<section id=\"log\">"), "{b}");
        // The message, once, with the commit the hook saw.
        assert_eq!(b.matches("look at #1").count(), 1, "{b}");
        assert!(b.contains("abc1234 Parse the header"));
        // Each call with its arguments, before what it gave and wrote.
        let call = b.find("<code>{&quot;id&quot;:1}</code>").expect(&b);
        let pulled = b.find("<pre class=\"sent\">#1 Write the parser").unwrap();
        assert!(call < pulled, "{b}");
        let search = b.find("MCP search").unwrap();
        assert!(pulled < search, "what the show gave, before the next call");
        assert!(b.contains("MCP search <span class=\"muted\">(subagent agent-a)</span>"));
        assert!(b.contains(
            "<code>nomd status 2 nonsense</code> <span class=\"badge oc-miss\">failed</span>"
        ));
        let started = b.find("MCP start").unwrap();
        let claimed = b.find("<code>claimed_by</code>").unwrap();
        assert!(started < claimed, "{b}");
        assert!(b.contains("released by nomd at the end"), "{b}");

        // Filters: kind, item, conversation.
        let calls = get(&s, &format!("/session/{sid}?show=calls")).body;
        assert!(calls.contains("MCP search") && !calls.contains("#1 Write the parser"));
        assert!(!calls.contains("<code>claimed_by</code>"));
        let about = get(&s, &format!("/session/{sid}?item=2")).body;
        assert!(about.contains("nomd status 2") && !about.contains("MCP search"));
        let sub = get(&s, &format!("/session/{sid}?who=agent-a")).body;
        assert!(sub.contains("MCP search") && !sub.contains("nomd status"));
        assert!(
            get(&s, &format!("/session/{sid}?item=99"))
                .body
                .contains("Nothing in this session matches the filter.")
        );

        // A page at a time.
        for _ in 0..LOG_PAGE {
            let mark = s.call_mark().unwrap();
            s.log_call(&mark, &NewCall::new(CallVia::Mcp, "todo"))
                .unwrap();
        }
        let first = get(&s, &format!("/session/{sid}")).body;
        assert!(first.contains("page 1 of 2"), "{first}");
        assert!(first.contains(&format!("<a href=\"/session/{sid}?page=2#log\">2</a>")));
        assert!(!first.contains("MCP todo <span") && first.contains("look at #1"));
        let second = get(&s, &format!("/session/{sid}?page=2")).body;
        assert!(second.contains("page 2 of 2") && !second.contains("look at #1"));
        let pt = get(&s, &format!("/pt/session/{sid}?page=2")).body;
        assert!(pt.contains("página 2 de 2"), "{pt}");
    }

    /// Every piece of text nomd records has a name of its own in the
    /// session's history, in both languages (#406): the MCP tools' hints
    /// included. One recorded by another version is just text.
    #[test]
    fn every_recorded_piece_has_its_own_label() {
        use nomd_core::context::{DEFAULT_COUNTER, HINT_DONE, Piece};
        for lang in [i18n::Lang::En, i18n::Lang::Pt] {
            i18n::set(lang, "/".into());
            let generic = t("text");
            let mut seen = BTreeSet::new();
            for &p in Piece::ALL {
                let label = piece_label(p.as_str());
                assert_ne!(label, generic, "{p}");
                assert!(seen.insert(label), "{p}: {label} names another piece too");
            }
            assert_eq!(piece_label("a piece of another version"), generic);
        }
        // The hints a show and a start bring, as the page shows them.
        let mut s = store();
        let sid = s.actor().session_id.unwrap();
        let start = "To work on it: start 1.";
        s.hint_once(Piece::HintStart, "MCP show", start, &DEFAULT_COUNTER)
            .unwrap();
        s.hint_once(Piece::HintDone, "MCP start", HINT_DONE, &DEFAULT_COUNTER)
            .unwrap();
        let b = get(&s, &format!("/session/{sid}")).body;
        for label in ["hint to start the work", "hint to close the work"] {
            assert!(
                b.contains(&format!("<span class=\"piece\">{label}</span>")),
                "{b}"
            );
        }
        assert!(!b.contains("<span class=\"piece\">text</span>"), "{b}");
        let pt = get(&s, &format!("/pt/session/{sid}")).body;
        for label in ["dica de começar o trabalho", "dica de fechar o trabalho"] {
            assert!(
                pt.contains(&format!("<span class=\"piece\">{label}</span>")),
                "{pt}"
            );
        }
    }

    #[test]
    fn markdown_subset() {
        let html = markdown(
            "Intro line\nsecond line\n\n- one `a<b`\n- two **bold**\n  continued\n\n\
             1. first\n2. see #12\n\n## Why\n\n```\nlet x = \"<y>\";\n```\nend",
        );
        assert_eq!(
            html,
            "<p>Intro line<br>second line</p>\
             <ul><li>one <code>a&lt;b</code></li><li>two <strong>bold</strong><br>continued</li></ul>\
             <ol><li>first</li><li>see <a href=\"/item/12\">#12</a></li></ol>\
             <h4>Why</h4>\
             <pre><code>let x = &quot;&lt;y&gt;&quot;;</code></pre>\
             <p>end</p>"
        );
    }

    /// #353: a fence of tildes, or one longer than a fence inside it,
    /// holds its example whole.
    #[test]
    fn markdown_fences_of_tildes_and_longer_runs() {
        assert_eq!(
            markdown("~~~md\n# not a heading\n- [ ] x\n~~~\nend"),
            "<pre><code># not a heading\n- [ ] x</code></pre><p>end</p>"
        );
        assert_eq!(
            markdown("````\n```\nx\n````\n## After"),
            "<pre><code>```\nx</code></pre><h4>After</h4>"
        );
    }

    #[test]
    fn markdown_tables() {
        // The table of #106: empty first header cell, aligned columns.
        let html = markdown(
            "Resultado\n\n| | Jev | Haiku |\n|---|:--:|--:|\n| needed | 3 of 3 | 3 of 3 |\n\
             | `a|b` and a\\|b | **29** |\nafter",
        );
        assert_eq!(
            html,
            "<p>Resultado</p>\
             <div class=\"md-table\"><table><thead><tr><th></th><th class=\"al-c\">Jev</th>\
             <th class=\"al-r\">Haiku</th></tr></thead><tbody>\
             <tr><td>needed</td><td class=\"al-c\">3 of 3</td><td class=\"al-r\">3 of 3</td></tr>\
             <tr><td><code>a|b</code> and a|b</td><td class=\"al-c\"><strong>29</strong></td>\
             <td class=\"al-r\"></td></tr>\
             </tbody></table></div><p>after</p>",
            "a short row is padded; a bar in code or escaped is text; a line without | ends it"
        );
        // Without outer bars, too.
        assert!(markdown("a | b\n--- | ---\n1 | 2").starts_with("<div class=\"md-table\">"));
        // No delimiter row, or one with another width: plain text.
        assert_eq!(markdown("a | b\nc | d"), "<p>a | b<br>c | d</p>");
        assert_eq!(markdown("a | b\n---"), "<p>a | b<br>---</p>");
        assert!(markdown("<b> | x\n-|-").contains("<th>&lt;b&gt;</th>"));
    }

    #[test]
    fn markdown_links_and_images_stay_safe() {
        assert_eq!(
            inline("[site](https://example.com/a?b=1&c=2)"),
            "<a href=\"https://example.com/a?b=1&amp;c=2\" rel=\"noreferrer noopener\">site</a>"
        );
        // Only http(s) links; anything else stays text.
        assert_eq!(
            inline("[x](javascript:alert(1))"),
            "[x](javascript:alert(1))"
        );
        assert_eq!(
            inline("![tela](00ff00ff00ff00ff-tela.png)"),
            "<img src=\"/files/00ff00ff00ff00ff-tela.png\" alt=\"tela\">"
        );
        // An image only from files/: a path or an outside address is text.
        assert_eq!(inline("![x](../state.db)"), "![x](../state.db)");
        assert_eq!(
            inline("![x](https://evil.example/a.png)"),
            "![x](https://evil.example/a.png)"
        );
        // A label holds no bracket; a target may (#412 kept both).
        assert_eq!(
            inline("[[a](https://x) [b]](https://y) [c](https://z/[d])"),
            "[<a href=\"https://x\" rel=\"noreferrer noopener\">a</a> [b]](https://y) \
             <a href=\"https://z/[d]\" rel=\"noreferrer noopener\">c</a>"
        );
        // A target runs to the next `)`: here the first one has a space.
        assert_eq!(
            inline("[a](x [b](https://y)"),
            "[a](x <a href=\"https://y\" rel=\"noreferrer noopener\">b</a>"
        );
        assert_eq!(
            inline("[a](https://x [b](https://y)"),
            "[a](https://x <a href=\"https://y\" rel=\"noreferrer noopener\">b</a>"
        );
        // Whitespace in a target, of any kind and anywhere before its `)`,
        // leaves the link as text; after the `)` it does not count. The
        // second link reuses the space the first one found after its `)`.
        assert_eq!(inline("[a](https://x y)"), "[a](https://x y)");
        assert_eq!(inline("[a](https://x )"), "[a](https://x )");
        assert_eq!(inline("[a](https://x\ty)"), "[a](https://x\ty)");
        assert_eq!(inline("[a](https://x\u{a0}y)"), "[a](https://x\u{a0}y)");
        assert_eq!(
            inline("[a](https://x)[b](https://y) [c](https://z w) [d](https://v)"),
            "<a href=\"https://x\" rel=\"noreferrer noopener\">a</a>\
             <a href=\"https://y\" rel=\"noreferrer noopener\">b</a> \
             [c](https://z w) <a href=\"https://v\" rel=\"noreferrer noopener\">d</a>"
        );
        // An image's target is not refused for whitespace: it is text whole.
        assert_eq!(
            inline("![x](a b) #1"),
            "![x](a b) <a href=\"/item/1\">#1</a>"
        );
        assert_eq!(inline("<script>"), "&lt;script&gt;");
        assert_eq!(inline("a#1 and #2"), "a#1 and <a href=\"/item/2\">#2</a>");
        assert_eq!(inline("**"), "**");
        assert_eq!(inline("# not a heading"), "# not a heading");
        assert_eq!(heading("#12 is a reference"), None);
        assert_eq!(heading("### Title"), Some("Title"));
    }

    /// #412 (review): a quote in a link's target or an image's alt cannot
    /// close the attribute it goes in (`href`, `alt`) and open another, of
    /// either kind; `<`, `>` and `&` are escaped there too. An image's
    /// target with a quote is no attached image: the whole of it is text.
    #[test]
    fn markdown_link_and_image_attributes_escape_quotes() {
        const LINK: &str = "\" rel=\"noreferrer noopener\">";
        // Double quote in href.
        assert_eq!(
            inline("[a](https://x/\"onmouseover=\"y)"),
            format!("<a href=\"https://x/&quot;onmouseover=&quot;y{LINK}a</a>")
        );
        // Single quote in href.
        assert_eq!(
            inline("[a](https://x/'onmouseover='y)"),
            format!("<a href=\"https://x/&#39;onmouseover=&#39;y{LINK}a</a>")
        );
        // `<`, `>` and `&` in href.
        assert_eq!(
            inline("[a](https://x/<b>&c)"),
            format!("<a href=\"https://x/&lt;b&gt;&amp;c{LINK}a</a>")
        );
        // Quotes in a link's text: escaped as text, not attribute.
        assert_eq!(
            inline("[\"a' b](https://x)"),
            format!("<a href=\"https://x{LINK}&quot;a&#39; b</a>")
        );
        const IMG: &str = "<img src=\"/files/00ff00ff00ff00ff-tela.png\" alt=\"";
        // Double quote in alt.
        assert_eq!(
            inline("![a\"onerror=\"alert(1)](00ff00ff00ff00ff-tela.png)"),
            format!("{IMG}a&quot;onerror=&quot;alert(1)\">")
        );
        // Single quote in alt.
        assert_eq!(
            inline("![a'onerror='alert(1)](00ff00ff00ff00ff-tela.png)"),
            format!("{IMG}a&#39;onerror=&#39;alert(1)\">")
        );
        // `<`, `>` and `&` in alt.
        assert_eq!(
            inline("![<b>&c](00ff00ff00ff00ff-tela.png)"),
            format!("{IMG}&lt;b&gt;&amp;c\">")
        );
        // A quote in an image's target: not an attached image, text whole.
        assert_eq!(
            inline("![x](00ff\"onerror=\"y.png)"),
            "![x](00ff&quot;onerror=&quot;y.png)"
        );
        assert_eq!(
            inline("![x](00ff'onerror='y.png)"),
            "![x](00ff&#39;onerror=&#39;y.png)"
        );
        // The same through the body's Markdown, as the item page draws it.
        assert_eq!(
            markdown("[a](https://x/\"y) ![b'c](00ff00ff00ff00ff-tela.png)"),
            format!("<p><a href=\"https://x/&quot;y{LINK}a</a> {IMG}b&#39;c\"></p>")
        );
    }

    /// #412: a line of 1 MiB with a `[` at every few bytes and no `](`
    /// (minified JSON), a `](` at every few and no `)`, or `[a](http://x`
    /// repeated up to one ` )` (every target sharing that `)` and that
    /// space), was read to its end at each one: minutes for the item page,
    /// and, then, every other tab waiting. Now each line is read a bounded
    /// number of times. Timed against itself, not a clock (#743: 5 s were
    /// passed on a busy machine): a line at once against eight of an eighth
    /// of it, half before and half after, which take as long when the time
    /// is linear and an eighth as long when it is quadratic; a round over
    /// the limit is measured again, the fastest of each side kept.
    #[test]
    fn long_lines_of_brackets_render_in_linear_time() {
        for (unit, end) in [
            ("[1,2],", ""),
            ("[](", ""),
            ("![a](x ", ""),
            ("[a](http://x", " )"),
            ("![a](x", " )"),
        ] {
            let run = |size: usize| {
                let line = unit.repeat(size / unit.len()) + end;
                let start = Instant::now();
                let html = markdown(&line);
                let took = start.elapsed();
                assert_eq!(html, format!("<p>{line}</p>"), "{unit}");
                took
            };
            let size = 1 << 18;
            let (mut shorts, mut long) = (Duration::MAX, Duration::MAX);
            let linear = (0..6).any(|_| {
                let four = || (0..4).map(|_| run(size / 8)).sum::<Duration>();
                let before = four();
                long = long.min(run(size));
                shorts = shorts.min(before + four());
                long.as_secs_f64() < 1.75 * shorts.as_secs_f64()
            });
            assert!(linear, "{unit}: {long:?}, against {shorts:?} in eight");
        }
    }

    #[test]
    fn files_route_serves_only_attached_images() {
        // In memory there is no files/ directory: every name is 404.
        let s = store();
        assert_eq!(get(&s, "/files/../state.db").status, 404);
        assert_eq!(get(&s, "/files/00ff00ff00ff00ff-x.png").status, 404);
    }

    #[test]
    fn inline_code_pairs_backticks() {
        assert_eq!(inline_code("a `b` c"), "a <code>b</code> c");
        assert_eq!(inline_code("`x` and `y"), "<code>x</code> and `y");
        assert_eq!(inline_code("none"), "none");
    }

    #[test]
    fn item_filters() {
        let s = store();
        assert_eq!(ids(&get(&s, "/items")), vec![1, 2]);
        assert_eq!(ids(&get(&s, "/items?closed=1")), vec![1, 2, 3]);
        assert_eq!(ids(&get(&s, "/items?kind=decision")), vec![2]);
        assert_eq!(
            ids(&get(&s, "/items?kind=task&kind=note&closed=1")),
            vec![1, 3]
        );
        assert_eq!(ids(&get(&s, "/items?status=discarded")), vec![3]);
        assert_eq!(ids(&get(&s, "/items?p=1")), vec![1]);
        assert_eq!(ids(&get(&s, "/items?tag=parser")), vec![1]);
        // An alias, or another spelling of the name, finds its topic (#259).
        assert_eq!(ids(&get(&s, "/items?tag=parsing")), vec![1]);
        assert_eq!(ids(&get(&s, "/items?tag=Parsers")), vec![1]);
        // A word that is no topic finds nothing, and the page still shows.
        let p = get(&s, "/items?tag=nope");
        assert_eq!((p.status, ids(&p)), (200, Vec::<i64>::new()));
        assert_eq!(ids(&get(&s, "/items?branch=main")), vec![1, 2]);
        assert_eq!(ids(&get(&s, "/items?branch=feat")), Vec::<i64>::new());
        assert_eq!(ids(&get(&s, "/items?sort=id&closed=1")), vec![1, 2, 3]);
    }

    #[test]
    fn todo_lists_what_waits_on_another_item() {
        let mut s = store();
        let first = s
            .create_item(NewItem::new(Kind::Task, "Test the subagents"))
            .unwrap();
        let after = s
            .create_item(NewItem::new(Kind::Task, "Write it up"))
            .unwrap();
        s.link(first, nomd_core::LinkKind::Blocks, after).unwrap();
        let p = get(&s, "/todo");
        // Not in the list, but in its own section, with what holds it (#120).
        let (list, waiting) = p.body.split_once("<h2 id=\"waiting\">").unwrap();
        assert!(list.contains("Test the subagents"));
        assert!(!list.contains("Write it up"));
        assert!(waiting.starts_with("Waiting on another item</h2>"));
        assert!(waiting.contains("Write it up"));
        assert!(waiting.contains(&format!("waits on <a href=\"/item/{first}\">#{first}</a>")));
        // The Start tab points at it.
        assert!(get(&s, "/").body.contains("1 waiting on another item →"));
        // In Portuguese too.
        let pt = get(&s, "/pt/todo").body;
        assert!(pt.contains("Esperando outro item"), "{pt}");
    }

    #[test]
    fn todo_lists_the_items_in_progress_apart() {
        // #233: started work is not in the list of what can be started.
        let mut s = store();
        let started = s
            .create_item(NewItem::new(Kind::Task, "The month-long pilot"))
            .unwrap();
        s.create_item(NewItem::new(Kind::Task, "Next thing"))
            .unwrap();
        s.set_status(started, Status::InProgress, None).unwrap();
        let p = get(&s, "/todo");
        let (list, rest) = p.body.split_once("<h2 id=\"in-progress\">").unwrap();
        assert!(list.contains("Next thing") && !list.contains("The month-long pilot"));
        assert!(rest.starts_with("In progress</h2>"));
        assert!(rest.contains("The month-long pilot"));
        let pt = get(&s, "/pt/todo").body;
        assert!(pt.contains("já começados"), "{pt}");
    }

    #[test]
    fn todo_lists_what_waits_on_something_outside() {
        // #199.
        let mut s = store();
        let p = get(&s, "/todo");
        assert!(
            !p.body.contains("id=\"blocked\""),
            "none blocked: no section"
        );
        let id = s
            .create_item(NewItem::new(Kind::Task, "Publish the crate"))
            .unwrap();
        s.set_status(id, Status::Blocked, Some("a token from the owner"))
            .unwrap();
        let p = get(&s, "/todo");
        let (list, blocked) = p.body.split_once("<h2 id=\"blocked\">").unwrap();
        assert!(!list.contains("Publish the crate"));
        assert!(blocked.starts_with("Waiting on something outside</h2>"));
        assert!(blocked.contains("1 item(s) waiting on something outside the project"));
        assert!(blocked.contains("Publish the crate"));
        assert!(
            blocked.contains("waiting on: a token from the owner"),
            "{blocked}"
        );
        let pt = get(&s, "/pt/todo").body;
        assert!(pt.contains("Esperando algo de fora"), "{pt}");
        assert!(
            pt.contains("1 item(ns) esperando algo de fora do projeto"),
            "{pt}"
        );
    }

    #[test]
    fn due_dates_show_in_the_list_and_on_the_item() {
        // #122.
        let mut s = store();
        let mut n = NewItem::new(Kind::Task, "Weekly review");
        n.due = Some("2026-12-13".into());
        n.every = Some(7);
        let id = s.create_item(n).unwrap();
        assert!(
            get(&s, "/todo")
                .body
                .contains("due: 2026-12-13, every 7 days")
        );
        let page = get(&s, &format!("/item/{id}")).body;
        assert!(
            page.contains("<dt>Due</dt><dd>2026-12-13, every 7 days</dd>"),
            "{page}"
        );
        let pt = get(&s, "/pt/todo").body;
        assert!(pt.contains("prazo: 2026-12-13, a cada 7 dias"), "{pt}");
    }

    #[test]
    fn text_search_uses_the_core_search() {
        let s = store();
        // Accent-free, stemmed: "sqlite" finds the decision.
        assert_eq!(ids(&get(&s, "/items?q=sqlite")), vec![2]);
        // Closed items only with the box ticked.
        assert_eq!(ids(&get(&s, "/items?q=parsing")), Vec::<i64>::new());
        assert_eq!(ids(&get(&s, "/items?q=parsing&closed=1")), vec![3]);
    }

    /// #431: the rounds and a round's candidates, which are no items: the
    /// item pages never show them.
    #[test]
    fn rounds_show_their_candidates_and_the_items_do_not() {
        let mut s = store();
        assert!(get(&s, "/rounds").body.contains("No review round yet"));
        let round = s
            .open_round(1, Some("Parser review"), "orchestrator")
            .unwrap();
        let ids = s
            .add_candidates(
                round,
                &[
                    nomd_core::rounds::NewCandidate {
                        title: "Lexer drops the <last> token".into(),
                        severity: Some(nomd_core::rounds::Severity::High),
                        files: vec!["src/lexer.rs".into()],
                        ..Default::default()
                    },
                    nomd_core::rounds::NewCandidate {
                        title: "Comment parsing is slow".into(),
                        lead: true,
                        ..Default::default()
                    },
                ],
                "finder",
            )
            .unwrap();
        s.make_batches(round, 1, false).unwrap();
        s.next_batch(round, "checker-1", None).unwrap();
        let mut v = nomd_core::rounds::VerdictGiven::new(
            nomd_core::rounds::Verdict::Confirmed,
            "checker-1",
        );
        v.note = Some("Seen with #1's input".into());
        s.give_verdict(ids[0], &v).unwrap();

        let list = get(&s, "/rounds").body;
        assert!(list.contains("<a href=\"/round/1\">1</a>"), "{list}");
        assert!(list.contains("Parser review"), "{list}");
        assert!(list.contains("<a href=\"/rounds\" class=\"active\">Rounds</a>"));
        let page = get(&s, "/round/1");
        assert_eq!(page.status, 200);
        let body = page.body;
        assert!(
            body.contains("Lexer drops the &lt;last&gt; token"),
            "{body}"
        );
        assert!(body.contains("checker-1"), "{body}");
        assert!(body.contains("(lead)"), "{body}");
        assert!(body.contains("<a href=\"/item/1\">#1</a>"), "{body}");
        assert!(body.contains("to check"), "{body}");
        assert!(!get(&s, "/items?closed=1").body.contains("Lexer drops"));
        assert!(!get(&s, "/todo").body.contains("Lexer drops"));
        assert_eq!(get(&s, "/round/9").status, 404);

        let c = s.candidate(ids[0]).unwrap();
        let item = s.promotion_item(&c).unwrap();
        let made = s.promote_candidate(&c, item).unwrap().item;
        let body = get(&s, "/round/1").body;
        assert!(
            body.contains(&format!("<a href=\"/item/{made}\">#{made}</a>")),
            "{body}"
        );
    }

    #[test]
    fn kind_pages_have_their_own_title() {
        let s = store();
        let p = get(&s, "/items?kind=decision");
        assert!(p.body.contains("<h1>Decisions</h1>"));
        // A view of the items: Items stays active in the menu, the kind is a tab.
        assert!(
            p.body
                .contains("<a href=\"/items\" class=\"active\">Items</a>")
        );
        assert!(p.body.contains("<nav class=\"tabs\""));
        assert!(
            get(&s, "/todo")
                .body
                .contains("<a href=\"/todo\" class=\"active\">TODO</a>")
        );
        assert!(get(&s, "/item/1").body.contains("<nav class=\"tabs\""));
        assert!(!get(&s, "/rules").body.contains("<nav class=\"tabs\""));
        assert!(
            p.body
                .contains("href=\"/items?kind=decision\" class=\"active\"")
        );
    }

    /// The work in review has its tab, right of TODO (#666): the list
    /// filtered by that status, of any kind, with a title of its own.
    #[test]
    fn review_tab_lists_the_work_in_review() {
        let mut s = store();
        let holder = s.actor().holder();
        let kept = Kept::Nothing("nothing to keep".into());
        let mut submitted = Vec::new();
        for (kind, title) in [(Kind::Task, "Submitted task"), (Kind::Bug, "Fixed bug")] {
            let id = s.create_item(NewItem::new(kind, title)).unwrap();
            s.start_item(Some(id), &holder).unwrap();
            s.submit_review(id, Some("Fixed in abc123"), Some(&kept))
                .unwrap();
            submitted.push(id);
        }
        let p = get(&s, "/items?status=review");
        assert_eq!(p.status, 200);
        let mut listed = ids(&p);
        listed.sort_unstable();
        assert_eq!(listed, submitted);
        assert!(p.body.contains("<h1>In review</h1>"));
        assert!(
            p.body
                .contains("<a href=\"/items?status=review\" class=\"active\">In review</a>")
        );
        // Items stays active in the menu: a view of the items.
        assert!(
            p.body
                .contains("<a href=\"/items\" class=\"active\">Items</a>")
        );
        // Right of TODO, on every item view.
        let tabs = get(&s, "/items").body;
        let at = |href: &str| tabs.find(&format!("href=\"{href}\"")).unwrap();
        assert!(at("/todo") < at("/items?status=review"));
        assert!(at("/items?status=review") < at("/items?kind=task"));
        // Narrowed to a kind, it is that kind's tab.
        let bugs = get(&s, "/items?status=review&kind=bug");
        assert_eq!(ids(&bugs), vec![submitted[1]]);
        assert!(bugs.body.contains("<h1>Bugs</h1>"));
        // In Portuguese.
        let pt = get(&s, "/pt/items?status=review").body;
        assert!(pt.contains("<h1>Em revisão</h1>"));
        assert!(pt.contains("<a href=\"/pt/items?status=review\" class=\"active\">Em revisão</a>"));
    }

    #[test]
    fn item_page_shows_body_tags_and_history() {
        let s = store();
        let p = get(&s, "/item/1");
        assert_eq!(p.status, 200);
        assert!(p.body.contains("Write the &lt;parser&gt;"), "title escaped");
        assert!(!p.body.contains("<parser>"));
        assert!(p.body.contains("Needs <a href=\"/item/2\">#2</a> first."));
        assert!(p.body.contains("href=\"/items?tag=parser\""));
        assert!(p.body.contains("item create"));
        assert_eq!(get(&s, "/item/99").status, 404);
        assert_eq!(get(&s, "/nowhere").status, 404);
    }

    /// The history of an item says what each link, file and topic event is
    /// about (#498), as the item's links and references read it, from the
    /// event's target: a link event has no value before and after (it read
    /// ∅ → ∅); a file and a topic written here with none read the same.
    #[test]
    fn the_history_says_what_links_files_and_topics_are_about() {
        let mut s = store();
        let debt = s
            .create_item(NewItem::new(Kind::Debt, "Old reader"))
            .unwrap();
        s.link(2, LinkKind::Related, 1).unwrap();
        s.link(debt, LinkKind::Blocks, 1).unwrap();
        s.link(1, LinkKind::Supersedes, 3).unwrap();
        s.unlink(debt, LinkKind::Blocks, 1).unwrap();
        s.update_item(
            1,
            ItemPatch {
                add_refs: vec![
                    (RefKind::File, "src/a.rs".into()),
                    (RefKind::Url, "https://example.com/a:b".into()),
                ],
                ..ItemPatch::default()
            },
        )
        .unwrap();
        // A file and a topic with no value: read from the target too.
        let sid = s.actor().session_id.unwrap();
        s.connection()
            .execute(
                "INSERT INTO events(target_type, target_id, action, session_id)
                 VALUES ('ref', '1:file:src/old.rs', 'create', ?1),
                        ('tag', '1:old-topic', 'delete', ?1)",
                [sid],
            )
            .unwrap();
        let history = |s: &Store, target: &str| {
            let b = get(s, target).body;
            let start = b.find("<table class=\"events\">").unwrap();
            let end = start + b[start..].find("</table>").unwrap();
            b[start..end].to_owned()
        };
        let rows = |h: &str| -> Vec<String> { h.split("<tr").skip(2).map(str::to_owned).collect() };

        let h = history(&s, "/item/1");
        assert!(!h.contains('∅'), "{h}");
        let r = rows(&h);
        let row = |what: &str| {
            r.iter()
                .find(|row| row.contains(what))
                .unwrap_or_else(|| panic!("{what}: {h}"))
                .clone()
        };
        assert!(row("related to <a href=\"/item/2\">#2</a>").contains("link create"));
        let blocked = format!("blocked by <a href=\"/item/{debt}\">#{debt}</a>");
        assert_eq!(
            r.iter().filter(|row| row.contains(&blocked)).count(),
            2,
            "{h}"
        );
        assert!(row(&blocked).contains("link delete"), "newest first");
        assert!(row("supersedes <a href=\"/item/3\">#3</a>").contains("link create"));
        assert!(
            row("<span class=\"muted\">file</span> <code>src/a.rs</code>").contains("ref create")
        );
        // A web address keeps its colons, and is a link out.
        assert!(
            row(
                "<span class=\"muted\">url</span> <a href=\"https://example.com/a:b\" \
                 rel=\"noreferrer noopener\">https://example.com/a:b</a>"
            )
            .contains("ref create")
        );
        assert!(
            row("<a class=\"tag\" href=\"/items?tag=parser\">parser</a>").contains("tag create")
        );
        assert!(
            row("<span class=\"muted\">file</span> <code>src/old.rs</code>").contains("ref create")
        );
        assert!(
            row("<a class=\"tag\" href=\"/items?tag=old-topic\">old-topic</a>")
                .contains("tag delete")
        );

        // From the other end, the link reads the other way.
        let h = history(&s, "/item/3");
        assert!(
            h.contains("superseded by <a href=\"/item/1\">#1</a>"),
            "{h}"
        );
        let h = history(&s, &format!("/item/{debt}"));
        assert!(h.contains("blocks <a href=\"/item/1\">#1</a>"), "{h}");
        // In Portuguese.
        let h = history(&s, "/pt/item/2");
        assert!(
            h.contains("relacionado a <a href=\"/pt/item/1\">#1</a>"),
            "{h}"
        );

        // The session's log says it too, with no value before and after.
        let b = get(&s, &format!("/session/{sid}")).body;
        for (what, object) in [
            (
                "ref create",
                "<span class=\"muted\">file</span> <code>src/a.rs</code>",
            ),
            (
                "ref create",
                "<span class=\"muted\">file</span> <code>src/old.rs</code>",
            ),
            (
                "tag delete",
                "<a class=\"tag\" href=\"/items?tag=old-topic\">old-topic</a>",
            ),
        ] {
            let (kind, action) = what.split_once(' ').unwrap();
            let row = format!(
                "<a href=\"/item/1\">#1</a> {kind} <span class=\"muted\">{action}</span> {object}</td>"
            );
            assert!(b.contains(&row), "{row}: {b}");
        }
        assert!(
            b.contains(
                "link <a href=\"/item/2\">#2</a> related <a href=\"/item/1\">#1</a> \
                 <span class=\"muted\">create</span> </td>"
            ),
            "{b}"
        );
    }

    /// A topic merge in the session's log shows the topic it went into, not
    /// the event id it keeps as the value before (#756, #779).
    #[test]
    fn a_topic_merge_in_the_session_log_shows_no_event_id() {
        let mut s = store();
        let (v, _) = s.list_topics().unwrap();
        s.create_topic(
            NewTopic {
                name: "network".into(),
                description: "Sockets, retries and timeouts.".into(),
                seen_version: Some(v),
                ..NewTopic::default()
            },
            &NoJudge,
        )
        .unwrap();
        s.merge_topic("network", "parser").unwrap();
        let sid = s.actor().session_id.unwrap();
        let b = get(&s, &format!("/session/{sid}")).body;
        let row = "topic network <span class=\"muted\">delete <code>merged_into</code></span> \
                   <span class=\"body\">parser</span></td>";
        assert!(b.contains(row), "{b}");
    }

    /// What the history reads from an event's target is escaped and
    /// masked (#498): a reference from before they were refused (#325) keeps
    /// a secret in its target, and the history keeps it after the reference
    /// is removed; masked, there or on the page, it is text, not a link. Only
    /// an http(s) address is a link out, never `javascript:`. The session's
    /// log reads it the same, also a target the history cannot read. A
    /// reference still on the item is masked too, in its list and in the
    /// edit form, and so is a value that starts with the name of its
    /// secret (`password=…`), which the number and kind before it in the
    /// target would hide from the detector, and each secret of an address
    /// with two.
    #[test]
    fn the_history_escapes_and_masks_what_it_reads_from_the_target() {
        const GH: &str = "ghp_1234567890abcdefghijABCDEFGHIJ123456";
        const PIN: &str = "password=73519";
        const TWO: &str = "https://example.com/two?password=zq7391x&token=wv4826y";
        let mut s = store();
        let secret_url = format!("https://example.com/hook?access={GH}");
        legacy_ref(&s, RefKind::Url, &secret_url);
        legacy_ref(
            &s,
            RefKind::Url,
            &format!("https://example.com/kept?access={GH}"),
        );
        legacy_ref(&s, RefKind::File, PIN);
        legacy_ref(&s, RefKind::Url, TWO);
        let refs = vec![
            (RefKind::Url, "javascript:alert(1)".to_owned()),
            (RefKind::Url, "https://example.com/\"><b>x".to_owned()),
            (RefKind::File, "src/<i>a</i>.rs".to_owned()),
        ];
        s.update_item(
            1,
            ItemPatch {
                add_refs: refs,
                ..ItemPatch::default()
            },
        )
        .unwrap();
        s.update_item(
            1,
            ItemPatch {
                remove_refs: vec![(RefKind::Url, secret_url)],
                ..ItemPatch::default()
            },
        )
        .unwrap();
        // A topic from before topics with markup, one with a secret, and a
        // reference of a kind nomd no longer reads, written by hand.
        let sid = s.actor().session_id.unwrap();
        s.connection()
            .execute(
                &format!(
                    "INSERT INTO events(target_type, target_id, action, session_id)
                     VALUES ('tag', '1:<b>t</b>&x', 'create', ?1),
                            ('tag', '1:{GH}', 'delete', ?1),
                            ('ref', '1:gone:{GH}', 'create', ?1),
                            ('ref', '1:gone:{PIN}', 'create', ?1)"
                ),
                [sid],
            )
            .unwrap();

        let page = get(&s, "/item/1").body;
        assert!(!page.contains("ghp_"), "{page}");
        assert!(!page.contains(PIN), "{page}");
        let masked = "<code>https://example.com/hook?access=[secret: ";
        assert_eq!(page.matches(masked).count(), 2, "added and removed: {page}");
        assert!(!page.contains("href=\"https://example.com/hook"), "{page}");
        // Still on the item: masked in its references and in the history.
        let kept = "<code>https://example.com/kept?access=[secret: ";
        assert_eq!(page.matches(kept).count(), 2, "listed and added: {page}");
        assert!(!page.contains("href=\"https://example.com/kept"), "{page}");
        assert_eq!(
            page.matches("<code>password=[secret: ").count(),
            2,
            "listed and added: {page}"
        );
        assert!(
            page.contains("<textarea name=\"files\" rows=\"2\">\npassword=[secret: "),
            "the edit form: {page}"
        );
        // Both secrets of the address with two, not only the first.
        assert!(
            !page.contains("zq7391x") && !page.contains("wv4826y"),
            "{page}"
        );
        let two = "<code>https://example.com/two?password=[secret: a password or token \
                   assigned to a name]&amp;token=[secret: ";
        assert_eq!(page.matches(two).count(), 2, "listed and added: {page}");
        assert!(page.contains("<code>[secret: "), "the topic: {page}");
        // javascript: is not a link, here or in the references.
        assert!(!page.contains("href=\"javascript:"), "{page}");
        assert!(
            page.contains("<span class=\"muted\">url</span> <code>javascript:alert(1)</code>"),
            "{page}"
        );
        // Markup is text, in the address, its link and the file.
        assert!(
            !page.contains("<b>x") && !page.contains("<i>a</i>"),
            "{page}"
        );
        assert!(
            page.contains(
                "<a href=\"https://example.com/&quot;&gt;&lt;b&gt;x\" rel=\"noreferrer noopener\">"
            ),
            "{page}"
        );
        assert!(
            page.contains("<code>src/&lt;i&gt;a&lt;/i&gt;.rs</code>"),
            "{page}"
        );
        assert!(
            page.contains(
                "<a class=\"tag\" href=\"/items?tag=%3Cb%3Et%3C%2Fb%3E%26x\">\
                 &lt;b&gt;t&lt;/b&gt;&amp;x</a>"
            ),
            "{page}"
        );
        assert!(!page.contains("<b>t</b>"), "{page}");

        // The session's log: masked and escaped too, the reference it
        // cannot read included.
        let log = get(&s, &format!("/session/{sid}")).body;
        assert!(!log.contains("ghp_"), "{log}");
        assert!(!log.contains(PIN), "{log}");
        assert!(
            !log.contains("zq7391x") && !log.contains("wv4826y"),
            "{log}"
        );
        assert_eq!(log.matches(two).count(), 1, "added: {log}");
        assert_eq!(log.matches(masked).count(), 2, "{log}");
        assert!(log.contains("ref 1:gone:[secret: "), "{log}");
        assert!(log.contains("ref 1:gone:password=[secret: "), "{log}");
        assert!(!log.contains("href=\"javascript:"), "{log}");
        assert!(
            !log.contains("<b>t</b>") && !log.contains("<i>a</i>"),
            "{log}"
        );
    }

    /// The resolution's heading says how the item stands (#405): done,
    /// reopened since, or discarded after it was done or submitted, which
    /// is not reopened.
    #[test]
    fn the_resolution_heading_follows_the_status() {
        let mut s = store();
        let holder = s.actor().holder();
        let kept = Kept::Nothing("nothing to keep".into());
        let finished = |s: &mut Store, title: &str| {
            let id = s.create_item(NewItem::new(Kind::Task, title)).unwrap();
            s.start_item(Some(id), &holder).unwrap();
            s.finish_item(id, Some("Fixed in abc123"), Some(&kept))
                .unwrap();
            id
        };
        let done = finished(&mut s, "Done one");
        let reopened = finished(&mut s, "Reopened one");
        s.set_status(reopened, Status::Open, None).unwrap();
        let discarded = finished(&mut s, "Discarded one");
        s.set_status(discarded, Status::Discarded, None).unwrap();
        let heading = |s: &Store, target: &str| {
            let p = get(s, target);
            assert!(p.body.contains("Fixed in abc123"), "{target}");
            p.body
                .split("<h2>")
                .filter_map(|h| h.split_once("</h2>"))
                .map(|(h, _)| h.to_owned())
                .find(|h| {
                    h.contains("ended")
                        || h.contains("done")
                        || h.contains("feito")
                        || h.contains("approved")
                        || h.contains("aprovado")
                })
                .unwrap()
        };
        assert_eq!(heading(&s, &format!("/item/{done}")), "How it ended");
        assert_eq!(
            heading(&s, &format!("/item/{reopened}")),
            "How it ended (before it was reopened)"
        );
        assert_eq!(
            heading(&s, &format!("/item/{discarded}")),
            "What was done (before it was discarded)"
        );
        assert_eq!(
            heading(&s, &format!("/pt/item/{discarded}")),
            "O que foi feito (antes de ser descartado)"
        );
        // Submitted for review and discarded: not reopened either.
        let submitted = s
            .create_item(NewItem::new(Kind::Task, "Submitted one"))
            .unwrap();
        s.start_item(Some(submitted), &holder).unwrap();
        s.submit_review(submitted, Some("Fixed in abc123"), Some(&kept))
            .unwrap();
        s.set_status(submitted, Status::Discarded, None).unwrap();
        assert_eq!(
            heading(&s, &format!("/item/{submitted}")),
            "What was done (before it was discarded)"
        );
        // Returned from review: never ended, nor reopened (#619).
        let returned = s
            .create_item(NewItem::new(Kind::Task, "Returned one"))
            .unwrap();
        s.start_item(Some(returned), &holder).unwrap();
        s.submit_review(returned, Some("Fixed in abc123"), Some(&kept))
            .unwrap();
        s.set_status(returned, Status::Open, Some("no test"))
            .unwrap();
        assert_eq!(
            heading(&s, &format!("/item/{returned}")),
            "Submitted for review (not approved)"
        );
        assert_eq!(
            heading(&s, &format!("/pt/item/{returned}")),
            "Enviado para revisão (não aprovado)"
        );
    }

    /// A linked item reads `#N Kind: title` (#543), in the links and as
    /// the parent, the kind translated in Portuguese.
    #[test]
    fn linked_items_say_their_kind() {
        let mut s = store();
        s.link(2, LinkKind::Related, 1).unwrap();
        let debt = s
            .create_item(NewItem::new(Kind::Debt, "Old reader"))
            .unwrap();
        s.link(debt, LinkKind::Blocks, 1).unwrap();
        let mut child = NewItem::new(Kind::Bug, "Crash on an empty file");
        child.parent_id = Some(1);
        let child = s.create_item(child).unwrap();

        let p = get(&s, "/item/1");
        assert!(
            p.body.contains(
                "<li>related to <a href=\"/item/2\">#2 Decision: Use SQLite for state</a> \
                 <span class=\"badge st-open\">open</span> <form method=\"post\" \
                 action=\"/item/1\" class=\"inline\">"
            ),
            "{}",
            p.body
        );
        assert!(p.body.contains(&format!(
            "<li>blocked by <a href=\"/item/{debt}\">#{debt} Debt: Old reader</a>"
        )));
        // The other side, and the parent.
        assert!(
            get(&s, "/item/2").body.contains(
                "<li>related to <a href=\"/item/1\">#1 Task: Write the &lt;parser&gt;</a>"
            )
        );
        let p = get(&s, &format!("/item/{child}"));
        assert!(p.body.contains(
            "<dt>Parent</dt><dd><a href=\"/item/1\">#1 Task: Write the &lt;parser&gt;</a></dd>"
        ));

        let p = get(&s, "/pt/item/1");
        assert!(
            p.body.contains("#2 Decisão: Use SQLite for state</a>"),
            "{}",
            p.body
        );
        assert!(p.body.contains(&format!("#{debt} Dívida: Old reader</a>")));
        assert!(
            get(&s, &format!("/pt/item/{child}"))
                .body
                .contains("#1 Tarefa: Write the &lt;parser&gt;</a>")
        );
    }

    #[test]
    fn topics_page_counts_items() {
        let s = store();
        let p = get(&s, "/topics");
        assert!(p.body.contains("Reading source files into a tree."));
        assert!(p.body.contains("/items?tag=parser&amp;status=open\">1</a>"));
    }

    #[test]
    fn query_decoding() {
        let q = Query::parse("q=sess%C3%B5es+abertas&kind=task&kind=&x");
        assert_eq!(q.get("q"), Some("sessões abertas"));
        assert_eq!(q.all("kind").collect::<Vec<_>>(), vec!["task"]);
        assert!(!q.flag("x"));
        assert_eq!(decode("100%"), "100%");
        assert_eq!(decode("%zz"), "%zz");
        assert_eq!(encode("a b/ç"), "a%20b%2F%C3%A7");
    }

    #[test]
    fn text_links_item_references_only() {
        assert_eq!(text("see #12."), "see <a href=\"/item/12\">#12</a>.");
        assert_eq!(text("it's a#1 #x"), "it&#39;s a#1 #x");
        assert_eq!(text("<b>"), "&lt;b&gt;");
    }

    /// The request is read up to `MAX_REQUEST` (#401): headers past it are
    /// refused, not taken as ended, wherever the `Host` is; a form's body
    /// counts too.
    #[test]
    fn requests_past_the_limit_are_refused() {
        let max = MAX_REQUEST as usize;
        let head = |raw: &str| {
            let mut r = BufReader::new(Read::take(raw.as_bytes(), MAX_REQUEST));
            let mut line = Vec::new();
            match read_head(&mut r, &mut line).unwrap() {
                Received::Whole(h) => Received::Whole((line, h)),
                Received::Nothing => Received::Nothing,
                Received::Cut => Received::Cut,
                Received::TooLarge => Received::TooLarge,
            }
        };
        let host = "Host: 127.0.0.1:7700\r\n";
        let ok = format!("GET /todo HTTP/1.1\r\n{host}\r\n");
        let Received::Whole((line, h)) = head(&ok) else {
            panic!("{ok}")
        };
        assert_eq!(line, b"GET /todo HTTP/1.1\r\n");
        assert_eq!(h.host.as_deref(), Some("127.0.0.1:7700"));
        // Exactly the limit, the blank line its last bytes; one byte more.
        let cookie = |n: usize| {
            format!(
                "GET /todo HTTP/1.1\r\n{host}Cookie: {}\r\n\r\n",
                "a".repeat(n)
            )
        };
        let pad = max - ok.len() - "Cookie: \r\n".len();
        assert_eq!(cookie(pad).len(), max);
        assert!(matches!(head(&cookie(pad)), Received::Whole(_)));
        assert!(matches!(head(&cookie(pad + 1)), Received::TooLarge));
        // Before, the `Host` past the limit made it a 403, and a long
        // request line too.
        let before = format!(
            "GET /todo HTTP/1.1\r\nCookie: {}\r\n{host}\r\n",
            "a".repeat(17_000)
        );
        assert!(matches!(head(&before), Received::TooLarge));
        let long_line = format!("GET /{} HTTP/1.1\r\n{host}\r\n", "a".repeat(20_000));
        assert!(matches!(head(&long_line), Received::TooLarge));
        // Closed early: without a byte, or before the blank line.
        assert!(matches!(head(""), Received::Nothing));
        let unended = format!("GET / HTTP/1.1\r\n{host}");
        assert!(matches!(head(&unended), Received::Cut));
        assert!(matches!(head("GET / HTTP/1.1"), Received::Cut));

        // A form's body: up to its own limit after the headers (#667),
        // whole or cut, and never past what it says it is.
        let form = |raw: &str, len: u64| {
            let mut r = BufReader::new(Read::take(raw.as_bytes(), MAX_REQUEST));
            let Received::Whole(_) = read_head(&mut r, &mut Vec::new()).unwrap() else {
                panic!("{raw}")
            };
            read_body(&mut r, len).unwrap()
        };
        let post = format!("POST /owner HTTP/1.1\r\n{host}\r\nid=1&choice=a");
        assert!(matches!(form(&post, 13), Received::Whole(b) if b == b"id=1&choice=a"));
        assert!(matches!(form(&post, 4), Received::Whole(b) if b == b"id=1"));
        assert!(matches!(form(&post, 20), Received::Cut));
        let big = format!("{post}{}", "a".repeat(MAX_FORM as usize));
        assert!(matches!(form(&big, MAX_FORM), Received::Whole(b) if b.len() as u64 == MAX_FORM));
        assert!(matches!(form(&big, MAX_FORM + 1), Received::TooLarge));
    }

    /// A byte that is not UTF-8 does not end the reading (#402): before,
    /// `read_line` failed with `InvalidData` and the connection closed with
    /// no answer. A header the page does not read is left alone, the
    /// request line comes as it was sent, and a `Host` with such a byte is
    /// not this machine's.
    #[test]
    fn bytes_that_are_not_utf8_are_read() {
        let head = |raw: &[u8]| {
            let mut r = BufReader::new(Read::take(raw, MAX_REQUEST));
            let mut line = Vec::new();
            match read_head(&mut r, &mut line).unwrap() {
                Received::Whole(h) => (line, h),
                other => panic!("{other:?}"),
            }
        };
        // `nome=João` in Latin-1, as another server on localhost set it.
        let (line, h) =
            head(b"GET /todo HTTP/1.1\r\nCookie: nome=Jo\xe3o\r\nHost: localhost:7700\r\n\r\n");
        assert_eq!(line, b"GET /todo HTTP/1.1\r\n");
        assert_eq!(h.host.as_deref(), Some("localhost:7700"));
        let (line, h) = head(b"GET /\xff HTTP/1.1\r\nHost: 127.0.0.1:7700\r\n\r\n");
        assert!(String::from_utf8(line).is_err());
        assert_eq!(h.host.as_deref(), Some("127.0.0.1:7700"));
        let (_, h) = head(b"GET / HTTP/1.1\r\nHost: 127.0.0.1:7700\xff\r\n\r\n");
        assert!(!host_ok(h.host.as_deref(), 7700), "{:?}", h.host);
    }

    /// The time is for the whole request (#401): a client that sends a byte
    /// every 100 ms, each read well within what it waits, is cut off when
    /// the request's time is up (before, each read got the whole time
    /// again, and it held on for as long as it kept sending).
    #[test]
    fn a_slow_request_runs_out_of_time() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            let mut c = TcpStream::connect(addr).unwrap();
            c.write_all(b"GET / HTTP/1.1\r\nCookie: ").unwrap();
            // Until the server closes, or for 5 s.
            for _ in 0..50 {
                std::thread::sleep(Duration::from_millis(100));
                if c.write_all(b"a").is_err() {
                    break;
                }
            }
        });
        let (stream, _) = listener.accept().unwrap();
        let start = Instant::now();
        let until = start + Duration::from_millis(800);
        let mut r = BufReader::new(Read::take(
            Until {
                stream: &stream,
                until,
            },
            MAX_REQUEST,
        ));
        let err = read_head(&mut r, &mut Vec::new()).unwrap_err();
        let took = start.elapsed();
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut, "{err}");
        assert!(
            took >= Duration::from_millis(800) && took < Duration::from_secs(4),
            "{took:?}"
        );
        drop(r);
        drop(stream);
        client.join().unwrap();
    }

    /// A connection that sends nothing until the request's time is up is
    /// one a browser opened ahead and did not use (#403): nothing came,
    /// as when it closes, and not an error that `serve` prints (before,
    /// three lines of `os error 10060` on Windows, then one of "the request
    /// came too slowly"). A request line begun and not ended in time is
    /// still an error.
    #[test]
    fn an_idle_connection_is_not_an_error() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let read = |sent: &'static [u8]| {
            let (done, wait) = std::sync::mpsc::channel::<()>();
            let client = std::thread::spawn(move || {
                let mut c = TcpStream::connect(addr).unwrap();
                c.write_all(sent).unwrap();
                // Open, and silent, until the server has read.
                let _ = wait.recv();
            });
            let (stream, _) = listener.accept().unwrap();
            let start = Instant::now();
            let mut r = BufReader::new(Read::take(
                Until {
                    stream: &stream,
                    until: start + Duration::from_millis(300),
                },
                MAX_REQUEST,
            ));
            let got = read_head(&mut r, &mut Vec::new());
            assert!(start.elapsed() >= Duration::from_millis(300));
            drop(done);
            client.join().unwrap();
            got
        };
        assert!(matches!(read(b""), Ok(Received::Nothing)));
        let err = read(b"GET / HT").unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut, "{err}");
    }

    /// A `Content-Length` that is no number is told from one that is not
    /// there (#618), and one no `u64` holds is too large, not nothing.
    #[test]
    fn a_content_length_is_a_number_or_refused() {
        for (sent, len) in [
            (None, Some(0)),
            (Some("0"), Some(0)),
            (Some("13"), Some(13)),
            (Some("99999999999999999999999"), Some(u64::MAX)),
            (Some(""), None),
            (Some("+5"), None),
            (Some("-1"), None),
            (Some("1\u{fffd}"), None),
            (Some("5, 5"), None),
        ] {
            assert_eq!(body_len(sent), len, "{sent:?}");
        }
    }

    /// The names of this machine, any case, on this port; on port 80 a
    /// browser leaves the port out (#411). Anything else is refused, the
    /// spellings no link of this page has too (a final dot, IPv6).
    #[test]
    fn only_the_names_of_this_machine_are_served() {
        for (host, port, ok) in [
            ("127.0.0.1:7700", 7700, true),
            ("LocalHost:7700", 7700, true),
            ("127.0.0.1", 80, true),
            ("LOCALHOST", 80, true),
            ("localhost:80", 80, true),
            ("localhost", 7700, false),
            ("localhost:80", 7700, false),
            ("localhost:77000", 7700, false),
            ("localhost.:7700", 7700, false),
            ("localhost.", 80, false),
            ("[::1]:7700", 7700, false),
            ("[::1]", 80, false),
            ("localhost:7700.evil.example", 7700, false),
            ("evil.example", 80, false),
            ("", 80, false),
        ] {
            assert_eq!(host_ok(Some(host), port), ok, "{host:?} on {port}");
        }
        assert!(!host_ok(None, 80));
    }

    #[test]
    fn requests_are_checked() {
        let s = store();
        let get_page = |line: &str, host: Option<&str>| answer(line, host, 7700, || Ok(&s));
        let (p, head) = get_page("GET /todo HTTP/1.1", Some("127.0.0.1:7700"));
        assert_eq!((p.status, head), (200, false));
        let (p, head) = get_page("HEAD / HTTP/1.1", Some("localhost:7700"));
        assert_eq!((p.status, head), (200, true));
        assert_eq!(
            get_page("POST /items HTTP/1.1", Some("127.0.0.1:7700"))
                .0
                .status,
            405
        );
        assert_eq!(
            get_page("GET / HTTP/1.1", Some("evil.example:7700"))
                .0
                .status,
            403
        );
        assert_eq!(get_page("GET / HTTP/1.1", None).0.status, 403);
        assert_eq!(get_page("garbage", None).0.status, 400);
    }

    /// The one write of the page (#591, the exception to #63): the owner's
    /// answer from the form of `/owner`, written through the store; a form
    /// from another site, host or process, or to another path, is refused.
    #[test]
    fn the_owners_answer_is_the_only_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        let mut w = Store::open(&path, Actor::default()).unwrap();
        for title in ["Pick a storage", "Pick a name", "Build on it"] {
            w.create_item(NewItem::new(Kind::Task, title)).unwrap();
        }
        w.link(1, LinkKind::Blocks, 3).unwrap();
        let choices = [
            Choice::new("SQLite", Some("one file".into())),
            Choice::new("Postgres <server>", None),
        ];
        for (id, q) in [(1, "Which storage?"), (2, "Which name?")] {
            w.start_item(Some(id), "cli").unwrap();
            w.ask_owner(id, q, &choices).unwrap();
        }
        drop(w);
        let read = Store::open_read_only(&path).unwrap();

        let page = route(&read, "/owner", &Query::default());
        assert_eq!(page.status, 200);
        let b = &page.body;
        assert!(
            b.contains("Which storage?") && b.contains("Which name?"),
            "{b}"
        );
        assert!(b.contains("<b>b) Postgres &lt;server&gt;</b>"), "{b}");
        assert!(
            b.contains(&format!("name=\"token\" value=\"{}\"", form_token())),
            "{b}"
        );
        assert!(
            b.contains("Waiting on you <span class=\"count\">2</span>"),
            "{b}"
        );
        let todo = route(&read, "/todo", &Query::default()).body;
        assert!(
            todo.contains("<h2 id=\"owner\">Waiting on you</h2>"),
            "{todo}"
        );
        assert!(todo.contains("asks the owner: Which storage?"), "{todo}");

        let headers = |origin: Option<&str>| Headers {
            host: Some("127.0.0.1:7700".into()),
            origin: origin.map(str::to_owned),
            fetch_site: Some("same-origin".into()),
            content_type: Some("application/x-www-form-urlencoded".into()),
            content_length: None,
        };
        let ok = headers(Some("http://127.0.0.1:7700"));
        let form = |rest: &str| format!("token={}&{rest}", form_token());
        let send = |line: &str, h: &Headers, body: &str| {
            post(
                line,
                h,
                body,
                7700,
                || Ok(&read),
                || Store::open(&path, Actor::default()),
            )
        };
        // Refused, and nothing written.
        let p = send(
            "POST /owner HTTP/1.1",
            &headers(Some("http://evil.example")),
            &form("id=1&choice=a"),
        );
        assert_eq!(p.status, 403, "{}", p.body);
        // `Origin: null` (pages go out with no-referrer): only with the
        // browser saying the form is this site's.
        let mut null = headers(Some("null"));
        null.fetch_site = None;
        assert_eq!(
            send("POST /owner HTTP/1.1", &null, &form("id=1&choice=a")).status,
            403
        );
        let mut cross = headers(Some("null"));
        cross.fetch_site = Some("cross-site".into());
        assert_eq!(
            send("POST /owner HTTP/1.1", &cross, &form("id=1&choice=a")).status,
            403
        );
        let mut cross = headers(None);
        cross.fetch_site = Some("cross-site".into());
        assert_eq!(
            send("POST /owner HTTP/1.1", &cross, &form("id=1&choice=a")).status,
            403
        );
        let mut other_host = headers(None);
        other_host.host = Some("evil.example:7700".into());
        assert_eq!(
            send("POST /owner HTTP/1.1", &other_host, &form("id=1&choice=a")).status,
            403
        );
        let p = send("POST /owner HTTP/1.1", &ok, "token=old&id=1&choice=a");
        assert_eq!(p.status, 403);
        assert!(p.body.contains("reload the page"), "{}", p.body);
        let mut json = headers(None);
        json.content_type = Some("application/json".into());
        assert_eq!(
            send("POST /owner HTTP/1.1", &json, &form("id=1&choice=a")).status,
            400
        );
        assert_eq!(
            send("POST /items HTTP/1.1", &ok, &form("id=1&choice=a")).status,
            405
        );
        let p = send("POST /owner HTTP/1.1", &ok, &form("id=1"));
        assert_eq!(p.status, 400);
        assert!(p.body.contains("pick an alternative"), "{}", p.body);
        let p = send("POST /owner HTTP/1.1", &ok, &form("id=1&choice=z"));
        assert_eq!(p.status, 400);
        assert_eq!(read.get_item(1).unwrap().status, Status::AwaitingOwner);

        // An alternative, with what the owner adds; from the page as a
        // browser sends it (`Origin: null`, same-origin).
        let p = send(
            "POST /owner HTTP/1.1",
            &headers(Some("null")),
            &form("id=1&choice=b&text=a+small+one"),
        );
        assert_eq!(p.status, 303, "{}", p.body);
        assert_eq!(p.location.as_deref(), Some("/owner?answered=1#i1"));
        let i = read.get_item(1).unwrap();
        assert_eq!(i.status, Status::Open);
        let body = i.body.unwrap();
        assert!(
            body.contains("web) to: Which storage?\nb) Postgres <server>\na small one"),
            "{body}"
        );
        let after = route(&read, "/owner", &Query::parse("answered=1")).body;
        assert!(
            after.contains("Answer recorded: <a href=\"/item/1\">#1</a>"),
            "{after}"
        );
        assert!(!after.contains("Which storage?"), "{after}");
        // Again: no longer waits, refused on the page, with why.
        let p = send("POST /owner HTTP/1.1", &ok, &form("id=1&choice=a"));
        assert_eq!(p.status, 400);
        assert!(
            p.body.contains("The answer was not recorded:"),
            "{}",
            p.body
        );

        // Something else, from the page in Portuguese, without Origin.
        let p = send(
            "POST /pt/owner HTTP/1.1",
            &headers(None),
            &form("id=2&choice=other&text=neither"),
        );
        assert_eq!(p.status, 303, "{}", p.body);
        assert_eq!(p.location.as_deref(), Some("/pt/owner?answered=2#i2"));
        let body = read.get_item(2).unwrap().body.unwrap();
        assert!(body.contains("Instead: neither"), "{body}");
        let events: i64 = read
            .connection()
            .query_row(
                "SELECT count(*) FROM events WHERE target_id = '2' AND session_id IS NULL
                   AND field = 'status' AND new_value = 'open'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(events, 1);
    }

    /// An alternative that only defers the item (#595) is marked on the
    /// form; picked, the item waits blocked, out of the to-do list, and the
    /// page says so.
    #[test]
    fn an_alternative_that_waits_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        let mut w = Store::open(&path, Actor::default()).unwrap();
        w.create_item(NewItem::new(Kind::Task, "Publish")).unwrap();
        w.start_item(Some(1), "cli").unwrap();
        w.ask_owner(
            1,
            "Publish now?",
            &[
                Choice::new("publish", Some("today".into())),
                Choice::new("wait", Some("not for now".into())).waiting(),
            ],
        )
        .unwrap();
        drop(w);
        let read = Store::open_read_only(&path).unwrap();
        let b = route(&read, "/owner", &Query::default()).body;
        assert!(
            b.contains(
                "<b>b) wait</b> not for now <span class=\"badge\">keeps it waiting, out of the \
                 to-do list</span>"
            ),
            "{b}"
        );
        let b = route(&read, "/pt/owner", &Query::default()).body;
        assert!(b.contains("deixa esperando, fora da lista"), "{b}");
        let h = Headers {
            host: Some("127.0.0.1:7700".into()),
            origin: Some("http://127.0.0.1:7700".into()),
            fetch_site: Some("same-origin".into()),
            content_type: Some("application/x-www-form-urlencoded".into()),
            content_length: None,
        };
        let p = post(
            "POST /owner HTTP/1.1",
            &h,
            &format!("token={}&id=1&choice=b", form_token()),
            7700,
            || Ok(&read),
            || Store::open(&path, Actor::default()),
        );
        assert_eq!(p.status, 303, "{}", p.body);
        assert_eq!(read.get_item(1).unwrap().status, Status::Blocked);
        let after = route(&read, "/owner", &Query::parse("answered=1")).body;
        assert!(
            after.contains(
                "Answer recorded: <a href=\"/item/1\">#1</a> waits, out of the to-do list"
            ),
            "{after}"
        );
    }

    /// #593: the history of an item's page marks an approval and an answer
    /// given by a `nomd` with no session, and not those of the web page or
    /// of a session's conversation.
    #[test]
    fn the_history_marks_what_came_from_a_terminal_with_no_session() {
        let mut s = Store::open_in_memory(Actor::default()).unwrap();
        let ask = [Choice::new("SQLite", None), Choice::new("Postgres", None)];
        let kept = nomd_core::Kept::Nothing("a test".into());
        for id in 1..=2 {
            s.create_item(NewItem::new(Kind::Task, format!("Task {id}")))
                .unwrap();
            s.start_item(Some(id), "cli").unwrap();
            s.ask_owner(id, "Which?", &ask).unwrap();
            let via = if id == 1 {
                nomd_core::Event::AT_TERMINAL
            } else {
                "chat"
            };
            s.answer_owner(id, &OwnerAnswer::Choice(0, None), via, true)
                .unwrap();
            s.submit_review(id, Some("written"), Some(&kept)).unwrap();
            if id == 2 {
                s.set_on_web();
            }
            s.finish_item(id, Some("read it"), None).unwrap();
        }
        let page = get(&s, "/item/1").body;
        assert!(
            page.contains("(approved at the terminal, no session)"),
            "{page}"
        );
        assert!(
            page.contains("(answered at the terminal, no session)"),
            "{page}"
        );
        let page = get(&s, "/pt/item/1").body;
        assert!(
            page.contains("(aprovado pelo terminal, sem sessão)"),
            "{page}"
        );
        assert!(
            page.contains("(respondido pelo terminal, sem sessão)"),
            "{page}"
        );
        let page = get(&s, "/item/2").body;
        assert!(
            page.contains("Reviewed by the owner (web): read it"),
            "{page}"
        );
        assert!(!page.contains("at the terminal, no session"), "{page}");
    }

    /// What the owner told to wait (#664) stays on `/owner`, with a form
    /// to release it, and the lists of what waits outside point there;
    /// released, it goes back to the to-do list, the release in its body,
    /// and leaves the page. An item blocked by something outside is not
    /// there, and a release of it is refused.
    #[test]
    fn what_the_owner_told_to_wait_is_released_on_the_page() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        let mut w = Store::open(&path, Actor::default()).unwrap();
        w.create_item(NewItem::new(Kind::Task, "Publish")).unwrap();
        w.create_item(NewItem::new(Kind::Task, "Sign <it>"))
            .unwrap();
        w.set_status(2, Status::Blocked, Some("the lawyer"))
            .unwrap();
        w.start_item(Some(1), "cli").unwrap();
        w.ask_owner(
            1,
            "Publish now?",
            &[
                Choice::new("publish", Some("today".into())),
                Choice::new("wait", Some("until you release it".into())).waiting(),
            ],
        )
        .unwrap();
        w.answer_owner(1, &OwnerAnswer::Choice(1, None), "web", false)
            .unwrap();
        drop(w);
        let read = Store::open_read_only(&path).unwrap();

        let b = route(&read, "/owner", &Query::default()).body;
        assert!(!b.contains("Nothing waits on you."), "{b}");
        assert!(b.contains("<h2 id=\"told\">Told to wait</h2>"), "{b}");
        assert!(
            b.contains("<p class=\"question\">the owner chose to wait ("),
            "{b}"
        );
        assert!(
            b.contains("<input type=\"hidden\" name=\"release\" value=\"1\">"),
            "{b}"
        );
        assert!(!b.contains("the lawyer"), "{b}");
        // Not a question: the count of the menu is the questions'.
        assert!(!b.contains("Waiting on you <span class=\"count\">"), "{b}");
        for page in ["/todo", "/"] {
            let p = route(&read, page, &Query::default()).body;
            assert_eq!(
                p.matches("<a href=\"/owner#i1\">Release it on Waiting on you →</a>")
                    .count(),
                1,
                "{page}: {p}"
            );
            assert!(!p.contains("/owner#i2"), "{page}: {p}");
        }
        let pt = route(&read, "/pt/owner", &Query::default()).body;
        assert!(pt.contains("Você mandou esperar"), "{pt}");
        assert!(pt.contains(">Liberar</button>"), "{pt}");

        let h = Headers {
            host: Some("127.0.0.1:7700".into()),
            origin: Some("http://127.0.0.1:7700".into()),
            fetch_site: Some("same-origin".into()),
            content_type: Some("application/x-www-form-urlencoded".into()),
            content_length: None,
        };
        let send = |body: &str| {
            post(
                "POST /owner HTTP/1.1",
                &h,
                &format!("token={}&{body}", form_token()),
                7700,
                || Ok(&read),
                || Store::open(&path, Actor::default()),
            )
        };
        // A pick is no go-ahead, and what waits outside is not released.
        let p = send("id=1&choice=a");
        assert_eq!(p.status, 400, "{}", p.body);
        assert!(p.body.contains("--release"), "{}", p.body);
        let p = send("id=2&release=1");
        assert_eq!(p.status, 400, "{}", p.body);
        assert_eq!(read.get_item(2).unwrap().status, Status::Blocked);

        let p = send("id=1&release=1&text=the+licenses+are+in");
        assert_eq!(p.status, 303, "{}", p.body);
        assert_eq!(p.location.as_deref(), Some("/owner?released=1"));
        let i = read.get_item(1).unwrap();
        assert_eq!((i.status, i.blocked_reason), (Status::Open, None));
        let body = i.body.unwrap();
        assert!(body.contains("Released by the owner ("), "{body}");
        assert!(body.ends_with("\nthe licenses are in"), "{body}");
        let after = route(&read, "/owner", &Query::parse("released=1")).body;
        assert!(
            after.contains("Released: <a href=\"/item/1\">#1</a> goes back to the to-do list"),
            "{after}"
        );
        assert!(!after.contains("Told to wait"), "{after}");
        assert!(after.contains("Nothing waits on you."), "{after}");
    }

    /// The headers of the page's own form, as a browser sends them.
    fn form_headers() -> Headers {
        Headers {
            host: Some("127.0.0.1:7700".into()),
            origin: Some("null".into()),
            fetch_site: Some("same-origin".into()),
            content_type: Some("application/x-www-form-urlencoded".into()),
            content_length: None,
        }
    }

    /// The value of attribute `name` in `tag`, unescaped.
    fn attr(tag: &str, name: &str) -> Option<String> {
        let key = format!(" {name}=\"");
        let at = tag.find(&key)? + key.len();
        let end = tag[at..].find('"')? + at;
        Some(unescape(&tag[at..end]))
    }

    fn unescape(s: &str) -> String {
        s.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&amp;", "&")
    }

    /// What a browser sends for the form of `page` that does `what`
    /// (#667), the `n`th of them: its inputs (boxes and radios only when
    /// checked), the selected option of each select and its textareas
    /// (line breaks as CRLF), with `set` in place of what the page put
    /// in the fields it names (a field named more than once takes every
    /// value, as boxes of one name do).
    fn browser_form(page: &str, what: &str, n: usize, set: &[(&str, &str)]) -> String {
        let marker = format!("<input type=\"hidden\" name=\"do\" value=\"{what}\">");
        let start = page.match_indices(&marker).nth(n).expect(what).0;
        let form = &page[start..start + page[start..].find("</form>").unwrap()];
        let mut fields: Vec<(String, String)> = vec![("do".into(), what.into())];
        let token_at = page[..start].rfind("name=\"token\" value=\"").unwrap();
        fields.push((
            "token".into(),
            attr(&page[token_at - 1..start], "value").unwrap(),
        ));
        let mut rest = form;
        while let Some(at) = rest.find('<') {
            rest = &rest[at..];
            let end = rest.find('>').unwrap();
            let tag = &rest[..=end];
            if tag.starts_with("<input ") && !tag.contains("name=\"do\"") {
                let checkable = tag.contains("type=\"checkbox\"") || tag.contains("type=\"radio\"");
                if let Some(name) = attr(tag, "name")
                    && (!checkable || tag.contains(" checked"))
                {
                    fields.push((name, attr(tag, "value").unwrap_or_default()));
                }
            } else if tag.starts_with("<textarea ") {
                let close = rest.find("</textarea>").unwrap();
                let text = rest[end + 1..close]
                    .strip_prefix('\n')
                    .unwrap_or(&rest[end + 1..close]);
                fields.push((
                    attr(tag, "name").unwrap(),
                    unescape(text).replace('\n', "\r\n"),
                ));
            } else if tag.starts_with("<select ") {
                let close = rest.find("</select>").unwrap();
                let options = &rest[end + 1..close];
                let chosen = options
                    .split("<option ")
                    .skip(1)
                    .find(|o| o.contains(" selected"))
                    .or_else(|| options.split("<option ").nth(1))
                    .unwrap();
                fields.push((
                    attr(tag, "name").unwrap(),
                    attr(&format!(" {chosen}"), "value").unwrap(),
                ));
            }
            rest = &rest[end + 1..];
        }
        for (k, _) in set {
            fields.retain(|(f, _)| f != k);
        }
        for (k, v) in set {
            fields.push(((*k).to_owned(), (*v).to_owned()));
        }
        fields
            .iter()
            .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
            .collect::<Vec<_>>()
            .join("&")
    }

    /// A reference of item 1 with a secret, and its event, as nomd wrote
    /// them before refusing it (#325).
    fn legacy_ref(s: &Store, kind: RefKind, value: &str) {
        let sql = format!(
            "INSERT INTO refs(item_id, kind, value) VALUES (1, '{kind}', '{value}');
             INSERT INTO events(target_type, target_id, action, new_value, session_id)
               VALUES ('ref', '1:{kind}:{value}', 'create', '{}', {});",
            secrets::mask(value),
            s.actor()
                .session_id
                .map_or_else(|| "NULL".to_owned(), |id| id.to_string()),
        );
        s.connection().execute_batch(&sql).unwrap();
    }

    /// A database for the forms of an item's page (#667): `items` tasks
    /// and the topics parser and search.
    fn form_db(items: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        let mut w = Store::open(&path, Actor::default()).unwrap();
        for (name, description) in [
            ("parser", "Reading source files into a tree."),
            ("search", "Finding items by words, ranked by relevance."),
        ] {
            let (v, _) = w.list_topics().unwrap();
            w.create_topic(
                NewTopic {
                    name: name.into(),
                    description: description.into(),
                    seen_version: Some(v),
                    ..NewTopic::default()
                },
                &NoJudge,
            )
            .unwrap();
        }
        for title in items {
            w.create_item(NewItem::new(Kind::Task, *title)).unwrap();
        }
        (dir, path)
    }

    /// A rule's edit form on `/rules` (#717): what the owner changed is
    /// written, one event per field, and the rest left as it is now, an
    /// agent's change to it included; a field both changed is refused, with
    /// what was typed kept in the form, and sending it again writes it.
    #[test]
    fn the_rules_page_edits_a_rule() {
        let (_dir, path) = form_db(&[]);
        let mut w = Store::open(&path, Actor::default()).unwrap();
        w.create_rule("project", "Another rule", false).unwrap();
        w.create_rule_with(
            "project",
            "Tag <only>\nfrom main",
            true,
            &[
                RuleTrigger::Command("git tag*".into()),
                RuleTrigger::Words("release".into()),
            ],
        )
        .unwrap();
        let read = Store::open_read_only(&path).unwrap();
        let send = |target: &str, body: &str| {
            post(
                &format!("POST {target} HTTP/1.1"),
                &form_headers(),
                body,
                7700,
                || Ok(&read),
                || Store::open(&path, Actor::default()),
            )
        };
        let rule = || {
            let rules = read.list_rules(true).unwrap();
            rules.into_iter().find(|r| r.id == 2).unwrap()
        };
        let fields = || -> Vec<String> {
            read.connection()
                .prepare(
                    "SELECT field FROM events WHERE target_type = 'rule' AND target_id = '2'
                        AND action = 'update' ORDER BY id",
                )
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        assert_eq!(fields(), ["triggers"]);

        // R2, always, is the first of the page. Unchanged: nothing written.
        let page = get(&read, "/rules").body;
        let p = send("/rules", &browser_form(&page, "rule", 0, &[]));
        assert_eq!(
            p.location.as_deref(),
            Some("/rules?done=same&rule=2#r2"),
            "{}",
            p.body
        );
        assert_eq!(fields(), ["triggers"]);

        // An agent changes the scope meanwhile: it stays.
        w.update_rule(
            2,
            RulePatch {
                scope: Some("global".into()),
                ..RulePatch::default()
            },
        )
        .unwrap();
        let p = send(
            "/pt/rules",
            &browser_form(
                &page,
                "rule",
                0,
                &[
                    ("text", "Tag from main\r\nwith notes"),
                    ("words", "release\r\n\r\n nova versão "),
                    ("always", ""),
                ],
            ),
        );
        assert_eq!(
            p.location.as_deref(),
            Some("/pt/rules?done=edit&rule=2#r2"),
            "{}",
            p.body
        );
        let r = rule();
        assert_eq!(r.text, "Tag from main\nwith notes");
        assert_eq!(
            (r.scope.as_str(), r.always, r.active),
            ("global", false, true)
        );
        assert_eq!(
            r.triggers,
            [
                RuleTrigger::Words("release".into()),
                RuleTrigger::Words("nova versão".into()),
                RuleTrigger::Command("git tag*".into()),
            ]
        );
        assert_eq!(
            fields(),
            ["triggers", "scope", "text", "always", "triggers"]
        );
        let after = get(&read, "/rules?done=edit&rule=2").body;
        assert!(after.contains("<p class=\"done\">R2 saved.</p>"), "{after}");

        // From the old page, the text both changed: refused, kept typed.
        let p = send(
            "/rules",
            &browser_form(&page, "rule", 0, &[("text", "Mine <b>")]),
        );
        assert_eq!(p.status, 400);
        assert!(
            p.body.contains("someone changed the text of R2"),
            "{}",
            p.body
        );
        assert!(p.body.contains("\nMine &lt;b&gt;</textarea>"), "{}", p.body);
        assert_eq!(p.body.matches("<details class=\"act\" open>").count(), 1);
        assert_eq!(rule().text, "Tag from main\nwith notes");
        // Sent again, over it. R2 is still the first: neither is
        // always now, and global comes before project.
        let p = send("/rules", &browser_form(&p.body, "rule", 0, &[]));
        assert!(p.location.is_some(), "{}", p.body);
        assert_eq!(rule().text, "Mine <b>");

        // Deactivated: the page goes back with the inactive ones.
        let page = get(&read, "/rules").body;
        let off = browser_form(&page, "rule", 0, &[("active", "")]);
        let p = send("/rules", &off);
        assert_eq!(
            p.location.as_deref(),
            Some("/rules?all=1&done=edit&rule=2#r2"),
            "{}",
            p.body
        );
        assert!(!rule().active);

        // An empty text, and a rule that is not there.
        let page = get(&read, "/rules?all=1").body;
        let p = send("/rules", &browser_form(&page, "rule", 0, &[("text", "")]));
        assert!(p.body.contains("cannot be empty"), "{}", p.body);
        let p = send("/rules", &browser_form(&page, "rule", 0, &[("rule", "9")]));
        assert!(p.body.contains("rule 9 not found"), "{}", p.body);
        // The Start page shows the always rules without the form.
        assert!(!get(&read, "/").body.contains("value=\"rule\""));
    }

    /// A rule's form refused for a secret comes back masked, and sent again
    /// as it is, is refused again: the mask is not written in the place of
    /// what was typed (#725). A mask the rule already quotes stays.
    #[test]
    fn a_mask_left_in_a_rules_form_is_not_written() {
        let (_dir, path) = form_db(&[]);
        let mut w = Store::open(&path, Actor::default()).unwrap();
        w.create_rule("project", "Shown as [secret: x]", false)
            .unwrap();
        let read = Store::open_read_only(&path).unwrap();
        let send = |body: &str| {
            post(
                "POST /rules HTTP/1.1",
                &form_headers(),
                body,
                7700,
                || Ok(&read),
                || Store::open(&path, Actor::default()),
            )
        };
        let rule = || read.list_rules(true).unwrap().remove(0);
        let before = rule();
        let page = get(&read, "/rules").body;
        for (field, typed) in [
            ("text", "Shown as [secret: x], password=hunter22"),
            ("scope", "password=hunter22"),
            ("words", "release\r\npassword=hunter22"),
            ("commands", "deploy password=hunter22"),
        ] {
            let mut p = send(&browser_form(&page, "rule", 0, &[(field, typed)]));
            assert_eq!(p.status, 400, "{field}: {}", p.body);
            assert!(p.body.contains("looks like it holds a secret"), "{field}");
            // As many times as it is sent.
            for _ in 0..2 {
                p = send(&browser_form(&p.body, "rule", 0, &[]));
                assert_eq!(p.status, 400, "{field}: {}", p.body);
                let why = format!("the {field} still has the mask");
                assert!(p.body.contains(&why), "{field}: {}", p.body);
                assert!(!p.body.contains("hunter22"), "{field}: {}", p.body);
            }
            let now = rule();
            assert_eq!(
                (&now.text, &now.scope, &now.triggers),
                (&before.text, &before.scope, &before.triggers)
            );
            if field == "text" {
                // The mask taken off, the one the text quotes kept.
                let text = "Shown as [secret: x], from the vault";
                let p = send(&browser_form(&p.body, "rule", 0, &[("text", text)]));
                assert_eq!(p.status, 303, "{}", p.body);
                assert_eq!(rule().text, text);
                w.update_rule(
                    1,
                    RulePatch {
                        text: Some(before.text.clone()),
                        ..RulePatch::default()
                    },
                )
                .unwrap();
            }
        }
        // One typed on purpose, with no refusal before, is text.
        let p = send(&browser_form(
            &page,
            "rule",
            0,
            &[("text", "Shown as [secret: x] or [secret: y]")],
        ));
        assert_eq!(p.status, 303, "{}", p.body);
    }

    /// An item's edit form (#667): what the owner changed is written in
    /// one write, as they typed it; what they did not touch is left as
    /// it is now, even if an agent changed it after the page was made; a
    /// field they changed that someone else changed in between is refused,
    /// and the page keeps what they typed, so sending it again writes it.
    #[test]
    fn an_items_page_edits_it() {
        let (_dir, path) = form_db(&["Write the parser", "Other"]);
        let mut w = Store::open(&path, Actor::default()).unwrap();
        w.update_item(
            1,
            ItemPatch {
                body: Some(Some("First line".into())),
                add_tags: vec!["parser".into()],
                add_refs: vec![(RefKind::File, "src/a.rs".into())],
                ..ItemPatch::default()
            },
        )
        .unwrap();
        let read = Store::open_read_only(&path).unwrap();
        let send = |target: &str, body: &str| {
            post(
                &format!("POST {target} HTTP/1.1"),
                &form_headers(),
                body,
                7700,
                || Ok(&read),
                || Store::open(&path, Actor::default()),
            )
        };
        let page = get(&read, "/item/1").body;
        assert!(page.contains("<summary>Edit</summary>"), "{page}");
        assert!(
            page.contains("name=\"tag\" value=\"parser\" checked> parser</label>"),
            "{page}"
        );
        assert!(
            page.contains("name=\"tag\" value=\"search\"> search</label>"),
            "{page}"
        );

        // Unchanged: nothing is written.
        let p = send("/item/1", &browser_form(&page, "edit", 0, &[]));
        assert_eq!(
            p.location.as_deref(),
            Some("/item/1?done=same"),
            "{}",
            p.body
        );

        let p = send(
            "/item/1",
            &browser_form(
                &page,
                "edit",
                0,
                &[
                    ("title", "Write the parser, fast"),
                    ("body", "First line\r\nSecond, after #2"),
                    ("priority", "1"),
                    ("tag", "search"),
                    ("files", "src/b.rs\r\n"),
                ],
            ),
        );
        assert_eq!(
            p.location.as_deref(),
            Some("/item/1?done=edit&cites=2"),
            "{}",
            p.body
        );
        let d = read.show(1).unwrap();
        assert_eq!(d.item.title, "Write the parser, fast");
        assert_eq!(d.item.body.as_deref(), Some("First line\nSecond, after #2"));
        assert_eq!(d.item.priority, 1);
        assert_eq!(d.tags, ["search"]);
        assert_eq!(d.refs, [(RefKind::File, "src/b.rs".to_owned())]);
        // A file is recorded from the root however it is typed (#722): one
        // the item has is not added again.
        let page = get(&read, "/item/1").body;
        for (files, done) in [
            ("src/b.rs\r\n./src/b.rs", "same"),
            ("src/b.rs\r\n./src/../src/c.rs", "edit"),
        ] {
            let p = send(
                "/item/1",
                &browser_form(&page, "edit", 0, &[("files", files)]),
            );
            assert_eq!(p.location, Some(format!("/item/1?done={done}")), "{files}");
        }
        assert_eq!(
            read.show(1).unwrap().refs,
            ["src/b.rs", "src/c.rs"].map(|f| (RefKind::File, f.to_owned()))
        );
        let after = get(&read, "/item/1?done=edit&cites=2").body;
        assert!(after.contains("<p class=\"done\">Saved.</p>"), "{after}");
        assert!(
            after.contains("cites <a href=\"/item/2\">#2</a> with no link"),
            "{after}"
        );

        // An agent changes the priority and the body after the page was
        // made; the owner changes the title and the body there.
        let page = get(&read, "/item/1").body;
        w.update_item(
            1,
            ItemPatch {
                priority: Some(4),
                body: Some(Some("The agent's body".into())),
                ..ItemPatch::default()
            },
        )
        .unwrap();
        let typed = [("title", "Parser"), ("body", "The owner's body")];
        let p = send("/item/1", &browser_form(&page, "edit", 0, &typed));
        assert_eq!(p.status, 400, "{}", p.body);
        assert!(
            p.body
                .contains("someone changed the body of #1 since this page was loaded"),
            "{}",
            p.body
        );
        // Nothing written; the page shows the item as it is, the owner's
        // text kept in the form, open.
        let i = read.get_item(1).unwrap();
        assert_eq!(
            (i.title.as_str(), i.body.as_deref()),
            ("Write the parser, fast", Some("The agent's body"))
        );
        assert!(p.body.contains("The agent&#39;s body"), "{}", p.body);
        assert!(
            p.body
                .contains("<textarea name=\"body\" rows=\"14\">\nThe owner&#39;s body"),
            "{}",
            p.body
        );
        assert!(p.body.contains("value=\"Parser\""), "{}", p.body);
        assert!(
            p.body.contains("<details class=\"act\" open><summary>Edit"),
            "{}",
            p.body
        );
        // Sent again from there: the owner's over the agent's, and the
        // priority the owner did not touch stays the agent's.
        let p = send("/item/1", &browser_form(&p.body, "edit", 0, &[]));
        assert_eq!(p.status, 303, "{}", p.body);
        let i = read.get_item(1).unwrap();
        assert_eq!(
            (i.title.as_str(), i.body.as_deref(), i.priority),
            ("Parser", Some("The owner's body"), 4)
        );

        // The same refusals as the owner's answers: another site, an old
        // token, a path that takes no form.
        let page = get(&read, "/item/1").body;
        let body = browser_form(&page, "edit", 0, &[("title", "Not mine")]);
        let mut cross = form_headers();
        cross.fetch_site = Some("cross-site".into());
        let p = post(
            "POST /item/1 HTTP/1.1",
            &cross,
            &body,
            7700,
            || Ok(&read),
            || Store::open(&path, Actor::default()),
        );
        assert_eq!(p.status, 403);
        let old = body.replacen(&format!("token={}", form_token()), "token=old", 1);
        assert_eq!(send("/item/1", &old).status, 403);
        assert_eq!(send("/item/one", &body).status, 405);
        assert_eq!(send("/items", &body).status, 405);
        assert_eq!(read.get_item(1).unwrap().title, "Parser");
        // Written as the CLI writes, with no session.
        let events: i64 = read
            .connection()
            .query_row(
                "SELECT count(*) FROM events WHERE target_id = '1' AND field = 'title'
                   AND session_id IS NULL AND new_value = 'Parser'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(events, 1);
    }

    /// A file with a secret is in the edit form masked (#498), as the page
    /// lists it: the form sent untouched writes nothing, one that keeps its
    /// line keeps the file, and taking its line off takes off the file.
    #[test]
    fn the_edit_form_masks_a_file_with_a_secret() {
        const PIN: &str = "password=73519";
        let (_dir, path) = form_db(&["Deploy"]);
        let mut w = Store::open(&path, Actor::default()).unwrap();
        legacy_ref(&w, RefKind::File, PIN);
        w.add_ref(1, RefKind::File, "src/a.rs").unwrap();
        let read = Store::open_read_only(&path).unwrap();
        let send = |body: &str| {
            post(
                "POST /item/1 HTTP/1.1",
                &form_headers(),
                body,
                7700,
                || Ok(&read),
                || Store::open(&path, Actor::default()),
            )
        };
        let files = |s: &Store| -> Vec<String> {
            s.show(1)
                .unwrap()
                .refs
                .into_iter()
                .map(|(_, v)| v)
                .collect()
        };
        let page = get(&read, "/item/1").body;
        assert!(!page.contains(PIN), "{page}");
        let masked = "password=[secret: a password or token assigned to a name]";
        assert!(
            page.contains(&format!(
                "<textarea name=\"files\" rows=\"2\">\n{masked}\nsrc/a.rs</textarea>"
            )),
            "{page}"
        );

        let p = send(&browser_form(&page, "edit", 0, &[]));
        assert_eq!(
            p.location.as_deref(),
            Some("/item/1?done=same"),
            "{}",
            p.body
        );
        assert_eq!(files(&read), [PIN, "src/a.rs"]);

        let typed = format!("{masked}\r\nsrc/a.rs\r\nsrc/b.rs");
        let p = send(&browser_form(&page, "edit", 0, &[("files", &typed)]));
        assert_eq!(
            p.location.as_deref(),
            Some("/item/1?done=edit"),
            "{}",
            p.body
        );
        assert_eq!(files(&read), [PIN, "src/a.rs", "src/b.rs"]);

        let page = get(&read, "/item/1").body;
        let p = send(&browser_form(&page, "edit", 0, &[("files", "src/b.rs")]));
        assert_eq!(
            p.location.as_deref(),
            Some("/item/1?done=edit"),
            "{}",
            p.body
        );
        assert_eq!(files(&read), ["src/b.rs"]);
    }

    /// A file with a secret, masked in the edit form (#498), is still
    /// told apart: another value under the same mask, written since the
    /// page was made, refuses taking its line off, as any change someone
    /// else made. What the owner typed comes back masked after a refusal:
    /// a file with a secret, which is then typed again rather than written
    /// as the mask, and a secret in the text the store refused.
    #[test]
    fn the_edit_form_sees_a_secret_changed_under_its_mask() {
        const PIN: &str = "password=73519";
        const NEW_PIN: &str = "password=28406";
        const TOKEN: &str = "token=zq7391xw";
        let (_dir, path) = form_db(&["Deploy"]);
        let mut w = Store::open(&path, Actor::default()).unwrap();
        let files_patch = |add: &[&str], remove: &[&str]| ItemPatch {
            add_refs: add.iter().map(|f| (RefKind::File, (*f).into())).collect(),
            remove_refs: remove
                .iter()
                .map(|f| (RefKind::File, (*f).into()))
                .collect(),
            ..ItemPatch::default()
        };
        legacy_ref(&w, RefKind::File, PIN);
        w.update_item(1, files_patch(&["src/a.rs"], &[])).unwrap();
        let read = Store::open_read_only(&path).unwrap();
        let send = |body: &str| {
            post(
                "POST /item/1 HTTP/1.1",
                &form_headers(),
                body,
                7700,
                || Ok(&read),
                || Store::open(&path, Actor::default()),
            )
        };
        let files = |s: &Store| -> Vec<String> {
            s.show(1)
                .unwrap()
                .refs
                .into_iter()
                .map(|(_, v)| v)
                .collect()
        };
        let leaks = |page: &str| {
            [PIN, NEW_PIN, TOKEN, "hunter22"]
                .iter()
                .any(|s| page.contains(s))
        };

        // Another value under the same mask since the page was made: the
        // line taken off is refused, and the new value stays.
        let page = get(&read, "/item/1").body;
        w.update_item(1, files_patch(&[], &[PIN])).unwrap();
        legacy_ref(&w, RefKind::File, NEW_PIN);
        let p = send(&browser_form(&page, "edit", 0, &[("files", "src/a.rs")]));
        assert_eq!(p.status, 400, "{}", p.body);
        assert!(
            p.body
                .contains("someone changed the files of #1 since this page was loaded"),
            "{}",
            p.body
        );
        assert!(!leaks(&p.body), "{}", p.body);
        assert_eq!(files(&read), [NEW_PIN, "src/a.rs"]);
        // Sent again from there, the change seen: the owner's over it.
        let p = send(&browser_form(&p.body, "edit", 0, &[]));
        assert_eq!(p.status, 303, "{}", p.body);
        assert_eq!(files(&read), ["src/a.rs"]);

        // A file with a secret typed while someone else changed the
        // files: refused, and it comes back masked.
        let page = get(&read, "/item/1").body;
        w.update_item(1, files_patch(&["src/c.rs"], &[])).unwrap();
        let typed = format!("src/a.rs\r\n{TOKEN}");
        let p = send(&browser_form(&page, "edit", 0, &[("files", &typed)]));
        assert_eq!(p.status, 400, "{}", p.body);
        assert!(
            p.body.contains("someone changed the files of #1"),
            "{}",
            p.body
        );
        assert!(!leaks(&p.body), "{}", p.body);
        let masked = "token=[secret: a password or token assigned to a name]";
        assert!(
            p.body.contains(&format!("\nsrc/a.rs\n{masked}</textarea>")),
            "{}",
            p.body
        );
        // Sent again as it is, the mask is no file of the item's: refused,
        // not written as the mask.
        let p = send(&browser_form(&p.body, "edit", 0, &[]));
        assert_eq!(p.status, 400, "{}", p.body);
        assert!(
            p.body
                .contains("is masked, and #1 has no file under that mask now"),
            "{}",
            p.body
        );
        assert!(!leaks(&p.body), "{}", p.body);
        assert_eq!(files(&read), ["src/a.rs", "src/c.rs"]);
        // A secret in quotes beside a mask: the reason quotes the line, with
        // the quotes escaped, and does not show it.
        let typed = "src/a.rs\r\nsrc/c.rs\r\n[secret: x] password=\"hunter22 horse\"";
        let r = send(&browser_form(&p.body, "edit", 0, &[("files", typed)]));
        assert_eq!(r.status, 400, "{}", r.body);
        assert!(r.body.contains("is masked, and #1 has no"), "{}", r.body);
        assert!(!leaks(&r.body) && !r.body.contains("horse"), "{}", r.body);
        // A private key pasted there, its lines files to the form: none of
        // them comes back, the short last one included, and the item's files
        // stay in the form.
        let stale = get(&read, "/item/1").body;
        w.update_item(1, files_patch(&["src/d.rs"], &[])).unwrap();
        let line = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASC";
        for footer in ["\r\n-----END PRIVATE KEY-----", ""] {
            let typed = format!(
                "src/a.rs\r\n-----BEGIN PRIVATE KEY-----\r\n{line}\r\nqL7xZw=={footer}\r\nsrc/c.rs"
            );
            let r = send(&browser_form(&stale, "edit", 0, &[("files", &typed)]));
            assert_eq!(r.status, 400, "{}", r.body);
            assert!(!r.body.contains(line), "{}", r.body);
            assert!(!r.body.contains("qL7xZw"), "{}", r.body);
            assert!(
                r.body
                    .contains("\n[secret: a private key]\nsrc/a.rs\nsrc/c.rs</textarea>"),
                "{}",
                r.body
            );
        }
        w.update_item(1, files_patch(&[], &["src/d.rs"])).unwrap();
        // Typed again: refused by the store (#325), and masked again.
        let typed = format!("src/a.rs\r\nsrc/c.rs\r\n{TOKEN}");
        let p = send(&browser_form(&p.body, "edit", 0, &[("files", &typed)]));
        assert_eq!(p.status, 400, "{}", p.body);
        assert!(
            p.body
                .contains("the reference looks like it holds a secret"),
            "{}",
            p.body
        );
        assert!(!leaks(&p.body), "{}", p.body);
        assert_eq!(files(&read), ["src/a.rs", "src/c.rs"]);

        // A secret in the body, which the store refuses: it comes back
        // masked, and the error names no value.
        let page = get(&read, "/item/1").body;
        let body = "Deploy with password=hunter22";
        let p = send(&browser_form(&page, "edit", 0, &[("body", body)]));
        assert_eq!(p.status, 400, "{}", p.body);
        assert!(
            p.body.contains("looks like it holds a secret"),
            "{}",
            p.body
        );
        assert!(!leaks(&p.body), "{}", p.body);
        assert!(
            p.body
                .contains("<textarea name=\"body\" rows=\"14\">\nDeploy with password=[secret: "),
            "{}",
            p.body
        );
        assert_eq!(read.get_item(1).unwrap().body, None);
        // Sent again as it is, the mask is not written either (#725).
        let p = send(&browser_form(&p.body, "edit", 0, &[]));
        assert_eq!(p.status, 400, "{}", p.body);
        assert!(p.body.contains("the body still has the mask"), "{}", p.body);
        assert_eq!(read.get_item(1).unwrap().body, None);
    }

    /// An item's page moves its status (#667) the ways that fit the one it
    /// is in, as `nomd status` does, and refuses a form made before
    /// someone else moved it.
    #[test]
    fn an_items_page_moves_its_status() {
        let (_dir, path) = form_db(&["Ship it", "Reviewed", "Returned", "Started"]);
        let mut w = Store::open(&path, Actor::default()).unwrap();
        for id in [2, 3] {
            w.start_item(Some(id), "cli").unwrap();
            w.submit_review(id, Some("did it"), Some(&Kept::Nothing("small".into())))
                .unwrap();
        }
        w.start_item(Some(4), "session-9").unwrap();
        let decision = w
            .create_item(NewItem::new(Kind::Decision, "Use SQLite"))
            .unwrap();
        drop(w);
        let read = Store::open_read_only(&path).unwrap();
        let send = |id: i64, body: &str| {
            post(
                &format!("POST /item/{id} HTTP/1.1"),
                &form_headers(),
                body,
                7700,
                || Ok(&read),
                || Store::open(&path, Actor::default()),
            )
        };
        let page = |id: i64| get(&read, &format!("/item/{id}")).body;
        let status = |id: i64| read.get_item(id).unwrap().status;

        // Open: block it with what it waits on, then unblock it.
        let p = page(1);
        assert!(p.contains("<summary>Block</summary>"), "{p}");
        assert!(!p.contains(">Unblock</button>"), "{p}");
        let stale = browser_form(&p, "status", 0, &[]);
        let r = send(
            1,
            &browser_form(&p, "status", 1, &[("reason", "the vendor")]),
        );
        assert_eq!(
            r.location.as_deref(),
            Some("/item/1?done=status"),
            "{}",
            r.body
        );
        let i = read.get_item(1).unwrap();
        assert_eq!(
            (i.status, i.blocked_reason.as_deref()),
            (Status::Blocked, Some("the vendor"))
        );
        let said = get(&read, "/item/1?done=status").body;
        assert!(
            said.contains("Status changed: now <span class=\"badge st-blocked\">"),
            "{said}"
        );
        // The discard of the page made while it was open: refused.
        let r = send(1, &stale);
        assert_eq!(r.status, 400);
        assert!(r.body.contains("#1 is blocked now, not open"), "{}", r.body);
        assert_eq!(status(1), Status::Blocked);
        let r = send(1, &browser_form(&page(1), "status", 0, &[]));
        assert_eq!(r.status, 303, "{}", r.body);
        assert_eq!(status(1), Status::Open);

        // In review: approved by the owner, or returned with what is
        // missing and the priority of what is left.
        let p = page(2);
        assert!(p.contains("<summary>Approve</summary>"), "{p}");
        let r = send(
            2,
            &browser_form(&p, "status", 1, &[("summary", "ran the tests")]),
        );
        assert_eq!(r.status, 303, "{}", r.body);
        let i = read.get_item(2).unwrap();
        assert_eq!(i.status, Status::Done);
        assert!(
            i.resolution
                .unwrap()
                .ends_with("Reviewed by the owner (web): ran the tests"),
        );
        let r = send(
            3,
            &browser_form(
                &page(3),
                "status",
                2,
                &[("reason", "no test"), ("status", "open"), ("priority", "3")],
            ),
        );
        assert_eq!(r.status, 303, "{}", r.body);
        let i = read.get_item(3).unwrap();
        assert_eq!(
            (i.status, i.priority, i.review_note.as_deref()),
            (Status::Open, 3, Some("no test"))
        );

        // In progress, held by a session: the claim let go, then closed
        // as done by the owner.
        let p = page(4);
        assert!(p.contains(">Release the claim</button>"), "{p}");
        let wrong = browser_form(&p, "release", 0, &[("holder", "session-8")]);
        assert_eq!(send(4, &wrong).status, 400);
        let r = send(4, &browser_form(&p, "release", 0, &[]));
        assert_eq!(
            r.location.as_deref(),
            Some("/item/4?done=release"),
            "{}",
            r.body
        );
        assert_eq!(read.get_item(4).unwrap().claimed_by, None);
        let p = page(4);
        assert!(p.contains("<summary>Close as done</summary>"), "{p}");
        // The buttons first (back to the list, discard), then the forms.
        let r = send(
            4,
            &browser_form(&p, "status", 2, &[("summary", "done by hand")]),
        );
        assert_eq!(r.status, 400, "{}", r.body);
        assert_eq!(status(4), Status::InProgress);
        let r = send(
            4,
            &browser_form(
                &p,
                "status",
                2,
                &[("summary", "done by hand"), ("no_notes", "nothing new")],
            ),
        );
        assert_eq!(r.status, 303, "{}", r.body);
        assert_eq!(status(4), Status::Done);
        assert!(page(4).contains(">Reopen</button>"));

        // A decision: discarded, and reopened.
        let p = page(decision);
        assert!(!p.contains("<summary>Block</summary>"), "{p}");
        assert_eq!(
            send(decision, &browser_form(&p, "status", 0, &[])).status,
            303
        );
        assert_eq!(status(decision), Status::Discarded);
        assert_eq!(
            send(decision, &browser_form(&page(decision), "status", 0, &[])).status,
            303
        );
        assert_eq!(status(decision), Status::Open);
        // What only an agent does is refused.
        let ask = browser_form(&page(1), "status", 0, &[("status", "awaiting_owner")]);
        assert_eq!(send(1, &ask).status, 400);
        assert_eq!(status(1), Status::Open);
    }

    /// An item's page adds and removes its links (#667), in either
    /// language.
    #[test]
    fn an_items_page_links_and_unlinks() {
        let (_dir, path) = form_db(&["Build on it", "Pick a storage"]);
        let read = Store::open_read_only(&path).unwrap();
        let send = |target: &str, body: &str| {
            post(
                &format!("POST {target} HTTP/1.1"),
                &form_headers(),
                body,
                7700,
                || Ok(&read),
                || Store::open(&path, Actor::default()),
            )
        };
        let p = get(&read, "/pt/item/1").body;
        assert!(p.contains("<summary>Adicionar um link</summary>"), "{p}");
        assert!(p.contains("action=\"/pt/item/1\""), "{p}");
        let body = browser_form(&p, "link", 0, &[("rel", "blocked_by"), ("other", "#2")]);
        let r = send("/pt/item/1", &body);
        assert_eq!(
            r.location.as_deref(),
            Some("/pt/item/1?done=link#links"),
            "{}",
            r.body
        );
        let links = read.show(1).unwrap().links;
        assert_eq!(
            (
                links.len(),
                links[0].kind,
                links[0].outgoing,
                links[0].other_id
            ),
            (1, LinkKind::Blocks, false, 2)
        );
        // Again: the store's refusal, on the page.
        let r = send("/pt/item/1", &body);
        assert_eq!(r.status, 400);
        assert!(r.body.contains("Não foi alterado:"), "{}", r.body);

        let p = get(&read, "/item/1").body;
        let r = send("/item/1", &browser_form(&p, "unlink", 0, &[]));
        assert_eq!(
            r.location.as_deref(),
            Some("/item/1?done=unlink#links"),
            "{}",
            r.body
        );
        assert!(read.show(1).unwrap().links.is_empty());
        // A link of other items is not this page's to remove.
        let other = browser_form(&p, "unlink", 0, &[("src", "5"), ("dst", "6")]);
        assert_eq!(send("/item/1", &other).status, 400);
    }

    /// A form's body is a urlencoded form by its media type alone (#667):
    /// any case, with parameters or none, but nothing glued to the name.
    #[test]
    fn a_form_is_its_media_type_alone() {
        for ok in [
            "application/x-www-form-urlencoded",
            "Application/X-WWW-Form-Urlencoded; charset=UTF-8",
            " application/x-www-form-urlencoded ;charset=utf-8",
        ] {
            assert!(is_form(ok), "{ok}");
        }
        for no in [
            "application/x-www-form-urlencodedx",
            "application/x-www-form-urlencoded-evil; charset=UTF-8",
            "application/x-www-form-urlencoded,text/plain",
            "multipart/form-data",
            "text/plain",
            "",
        ] {
            assert!(!is_form(no), "{no}");
        }
        let (_dir, path) = form_db(&["Write the parser"]);
        let read = Store::open_read_only(&path).unwrap();
        let body = browser_form(
            &get(&read, "/item/1").body,
            "edit",
            0,
            &[("title", "Not mine")],
        );
        let mut glued = form_headers();
        glued.content_type = Some("application/x-www-form-urlencodedx".into());
        let p = post(
            "POST /item/1 HTTP/1.1",
            &glued,
            &body,
            7700,
            || Ok(&read),
            || Store::open(&path, Actor::default()),
        );
        assert_eq!(p.status, 400);
        assert_eq!(read.get_item(1).unwrap().title, "Write the parser");
    }

    /// A form of an item's page is checked against the item as the write
    /// finds it, in its transaction (#667): the status it saw, said or
    /// refused; only a move the page offers from the status the item is
    /// in, never the go-ahead on what the owner told to wait (`/owner`'s);
    /// the claim of exactly the holder it saw, not a subagent of the same
    /// session that took it since; and Reviewed from the due date it saw.
    #[test]
    fn an_items_page_writes_only_over_what_it_saw() {
        let (_dir, path) = form_db(&["Publish", "Held", "Every week"]);
        let mut w = Store::open(&path, Actor::default()).unwrap();
        w.start_item(Some(1), "cli").unwrap();
        w.ask_owner(
            1,
            "Publish now?",
            &[
                Choice::new("publish", None),
                Choice::new("wait", Some("until you release it".into())).waiting(),
            ],
        )
        .unwrap();
        w.answer_owner(1, &OwnerAnswer::Choice(1, None), "web", false)
            .unwrap();
        w.start_item(Some(2), "session-9").unwrap();
        w.update_item(
            3,
            ItemPatch {
                due: Some(Some("2026-01-05".into())),
                every: Some(Some(7)),
                ..ItemPatch::default()
            },
        )
        .unwrap();
        let read = Store::open_read_only(&path).unwrap();
        let send = |id: i64, body: &str| {
            post(
                &format!("POST /item/{id} HTTP/1.1"),
                &form_headers(),
                body,
                7700,
                || Ok(&read),
                || Store::open(&path, Actor::default()),
            )
        };
        let page = |id: i64| get(&read, &format!("/item/{id}")).body;

        // Told to wait by the owner: released on `/owner` only, its own
        // page offering the discard alone; a forged unblock is refused.
        let p = page(1);
        assert!(!p.contains(">Unblock</button>"), "{p}");
        assert!(p.contains(">Discard</button>"), "{p}");
        for to in ["open", "in_progress", "blocked"] {
            let forged = browser_form(&p, "status", 0, &[("status", to), ("reason", "the vendor")]);
            let r = send(1, &forged);
            assert_eq!(r.status, 400, "{to}: {}", r.body);
            assert!(
                r.body.contains("release it on Waiting on you"),
                "{}",
                r.body
            );
        }
        let i = read.get_item(1).unwrap();
        assert!(i.waits_for_owner_release(), "{i:?}");

        // A status form that does not say what it saw is refused.
        let p = page(2);
        let r = send(2, &browser_form(&p, "status", 0, &[("from", "")]));
        assert_eq!(r.status, 400, "{}", r.body);
        assert!(r.body.contains("does not say what status"), "{}", r.body);
        assert_eq!(read.get_item(2).unwrap().status, Status::InProgress);

        // The claim passed from session-9 to one of its subagents since
        // the page was made: the page's release is refused, and one that
        // names no holder too.
        w.release(2, None).unwrap();
        w.claim(2, "session-9/agent-1").unwrap();
        let r = send(2, &browser_form(&p, "release", 0, &[]));
        assert_eq!(r.status, 400, "{}", r.body);
        assert!(
            r.body
                .contains("claimed by session-9/agent-1 now, not session-9"),
            "{}",
            r.body
        );
        let r = send(2, &browser_form(&p, "release", 0, &[("holder", "")]));
        assert_eq!(r.status, 400, "{}", r.body);
        assert_eq!(
            read.get_item(2).unwrap().claimed_by.as_deref(),
            Some("session-9/agent-1")
        );
        // From the page as it is now: let go.
        let r = send(2, &browser_form(&page(2), "release", 0, &[]));
        assert_eq!(r.status, 303, "{}", r.body);
        assert_eq!(read.get_item(2).unwrap().claimed_by, None);

        // Reviewed on a page made before an agent reviewed it: refused,
        // naming the due date, which stays the agent's; sent again from the
        // page that says so, it moves on from there.
        let p = page(3);
        assert!(p.contains("name=\"reviewed\""), "{p}");
        let agents = w.reviewed(3).unwrap();
        let r = send(3, &browser_form(&p, "edit", 0, &[("reviewed", "1")]));
        assert_eq!(r.status, 400, "{}", r.body);
        assert!(
            r.body
                .contains("someone changed the due of #3 since this page was loaded"),
            "{}",
            r.body
        );
        assert_eq!(
            read.get_item(3).unwrap().due.as_deref(),
            Some(agents.as_str())
        );
        let r = send(3, &browser_form(&r.body, "edit", 0, &[]));
        assert_eq!(r.status, 303, "{}", r.body);
        let due = read.get_item(3).unwrap().due.unwrap();
        assert!(due > agents, "{due} after {agents}");
    }
}
