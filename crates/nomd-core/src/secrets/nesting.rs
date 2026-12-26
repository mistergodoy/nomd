//! What a byte of a text is inside of: braces left open, counted out of its
//! strings, comments and code (#691), and the code spans of markdown.

use std::cell::OnceCell;

use super::markdown::closed_runs;

/// Where braces stand open in a text (#691, the review of e8c3a09), and its
/// code spans of markdown: read once, in one pass ([`read_nesting`]), the
/// first time a name that may be an entry of them asks (right after a `{` or a
/// `,`, or starting its line: `literal`) or a value meets a backtick
/// (`value`), so a text of many names costs what reading it once does. Where
/// the name of a value after `=` stands is not asked (the review of df63ddd):
/// only a backtick in the value has the text read.
pub(super) struct Nesting<'a> {
    text: &'a str,
    read: OnceCell<Read>,
}

/// What [`read_nesting`] reads of a text.
struct Read {
    /// The bytes where how many braces stand open changes, each with how
    /// many from it on.
    depths: Vec<(usize, u32)>,
    /// The code spans, in order: where the run of backticks that opens each
    /// starts, where its code starts (past that run) and where the run that
    /// closes it starts.
    spans: Vec<(usize, usize, usize)>,
}

impl<'a> Nesting<'a> {
    pub(super) fn new(text: &'a str) -> Self {
        Nesting {
            text,
            read: OnceCell::new(),
        }
    }

    fn read(&self) -> &Read {
        self.read.get_or_init(|| read_nesting(self.text))
    }

    /// Whether braces stand open at byte `at` ([`read_nesting`]).
    pub(super) fn open_at(&self, at: usize) -> bool {
        let depths = &self.read().depths;
        let i = depths.partition_point(|&(byte, _)| byte < at);
        i > 0 && depths[i - 1].1 > 0
    }

    /// Where the run of backticks starts that closes the code span byte
    /// `at` is in, if it is in one; the run itself counts as in it.
    pub(super) fn code_closes(&self, at: usize) -> Option<usize> {
        let spans = &self.read().spans;
        let i = spans.partition_point(|&(_, code, _)| code <= at);
        let (_, _, close) = *spans.get(i.checked_sub(1)?)?;
        (at <= close).then_some(close)
    }

    /// Whether a run of backticks that opens a code span starts at byte `at`.
    pub(super) fn code_opens(&self, at: usize) -> bool {
        let spans = &self.read().spans;
        spans
            .binary_search_by_key(&at, |&(open, _, _)| open)
            .is_ok()
    }
}

