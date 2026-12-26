//! The code spans of a markdown text, and its blocks as CommonMark lays them
//! out. A span ends with its block (a blank line, a heading, a list item, a
//! nested quote...), and none is in code, in a fence or indented 4 columns.

use std::collections::HashMap;

/// Where the runs of backticks of `text` start that a run as long follows in
/// their block, in order: those that open a code span of markdown, as
/// CommonMark has it (`read_nesting`). A run is read whole. The blocks are
/// those of text, where a span may be (a paragraph, a heading, a row of a
/// table), read line by line as CommonMark lays them out ([`Blocks`]); a line
/// of code, in a fence or indented, is in none, and its backticks open
/// nothing.
///
/// The review of 8b1eecf: a backtick none closed in a heading of `#` and the
/// one of a contraction in a mapping on the next line were read as a span,
/// which took the braces of the mapping from the names after it, and a
/// password of letters went as prose. In one pass and one back over the
/// runs, keeping for each length the block of the last run seen, so no block
/// costs what those before it held.
pub(super) fn closed_runs(text: &str) -> Vec<usize> {
    // Each run: where it starts, how long it is, and its block.
    let mut runs: Vec<(usize, usize, usize)> = Vec::new();
    let mut blocks = Blocks::default();
    for (start, line) in lines(text) {
        let Some(block) = blocks.line(line) else {
            continue;
        };
        let mut chars = line.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if c == '`' {
                let mut run = 1;
                while chars.next_if(|&(_, n)| n == '`').is_some() {
                    run += 1;
                }
                runs.push((start + i, run, block));
            }
        }
    }
    let mut later: HashMap<usize, usize> = HashMap::new();
    let mut out = Vec::new();
    for &(at, run, block) in runs.iter().rev() {
        if later.insert(run, block) == Some(block) {
            out.push(at);
        }
    }
    out.reverse();
    out
}

/// The lines of `text`, each with the byte where it starts, without its
/// line break (`\n`, `\r\n` or `\r`).
fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = Some(0);
    std::iter::from_fn(move || {
        let start = at?;
        let rest = &text[start..];
        let Some(end) = rest.find(['\n', '\r']) else {
            at = None;
            return Some((start, rest));
        };
        let line_break = if rest[end..].starts_with("\r\n") {
            2
        } else {
            1
        };
        at = Some(start + end + line_break);
        Some((start, &rest[..end]))
    })
}

/// The blocks of markdown open where a text is read, line by line
/// ([`Blocks::line`]), as CommonMark lays them out, after its reference
/// implementation, cmark (#691). A line goes on with the containers open,
/// in order: a quote, with its `>` after up to three columns; a list item,
/// indented as deep as its text, or blank once it holds something. Past
/// them it may open others, then start a block in the last; a paragraph
/// goes on with a line of text in its containers, or with a lazy one, which
/// goes on with fewer of them and leaves the rest open (`> a` then `b`).
/// Columns count a tab up to the next multiple of 4. Not the reader the
/// readers of a markdown file's structure share ([`crate::markdown::Fences`],
/// #565), which by design tracks no paragraph and takes no quote for a
/// container: what ends a code span is the end of its paragraph.
/// - Indented 4 columns or more past its containers, a line starts no block
///   (the review of a1dd8d1: a fence of backticks so indented was read as
///   one, and the false fence took the span around the `}` of a mapping,
///   whose password of letters went as prose): in a paragraph, open or
///   lazy, it goes on with it; else it is code, as the lines after it that
///   are blank or as indented.
/// - A fence of code (three backticks or more with no backtick after them on
///   the line, or three tildes or more, after up to three columns) holds the
///   lines after it up to the one that closes it in the same containers (of
///   its character, as long or longer, after up to three columns, with only
///   spaces and tabs after it; the review of a1dd8d1: `> ~~~` in a fence
///   opened out of any quote closed it, and two passwords after it made a
///   span), to the end of those containers or of the text. Its lines are
///   code, and its own too.
/// - A quote, a heading of `#`, a fence, a thematic break and a row of a
///   table (`|` first) interrupt a paragraph; so does a list item, but in the
///   containers of the paragraph (the line goes on with all of them) only
///   as a bullet or the number 1, with text after its marker (the review of
///   a131fd3: `2.` in a paragraph ended a span that went on in it). A lazy
///   line is read in the containers it goes on with, where no paragraph is
///   open, so any item starts a block there: CommonMark's example of a
///   delimiter that changes (`1. foo`, `2. bar`, `3) baz`) starts a list at
///   `3)`, where the paragraph `bar` would take the line as lazy, and cmark
///   reads a quote alike (`> > a` then `> 2. b`: a list in the outer quote;
///   the review of a1dd8d1 read it by the letter of the rule, a lazy line).
/// - The line under a paragraph in its containers that is only `=`, or only
///   `-`, makes it a heading of setext and ends it.
///
/// Simpler than cmark: a block of HTML is read as a paragraph, and a row of
/// a table as a block alone, with no row of `-` asked under the first.
#[derive(Default)]
struct Blocks {
    /// The containers open, the outermost first.
    open: Vec<Container>,
    /// From which of them on all are list items that hold something: a
    /// line blank with no column left past the containers before goes
    /// on with them all at once, as with each, and changes none
    /// ([`Blocks::goes_on_with`]). Any index from which that holds will
    /// do: the lower, the fewer are visited one by one.
    filled_from: usize,
    /// The block of lines open in the last of them.
    leaf: Leaf,
    /// The number of the last block of text started.
    block: usize,
}

