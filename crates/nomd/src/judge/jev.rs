//! Jev, TypeSafe AI's decision model, over its System One API: what the
//! judges that ask it share.
//!
//! A request holds a `state` and the questions about it: a `choice` among
//! options, or a `noul` (yes/no). Jev answers with probabilities; what
//! counts is each judge's to say.
//!
//! `TYPESAFE_API_KEY` is the key (the name TypeSafe's SDKs read). The model
//! and the endpoint are the defaults here unless the judge's own variables
//! give others.

use std::time::{Duration, Instant};

use nomd_core::secrets::mask_cut_with;
use serde_json::Value;

const URL: &str = "https://api.typesafe.ai/v1/systemone";
pub(crate) const DEFAULT_MODEL: &str = "jev-latest";
/// Why the environment gives no [`Client`].
pub(crate) const KEY_MISSING: &str = "TYPESAFE_API_KEY is not set";

/// `TYPESAFE_API_KEY`, if it is set and not blank.
pub(crate) fn key() -> Option<String> {
    let key = std::env::var("TYPESAFE_API_KEY").ok()?;
    let key = key.trim();
    (!key.is_empty()).then(|| key.to_owned())
}

/// Jev, as one judge asks it.
pub(crate) struct Client {
    pub(crate) key: String,
    pub(crate) model: String,
    pub(crate) url: String,
}

impl Client {
    /// With the key of the environment, `None` without it; `model`, or the
    /// default one; and the endpoint the variable `url` names, or the API's.
    pub(crate) fn from_env(model: Option<String>, url: &str) -> Option<Self> {
        Some(Self {
            key: key()?,
            model: model.unwrap_or_else(|| DEFAULT_MODEL.to_owned()),
            url: std::env::var(url).unwrap_or_else(|_| URL.to_owned()),
        })
    }

    /// Jev's reply to `request` ([`post`]), which [`answers`] reads.
    pub(crate) fn ask(&self, request: &Value, timeout: Duration) -> Result<Value, String> {
        post(&self.url, &self.key, request, timeout)
    }
}

/// The answers in a `reply` of Jev's, by question.
pub(crate) fn answers(reply: &Value) -> Result<&Value, String> {
    reply
        .get("answers")
        .ok_or_else(|| "Jev's answer has no 'answers'".to_owned())
}

/// What was chosen in the `choice` question `name`, and how sure Jev is of
/// it: the probability of the choice, or else the answer's `confidence`.
/// None when it gave neither: that is not a 0 (#782).
pub(crate) fn choice<'a>(answers: &'a Value, name: &str) -> Result<(&'a str, Option<f64>), String> {
    let answer = &answers[name];
    let choice = answer["choice"]
        .as_str()
        .ok_or_else(|| format!("Jev's answer has no choice for {name}"))?;
    let p = answer["probabilities"][choice]
        .as_f64()
        .or_else(|| answer["confidence"].as_f64());
    Ok((choice, p))
}

/// The probability of a yes to the `noul` question `name`, if it was
/// answered.
pub(crate) fn noul(answers: &Value, name: &str) -> Option<f64> {
    answers[name]["noul"].as_f64()
}

/// How much of a choice that is none of the options its error quotes.
const CHOICE_CHARS: usize = 100;

/// The error for a `choice` that is none of the `what`s Jev was offered,
/// quoted masked ([`shown`]), the `key` it was asked with included (#691,
/// the review of e8c3a09: an answer of 200 that echoed a short key as the
/// choice put it in the error as it was), and only its start. Masked first
/// and quoted then: quoted first, its own quotes come escaped (`\"`), and a
/// password in them no longer reads as one (the review of 396484c).
pub(crate) fn unknown_choice(what: &str, choice: &str, key: &str) -> String {
    let shown = shown(choice, key, CHOICE_CHARS);
    format!("Jev chose an unknown {what} {shown:?}")
}

/// The wait before the one retry after a 429 or a 529.
const RETRY_WAIT: Duration = Duration::from_secs(1);