/// How many braces stand open through `text`, and where its code spans of
/// markdown are ([`Read`]). The braces are counted as code has them, not
/// as they are written (the review of e8c3a09: a `}` in a string of a field
/// before left the password after it as prose, and a `{` in markdown's code
/// before a label in a sentence made it a key):
/// - not in a string: in quotes opened after a space or a delimiter (not an
///   apostrophe, after a letter), up to the closing quote not escaped with
///   `\` or the end of the line. Out of braces it is a quote of prose, which
///   may be stray, and the braces in it count, from where they are (more
///   open, never fewer): a quote that reads as opening one ([`opens`]) does
///   not close it, and opens another; if it closes, or the code span it is
///   in does, those it left open close with it (`Type "{", then …`), and if
///   it does not, at the end of its line, at that quote or where a code span
///   opens in it, they stand open past it (`say "hi {user: bob, password:
///   "…"}`). The review of 1c4741f: those of a quote of prose that closed
///   were dropped, and of `The log printed "{password: '…'}", before` the
///   mapping in it was not read as one, nor the one after a quote that read
///   as opening one and held it up to an apostrophe that closed it
///   (`'Config: ', followed by {password: "…"} isn't`): their passwords of
///   letters went as prose. In a mapping in it, an [`apostrophe`] does not
///   close it (#718: of `'{user: bob, it's on, password: "…"}'` the one of
///   `it's` closed the mapping too, and the password of letters went as
///   prose), and a string in the other
///   quotes has its own braces, and once it closes, a `{` left open that
///   prose only names counts for nothing ([`Held`], the review of e3ffb76:
///   the `}` of `"{note: '}', password: '…'}"` closed the mapping, and the
///   password went as prose; and a label in `"Press { to expand, Password:
///   'Required', …"` was refused as an entry). A string's
///   backticks are its own, but for the run that closes the code span it is
///   in, which ends it, and out of braces a run that opens one (the review
///   of c050453: in a mapping in flow, two backticks in a string ended it,
///   the `}` after them in it closed the mapping, and a password of letters
///   on the next line went as prose; the review of a131fd3: out of braces a
///   backtick that opens and closes nothing ended it, and a `{` in a quote
///   of prose after one stood open on the next line, where a label of a form
///   after a comma was refused as an entry);
/// - not in a regular expression of JS, where a value may be in a mapping,
///   nor do the quotes in one open or close a string ([`regex_end`], the
///   review of 4d10376: the `'` of `"{pattern: /'/, nested: {note: 'ok'},
///   password: '…'}"` opened a string that took the `{` after it, and the
///   password went as prose);
/// - not in a comment, in braces left open: from a `#` or a `//` at the
///   start of a line or after a space or a tab to the end of the line, as
///   YAML and JS read them (the review of df63ddd: a `}` in a comment closed
///   the mapping, and a password after it went as prose);
/// - in a code span of markdown, only those opened in it, for the names in
///   it. As CommonMark has it, a run of backticks opens one when a run as
///   long follows it in its block ([`closed_runs`]), and that run closes it,
///   across line breaks (the review of df63ddd: two backticks around a `{`
///   were read as two spans, empty, and the `{` between them as prose, which
///   made a label in a sentence on the next line a key; the review of
///   c050453: the end of the line closed the span, the run that closed it on
///   the next line opened another, and a `{` between them stood open past
///   it, which made a label of a form a key). A run that none follows is
///   backticks, not code, and changes nothing, of the braces or of the
///   strings: those opened after it count as any other, past its line too
///   (the review of 8b1eecf: they closed with its line, as those of a span
///   left open by mistake, and with a backtick of a contraction in a
///   mapping in flow, a mapping opened in it on that line closed the outer
///   one at its `}` on the next line, and a password of letters after it
///   went as prose). Assumed: after a span left open by mistake (`` See `{a
///   ``), or in a quote of prose left open at the end of its line (`He typed
///   "{`), the `{` stands open on the next line as written, and a label of a
///   form there reads as an entry;
/// - out of one, those opened on the lines before too, but not past a blank
///   line, in the next paragraph.
///
/// Out of braces a `#` starts nothing: in prose it is a reference (`#12
/// {user: bob, …}`), and the braces after it are a mapping's.
fn read_nesting(text: &str) -> Read {
    let closed = closed_runs(text);
    // The next of `closed` that may be where the text is read.
    let mut next_closed = 0;
    let mut count = Count {
        outer: 0,
        code: None,
        depths: Vec::new(),
    };
    let mut spans = Vec::new();
    let mut string: Option<char> = None;
    // Of a string opened out of braces, a quote of prose that may be stray:
    // the braces in it, each with its byte, which count in it, and past it
    // if it does not close.
    let mut held: Option<Held> = None;
    let mut comment = false;
    // Where the last regular expression read ends ([`regex_end`]).
    let mut regex = 0;
    let mut escaped = false;
    let mut prev = ' ';
    // The last character of the line so far that is no space or tab ([`opens`]);
    // a space at its start.
    let mut sign = ' ';
    // The line so far holds only spaces and tabs, after a line break.
    let mut blank = false;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let before = count.now();
        match c {
            // `\r\n` is one line break, at its `\n`.
            '\r' if chars.peek().is_some_and(|&(_, n)| n == '\n') => continue,
            '\n' | '\r' => {
                if string.take().is_some() {
                    count.release(held.take());
                }
                comment = false;
                // A blank line ends the paragraph, and what is open in it; a
                // code span goes on across a line break, and closes in its
                // block before it ([`closed_runs`]).
                if blank {
                    count.outer = 0;
                    count.code = None;
                }
                blank = true;
            }
            ' ' | '\t' => {}
            '`' => {
                blank = false;
                let mut run = 1;
                while chars.next_if(|&(_, n)| n == '`').is_some() {
                    run += 1;
                }
                while closed.get(next_closed).is_some_and(|&at| at < i) {
                    next_closed += 1;
                }
                // In a string, escaped or in braces left open, a run is the
                // string's own, even one that would open a code span.
                let owned = string.is_some() && (escaped || before > 0);
                if let Some(code) = count.code.filter(|code| code.run == run) {
                    // The braces of a quote of prose in the span close with
                    // it, as all opened in it.
                    count.release(held.take());
                    spans.push((code.open, code.from, i));
                    count.code = None;
                    string = None;
                    comment = false;
                } else if !owned
                    && !comment
                    && count.code.is_none()
                    && closed.get(next_closed) == Some(&i)
                {
                    if string.take().is_some() {
                        count.release(held.take());
                    }
                    count.code = Some(Code {
                        open: i,
                        run,
                        from: i + run,
                        depth: 0,
                    });
                } else {
                    // Any other run is characters as any other: of the
                    // string it is in, and of nothing else.
                    escaped = false;
                }
            }
            _ => {
                blank = false;
                match (string, c) {
                    _ if comment || i < regex => {}
                    (Some(_), _) if escaped => escaped = false,
                    (Some(_), '\\') => escaped = true,
                    // An apostrophe in a mapping in a quote of prose, or in a
                    // string of it, whose own `}` closes nothing (#746).
                    (Some('\''), '\'')
                        if held
                            .as_ref()
                            .is_some_and(|held| held.depth > 0 || held.inner.is_some())
                            && apostrophe(prev, chars.peek().map(|&(_, n)| n)) => {}
                    (Some(q), _) if c == q => {
                        let next = chars.peek().map(|&(_, n)| n);
                        // The quote of prose lets its braces stand open
                        // past it, or closes those it left open.
                        let opening = held
                            .as_ref()
                            .is_some_and(|held| opens(prev, sign, next, held.depth > 0));
                        if opening {
                            count.release(held.take());
                            held = (count.now() == 0).then(Held::default);
                        } else {
                            string = None;
                            if let Some(held) = held.take() {
                                count.close(held.closed(text, i), i);
                            }
                        }
                    }
                    (Some(_), '{' | '}') => {
                        if let Some(held) = held.as_mut() {
                            held.brace(i, c);
                        }
                    }
                    (Some(_), '"' | '\'') => {
                        if let Some(held) = held.as_mut() {
                            held.quote(text, i, c);
                        }
                    }
                    (Some(_), '/') => {
                        if held.as_ref().is_some_and(Held::in_mapping) {
                            regex = regex_end(text, i, sign).unwrap_or(regex);
                        }
                    }
                    (Some(_), _) => {}
                    (None, '"' | '\'') if !prev.is_alphanumeric() => {
                        string = Some(c);
                        escaped = false;
                        held = (before == 0).then(Held::default);
                    }
                    (None, '#') if before > 0 && prev.is_whitespace() => comment = true,
                    (None, '/')
                        if before > 0
                            && prev.is_whitespace()
                            && chars.peek().is_some_and(|&(_, n)| n == '/') =>
                    {
                        comment = true
                    }
                    (None, '/') if before > 0 => {
                        regex = regex_end(text, i, sign).unwrap_or(regex);
                    }
                    (None, '{' | '}') => count.brace(i, c),
                    (None, _) => {}
                }
            }
        }
        prev = c;
        if matches!(c, '\n' | '\r') {
            sign = ' ';
        } else if !matches!(c, ' ' | '\t') {
            sign = c;
        }
        count.mark(i);
    }
    // The end of the text ends a string as the end of its line does.
    if string.is_some() {
        count.release(held);
    }
    Read {
        depths: count.depths,
        spans,
    }
}

