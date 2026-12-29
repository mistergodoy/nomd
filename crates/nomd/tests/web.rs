//! `nomd web` through the binary: a real server on a free port.

#[path = "../../nomd-core/tests/common/mod.rs"]
mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Stdio};

fn nomd(dir: &Path, db: &Path, args: &[&str]) -> String {
    let out = common::command(env!("CARGO_BIN_EXE_nomd"))
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .args(args)
        .current_dir(dir)
        .env("NOMD_DB", db)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "nomd {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// Kills the server when the test ends, passing or not.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn request(port: u16, raw: &str) -> String {
    request_bytes(port, raw.as_bytes())
}

/// The answer, read as text, to a request that may not be.
fn request_bytes(port: u16, raw: &[u8]) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(raw).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    out
}

fn get(port: u16, target: &str) -> String {
    request(
        port,
        &format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
    )
}

/// Starts `nomd web` on a free port; returns the server and the port.
fn serve(d: &Path, db: &Path) -> (Server, u16) {
    serve_saying(d, db, Stdio::inherit())
}

/// [`serve`], with what it says on the terminal's stderr going to `stderr`.
fn serve_saying(d: &Path, db: &Path, stderr: Stdio) -> (Server, u16) {
    let mut child = common::command(env!("CARGO_BIN_EXE_nomd"))
        // Inside a Claude Code session the page still joins none.
        .env("CLAUDE_CODE_SESSION_ID", "web-test")
        .args(["web", "--port", "0"])
        .current_dir(d)
        .env("NOMD_DB", db)
        .stdout(Stdio::piped())
        .stderr(stderr)
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let server = Server(child);
    let mut line = String::new();
    BufReader::new(stdout).read_line(&mut line).unwrap();
    let port: u16 = line
        .split("127.0.0.1:")
        .nth(1)
        .and_then(|r| r.split('/').next())
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("no port in {line:?}"));
    (server, port)
}

#[test]
fn serves_the_database_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    nomd(d, &db, &["init"]);
    nomd(d, &db, &["add", "Write the parser", "-p", "1"]);
    nomd(d, &db, &["add", "Use SQLite", "-k", "decision"]);
    nomd(d, &db, &["rule", "add", "Answer in Portuguese", "--always"]);
    let before = nomd(d, &db, &["export"]);
    let (_server, port) = serve(d, &db);

    let start = get(port, "/");
    assert!(start.starts_with("HTTP/1.1 200 OK"), "{start}");
    assert!(start.contains("Content-Security-Policy"));
    assert!(start.contains("Answer in Portuguese"));
    assert!(start.contains("Write the parser"));

    let decisions = get(port, "/items?kind=decision");
    assert!(decisions.contains("Use SQLite"));
    assert!(!decisions.contains("Write the parser"));
    assert!(get(port, "/item/1").contains("item create"));
    assert!(get(port, "/item/42").starts_with("HTTP/1.1 404"));

    let post = request(
        port,
        &format!("POST /items HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 0\r\n\r\n"),
    );
    assert!(post.starts_with("HTTP/1.1 405"), "{post}");
    let foreign = request(port, "GET / HTTP/1.1\r\nHost: attacker.example\r\n\r\n");
    assert!(foreign.starts_with("HTTP/1.1 403"), "{foreign}");
    // An idle connection does not hold the others up.
    let _idle = TcpStream::connect(("127.0.0.1", port)).unwrap();
    assert!(get(port, "/topics").starts_with("HTTP/1.1 200"));

    // Nothing was written: no session, no telemetry, no event.
    assert_eq!(nomd(d, &db, &["export"]), before);
    let s = nomd_core::Store::open_read_only(&db).unwrap();
    let count = |sql: &str| -> i64 { s.connection().query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(count("SELECT count(*) FROM sessions"), 0);
    assert_eq!(count("SELECT count(*) FROM injections"), 0);
}

