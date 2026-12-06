//! `nomd web` through the binary: a real server on a free port.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};

fn nomd(dir: &Path, db: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_nomd"))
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

    let mut child = Command::new(env!("CARGO_BIN_EXE_nomd"))
        // Inside a Claude Code session the page still joins none.
        .env("CLAUDE_CODE_SESSION_ID", "web-test")
        .args(["web", "--port", "0"])
        .current_dir(d)
        .env("NOMD_DB", &db)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let _server = Server(child);
    let mut line = String::new();
    BufReader::new(stdout).read_line(&mut line).unwrap();
    let port: u16 = line
        .split("127.0.0.1:")
        .nth(1)
        .and_then(|r| r.split('/').next())
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("no port in {line:?}"));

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