/// Whether a quote between the characters `prev` and `next` (none at the
/// end of the text) reads as opening a string rather than closing one, in a
/// quote of prose ([`read_nesting`]), with `sign` the last character before it on
/// its line that is no space or tab, and `open` whether a `{` of the quote
/// of prose stands open: before a letter or a digit, after no letter or
/// digit; in a mapping in it, also after a `:`, a `=`, a `,`, a `(` or a
/// `[` there, which a value follows, before any character but a line break,
/// and after a space before a sign. The review of a1dd8d1: only a letter or
/// a digit after it opened one, and of `say "{user: bob, password: "!…"}`
/// the quote before a password that starts with a sign closed the quote of
/// prose, whose `{` was dropped, and the password of letters went as prose;
/// the review of 27c7322: so did the quote of `password: " !…"`, before a
/// space. The review of 2fdbee7: the sign counted out of a mapping too, and
/// of `the 'Config: ' {password: "…"} but isn't` the quote after `: ` stood
/// open past the mapping, which it held, and dropped it at the apostrophe of
/// `isn't`, which closed it: the password of letters went as prose. The
/// review of 1c4741f: so did the quote after a space before a sign, out of
/// a mapping (`'Config: ', followed by {…} isn't`). A quote at the end of
/// its line closes one, and so do one before a space after no such sign or
/// out of a mapping, one after another sign before a sign and one out of a
/// mapping before a sign (`Type "{", then …`, `Type "{ " and …`,
/// `the 'Config:'. {…}`, `the 'Config: ', then {…}`). Assumed: a quote of
/// prose that ends in such a sign and a space in a mapping
/// (`He typed "{a: " and left`) is read as opening a string at its last
/// quote, and its `{` stands open.
fn opens(prev: char, sign: char, next: Option<char>, open: bool) -> bool {
    let Some(next) = next.filter(|n| !matches!(n, '\n' | '\r')) else {
        return false;
    };
    let value = open && matches!(sign, ':' | '=' | ',' | '(' | '[');
    if next.is_whitespace() {
        return value;
    }
    if next.is_alphanumeric() {
        return !prev.is_alphanumeric();
    }
    value || (open && prev.is_whitespace())
}