/// A container of markdown ([`Blocks`]).
#[derive(Clone, Copy)]
enum Container {
    /// A quote: its lines start with `>`.
    Quote,
    /// A list item: how many columns its lines take before its text, and
    /// whether it holds anything yet (one opened empty ends at a blank line).
    Item { width: usize, filled: bool },
}

/// The block of lines open in the last container ([`Blocks`]).
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Leaf {
    #[default]
    None,
    Paragraph,
    /// A fence of code: its character and how many.
    Fence {
        ch: u8,
        len: usize,
    },
    /// Code indented 4 columns.
    Indented,
}

/// A block a line starts past the containers it opens, but a paragraph
/// ([`Blocks::starts`]).
#[derive(Clone, Copy)]
enum Start {
    /// A block of text of one line: a heading of `#`, a row of a table.
    Alone,
    /// A thematic break, or the line under a heading of setext: the end of
    /// the paragraph, with no text.
    End,
    Fence {
        ch: u8,
        len: usize,
    },
    Indented,
}

impl Blocks {
    /// Reads the next line of the text (cmark's `S_process_line`): the
    /// number of the block of text it is in, if it is in one (a paragraph,
    /// a heading of `#`, a row of a table); `None` for a blank line, a line
    /// of code (in a fence, its own included, or indented), a thematic break
    /// and the line under a heading of setext.
    fn line(&mut self, line: &str) -> Option<usize> {
        let mut at = Cursor::new(line.as_bytes());
        let blockers = blockers(at.line);
        let matched = self.goes_on_with(&mut at);
        let all = matched == self.open.len();
        if all && self.in_code(&mut at) {
            return None;
        }
        let blank = at.blank();
        // The paragraph goes on in its containers, unless a block starts.
        let paragraph = all && self.leaf == Leaf::Paragraph && !blank;
        let (opened, start) = self.starts(&mut at, paragraph, &blockers);
        let starts_none = opened.is_empty() && start.is_none();
        if starts_none && !blank && self.leaf == Leaf::Paragraph && !paragraph {
            // A lazy line: the paragraph goes on, and the containers it
            // does not go on with stay open.
            return Some(self.block);
        }
        self.open_in(matched, opened);
        let (leaf, text) = match start {
            Some(Start::Alone) => (Leaf::None, true),
            Some(Start::End) => (Leaf::None, false),
            Some(Start::Fence { ch, len }) => (Leaf::Fence { ch, len }, false),
            Some(Start::Indented) => (Leaf::Indented, false),
            None if at.blank() => (Leaf::None, false),
            None => (Leaf::Paragraph, true),
        };
        self.leaf = leaf;
        let goes_on = paragraph && starts_none;
        if text && !goes_on {
            self.block += 1;
        }
        text.then_some(self.block)
    }

    /// How many of the containers open, from the outermost, the line goes on
    /// with, read past what each takes of it.
    fn goes_on_with(&mut self, at: &mut Cursor<'_>) -> usize {
        let count = self.open.len();
        let mut matched = 0;
        // Of the containers, the first where the line is blank with no
        // column left: from it on, one goes on with the line only as an item
        // that holds something, and takes nothing of it. Before it, each that
        // goes on takes a column of the line at least.
        let mut bare = None;
        for container in &mut self.open {
            let (first, indent) = at.nonspace();
            let blank = first == at.line.len();
            if blank && indent == 0 {
                if matched >= self.filled_from {
                    // Not visited one by one (the review of 2fdbee7: many
                    // items one in the other and as many blank lines after
                    // them cost the square of their number).
                    matched = count;
                    break;
                }
                bare.get_or_insert(matched);
            }
            match container {
                Container::Quote if indent <= 3 && at.line.get(first) == Some(&b'>') => {
                    at.quote(indent);
                }
                Container::Item { width, filled } if indent >= *width => {
                    at.advance(*width);
                    *filled |= !blank;
                }
                Container::Item { filled: true, .. } if blank => at.advance(indent),
                _ => break,
            }
            matched += 1;
        }
        // Those that went on past `bare` hold something; those that did not
        // close with the line, a blank one, which no paragraph takes as lazy.
        if let Some(bare) = bare {
            self.filled_from = self.filled_from.min(bare);
        }
        matched
    }

