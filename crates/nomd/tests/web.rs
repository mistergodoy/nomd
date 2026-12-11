//! `nomd web` through the binary: a real server on a free port.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};

fn nomd(dir: &Path, db: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_nomd"))
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env("NOMD_KIND_JUDGE", "off")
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
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(raw.as_bytes()).unwrap();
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
    let mut child = Command::new(env!("CARGO_BIN_EXE_nomd"))
        // Inside a Claude Code session the page still joins none.
        .env("CLAUDE_CODE_SESSION_ID", "web-test")
        .args(["web", "--port", "0"])
        .current_dir(d)
        .env("NOMD_DB", db)
        .stdout(Stdio::piped())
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
    let svg = Command::new(env!("CARGO_BIN_EXE_nomd"))
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env("NOMD_KIND_JUDGE", "off")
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
}
