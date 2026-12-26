use super::*;
use std::cell::Cell;
use std::path::Path;
use std::time::Duration;

use super::formats::PRIVATE_KEY;

thread_local! {
    /// How many bytes [`scan_with`] was given in this thread: what a test
    /// asks to tell how much was read, with no clock (#752).
    pub(super) static SCANNED: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn kind(text: &str) -> Option<&'static str> {
    scan(text).first().map(|s| s.kind)
}

/// The time the processor gave this thread so far: what it did, not what
/// it waited for while others ran (#759). On Windows, where std has no
/// such clock and this crate forbids `unsafe`, the time that went by.
#[cfg(unix)]
fn worked() -> Duration {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime);
    Duration::try_from(t).unwrap()
}

#[cfg(not(unix))]
fn worked() -> Duration {
    static START: std::sync::LazyLock<std::time::Instant> =
        std::sync::LazyLock::new(std::time::Instant::now);
    START.elapsed()
}

/// What `run` gives, and how long this thread worked on it ([`worked`]).
pub(super) fn timed<T>(run: impl FnOnce() -> T) -> (T, Duration) {
    let start = worked();
    let out = run();
    (out, worked() - start)
}

/// How many times [`assert_keeps_pace`] measures before it fails (#759:
/// after 6, what is linear was at 1.88 on a machine that built others).
const ROUNDS: usize = 20;

/// Fails when `long` takes over 1.75 times as long as `times` runs of `short`.
/// Timed against each other, not against a clock (#699): the two sides do
/// about the same work, so they last about as long and a busy machine slows
/// both alike (one short run could fit in a quiet moment that a long one never
/// gets), and by the work of the thread, not the time that went by
/// ([`worked`]). The short runs go half before and half after the long one,
/// and a round over the limit is measured again, the fastest of each side
/// kept, up to [`ROUNDS`] times: what is slower only by chance gets there,
/// what grows faster never does. Measured in a debug build with the CPU at
/// 100%: up to 1.26 for what is linear; from 2.2 with the search of df63ddd
/// put back in [`scan`] (a square on top of a linear part).
fn assert_keeps_pace(
    what: &str,
    times: u32,
    short: impl Fn() -> Duration,
    long: impl Fn() -> Duration,
) {
    let (mut shorts, mut longest) = (Duration::MAX, Duration::MAX);
    for _ in 0..ROUNDS {
        let before: Duration = (0..times / 2).map(|_| short()).sum();
        let took = long();
        let after: Duration = (times / 2..times).map(|_| short()).sum();
        shorts = shorts.min(before + after);
        longest = longest.min(took);
        if longest.as_secs_f64() < 1.75 * shorts.as_secs_f64() {
            return;
        }
    }
    panic!("{what}: {longest:?}, against {shorts:?} for {times} short runs");
}

/// Fails when the time `run` gives for a size grows faster than the
/// size: `n` at once against eight times an eighth of it, which take as
/// long when the time is linear and an eighth as long when it is
/// quadratic ([`assert_keeps_pace`]).
pub(super) fn assert_linear(what: &str, n: usize, run: impl Fn(usize) -> Duration) {
    assert_keeps_pace(what, 8, || run(n / 8), || run(n));
}

/// The rule of [`assert_linear`], with made-up times: slowed three times
/// but in its last round, what is linear passes; what has a square that
/// takes the long run to 2.2 times the short ones fails.
#[test]
fn a_slow_machine_is_told_from_a_square() {
    let runs = Cell::new(0);
    assert_linear("linear", 8_000, |n| {
        // Nine runs a round, the fifth of them the long one.
        let run = runs.replace(runs.get() + 1);
        let slow = run % 9 == 4 && run / 9 < ROUNDS - 1;
        Duration::from_micros(n as u64 * if slow { 3 } else { 1 })
    });
    assert_eq!(runs.get(), 9 * ROUNDS);
    let square = std::panic::catch_unwind(|| {
        assert_linear("a square", 8_000, |n| {
            let n = n as u64;
            Duration::from_nanos(1000 * n + n * n / 5)
        });
    });
    assert!(square.is_err());
}

pub(super) const GH: &str = "ghp_1234567890abcdefghijABCDEFGHIJ123456";

/// Synthetic key material: base64 lines with `/` and `+`, the last one
/// short.
const PEM_LINES: [&str; 3] = [
    "MIIEvAIBADANSyntheticKey/Material0nlyForTests0123456789abcdef+AB",
    "Fake/Key+Material0123456789ZYXWVUTSRQPONMabcdefghijklmnop/qrstuv",
    "AbCd1234==",
];

/// A PEM private key whose lines end in `br`.
pub(super) fn pem(br: &str) -> String {
    format!(
        "-----BEGIN PRIVATE KEY-----{br}{}{br}-----END PRIVATE KEY-----",
        PEM_LINES.join(br)
    )
}