/// #902: two projects' pages are told apart by the tab and the header, by
/// the folder's name until one is given; an error page too.
#[test]
fn every_page_names_the_project() {
    let dir = tempfile::tempdir().unwrap();
    let served = |folder: &str| {
        let d = dir.path().join(folder);
        std::fs::create_dir(&d).unwrap();
        let db = d.join(".nomd").join("state.db");
        nomd(&d, &db, &["init"]);
        let (server, port) = serve(&d, &db);
        (d, db, server, port)
    };
    let (d, db, _one, shop) = served("shop");
    let (_, _, _other, blog) = served("blog");
    for page in ["/", "/items", "/docs", "/pt/rules", "/item/42"] {
        for (port, name) in [(shop, "shop"), (blog, "blog")] {
            let got = get(port, page);
            assert!(got.contains(&format!("<title>{name} · ")), "{page}: {got}");
            assert!(got.contains(&format!(">{name}</span></a>")), "{page}");
        }
    }
    assert!(nomd(&d, &db, &["name"]).starts_with("shop\n(the folder's name"));
    assert_eq!(nomd(&d, &db, &["name", "Books & <more>"]), "name updated\n");
    assert_eq!(nomd(&d, &db, &["name"]), "Books & <more>\n");
    // The page already open shows it at the next request.
    let got = get(shop, "/items");
    assert!(got.contains("<title>Books &amp; &lt;more&gt; · "), "{got}");
    assert_eq!(nomd(&d, &db, &["name", "--clear"]), "name cleared\n");
    assert!(get(shop, "/").contains("<title>shop · "));

    // A secret in the folder's name shows nowhere: tab, header, footer, CLI.
    let token = "ghp_1234567890abcdefghijABCDEFGHIJ123456";
    let (d, db, _secret, port) = served(token);
    for page in ["/", "/items", "/item/42"] {
        let got = get(port, page);
        assert!(got.contains("<title>["), "{page}: {got}");
        assert!(!got.contains("ghp_"), "{page}: {got}");
    }
    assert!(!nomd(&d, &db, &["name"]).contains("ghp_"));
}

#[test]
fn attached_images_show_on_the_item_page() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    nomd(d, &db, &["init"]);
    nomd(d, &db, &["add", "Login screen"]);
    // Only the first bytes are checked.
    let png = [b"\x89PNG\r\n\x1a\n".as_slice(), b"pixels"].concat();
    std::fs::write(d.join("Tela de Login.png"), &png).unwrap();
    std::fs::write(d.join("x.svg"), "<svg onload=alert(1)>").unwrap();

    let out = nomd(d, &db, &["attach", "1", "Tela de Login.png"]);
    let name = out
        .split("image ")
        .nth(1)
        .and_then(|r| r.lines().next())
        .unwrap()
        .trim()
        .to_owned();
    assert!(name.ends_with("-tela-de-login.png"), "{out}");
    assert!(out.contains(&format!("![Tela de Login]({name})")), "{out}");
    assert_eq!(std::fs::read(d.join("files").join(&name)).unwrap(), png);
    // Attaching the same file again stores nothing new.
    nomd(d, &db, &["attach", "1", "Tela de Login.png"]);
    assert_eq!(std::fs::read_dir(d.join("files")).unwrap().count(), 1);
    // An SVG (or anything not PNG, JPEG, GIF, WebP) is refused.
    let svg = common::command(env!("CARGO_BIN_EXE_nomd"))
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .args(["attach", "1", "x.svg"])
        .current_dir(d)
        .env("NOMD_DB", &db)
        .output()
        .unwrap();
    assert!(!svg.status.success());
    assert!(String::from_utf8_lossy(&svg.stderr).contains("not a PNG"));
    assert!(nomd(d, &db, &["show", "1"]).contains(&format!("image: {name}")));

    let (_server, port) = serve(d, &db);
    let page = get(port, "/item/1");
    assert!(
        page.contains(&format!("<img src=\"/files/{name}\"")),
        "{page}"
    );
    assert!(page.contains("img-src 'self'"));
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(format!("GET /files/{name} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes())
        .unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&raw[..split]);
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(head.contains("Content-Type: image/png\r\n"), "{head}");
    assert_eq!(&raw[split + 4..], png.as_slice());
    // Nothing outside files/, nothing not attached.
    assert!(get(port, "/files/..%2Fstate.db").starts_with("HTTP/1.1 404"));
    assert!(get(port, "/files/0000000000000000-other.png").starts_with("HTTP/1.1 404"));
    // Gone from files/: 404. There and not readable (a directory in its
    // place): 500, not "no such image" (#409).
    let file = d.join("files").join(&name);
    std::fs::remove_file(&file).unwrap();
    assert!(get(port, &format!("/files/{name}")).starts_with("HTTP/1.1 404"));
    std::fs::create_dir(&file).unwrap();
    let out = get(port, &format!("/files/{name}"));
    assert!(out.starts_with("HTTP/1.1 500"), "{out}");
    assert!(out.contains("reading the image"), "{out}");
}

