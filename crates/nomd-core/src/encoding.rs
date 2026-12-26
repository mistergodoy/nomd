//! Bytes read as text (#351): UTF-8, or UTF-16 with its byte order mark, and
//! what in them is no text. Read so are the markdown files archived and
//! imported, a body given as a file and the candidates of a round.

/// The text of a file, from its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    /// Without the byte order mark at its start (#275).
    pub text: String,
    /// Why `text` is not the file whole, `None` when it is: what is not
    /// text in the file reads as U+FFFD in `text`, or as NUL.
    pub lost: Option<String>,
}

/// Reads `raw`, the bytes of a file or of the standard input, as text. UTF-8
/// is read whole, and UTF-16 with its byte order mark too: the `>` of Windows
/// PowerShell 5.1 and `Out-File -Encoding unicode` write it. Two cases are not
/// text, and [`Text::lost`] says which and where: bytes that are not UTF-8 (a
/// file saved in CP1252 or Latin-1: `ação` would read `a��o`), and NUL
/// characters (UTF-16 without a byte order mark: every other byte of ASCII
/// text is NUL, and it passes for UTF-8). Not guessed: CP1252 read as such
/// would turn a file in any other legacy encoding into other letters with
/// nothing to show it.
pub fn decode(raw: &[u8]) -> Text {
    let (text, mut lost) = if raw.starts_with(&[0xFF, 0xFE]) {
        utf16(raw, u16::from_le_bytes, "UTF-16LE")
    } else if raw.starts_with(&[0xFE, 0xFF]) {
        utf16(raw, u16::from_be_bytes, "UTF-16BE")
    } else {
        utf8(raw)
    };
    if lost.is_none()
        && let Some(at) = text.find('\0')
    {
        lost = Some(format!(
            "NUL characters, the first on line {} (UTF-16 without a byte order mark?)",
            line_after(&text.as_bytes()[..at])
        ));
    }
    let text = match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => text,
    };
    Text { text, lost }
}

/// The line (1-based) that starts after `before`.
fn line_after(before: &[u8]) -> usize {
    before.iter().filter(|b| **b == b'\n').count() + 1
}

/// What follows the first of what does not read: how many more there are.
fn and_more(n: usize) -> String {
    match n {
        0 => String::new(),
        n => format!(", and {n} more"),
    }
}

/// `raw` as UTF-8, and where it is not.
fn utf8(raw: &[u8]) -> (String, Option<String>) {
    match std::str::from_utf8(raw) {
        Ok(t) => (t.to_owned(), None),
        Err(e) => {
            let at = e.valid_up_to();
            let line = line_after(&raw[..at]);
            let more = raw
                .utf8_chunks()
                .filter(|c| !c.invalid().is_empty())
                .count()
                - 1;
            let more = and_more(more);
            (
                String::from_utf8_lossy(raw).into_owned(),
                Some(format!(
                    "not UTF-8: byte 0x{:02X} on line {line}{more} (CP1252 or Latin-1?)",
                    raw[at]
                )),
            )
        }
    }
}

/// `raw` as UTF-16 in the byte order of `unit`, the byte order mark
/// included (read as U+FEFF), and where it is not.
fn utf16(raw: &[u8], unit: fn([u8; 2]) -> u16, name: &str) -> (String, Option<String>) {
    let (units, odd) = raw.as_chunks::<2>();
    let mut text = String::with_capacity(raw.len());
    let mut bad = 0usize;
    let mut first: Option<usize> = None;
    let mut push_bad = |text: &mut String| {
        bad += 1;
        first.get_or_insert_with(|| line_after(text.as_bytes()));
        text.push('\u{fffd}');
    };
    for c in char::decode_utf16(units.iter().map(|u| unit(*u))) {
        match c {
            Ok(c) => text.push(c),
            Err(_) => push_bad(&mut text),
        }
    }
    if !odd.is_empty() {
        push_bad(&mut text);
    }
    let lost = first.map(|line| {
        let more = and_more(bad - 1);
        format!("not {name}: a unit that is not text on line {line}{more}")
    });
    (text, lost)
}