/// Whether a `'` between the characters `prev` and `next` (none at the end of
/// the text) is an apostrophe in a word: between two letters or digits.
fn apostrophe(prev: char, next: Option<char>) -> bool {
    prev.is_alphanumeric() && next.is_some_and(char::is_alphanumeric)
}

/// The braces in a quote of prose ([`read_nesting`]), kept until it is known
/// whether it closes.
#[derive(Default)]
struct Held {
    /// Each with its byte, in order.
    braces: Vec<(usize, char)>,
    /// How many stand open after them, counted from none open.
    depth: usize,
    /// The string in the other quotes open in a mapping in it: its quote,
    /// and how many braces were held and how many stood open where it opened.
    inner: Option<(char, usize, usize)>,
}

impl Held {
    /// Whether it is in a mapping, out of the strings in it.
    fn in_mapping(&self) -> bool {
        self.depth > 0 && self.inner.is_none()
    }

    /// Keeps the brace `c` (`{` or `}`) at byte `at`.
    fn brace(&mut self, at: usize, c: char) {
        self.braces.push((at, c));
        self.depth = if c == '{' {
            self.depth + 1
        } else {
            self.depth.saturating_sub(1)
        };
    }

    /// Reads the quote `c` at byte `at` of `text`, other than the one of the
    /// quote of prose: after a `{` in such quotes on its own (`'{'`), which
    /// prose names, it drops it. Else in a mapping it opens a string, not an
    /// apostrophe after a letter, and the same one closes it and drops the
    /// braces in it, which are its own. Of a string that does not close in
    /// the quote of prose, a stray quote, they stay. Out of a mapping it
    /// opens none (`"'tis {password: '…'}"`).
    fn quote(&mut self, text: &str, at: usize, c: char) {
        let named = text[..at]
            .strip_suffix('{')
            .is_some_and(|before| before.ends_with(c))
            && !text[at + 1..].starts_with(char::is_alphanumeric);
        if self.inner.is_none() && named {
            self.braces.pop();
            self.depth -= 1;
            return;
        }
        match self.inner {
            Some((quote, braces, depth)) if quote == c => {
                self.braces.truncate(braces);
                self.depth = depth;
                self.inner = None;
            }
            None if self.depth > 0 && !text[..at].ends_with(char::is_alphanumeric) => {
                self.inner = Some((c, self.braces.len(), self.depth));
            }
            _ => {}
        }
    }

