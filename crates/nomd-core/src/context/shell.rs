//! The commands a shell line runs, as Bash or PowerShell chains them, and the
//! patterns of a rule's command trigger against them.

crate::model::str_enum!(
    /// The shell a command is written for (#458), as its harness and its tool
    /// say (`Harness::command_shell`, in the `nomd` crate). They escape, and
    /// quote text that is not a command, differently: `\` and here-documents
    /// (`<<EOF`) in Bash, `` ` `` and here-strings (`@'`…`'@`) in PowerShell.
    Shell {
        Bash => "bash",
        PowerShell => "powershell",
    }
);

/// Whether a command pattern matches the command, or one of the commands
/// it runs (`shell_commands`), each without the shell keywords and the
/// `VAR=value` assignments in front and with its program unquoted: `git
/// tag*` matches `cd x && git tag v1`, Bash's `if cargo test; then git tag
/// v1; fi`, PowerShell's `cargo test; if ($?) { git tag v1 }` and `& "git"
/// tag v1`, and not `echo "x; git tag v1"`. `*` is any run of characters,
/// `?` one; the whole command must match.
pub fn command_matches(pattern: &str, command: &str, shell: Shell) -> bool {
    let pattern: Vec<char> = pattern.trim().chars().collect();
    if pattern.is_empty() {
        return false;
    }
    shell_commands(command, shell)
        .into_iter()
        .filter_map(command_text)
        .any(|c| wildcard(&pattern, &c.chars().collect::<Vec<_>>()))
}

/// Why command pattern `pattern` never matches (#332), or `None` when it
/// can: [`command_matches`] matches it with each command of a line on its
/// own, as [`command_text`] gives it. One that both shells split into
/// commands (`curl * | sh`, `*&&*`, `if ($?) { git tag* }`) matches none of
/// them; one that starts with what is taken off a command's front (`then git
/// tag*`, `RUST_LOG=1 cargo run*`, `"git" tag*`), no command. A separator in
/// quotes stays (`git commit -m "a|b"*`), and so does one that only one
/// shell splits (Bash's `\;`).
/// [`Store::create_rule_with`](crate::Store::create_rule_with) and
/// [`Store::set_rule_triggers`](crate::Store::set_rule_triggers) refuse such
/// a pattern.
pub(crate) fn command_pattern_problem(pattern: &str) -> Option<String> {
    let pattern = pattern.trim();
    if [Shell::Bash, Shell::PowerShell]
        .into_iter()
        .all(|shell| shell_commands(pattern, shell).len() > 1)
    {
        return Some(
            "a line is split into its commands at &, |, ;, (, ), {, }, a new line \
             and a comment, outside quotes, and the pattern is matched with each \
             command on its own: give one pattern per command, without these"
                .into(),
        );
    }
    match command_text(pattern) {
        Some(c) if c == pattern => None,
        c => Some(format!(
            "a command is matched without the shell keywords (if, then, do, ...), \
             the NAME=value assignments and the quotes of its program in front: \
             start the pattern at the program{}",
            c.map(|c| format!(", as `{c}`")).unwrap_or_default()
        )),
    }
}