    /// Whether a line that goes on with all the containers is of the code
    /// open in the last: of a fence, which it may close, or indented.
    fn in_code(&mut self, at: &mut Cursor<'_>) -> bool {
        let (first, indent) = at.nonspace();
        match self.leaf {
            Leaf::Fence { ch, len } => {
                let rest = &at.line[first..];
                let run = lead(rest, ch);
                if indent <= 3 && run >= len && spaces_only(&rest[run..]) {
                    self.leaf = Leaf::None;
                }
                true
            }
            Leaf::Indented => indent >= 4 || first == at.line.len(),
            _ => false,
        }
    }

    /// What the line starts past the containers it goes on with: those it
    /// opens, in order, and the block in the last of them, if it is no
    /// paragraph. `paragraph`: whether one goes on in its containers with the
    /// line, unless a block starts.
    fn starts(
        &self,
        at: &mut Cursor<'_>,
        paragraph: bool,
        blockers: &Blockers,
    ) -> (Vec<Container>, Option<Start>) {
        let mut opened: Vec<Container> = Vec::new();
        let start = loop {
            let (first, indent) = at.nonspace();
            let rest = &at.line[first..];
            if indent >= 4 {
                // Code, but where a paragraph may take it as a lazy line.
                let lazy = opened.is_empty() && self.leaf == Leaf::Paragraph;
                break (!lazy && !rest.is_empty()).then_some(Start::Indented);
            }
            let Some(&c) = rest.first() else {
                break None;
            };
            if c == b'>' {
                at.quote(indent);
                opened.push(Container::Quote);
                continue;
            }
            // In the paragraph's containers, under it.
            let under = paragraph && opened.is_empty();
            let hashes = lead(rest, b'#');
            if (1..=6).contains(&hashes) && apart(&rest[hashes..]) {
                break Some(Start::Alone);
            }
            if matches!(c, b'`' | b'~') {
                let len = lead(rest, c);
                if len >= 3 && (c == b'~' || !rest[len..].contains(&b'`')) {
                    break Some(Start::Fence { ch: c, len });
                }
            }
            let underline = matches!(c, b'=' | b'-') && spaces_only(&rest[lead(rest, c)..]);
            let thematic = blockers
                .iter()
                .find(|&&(t, _)| t == c)
                .is_some_and(|&(_, last)| last.is_none_or(|last| last < first))
                && rest.iter().filter(|&&b| b == c).count() >= 3;
            if (under && underline) || thematic {
                break Some(Start::End);
            }
            if c == b'|' {
                break Some(Start::Alone);
            }
            let Some((width, one)) = marker(rest) else {
                break None;
            };
            let text = !spaces_only(&rest[width..]);
            if under && !(one && text) {
                break None;
            }
            opened.push(Container::Item {
                width: at.item(indent + width, text),
                filled: text,
            });
        };
        (opened, start)
    }

    /// Closes the containers past the first `matched`, and opens those of
    /// `opened` in the last one left.
    fn open_in(&mut self, matched: usize, opened: Vec<Container>) {
        self.open.truncate(matched);
        self.filled_from = self.filled_from.min(matched);
        let held = |c: &Container| matches!(c, Container::Item { filled: true, .. });
        if let Some(last) = opened.iter().rposition(|c| !held(c)) {
            self.filled_from = matched + last + 1;
        }
        self.open.extend(opened);
    }
}

/// Of `*`, `-` and `_`, the last byte of a line that is no space, no tab and
/// not that character ([`blockers`]).
type Blockers = [(u8, Option<usize>); 3];

/// The [`Blockers`] of `line`: a thematic break of a character starts past its
/// own. Looked for once (the review of 27c7322: at each bullet of a line of
/// many, `- - … x`, the rest of the line was read to its end).
fn blockers(line: &[u8]) -> Blockers {
    b"*-_".map(|c| {
        let last = line
            .iter()
            .rposition(|&b| !matches!(b, b' ' | b'\t') && b != c);
        (c, last)
    })
}