    /// The braces that count in the quote of prose, which closed at byte
    /// `end` of `text`: all but a `{` nothing closes in it that reads as a character prose
    /// names ([`named_brace`]).
    fn closed(self, text: &str, end: usize) -> Vec<(usize, char)> {
        let mut open = Vec::new();
        for (i, &(_, c)) in self.braces.iter().enumerate() {
            if c == '{' {
                open.push(i);
            } else {
                open.pop();
            }
        }
        let quoted = text[..end].trim_end();
        let cut = quoted.ends_with("...") || quoted.ends_with('…');
        let mut open = open.into_iter().peekable();
        let mut braces = self.braces;
        let mut i = 0;
        braces.retain(|&(at, _)| {
            let left_open = open.next_if_eq(&i).is_some();
            i += 1;
            !(left_open && named_brace(text, at, cut))
        });
        braces
    }
}

/// Whether the `{` at byte `at` of `text`, which nothing closes, is a
/// character prose names rather than the start of a mapping cut short:
/// right before a `,`, or before a space and more than one word of prose up
/// to a `,` (`Press { to expand, …`), after a word or in a quote of prose
/// that is not `cut` (ends in no `...`). One word may be a field of JS
/// (`{user, password: …`), and a `:` or a `=` comes after a name. An
/// [`apostrophe`] is of its word (`Press { if it isn't open, …`, #718).
/// The review of 4d10376: more than one word was enough, and the `{` of
/// `"{... defaults, password: '…', po..."` was dropped, and the password of
/// letters went as prose. The review of a50fa4b: only after a word was a `{`
/// named, and the label of `"{ to expand, Password: 'Required', then …"` was
/// refused. Assumed: `config { first name, password: …` cut short reads as
/// prose, and so does `"{ first name, password: …"` cut with no `...`. It reads up to the next brace at most, and back
/// over the spaces before this one, so many cost what reading them once does.
fn named_brace(text: &str, at: usize, cut: bool) -> bool {
    let rest = &text[at + 1..];
    let mut prev = '{';
    let end = rest.char_indices().find(|&(i, c)| {
        let before = std::mem::replace(&mut prev, c);
        match c {
            '\'' => !apostrophe(before, rest[i + 1..].chars().next()),
            _ => matches!(c, ',' | ':' | '=' | '{' | '}' | '"' | '\n' | '\r'),
        }
    });
    let Some((end, ',')) = end else {
        return false;
    };
    let words = &rest[..end];
    words.trim().is_empty()
        || ((!cut || text[..at].trim_end().ends_with(char::is_alphanumeric))
            && words.starts_with(char::is_whitespace)
            && words
                .trim_start()
                .starts_with(|c: char| c.is_alphabetic() || c == '(')
            && words.split_whitespace().count() > 1)
}

/// How many bytes of a regular expression [`regex_end`] reads: a limit, so
/// that many a `/` that none closes take linear time.
const REGEX_MAX: usize = 500;

