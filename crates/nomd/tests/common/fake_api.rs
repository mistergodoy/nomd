//! A fake of a model's API, on a port of this machine: Jev's, for the tests of
//! the judges, and Anthropic's, for those of `nomd calibrate`. The integration
//! tests and the unit tests of the binary take it by its path.

// Each test binary uses its own part of it.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// A request as it came: its first line and headers, and its body.
pub struct Request {
    pub head: String,
    pub body: String,
}

impl Request {
    /// The one on `stream`; an error if the client goes before its end.
    pub fn read(stream: &TcpStream) -> std::io::Result<Self> {
        let mut reader = BufReader::new(stream);
        let (mut head, mut length) = (String::new(), 0);
        while !head.ends_with("\r\n\r\n") {
            let start = head.len();
            if reader.read_line(&mut head)? == 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            let line = head[start..].to_ascii_lowercase();
            if let Some(v) = line.strip_prefix("content-length:") {
                length = v.trim().parse().expect("a length");
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body)?;
        let body = String::from_utf8(body).expect("a body in UTF-8");
        Ok(Self { head, body })
    }
}

/// Answers the request on `stream` with `status` and `body`, whole (#748):
/// written in pieces, since one write of megabytes may find no room in the
/// system's buffers under load, and closed only once the client has read
/// it and gone, since a reset drops what it has not read. Either left it
/// with a piece of the answer (ureq's "Peer disconnected"). A client gone
/// before, killed by its test, is no failure.
pub fn respond(mut stream: &TcpStream, status: &str, body: &str) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    for piece in std::iter::once(head.as_bytes()).chain(body.as_bytes().chunks(16 * 1024)) {
        if let Err(e) = stream.write_all(piece) {
            eprintln!("the fake API could not write its answer: {e}");
            return;
        }
    }
    let _ = stream.shutdown(Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.read_to_end(&mut Vec::new());
}

/// A port that nothing reads yet, and the URL a test gives nomd for it.
pub fn listen() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/systemone", listener.local_addr().unwrap());
    (listener, url)
}

/// Answers one request with `status` and `body`, and stops listening. The
/// thread returns the request.
pub fn serve_once(status: &'static str, body: impl Into<String>) -> (String, JoinHandle<Request>) {
    let (listener, url) = listen();
    let body = body.into();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let request = Request::read(&stream).unwrap();
        respond(&stream, status, &body);
        request
    });
    (url, server)
}

/// Answers each request, one at a time, with the status and the body `answer`
/// has for it.
pub fn serve(
    mut answer: impl FnMut(&Request) -> (&'static str, String) + Send + 'static,
) -> String {
    let (listener, url) = listen();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            // A client gone in the middle, killed by its test, is no failure.
            let Ok(stream) = stream else { continue };
            let Ok(request) = Request::read(&stream) else {
                continue;
            };
            let (status, body) = answer(&request);
            respond(&stream, status, &body);
        }
    });
    url
}

/// The body of each request a fake got, in order, there before its answer
/// goes.
pub type Got = Arc<Mutex<Vec<String>>>;

/// [`serve`], with what it got.
pub fn serve_recorded(
    mut answer: impl FnMut(&Request) -> (&'static str, String) + Send + 'static,
) -> (String, Got) {
    let got = Got::default();
    let kept = Arc::clone(&got);
    let url = serve(move |request| {
        kept.lock().unwrap().push(request.body.clone());
        answer(request)
    });
    (url, got)
}

/// Answers every request with `body`, with what it got.
pub fn serve_always(body: impl Into<String>) -> (String, Got) {
    let body = body.into();
    serve_recorded(move |_| ("200 OK", body.clone()))
}