/// The pieces of a command line that may each be a command (#202, #458):
/// split at `&`, `|`, `;`, a new line, `(`, `)`, `{` and `}` (the blocks of
/// `if ($?) { … }`, `$( … )` and `( … )`), except where they are text: in
/// quotes, escaped, in a comment (`#` at the start of a word, and
/// PowerShell's `<# … #>`), in a Bash here-document (the lines after the
/// one with `<<EOF`, to the one that is `EOF`) or a PowerShell here-string.
/// A quote that never closes takes the rest. What a quoted string runs
/// (`"$(git tag v1)"`) is left out with the text.
pub(crate) fn shell_commands(line: &str, shell: Shell) -> Vec<&str> {
    let b = line.as_bytes();
    let (bash, esc) = match shell {
        Shell::Bash => (true, b'\\'),
        Shell::PowerShell => (false, b'`'),
    };
    let mut pieces = Vec::new();
    // The here-documents opened on the current line: their text starts on
    // the next one.
    let mut heredocs: Vec<(&str, bool)> = Vec::new();
    let (mut start, mut i) = (0, 0);
    while i < b.len() {
        match b[i] {
            c if c == esc => i += 2,
            b'\'' => {
                // Bash's `$'…'` takes escapes, other single quotes none.
                let e = (bash && i > 0 && b[i - 1] == b'$').then_some(esc);
                i = after_quote(b, i + 1, b'\'', e);
            }
            b'"' => i = after_quote(b, i + 1, b'"', Some(esc)),
            b'@' if !bash
                && matches!(b.get(i + 1), Some(b'\'' | b'"'))
                && line_ends_blank(&b[i + 2..]) =>
            {
                i = after_here_string(b, i + 2, b[i + 1]);
            }
            b'<' if !bash && b.get(i + 1) == Some(&b'#') => {
                pieces.push(&line[start..i]);
                i = line[i + 2..].find("#>").map_or(b.len(), |n| i + 2 + n + 2);
                start = i;
            }
            b'#' if i == 0
                || matches!(b[i - 1], b' ' | b'\t' | b'\r' | b'\n' | b';' | b'&' | b'|') =>
            {
                pieces.push(&line[start..i]);
                i = line[i..].find('\n').map_or(b.len(), |n| i + n);
                start = i;
            }
            b'<' if bash && b.get(i + 1) == Some(&b'<') => {
                if b.get(i + 2) == Some(&b'<') {
                    // `<<<`: a here-string, the word after it an argument.
                    i += 3;
                } else if let Some((word, tabs, end)) = heredoc(line, i + 2) {
                    heredocs.push((word, tabs));
                    i = end;
                } else {
                    i += 2;
                }
            }
            b'\n' => {
                pieces.push(&line[start..i]);
                i += 1;
                for (word, tabs) in heredocs.drain(..) {
                    i = after_heredoc(line, i, word, tabs);
                }
                start = i;
            }
            b'&' | b'|' | b';' | b'(' | b')' | b'{' | b'}' => {
                pieces.push(&line[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    pieces.push(&line[start..]);
    pieces
}

/// Where a quoted string that starts at `from` (after its opening quote
/// `q`) ends: after its closing quote, or at the end. `esc` skips the
/// character after it. A doubled quote (PowerShell's `''`) closes and
/// opens again.
fn after_quote(b: &[u8], from: usize, q: u8, esc: Option<u8>) -> usize {
    let mut j = from;
    while j < b.len() {
        if Some(b[j]) == esc {
            j += 2;
        } else if b[j] == q {
            return j + 1;
        } else {
            j += 1;
        }
    }
    b.len()
}

/// Whether the line goes on with nothing but blanks: how PowerShell's
/// here-string opens (`@'` and the end of the line).
fn line_ends_blank(rest: &[u8]) -> bool {
    rest.iter()
        .position(|&c| c == b'\n')
        .is_some_and(|n| rest[..n].iter().all(|c| matches!(c, b' ' | b'\t' | b'\r')))
}

/// Where a PowerShell here-string opened by `@` and `q` ends: after the
/// `q@` that starts a line, or at the end.
fn after_here_string(b: &[u8], from: usize, q: u8) -> usize {
    let mut j = from;
    while let Some(n) = b[j..].iter().position(|&c| c == b'\n') {
        j += n + 1;
        if b.get(j) == Some(&q) && b.get(j + 1) == Some(&b'@') {
            return j + 2;
        }
    }
    b.len()
}

/// The here-document that `<<` opens, with the text after it starting at
/// `from`: the word that ends it (quoted or not), whether its lines lose
/// their leading tabs (`<<-`), and where the word ends on the line. `None`
/// when no word follows, or one that starts with a digit (`1<<2` is a
/// shift).
fn heredoc(line: &str, from: usize) -> Option<(&str, bool, usize)> {
    let b = line.as_bytes();
    let tabs = b.get(from) == Some(&b'-');
    let mut j = from + usize::from(tabs);
    while matches!(b.get(j), Some(b' ' | b'\t')) {
        j += 1;
    }
    let (word, end) = match *b.get(j)? {
        q @ (b'\'' | b'"') => {
            let n = line[j + 1..].find(char::from(q))?;
            (&line[j + 1..j + 1 + n], j + n + 2)
        }
        c if c.is_ascii_alphabetic() || c == b'_' || c == b'\\' => {
            let s = j + usize::from(c == b'\\');
            let n = line[s..]
                .find(|ch: char| ch.is_whitespace() || "'\";&|<>()".contains(ch))
                .unwrap_or(line.len() - s);
            (&line[s..s + n], s + n)
        }
        _ => return None,
    };
    (!word.is_empty()).then_some((word, tabs, end))
}

/// Where the text of a here-document that starts at `from` ends: after
/// the line that is its `word` (without leading tabs for `<<-`), or at
/// the end.
fn after_heredoc(line: &str, from: usize, word: &str, tabs: bool) -> usize {
    let mut j = from;
    while j < line.len() {
        let end = line[j..].find('\n').map_or(line.len(), |n| j + n);
        let text = &line[j..end];
        let text = if tabs {
            text.trim_start_matches('\t')
        } else {
            text
        };
        if text.trim_end() == word {
            return (end + 1).min(line.len());
        }
        j = end + 1;
    }
    line.len()
}

/// A piece of a command line ([`shell_commands`]) as a command pattern
/// sees it: trimmed, without the keywords (`then git tag v1`) and the
/// assignments (`RUSTDOCFLAGS="-D warnings" cargo doc`) in front, and its
/// program out of its quotes (PowerShell's `& "git" tag v1`). `None` when
/// nothing is left.
fn command_text(piece: &str) -> Option<std::borrow::Cow<'_, str>> {
    let text = from_program(piece);
    if text.is_empty() {
        return None;
    }
    if let Some(rest) = text.strip_prefix(['"', '\''])
        && let Some(n) = rest.find(char::from(text.as_bytes()[0]))
    {
        return Some(format!("{}{}", &rest[..n], &rest[n + 1..]).into());
    }
    Some(text.into())
}

/// A command of a line without the shell keywords (`then`, `!`) and the
/// `NAME=value` in front, trimmed.
pub(crate) fn from_program(piece: &str) -> &str {
    let mut text = piece.trim();
    while let Some(rest) = without_keyword(text).or_else(|| without_assignment(text)) {
        text = rest;
    }
    text
}

/// The shell keywords a command can follow (Bash's, and PowerShell's `if`,
/// `else`, `do`, `while` and `until`, whose own commands come in braces).
const COMMAND_KEYWORDS: [&str; 9] = [
    "!", "if", "then", "elif", "else", "do", "while", "until", "time",
];

/// `text` without the shell keyword in front (any case: PowerShell's
/// `Else`), or `None` when it does not start with one.
fn without_keyword(text: &str) -> Option<&str> {
    let (word, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    COMMAND_KEYWORDS
        .iter()
        .any(|k| k.eq_ignore_ascii_case(word))
        .then(|| rest.trim_start())
}

/// `text` without the `NAME=value` in front (a quoted value whole), or
/// `None` when it does not start with one followed by more.
fn without_assignment(text: &str) -> Option<&str> {
    let (name, value) = text.split_once('=')?;
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let end = match value.chars().next() {
        Some(q @ ('"' | '\'')) => 1 + value[1..].find(q)? + 1,
        _ => value.find(char::is_whitespace)?,
    };
    let rest = value[end..].trim_start();
    (!rest.is_empty() && rest.len() < value[end..].len()).then_some(rest)
}

/// `*` and `?` over characters, the whole text.
fn wildcard(p: &[char], t: &[char]) -> bool {
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}