/// A database that a newer nomd migrated, or reindexed, with the page open
/// is refused with word to start it again (#429), a form too, which would
/// reindex it back; before, it was read by the rules of the older one. The
/// terminal says why too, a line for each request refused (#783).
#[test]
fn a_database_a_newer_nomd_changed_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    nomd(d, &db, &["init"]);
    nomd(d, &db, &["add", "Write the parser"]);
    let log = d.join("stderr.txt");
    let stderr = std::fs::File::create(&log).unwrap();
    let (_server, port) = serve_saying(d, &db, stderr.into());
    let said = || {
        let log = std::fs::read_to_string(&log).unwrap();
        log.matches("nomd web: opening the database: ").count()
    };
    let page = get(port, "/owner");
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert_eq!(said(), 0);
    let rule = get(port, "/item/1");
    let token = rule.split("name=\"token\" value=\"").nth(1).unwrap();
    let token = token.split('"').next().unwrap();
    let post = || {
        let body = format!("token={token}&id=1&text=x");
        request(
            port,
            &format!(
                "POST /owner HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: \
                 application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
    };
    let store = common::open(&db);
    let sql = |sql: &str| store.connection().execute_batch(sql).unwrap();
    let index = || -> String {
        store
            .connection()
            .query_row(
                "SELECT value FROM meta WHERE key = 'search_version'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    let (version, indexed) = (nomd_core::db::schema_version(), index());
    for (newer, back) in [
        (
            "PRAGMA user_version = 9999".to_owned(),
            format!("PRAGMA user_version = {version}"),
        ),
        (
            "UPDATE meta SET value = '9999' WHERE key = 'search_version'".to_owned(),
            format!("UPDATE meta SET value = '{indexed}' WHERE key = 'search_version'"),
        ),
    ] {
        sql(&newer);
        let (before, lines) = (index(), said());
        for out in [get(port, "/todo"), get(port, "/files/x.png"), post()] {
            assert!(out.starts_with("HTTP/1.1 500"), "{newer}: {out}");
            assert!(
                out.contains("stop nomd web (Ctrl+C) and start it again"),
                "{out}"
            );
        }
        assert_eq!(index(), before, "not reindexed back");
        assert_eq!(said(), lines + 3);
        sql(&back);
        assert!(get(port, "/todo").starts_with("HTTP/1.1 200"));
    }
}

/// Every answer, a page, a refusal or an error, carries the
/// headers that keep other sites and scripts out (#411).
#[test]
fn every_answer_carries_the_security_headers() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    nomd(d, &db, &["init"]);
    let (_server, port) = serve(d, &db);
    let host = format!("Host: 127.0.0.1:{port}\r\n");
    for (raw, status) in [
        (format!("GET / HTTP/1.1\r\n{host}\r\n"), "200"),
        (format!("HEAD / HTTP/1.1\r\n{host}\r\n"), "200"),
        (format!("GET /none HTTP/1.1\r\n{host}\r\n"), "404"),
        (format!("GET /files/none HTTP/1.1\r\n{host}\r\n"), "404"),
        (format!("PUT / HTTP/1.1\r\n{host}\r\n"), "405"),
        ("GET / HTTP/1.1\r\nHost: evil.example\r\n\r\n".into(), "403"),
    ] {
        let out = request(port, &raw);
        let (head, body) = out.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with(&format!("HTTP/1.1 {status} ")), "{head}");
        assert_eq!(body.is_empty(), raw.starts_with("HEAD"), "{raw}");
        for header in [
            "Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; \
             img-src 'self'; form-action 'self'; frame-ancestors 'none'",
            "X-Content-Type-Options: nosniff",
            "Referrer-Policy: no-referrer",
            "Cache-Control: no-store",
            "Connection: close",
        ] {
            assert!(head.lines().any(|l| l == header), "{header}: {head}");
        }
    }
}

/// Past its limit the request is refused (#401): headers past 16 KiB with
/// 431 wherever the `Host` is, a form past 256 KiB (#667: an item's body
/// goes whole in it) with 413; and the refusal arrives whole however much
/// more the client sends (the rest is read and thrown away, not left to
/// reset the connection).
#[test]
fn requests_past_their_limit_are_refused_whole() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    nomd(d, &db, &["init"]);
    let (_server, port) = serve(d, &db);
    let host = format!("Host: 127.0.0.1:{port}\r\n");
    let refused = |out: &str| {
        assert!(
            out.starts_with("HTTP/1.1 431 Request Header Fields Too Large\r\n"),
            "{out}"
        );
        assert!(out.ends_with("a cookie is sent to every port)\n"), "{out}");
    };
    for n in [17_000, 40_000, 200_000] {
        let a = "a".repeat(n);
        refused(&request(
            port,
            &format!("GET /todo HTTP/1.1\r\n{host}Cookie: {a}\r\n\r\n"),
        ));
        refused(&request(
            port,
            &format!("GET /todo HTTP/1.1\r\nCookie: {a}\r\n{host}\r\n"),
        ));
    }
    refused(&request(
        port,
        &format!("GET /{} HTTP/1.1\r\n{host}\r\n", "a".repeat(20_000)),
    ));
    // Up to the limit, served.
    let ok = format!("GET /todo HTTP/1.1\r\n{host}Cookie: \r\n\r\n");
    let a = "a".repeat(16 * 1024 - ok.len());
    let full = request(
        port,
        &format!("GET /todo HTTP/1.1\r\n{host}Cookie: {a}\r\n\r\n"),
    );
    assert!(full.starts_with("HTTP/1.1 200 OK\r\n"), "{full}");

    let form = |n: usize| {
        request(
            port,
            &format!(
                "POST /owner HTTP/1.1\r\n{host}Content-Type: \
                 application/x-www-form-urlencoded\r\nContent-Length: {n}\r\n\r\n{}",
                "a".repeat(n)
            ),
        )
    };
    // Past 16 KiB, a form is read (and refused for its token).
    let read = form(20_000);
    assert!(read.starts_with("HTTP/1.1 403 Forbidden\r\n"), "{read}");
    let large = form(300_000);
    assert!(
        large.starts_with("HTTP/1.1 413 Content Too Large\r\n"),
        "{large}"
    );
    assert!(large.ends_with("the form passes 256 KiB\n"), "{large}");
    // A length past what a number holds is too large, and one that is no
    // number is refused, not read as an empty form (#618).
    for (length, answer) in [
        (
            "99999999999999999999999",
            "HTTP/1.1 413 Content Too Large\r\n",
        ),
        ("12x", "HTTP/1.1 400 Bad Request\r\n"),
    ] {
        let out = request(
            port,
            &format!(
                "POST /owner HTTP/1.1\r\n{host}Content-Length: {length}\r\n\r\n{}",
                "a".repeat(100_000)
            ),
        );
        assert!(out.starts_with(answer), "{out}");
    }
    // A HEAD is refused with the headers alone (#618).
    let head = request(
        port,
        &format!(
            "HEAD /todo HTTP/1.1\r\n{host}Cookie: {}\r\n\r\n",
            "a".repeat(40_000)
        ),
    );
    assert!(head.starts_with("HTTP/1.1 431 "), "{head}");
    assert!(head.ends_with("\r\n\r\n"), "{head}");
    // The headers' end not sent before the client stops: 400.
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(format!("GET /todo HTTP/1.1\r\n{host}").as_bytes())
        .unwrap();
    s.shutdown(std::net::Shutdown::Write).unwrap();
    let mut cut = String::new();
    s.read_to_string(&mut cut).unwrap();
    assert!(cut.starts_with("HTTP/1.1 400 Bad Request\r\n"), "{cut}");
}

