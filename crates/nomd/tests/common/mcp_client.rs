//! An MCP client (JSON-RPC over stdio), as an agent host is one: starts a
//! `nomd mcp`, sends it messages, one a line, and reads its answers. The tests
//! that talk to a server take it by its path, and add to it the calls they
//! make.

// Each test binary uses its own part of it.
#![allow(dead_code)]

use std::io::{BufRead as _, BufReader, Write as _};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};

pub struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
    /// What came while [`Client::request`] waited for another answer.
    pub skipped: Vec<Value>,
}

impl Client {
    /// The server `cmd` runs, with nothing said to it yet.
    pub fn of(cmd: &mut Command) -> Self {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
            next_id: 1,
            skipped: Vec::new(),
        }
    }

    /// The id of the server's process.
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn send(&mut self, msg: &Value) {
        writeln!(self.stdin, "{msg}").unwrap();
        self.stdin.flush().unwrap();
    }

    /// Sends a request and returns its response, skipping notifications.
    pub fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        self.response(id)
    }

    /// The response to request `id`, sent before.
    pub fn response(&mut self, id: i64) -> Value {
        loop {
            let mut line = String::new();
            assert!(
                self.stdout.read_line(&mut line).unwrap() > 0,
                "server closed stdout"
            );
            let msg: Value = serde_json::from_str(&line)
                .unwrap_or_else(|e| panic!("stdout is not JSON-RPC ({e}): {line}"));
            if msg["id"] == json!(id) {
                return msg;
            }
            self.skipped.push(msg);
        }
    }

    /// The `initialize` handshake, as every client starts. Returns the
    /// server's answer.
    pub fn initialize(&mut self) -> Value {
        let answer = self.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "nomd-test", "version": "0"}
            }),
        );
        self.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        answer
    }

    /// Its stdin closed, as by a client that goes: the server stops on its
    /// own.
    pub fn close(self) {
        let status = self.hang_up().wait().unwrap();
        assert!(status.success(), "nomd mcp exited with {status}");
    }

    /// As [`Client::close`], without waiting: the process, to wait for.
    pub fn hang_up(self) -> Child {
        drop(self.stdin);
        self.child
    }

    /// Stops the server without closing its stdin, as a client that kills
    /// it does (or a crash): nothing of the server's runs at the end.
    pub fn kill(mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

/// What a tool answered in `resp`: (is_error, text).
pub fn answered(resp: &Value) -> (bool, String) {
    let result = &resp["result"];
    assert!(result.is_object(), "protocol error: {resp}");
    let Some(text) = result["content"][0]["text"].as_str() else {
        panic!("no text: {resp}");
    };
    (
        result["isError"].as_bool().unwrap_or(false),
        text.to_owned(),
    )
}