/// POSTs a request to the System One API; retries once on 429 (rate limit) and
/// 529 (overloaded), as TypeSafe asks.
///
/// `timeout` is the whole call's, the retry included (#388): the retry
/// gets only what the first try left, and is made only when, after the
/// wait, more than the wait itself is left. The message hook relies on
/// it: Claude Code kills the hook at its own limit (#265).
///
/// The key goes as it is, whatever its length: an endpoint of one's own
/// (`NOMD_JUDGE_URL` and the like) may take one TypeSafe would not; one on
/// this machine is called without the environment's proxy ([`local`]) (#691,
/// the review of 2a26637). An error keeps what the API answered with the
/// key masked, as it is and as JSON writes it ([`shown`]).
fn post(url: &str, key: &str, body: &Value, timeout: Duration) -> Result<Value, String> {
    post_waiting(url, key, body, timeout, RETRY_WAIT)
}

/// [`post`] with the wait before the retry given (tests).
fn post_waiting(
    url: &str,
    key: &str,
    body: &Value,
    timeout: Duration,
    retry_wait: Duration,
) -> Result<Value, String> {
    let deadline = Instant::now() + timeout;
    let mut config = ureq::Agent::config_builder().http_status_as_error(false);
    if local(url) {
        config = config.proxy(None);
    }
    let agent: ureq::Agent = config.build().into();
    let body = body.to_string();
    let auth = format!("Bearer {key}");
    let mut attempt = 0;
    loop {
        attempt += 1;
        let left = deadline.saturating_duration_since(Instant::now());
        let mut resp = agent
            .post(url)
            .config()
            .timeout_global(Some(left))
            .build()
            .header("Authorization", auth.as_str())
            .header("Content-Type", "application/json")
            .send(body.as_str())
            .map_err(|e| format!("calling Jev: {e}"))?;
        let status = resp.status().as_u16();
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("reading Jev's answer: {e}"))?;
        match status {
            200 => {
                return serde_json::from_str(&text)
                    .map_err(|e| format!("unreadable answer from Jev: {e}"));
            }
            429 | 529
                if attempt == 1
                    && deadline.saturating_duration_since(Instant::now()) > retry_wait * 2 =>
            {
                std::thread::sleep(retry_wait)
            }
            401 => {
                return Err("TypeSafe refused the key (401): check TYPESAFE_API_KEY".to_owned());
            }
            // What the API said, in one line, with its secrets and the key
            // masked (#691): an error's body may echo the request, the key
            // with it, and the callers keep the error (a return's history,
            // a note). Only its start is read ([`shown`]).
            _ => {
                let tail = shown(text.trim(), key, ERROR_CHARS);
                return Err(format!("Jev answered {status}: {tail}"));
            }
        }
    }
}

