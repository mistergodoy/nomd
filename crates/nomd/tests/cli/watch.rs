//! `nomd watch` (#497), which waits for a change and says it.

use super::*;

/// `nomd watch` running (#497): its output line by line, killed at the end
/// of the test.
struct Watch {
    child: std::process::Child,
    lines: std::sync::mpsc::Receiver<String>,
}

impl Watch {
    /// Started and waiting: it says so on stderr.
    fn start(dir: &Path, db: &Path, args: &[&str]) -> Self {
        use std::io::{BufRead, BufReader};
        use std::process::Stdio;
        let mut child = common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .arg("watch")
            .args(args)
            .current_dir(dir)
            .env("NOMD_DB", db)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut waiting = String::new();
        BufReader::new(child.stderr.take().unwrap())
            .read_line(&mut waiting)
            .unwrap();
        assert!(waiting.starts_with("nomd: waiting for"), "{waiting}");
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let (tx, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self { child, lines }
    }

    fn line(&self) -> String {
        self.lines
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("a line of nomd watch")
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn watch_waits_for_an_item_to_close() {
    let (dir, db) = new_project();
    let d = dir.path();
    // Done directly, with no review (#903).
    ok(d, &db, &["review", "off"]);
    ok(d, &db, &["add", "Write the parser"]);
    ok(d, &db, &["add", "Drop the lexer"]);

    let mut watch = Watch::start(d, &db, &["--item", "1"]);
    // Started is not closed: the first line is the conclusion.
    ok(d, &db, &["start", "1"]);
    let done = ["status", "1", "done", "--summary", "grammar written"];
    ok(d, &db, &[&done[..], &["--no-notes", "none"]].concat());
    assert_eq!(watch.line(), "#1 done: Write the parser");
    assert_eq!(watch.line(), "Done: grammar written");
    assert!(watch.child.wait().unwrap().success());

    // Already closed: at once. Discarded counts, with why.
    ok(
        d,
        &db,
        &["status", "2", "discarded", "--reason", "not needed"],
    );
    let out = ok(d, &db, &["watch", "--item", "2"]);
    assert!(
        out.starts_with("#2 discarded: Drop the lexer\nwhy discarded: not needed\n"),
        "{out}"
    );
    assert!(!nomd(d, &db, &["watch", "--item", "9"]).status.success());
    // One target, and --since only with a topic.
    for args in [
        &["watch"][..],
        &["watch", "--item", "2", "--topic", "x"],
        &["watch", "--item", "2", "--since", "1"],
        &["watch", "--topic", "nothing-like-it"],
    ] {
        assert!(!nomd(d, &db, args).status.success(), "{args:?}");
    }
}

#[test]
fn watch_prints_what_enters_a_topic() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(
        d,
        &db,
        &[
            "topic",
            "add",
            "upload",
            "Sending files to the server and retries",
            "--seen",
            "1",
        ],
    );
    ok(d, &db, &["add", "Before the watch", "--tag", "upload"]);

    let watch = Watch::start(d, &db, &["--topic", "upload"]);
    ok(d, &db, &["add", "Retry on 503", "--tag", "upload"]);
    let line = watch.line();
    assert!(
        line.starts_with("#2 ") && line.contains("Retry on 503"),
        "{line}"
    );
    let since = line
        .rsplit_once("(--since ")
        .unwrap()
        .1
        .trim_end_matches(')');
    drop(watch);

    // What entered while no one watched comes first in the next one.
    ok(d, &db, &["add", "Tagged later"]);
    ok(d, &db, &["tag", "3", "--add", "upload"]);
    let watch = Watch::start(d, &db, &["--topic", "upload", "--since", since]);
    let line = watch.line();
    assert!(line.starts_with("#3 "), "{line}");
}