/// Where a line of markdown is read ([`Blocks::line`]): the byte, and the
/// column there, which a tab moves to the next multiple of 4; a tab may be
/// taken in part (the space after a `>`), so the column may be inside it.
/// `ahead`: the first byte from a byte before on that is not a space or a
/// tab, and its column, once looked for ([`Cursor::nonspace`]).
#[derive(Clone, Copy)]
struct Cursor<'a> {
    line: &'a [u8],
    off: usize,
    col: usize,
    ahead: Option<(usize, usize)>,
}

impl<'a> Cursor<'a> {
    /// At the start of `line`.
    fn new(line: &'a [u8]) -> Self {
        Cursor {
            line,
            off: 0,
            col: 0,
            ahead: None,
        }
    }

    /// The first byte from here on that is not a space or a tab, and how
    /// many columns come before it. Looked for again only past the one found
    /// before: the columns of a byte are the same from wherever in the
    /// spaces before it the cursor stands, a tab ending at the next multiple
    /// of 4 (the review of 27c7322: each container of a line looked for it
    /// over the spaces left, and a line of many items one in the other, then
    /// one of as many spaces, cost the square of their number).
    fn nonspace(&mut self) -> (usize, usize) {
        let (at, col) = match self.ahead {
            Some((at, col)) if at >= self.off => (at, col),
            _ => {
                let mut at = self.off;
                let mut col = self.col;
                while let Some(&b) = self.line.get(at) {
                    match b {
                        b' ' => col += 1,
                        b'\t' => col += 4 - col % 4,
                        _ => break,
                    }
                    at += 1;
                }
                self.ahead = Some((at, col));
                (at, col)
            }
        };
        (at, col - self.col)
    }

    /// Whether only spaces and tabs are left of the line.
    fn blank(&mut self) -> bool {
        self.nonspace().0 == self.line.len()
    }

    /// Moves on `n` columns, over spaces, tabs and the ASCII of a marker:
    /// a tab wider than what is left of them is taken in part.
    fn advance(&mut self, mut n: usize) {
        while n > 0 {
            let Some(&b) = self.line.get(self.off) else {
                break;
            };
            let width = if b == b'\t' { 4 - self.col % 4 } else { 1 };
            let step = width.min(n);
            self.col += step;
            n -= step;
            if step == width {
                self.off += 1;
            }
        }
    }

    /// Past the `>` of a quote after `indent` columns, and the space or tab
    /// after it, if any (one column of it).
    fn quote(&mut self, indent: usize) {
        self.advance(indent + 1);
        if matches!(self.line.get(self.off), Some(b' ' | b'\t')) {
            self.advance(1);
        }
    }

    /// Past the marker of a list item, which ends `marker` columns from here,
    /// to its text, if the line has any (`text`): how many columns that takes.
    /// The text starts past one to four spaces after the marker; more, or none
    /// before the end of the line, and it starts one past the marker.
    fn item(&mut self, marker: usize, text: bool) -> usize {
        self.advance(marker);
        let mut past = *self;
        let mut spaces = 0;
        while spaces <= 5 && matches!(past.line.get(past.off), Some(b' ' | b'\t')) {
            past.advance(1);
            spaces += 1;
        }
        if (1..5).contains(&spaces) && text {
            *self = past;
            marker + spaces
        } else {
            self.advance(1);
            marker + 1
        }
    }
}

/// How many bytes `c` starts `s` with.
fn lead(s: &[u8], c: u8) -> usize {
    s.iter().take_while(|&&b| b == c).count()
}

/// Whether `s` is empty or starts with a space or a tab.
fn apart(s: &[u8]) -> bool {
    s.first().is_none_or(|b| matches!(b, b' ' | b'\t'))
}

/// Whether `s` holds only spaces and tabs.
fn spaces_only(s: &[u8]) -> bool {
    s.iter().all(|b| matches!(b, b' ' | b'\t'))
}

/// The marker of a list item that starts `s`, if one does: how many bytes
/// it takes, and whether it is a bullet or the number 1. A bullet is `-`,
/// `+` or `*`; a number, one to nine digits and `.` or `)`; then a space, a
/// tab or the end of the line.
fn marker(s: &[u8]) -> Option<(usize, bool)> {
    let digits = s.iter().take_while(|b| b.is_ascii_digit()).count();
    let (width, one) = match *s.first()? {
        b'-' | b'+' | b'*' => (1, true),
        _ if (1..=9).contains(&digits) && matches!(s.get(digits), Some(b'.' | b')')) => {
            let number = s[..digits]
                .iter()
                .fold(0u32, |n, b| n * 10 + u32::from(b - b'0'));
            (digits + 1, number == 1)
        }
        _ => return None,
    };
    apart(&s[width..]).then_some((width, one))
}

#[cfg(test)]
mod tests;