/// #691, the review of df63ddd: at each value found, the private keys
/// were looked for in all that was found before it: a text of many
/// secrets (a `{` and many lines with a field and a password in quotes)
/// cost the square of their number. The time test before had only texts
/// with none. Measured in a debug build: 40 thousand took 6.5 s before
/// and 60 thousand 11.4 s (the square growing); 80 thousand take some
/// 2.5 s now. The review of c050453: nor did it have private keys, each
/// looked for at a value (by halves then, at once now), with an
/// assignment after it; nor code spans of many lines. 40 thousand of
/// those with a private key take some 3 s (the line is longer).
#[test]
fn many_secrets_are_found_in_linear_time() {
    let pem = "-----BEGIN PRIVATE KEY-----\\nMIIEvAIBADANSyntheticKeyMaterial0\\n\
               -----END PRIVATE KEY-----\\n";
    // Each unit, the secrets in it, and how many times it is written.
    for (unit, each, times) in [
        (
            "  user: bob, password: \"riverstone\",\n".to_owned(),
            1,
            40_000,
        ),
        (
            "  password: \"riverstone\", port: 5432\n".to_owned(),
            1,
            40_000,
        ),
        ("password=hunter22 ".to_owned(), 1, 40_000),
        ("\"token\": \"riverstone\", ".to_owned(), 1, 40_000),
        (
            format!("  \"private_key\": \"{pem}\", password=hunter22,\n"),
            2,
            20_000,
        ),
        (
            format!("{}token=hunter22\n", pem.replace("\\n", "\n")),
            2,
            20_000,
        ),
        (
            "  ``{x,\n  password: \"riverstone\", port: 5432}``\n".to_owned(),
            1,
            40_000,
        ),
    ] {
        assert_linear(&unit, times, |times| {
            let text = format!("{{\n{}}}", unit.repeat(times));
            let (found, took) = timed(|| scan(&text));
            assert_eq!(found.len(), times * each, "{unit:?}");
            if unit.contains("-----BEGIN") {
                let keys = found.iter().filter(|s| s.kind == PRIVATE_KEY).count();
                assert_eq!(keys, times, "{unit:?}");
            }
            took
        });
    }
}

#[test]
fn any_text_is_read_without_panicking() {
    // The value is read in the text past its token (#360): every cut
    // falls between characters, whatever comes around the separator.
    let parts = [
        "token",
        "=",
        ":",
        " ",
        "\"",
        "'",
        "ção",
        "(",
        ")",
        "<",
        "\\",
        "\\n",
        "`",
        "\n",
        "&",
        ".",
        "::",
        "abc1234",
        "[secret: a password or token assigned to a name]",
    ];
    let mut text = String::new();
    for a in parts {
        for b in parts {
            for c in parts {
                for d in parts {
                    text.clear();
                    text.extend([a, b, c, d]);
                    let found = scan(&text);
                    assert!(
                        found.iter().all(|s| s.start < s.end
                            && text.is_char_boundary(s.start)
                            && text.is_char_boundary(s.end)),
                        "{text:?}"
                    );
                    mask(&mask(&text));
                }
            }
        }
    }
}

/// #750: the `]` of a mask left open was looked for to the end of the
/// text at each one.
#[test]
fn many_masks_left_open_take_linear_time() {
    for unit in ["password=[secret: ", "password = [secret: a "] {
        assert_linear(unit, 40_000, |times| {
            let text = unit.repeat(times);
            let (found, took) = timed(|| scan(&text));
            assert!(found.len() <= times, "{unit:?}");
            took
        });
    }
}

#[test]
fn this_module_s_documentation_holds_no_secret() {
    // #361: the examples of what counts as a secret in the module's
    // documentation are written so as to be none, as a note or a
    // README that cites them.
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![src.join("secrets.rs")];
    let mut folders = vec![src.join("secrets")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                files.push(path);
            }
        }
    }
    assert!(files.len() > 10, "{files:?}");
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let doc = text
            .lines()
            .filter_map(|l| l.strip_prefix("//!"))
            .collect::<Vec<_>>()
            .join("\n");
        let found: Vec<&str> = scan(&doc).iter().map(|s| &doc[s.start..s.end]).collect();
        assert!(found.is_empty(), "{}: {found:?}", file.display());
    }
}

#[test]
fn refusal_names_the_field_never_the_value() {
    let err = refuse("body", &format!("token {GH}"))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("body") && err.contains("GitHub token"),
        "{err}"
    );
    assert!(err.contains("at character 7"), "{err}");
    assert!(!err.contains("ghp_"), "{err}");
    assert!(refuse("body", "fine").is_ok());
}