/// Where the regular expression of JS that the `/` at byte `at` of `text`
/// starts ends, past its last `/`, if it reads as one, in a mapping: after a
/// `sign` ([`opens`]) that a value follows, up to the first `/` on its line
/// not escaped nor in brackets, with flags and what ends a value after it.
/// A path is none (`{dir: /etc/hosts, …}`), nor what goes from one to the
/// next (`{dir: /tmp, other: {dir: /, …}}`), whose braces count.
///
/// The review of a50fa4b: a `/` in a string of a later field ended one, and
/// of `{dir: /tmp, note: 'x / }', password: '…'}` the quote that opens the
/// string was skipped, the `}` in it closed the mapping, and the password of
/// letters went as prose. So none has, out of brackets, a quote after a space
/// or a comma, or a `:` after a comma, as the next field does, but the comma
/// of a count (`{1,3}`) and the `:` of a group (`(?:`), nor ends at a `/`
/// between spaces. Assumed: a regular expression with those (`/say 'x/`) is
/// read as a path, and its quotes and braces count.
fn regex_end(text: &str, at: usize, sign: char) -> Option<usize> {
    if !matches!(sign, ':' | '=' | ',' | '(' | '[') {
        return None;
    }
    let body = &text[at + 1..];
    if body.starts_with(|c: char| c.is_whitespace() || matches!(c, '/' | '*' | ',')) {
        return None;
    }
    let (mut escaped, mut class, mut comma) = (false, false, false);
    let mut prev = '/';
    for (i, c) in body.char_indices().take_while(|&(i, _)| i < REGEX_MAX) {
        match c {
            '\n' | '\r' => return None,
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '[' => class = true,
            ']' => class = false,
            _ if class => {}
            '"' | '\'' if prev.is_whitespace() || prev == ',' => return None,
            ':' if comma && prev != '?' => return None,
            ',' => {
                let count = prev.is_ascii_digit()
                    && body[i + 1..].starts_with(|c: char| c.is_ascii_digit() || c == '}');
                comma |= !count;
            }
            '/' => {
                let read = &body[..i];
                let value = read.trim_end();
                if value.len() < read.len() && value.ends_with([':', '=', ',', '(', '[']) {
                    return None;
                }
                if value.len() < read.len() && body[i + 1..].starts_with(char::is_whitespace) {
                    return None;
                }
                let after = body[i + 1..].trim_start_matches(|c| "dgimsuvy".contains(c));
                let ends = |c: char| c.is_whitespace() || matches!(c, ',' | '}' | ')' | ']' | '.');
                return (after.is_empty() || after.starts_with(ends)).then_some(at + 1 + i + 1);
            }
            _ => {}
        }
        prev = c;
    }
    None
}

/// A code span open, as [`read_nesting`] reads it: where its run of backticks
/// starts, how long the run is, where its code starts, and how many braces
/// opened in it stand open.
#[derive(Clone, Copy)]
struct Code {
    open: usize,
    run: usize,
    from: usize,
    depth: u32,
}

/// The braces open as [`read_nesting`] reads them: out of code, and in the code
/// span open; and where how many stand open changed.
struct Count {
    outer: u32,
    code: Option<Code>,
    depths: Vec<(usize, u32)>,
}

impl Count {
    /// How many stand open where the text is read.
    fn now(&self) -> u32 {
        self.code.map_or(self.outer, |code| code.depth)
    }

    /// Counts the brace `c` (`{` or `}`) at byte `at`.
    fn brace(&mut self, at: usize, c: char) {
        let depth = match self.code.as_mut() {
            Some(code) => &mut code.depth,
            None => &mut self.outer,
        };
        *depth = if c == '{' {
            depth.saturating_add(1)
        } else {
            depth.saturating_sub(1)
        };
        self.mark(at);
    }

    /// Counts the braces `held` in a quote of prose, each from where it is:
    /// no change was marked since it opened, so they come in order.
    fn release(&mut self, held: Option<Held>) {
        self.count(held.map(|held| held.braces).unwrap_or_default());
    }

    /// Counts `braces`, in order, each from where it is.
    fn count(&mut self, braces: Vec<(usize, char)>) {
        for (at, c) in braces {
            self.brace(at, c);
        }
    }

    /// Counts the `braces` of a quote of prose that closed at byte `at`
    /// ([`Held::closed`]), and closes there those left open: it opened where none stood
    /// open, and they stand open only in it ([`read_nesting`]).
    fn close(&mut self, braces: Vec<(usize, char)>, at: usize) {
        self.count(braces);
        match self.code.as_mut() {
            Some(code) => code.depth = 0,
            None => self.outer = 0,
        }
        self.mark(at);
    }

    /// Marks how many stand open from byte `at` on, if it changed.
    fn mark(&mut self, at: usize) {
        let now = self.now();
        if self.depths.last().map_or(0, |&(_, d)| d) != now {
            self.depths.push((at, now));
        }
    }
}

#[cfg(test)]
mod tests;