/// A byte that is not UTF-8 gets an answer (#402): before, the connection
/// closed with none, and a cookie in Latin-1 that another server on
/// localhost set (cookies are sent to every port) left every page blank.
#[test]
fn bytes_that_are_not_utf8_get_an_answer() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    nomd(d, &db, &["init"]);
    let (_server, port) = serve(d, &db);
    let host = format!("Host: 127.0.0.1:{port}\r\n");
    let raw = |parts: &[&[u8]]| parts.concat();

    let cookie = request_bytes(
        port,
        &raw(&[
            b"GET /todo HTTP/1.1\r\n",
            host.as_bytes(),
            b"Cookie: nome=Jo\xe3o\r\n\r\n",
        ]),
    );
    assert!(cookie.starts_with("HTTP/1.1 200 OK\r\n"), "{cookie}");
    let target = request_bytes(
        port,
        &raw(&[b"GET /\xff HTTP/1.1\r\n", host.as_bytes(), b"\r\n"]),
    );
    assert!(
        target.starts_with("HTTP/1.1 400 Bad Request\r\n"),
        "{target}"
    );
    assert!(target.ends_with("is not UTF-8 (a link's address goes percent-encoded)\n"));
    let foreign = request_bytes(
        port,
        &raw(&[
            b"GET /todo HTTP/1.1\r\nHost: 127.0.0.1:",
            port.to_string().as_bytes(),
            b"\xff\r\n\r\n",
        ]),
    );
    assert!(
        foreign.starts_with("HTTP/1.1 403 Forbidden\r\n"),
        "{foreign}"
    );
}