/// Whether `url` is on this machine. The proxy ureq takes from the
/// environment (`HTTP_PROXY`, `ALL_PROXY`) does not reach it: the call would
/// go to the proxy's own loopback (#393).
pub(crate) fn local(url: &str) -> bool {
    let Ok(uri) = url.parse::<ureq::http::Uri>() else {
        return false;
    };
    let host = uri.host().unwrap_or_default();
    host.eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// How many characters of an error's body go into the error.
const ERROR_CHARS: usize = 200;

/// What a masked TypeSafe key becomes: `[secret: the TypeSafe API key]`.
const KEY_KIND: &str = "the TypeSafe API key";

/// What Jev answered, as an error keeps it (#691): its first `max`
/// characters in one line, with its secrets and the TypeSafe key masked.
/// The key has no shape the detector knows, and may not look random
/// enough: a server's error that echoes the request echoes it (the review
/// of 7c6645a). It is masked in the text as it came, with the secrets
/// around it, so a password that starts with it is masked whole (the
/// review of 396484c); and only the start of a text of any size is read
/// (masking all of it held a return past its time). It is masked as JSON
/// writes it in a string too, a `\` of it doubled (the review of e8c3a09).
/// A short key is masked too, inside the words it is part of (the review
/// of 396484c: it was left as it was): what is around it in them is the
/// server's text, not the key. But one of fewer than 4 characters only
/// where it stands apart, not between letters or digits (the `n` of a line
/// break the JSON writes `\n` is none: the review of df63ddd): so short,
/// it is in the server's words by chance, and masked in each of them (one
/// letter, at each time it is written) the error is masks before the cut
/// (the review of e8c3a09; `secrets::mask_cut_with`). An empty key, or one
/// of spaces only, masks nothing more.
fn shown(text: &str, key: &str, max: usize) -> String {
    mask_cut_with(text, max, key.trim(), KEY_KIND)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Reads one HTTP request: head and body.
    fn read_request(stream: &TcpStream) -> String {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut head = String::new();
        let mut length = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = v.trim().parse().unwrap();
            }
            head.push_str(&line);
            if line == "\r\n" {
                break;
            }
        }
        let mut req = vec![0; length];
        reader.read_exact(&mut req).unwrap();
        head + &String::from_utf8(req).unwrap()
    }

    /// The whole answer (#748): in pieces, since one write of megabytes may
    /// find no room in the system's buffers under load, and closed only
    /// once the client has gone, since a reset drops what it has not read.
    fn respond(mut stream: &TcpStream, status: &str, body: &str) {
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes()).unwrap();
        for piece in body.as_bytes().chunks(16 * 1024) {
            stream.write_all(piece).unwrap();
        }
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = stream.read_to_end(&mut Vec::new());
    }

    /// Serves one HTTP response; the thread returns the request it got. The
    /// tests of the judges that ask Jev use it too.
    pub(crate) fn serve(
        status: &'static str,
        body: String,
    ) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1/systemone", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let req = read_request(&stream);
            respond(&stream, status, &body);
            req
        });
        (url, handle)
    }

    /// What the scripted server does with a request.
    enum Step {
        /// Answers with this status, after a while.
        Answer(Duration, &'static str),
        /// Never answers: waits until the client gives up.
        Hang,
    }

    /// Serves one connection per step, in order, then stops listening;
    /// counts the requests it read.
    fn serve_steps(steps: Vec<Step>) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1/systemone", listener.local_addr().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&count);
        std::thread::spawn(move || {
            for step in steps {
                let (stream, _) = listener.accept().unwrap();
                read_request(&stream);
                seen.fetch_add(1, Ordering::SeqCst);
                match step {
                    Step::Answer(after, status) => {
                        std::thread::sleep(after);
                        respond(&stream, status, r#"{"answers":{}}"#);
                    }
                    Step::Hang => {
                        let _ = (&stream).read_to_end(&mut Vec::new());
                    }
                }
            }
        });
        (url, count)
    }

    const BUSY: &str = "529 Site Overloaded";

    #[test]
    fn a_busy_api_is_tried_once_more() {
        let (url, count) = serve_steps(vec![
            Step::Answer(Duration::ZERO, BUSY),
            Step::Answer(Duration::ZERO, "200 OK"),
        ]);
        let answer = post_waiting(
            &url,
            "test-key",
            &json!({}),
            Duration::from_secs(10),
            Duration::from_millis(50),
        )
        .unwrap();
        assert_eq!(answer, json!({"answers": {}}));
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    /// #393: busy again at the retry, the error says so: there is no third
    /// try. An answer of 200 that is not JSON is an error too.
    #[test]
    fn a_second_busy_answer_and_an_unreadable_one_are_errors() {
        for status in ["429 Too Many Requests", BUSY] {
            let (url, count) = serve_steps(vec![
                Step::Answer(Duration::ZERO, status),
                Step::Answer(Duration::ZERO, status),
                Step::Answer(Duration::ZERO, "200 OK"),
            ]);
            let e = post_waiting(
                &url,
                "test-key",
                &json!({}),
                Duration::from_secs(10),
                Duration::from_millis(50),
            )
            .unwrap_err();
            assert!(
                e.starts_with(&format!("Jev answered {}", &status[..3])),
                "{e}"
            );
            assert_eq!(count.load(Ordering::SeqCst), 2, "{status}");
        }
        let (url, server) = serve("200 OK", "<html>maintenance</html>".into());
        let e = post(&url, "test-key", &json!({}), Duration::from_secs(10)).unwrap_err();
        server.join().unwrap();
        assert!(e.starts_with("unreadable answer from Jev"), "{e}");
    }

    #[test]
    fn only_an_endpoint_on_this_machine_is_local() {
        for url in [
            "http://127.0.0.1:8080/v1",
            "http://localhost/v1",
            "http://[::1]:80/v1",
        ] {
            assert!(local(url), "{url}");
        }
        for url in [
            URL,
            "http://127.0.0.1.example.com/",
            "http://10.0.0.1/",
            "no url",
        ] {
            assert!(!local(url), "{url}");
        }
    }

    /// #388: the retry gets what the first try left, not the whole limit
    /// again (3 s + 0.2 s + 8 s then). Seconds of room on each side, for a
    /// loaded machine (#755).
    #[test]
    fn the_retry_gets_only_what_is_left_of_the_limit() {
        let (url, count) =
            serve_steps(vec![Step::Answer(Duration::from_secs(3), BUSY), Step::Hang]);
        let start = Instant::now();
        let e = post_waiting(
            &url,
            "test-key",
            &json!({}),
            Duration::from_secs(8),
            Duration::from_millis(200),
        )
        .unwrap_err();
        let took = start.elapsed();
        assert!(e.starts_with("calling Jev"), "{e}");
        assert_eq!(count.load(Ordering::SeqCst), 2, "tried again");
        assert!(took < Duration::from_secs(11), "{took:?}");
    }

    /// #388: no retry when the wait would leave no time for it: here what
    /// the first try left is under twice the wait, and the whole limit is
    /// over it. The answer has most of the limit to come in (#755).
    #[test]
    fn no_retry_when_the_limit_has_no_room_for_it() {
        let (url, count) = serve_steps(vec![Step::Answer(Duration::from_secs(1), BUSY)]);
        let e = post_waiting(
            &url,
            "test-key",
            &json!({}),
            Duration::from_secs(30),
            Duration::from_millis(14_800),
        )
        .unwrap_err();
        assert!(e.starts_with("Jev answered 529"), "{e}");
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    /// #691, the review of 919dece: an error's body (which may echo the
    /// request) goes into the error in one line, its secrets masked whole
    /// before the cut, since callers keep it (a return's history, a note).
    #[test]
    fn an_errors_body_is_masked_in_one_line() {
        const KEY: &str = "ghp_0123456789abcdefghijABCDEFGHIJ012345";
        let (url, server) = serve(
            "500 Internal Server Error",
            format!("{{\"detail\": \"bad\\n\",\n \"input\": \"{KEY}\"}}"),
        );
        let e = post(&url, "test-key", &json!({}), Duration::from_secs(10)).unwrap_err();
        server.join().unwrap();
        assert_eq!(
            e,
            "Jev answered 500: {\"detail\": \"bad\\n\", \"input\": \"[secret: a GitHub token]\"}"
        );
        // A key across the cut is masked whole, not cut into a piece
        // that no longer reads as one.
        let (url, server) = serve(
            "500 Internal Server Error",
            format!("{} {KEY}", "x".repeat(190)),
        );
        let e = post(&url, "test-key", &json!({}), Duration::from_secs(10)).unwrap_err();
        server.join().unwrap();
        assert!(!e.contains("ghp_"), "{e}");
        assert!(e.ends_with(" [secret: …"), "{e}");
    }

    /// #691, the review of 7c6645a: an error that echoes the request
    /// echoes the key it was sent with, which has no shape the detector
    /// knows: it is masked, before the cut.
    #[test]
    fn an_error_that_echoes_the_key_does_not_hold_it() {
        const KEY: &str = "tsk-riverstone-meadowlark-quartz-91";
        assert!(
            nomd_core::secrets::scan(KEY).is_empty(),
            "the detector does not read it as a secret"
        );
        let (url, server) = serve(
            "500 Internal Server Error",
            format!(
                "{{\"error\": \"upstream failed\",\n \"headers\": {{\"authorization\": \"Bearer \
                 {KEY}\"}}}}"
            ),
        );
        let e = post(&url, KEY, &json!({}), Duration::from_secs(10)).unwrap_err();
        server.join().unwrap();
        assert_eq!(
            e,
            "Jev answered 500: {\"error\": \"upstream failed\", \"headers\": {\"authorization\": \
             \"Bearer [secret: the TypeSafe API key]\"}}"
        );
        // Across the cut too: masked whole first.
        let (url, server) = serve(
            "500 Internal Server Error",
            format!("{} {KEY} {KEY}", "x".repeat(190)),
        );
        let e = post(&url, KEY, &json!({}), Duration::from_secs(10)).unwrap_err();
        server.join().unwrap();
        assert!(!e.contains("riverstone"), "{e}");
        assert!(e.ends_with(" [secret: …"), "{e}");
        // Text without the key comes back as it is, in one line.
        assert_eq!(
            shown("nothing of\n it here", KEY, 200),
            "nothing of it here"
        );
    }

    /// #691, the review of 396484c: masking the key first left the rest of
    /// a password that began with it as text after a mask, which is not
    /// masked again: the key is masked with the secrets around it, and the
    /// password goes whole.
    #[test]
    fn a_password_that_starts_with_the_key_is_masked_whole() {
        const KEY: &str = "tsk-riverstone-meadowlark-quartz-91";
        let (url, server) = serve(
            "500 Internal Server Error",
            format!("{{\"echo\": {{\"password\": \"{KEY}hunter22\"}}, \"auth\": \"{KEY}\"}}"),
        );
        let e = post(&url, KEY, &json!({}), Duration::from_secs(10)).unwrap_err();
        server.join().unwrap();
        assert_eq!(
            e,
            "Jev answered 500: {\"echo\": {\"password\": \"[secret: a password or token assigned \
             to a name]\"}, \"auth\": \"[secret: the TypeSafe API key]\"}"
        );
        for text in [
            format!("password={KEY}hunter22"),
            format!("password: {KEY}-hunter22"),
            format!("{{\"token\": \"hunter22{KEY}\"}}"),
        ] {
            let e = shown(&text, KEY, 200);
            assert!(
                !e.contains("hunter22") && !e.contains("riverstone"),
                "{text}: {e}"
            );
        }
    }

    /// #691, the review of 2a26637: a key of fewer than 8 characters was
    /// refused before any request, by every judge, and an endpoint of one's
    /// own that took a shorter one stopped judging. Any key is sent; one
    /// that an error echoes is masked where it is, a short one too, inside
    /// the words it is part of (the review of 396484c: it was left as it
    /// was), from 4 characters on (shorter, where it stands apart:
    /// `a_key_of_a_character_leaves_the_error_readable`).
    #[test]
    fn a_short_key_is_sent_and_masked_where_it_is_echoed() {
        let k = "[secret: the TypeSafe API key]";
        for key in ["k9", "abc1234", "x"] {
            let (url, server) = serve(
                "500 Internal Server Error",
                format!("bad key {key}, as in Bearer {key}!"),
            );
            let e = post(&url, key, &json!({}), Duration::from_secs(10)).unwrap_err();
            let req = server.join().unwrap();
            assert!(req.contains(&format!("Bearer {key}\r\n")), "{key}: {req}");
            assert_eq!(
                e,
                format!("Jev answered 500: bad key {k}, as in Bearer {k}!"),
                "{key}"
            );
        }
        // Inside a word of the server's: what is around it stays.
        assert_eq!(
            shown("tokenabc1234ok", "abc1234", 200),
            format!("token{k}ok")
        );
        assert_eq!(
            shown("Bearer abc1234abc1234!", "abc1234", 200),
            format!("Bearer {k}{k}!")
        );
    }

    /// #691, the review of e8c3a09: the body of an error was masked as raw
    /// text, and an echo of the key in JSON, which doubles a `\` of it, went
    /// as it was. It is masked as JSON writes it too.
    #[test]
    fn an_echo_of_the_key_in_json_is_masked() {
        let k = "[secret: the TypeSafe API key]";
        for key in [r"k\9", r"tsk\riverstone/91", r#"tsk"river"#] {
            let (url, server) = serve(
                "500 Internal Server Error",
                json!({"error": "bad key", "auth": format!("Bearer {key}")}).to_string(),
            );
            let e = post(&url, key, &json!({}), Duration::from_secs(10)).unwrap_err();
            server.join().unwrap();
            assert_eq!(
                e,
                format!(r#"Jev answered 500: {{"error":"bad key","auth":"Bearer {k}"}}"#),
                "{key}"
            );
        }
        // `/` written `\/`, as PHP writes it.
        assert_eq!(
            shown(
                r#"{"auth": "tsk\\riverstone\/91"}"#,
                r"tsk\riverstone/91",
                200
            ),
            format!(r#"{{"auth": "{k}"}}"#)
        );
    }

    /// #691, the review of e8c3a09: a key of one character was masked at
    /// each time the letter was written, and the error was masks before the
    /// cut of 200, what the server said lost. A key of fewer than 4
    /// characters is masked only where it stands apart. An empty key masks
    /// nothing more (the same review: it was not checked).
    #[test]
    fn a_key_of_a_character_leaves_the_error_readable() {
        let k = "[secret: the TypeSafe API key]";
        let (url, server) = serve(
            "422 Unprocessable Entity",
            r#"{"detail": "a value is missing at state.title, a string is expected", "key": "a"}"#
                .into(),
        );
        let e = post(&url, "a", &json!({}), Duration::from_secs(10)).unwrap_err();
        server.join().unwrap();
        assert_eq!(
            e,
            format!(
                r#"Jev answered 422: {{"detail": "{k} value is missing at state.title, {k} string is expected", "key": "{k}"}}"#
            )
        );
        // Empty, or spaces only: nothing more masked, the detector's
        // secrets still.
        for key in ["", "  "] {
            assert_eq!(
                shown("a value is missing, password=hunter22", key, 200),
                "a value is missing, password=[secret: a password or token assigned to a name]",
                "{key:?}"
            );
        }
        let (url, server) = serve("500 Internal Server Error", "a value is missing".into());
        let e = post(&url, "", &json!({}), Duration::from_secs(10)).unwrap_err();
        server.join().unwrap();
        assert_eq!(e, "Jev answered 500: a value is missing");
    }

    /// #691, the review of df63ddd: a key of 1 to 3 characters right after a
    /// line break that the JSON of an error writes `\n` was seen after the
    /// `n`, inside a word, and went in the error as it was. After an escape
    /// of JSON it stands apart.
    #[test]
    fn a_short_key_after_an_escaped_line_break_is_masked() {
        let k = "[secret: the TypeSafe API key]";
        // #691, the review of c050453: `nn` after the `n` of `\n`, and `tt`
        // after the `t` of `\t`, overlap the escape's letter.
        for key in ["k9", "abc", "x", "nn", "tt"] {
            let (url, server) = serve(
                "500 Internal Server Error",
                json!({"error": format!("bad key:\n{key}"), "auth": format!("\t{key}")})
                    .to_string(),
            );
            let e = post(&url, key, &json!({}), Duration::from_secs(10)).unwrap_err();
            server.join().unwrap();
            assert_eq!(
                e,
                format!(r#"Jev answered 500: {{"error":"bad key:\n{k}","auth":"\t{k}"}}"#),
                "{key}"
            );
        }
    }

    /// #691, the review of 7c6645a: of an error page of any size only the
    /// start is masked, so the error comes in time (masking all of a page
    /// of many assignments held the return past its time limit).
    #[test]
    fn a_huge_error_page_is_masked_in_time() {
        // Under ureq's limit of 10 MB for a body read whole.
        let page = "password=hunter22 ".repeat(400_000);
        let (url, server) = serve("500 Internal Server Error", page);
        let start = Instant::now();
        let e = post(&url, "test-key", &json!({}), Duration::from_secs(30)).unwrap_err();
        let took = start.elapsed();
        server.join().unwrap();
        assert!(took < Duration::from_secs(5), "{took:?}");
        assert!(!e.contains("hunter22"), "{e}");
        assert!(
            e.starts_with("Jev answered 500: password=[secret: ") && e.ends_with('…'),
            "{e}"
        );
        assert_eq!(e.chars().count(), "Jev answered 500: ".len() + 201, "{e}");
    }
}
