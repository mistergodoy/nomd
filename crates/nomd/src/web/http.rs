//! The HTTP side: a connection read and answered, one thread each.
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

use std::io::{BufRead, BufReader, Read, Take, Write};
use std::net::{Shutdown, TcpStream};
use std::time::{Duration, Instant};

use super::form::post;
use super::{Page, Writes, answer, read};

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

/// The headers a request is answered by.
#[derive(Debug, Default)]
pub(super) struct Headers {
    pub(super) host: Option<String>,
    pub(super) origin: Option<String>,
    pub(super) fetch_site: Option<String>,
    pub(super) content_type: Option<String>,
    /// As it was sent: [`body_len`] reads it.
    pub(super) content_length: Option<String>,
}

pub(super) fn handle(writes: &Writes, stream: &TcpStream, port: u16) -> std::io::Result<()> {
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

pub(super) fn host_ok(host: Option<&str>, port: u16) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::{Ipv4Addr, TcpListener};

    use crate::web::tests::store;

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
}