/// #838: the times of a review round are local on the command line and on
/// its pages, as every other (decision #51), not the stored UTC. The
/// summary keeps UTC: its text is for a note.
#[test]
fn a_rounds_times_are_local() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let nomd = |args: &[&str]| nomd(d, &db, args);
    let stored = regex::Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ").unwrap();
    let local = |text: &str, before: &str| {
        let shown = regex::Regex::new(&format!(r"{before} \d{{4}}-\d\d-\d\d \d\d:\d\d\b")).unwrap();
        assert!(shown.is_match(text), "{before}: {text}");
        assert!(!stored.is_match(text), "{text}");
    };
    nomd(&["init"]);
    nomd(&["add", "Review the parser"]);
    nomd(&["round", "open", "--for", "1"]);
    std::fs::write(
        d.join("found.json"),
        r#"[{"title": "Lexer drops the final token"}]"#,
    )
    .unwrap();
    nomd(&["round", "add", "1", "--input", "found.json"]);
    nomd(&["round", "batch", "1"]);
    nomd(&["round", "next", "1", "--as", "checker"]);
    let status = nomd(&["round", "status", "1"]);
    local(&status, "opened");
    local(&status, "held by checker since");
    nomd(&["round", "verdict", "C1", "refuted", "--as", "checker"]);
    let shown = nomd(&["round", "show", "C1"]);
    local(&shown, r"found by \S+ at");
    local(&shown, "verdict: refuted by checker at");
    nomd(&["round", "close", "1"]);
    local(&nomd(&["round", "ls"]), "closed");
    assert!(stored.is_match(&nomd(&["round", "summary", "1"])));

    let (_server, port) = serve(d, &db);
    local(&get(port, "/rounds"), "closed");
    local(&get(port, "/round/1"), "opened");
}
