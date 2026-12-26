//! A long file in parts, for the agent to read in pieces.
//!
//! **Parts** ([`split_parts`]): a long file confuses the agent and costs a
//! long tool result, so it is read in parts of about [`PART_CHARS`]
//! characters. A part ends between blocks (a paragraph, a list, a code
//! block, a heading), never inside a sentence: an oversized paragraph is
//! split after a sentence ends (in Chinese and Japanese too, at a `。`
//! with no space after it, with the `」` or `）` it closes, but not at a
//! `．` before a digit or a Latin letter, as in `３．１４`: #471) or at
//! the start of a line that starts a list item, its indentation included
//! (one cut there, when a sentence ends just before it; the `.` of the
//! item's number, as in `12. `, ends no sentence: #641), and a
//! single sentence longer than a part stays whole up to four times a
//! part. Past that (minified text, a table in one line, a paragraph with
//! no stop it knows) it is cut just past a space, or between any two
//! characters where there is none. A code block is split
//! only when it alone is longer than a part, and then between lines. A
//! heading is never the last block of a part, nor a part's only text: the
//! block after it goes in with it even past the size. A part starts at a
//! heading when it is already well filled.
//! Each part says the headings it falls under. Joined, the parts are the
//! file, less the byte order mark an editor may put at its start: the
//! copy in the archive keeps it, the text read from it does not. An empty
//! file has no part: one an older version left to convert reads as empty,
//! and closes with `md_done` (#354). A file in
//! UTF-16 is archived as it is and read as text. One that does not read
//! whole but was archived anyway, by a version before #351, is read with a
//! warning first.

use crate::markdown::{Fenced, Fences};

/// About how many characters a part holds (~2 700 tokens).
pub const PART_CHARS: usize = 6000;

/// A part may exceed [`PART_CHARS`] to keep a sentence whole, up to this
/// many times; past that (minified text, a table in one line) it is cut
/// at a space.
const HARD_FACTOR: usize = 4;

// ----------------------------------------------------------------- parts

/// One part of a file, for reading in pieces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub text: String,
    /// 1-based, inclusive.
    pub first_line: usize,
    pub last_line: usize,
    /// The headings in force where the part starts, outermost first.
    pub under: Vec<String>,
}

/// A run of whole lines that a part never splits, unless it alone is
/// longer than a part.
#[derive(Debug, Clone)]
struct Block {
    text: String,
    first_line: usize,
    /// `Some(level)` for a heading line.
    heading: Option<usize>,
    code: bool,
    /// Headings in force before this block.
    under: Vec<String>,
}

impl Block {
    fn chars(&self) -> usize {
        self.text.chars().count()
    }

    fn lines(&self) -> usize {
        self.text.lines().count().max(1)
    }
}

/// The file as blocks: paragraphs and lists up to a blank line, code
/// blocks whole, headings alone. Blank lines stay with the block before.
/// Fences and headings are read by [`Fences`]: a `#` line in an indented
/// code block is no heading (#358).
fn blocks(text: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut under: Vec<(usize, String)> = Vec::new();
    let mut cur: Option<Block> = None;
    let mut fences = Fences::default();
    let trail = |under: &[(usize, String)]| under.iter().map(|(_, h)| h.clone()).collect();
    for (n, line) in text.split_inclusive('\n').enumerate() {
        let line_no = n + 1;
        let bare = line.trim_end_matches(['\n', '\r']);
        let read = fences.read(bare);
        let fenced = read.fenced;
        if matches!(fenced, Fenced::Inside | Fenced::Close) {
            let b = cur.as_mut().expect("a fence is inside a block");
            b.text.push_str(line);
            continue;
        }
        if fenced == Fenced::Open {
            if let Some(b) = cur.take() {
                out.push(b);
            }
            cur = Some(Block {
                text: line.to_owned(),
                first_line: line_no,
                heading: None,
                code: true,
                under: trail(&under),
            });
            continue;
        }
        let blank = bare.trim().is_empty();
        if blank {
            match cur.as_mut().or(out.last_mut()) {
                Some(b) => b.text.push_str(line),
                None => {
                    cur = Some(Block {
                        text: line.to_owned(),
                        first_line: line_no,
                        heading: None,
                        code: false,
                        under: Vec::new(),
                    });
                }
            }
            if let Some(b) = cur.take() {
                out.push(b);
            }
            continue;
        }
        if let Some((level, _)) = read.heading {
            if let Some(b) = cur.take() {
                out.push(b);
            }
            out.push(Block {
                text: line.to_owned(),
                first_line: line_no,
                heading: Some(level),
                code: false,
                under: trail(&under),
            });
            under.retain(|(l, _)| *l < level);
            under.push((level, bare.trim().to_owned()));
            continue;
        }
        match cur.as_mut() {
            Some(b) if !b.code => b.text.push_str(line),
            _ => {
                if let Some(b) = cur.take() {
                    out.push(b);
                }
                cur = Some(Block {
                    text: line.to_owned(),
                    first_line: line_no,
                    heading: None,
                    code: false,
                    under: trail(&under),
                });
            }
        }
    }
    if let Some(b) = cur.take() {
        out.push(b);
    }
    out
}

/// Whether `c` ends a sentence in Chinese or Japanese before `next`, with
/// no space after it (#471): the ideographic full stop, the wide `！` and
/// `？`, the halfwidth `｡` and the wide `．` of technical writing, unless
/// a digit or a Latin letter follows it, half or full width: then it is a
/// decimal point or the dot in a name (`３．１４`, `ｖ１．２`, `Ｕ．Ｓ`).
fn wide_stop(c: char, next: Option<char>) -> bool {
    match c {
        '。' | '！' | '？' | '｡' => true,
        '．' => !next.is_some_and(|n| {
            n.is_ascii_alphanumeric() || matches!(n, '０'..='９' | 'Ａ'..='Ｚ' | 'ａ'..='ｚ')
        }),
        _ => false,
    }
}

/// The quotes and brackets a sentence may close after its stop (`。」`,
/// `。）`, `。”` in Chinese).
const CLOSERS: &str = "」』）】〕〉》］｝〗〙｣”’)";

/// What may follow a wide stop before `next` and belongs with it, so the
/// next part does not start with it: another stop (`！？`), each checked
/// as [`wide_stop`] checks the first (`。．５`: the `．` stays with the
/// `５`), and the quote or bracket the sentence closes ([`CLOSERS`]).
fn after_stop(c: char, next: Option<char>) -> bool {
    wide_stop(c, next) || c == '!' || c == '?' || CLOSERS.contains(c)
}

/// Where a sentence ends inside `text`, in order: byte offsets just past
/// the end (after the punctuation and the whitespace that follows it),
/// and at each line that starts a list item. A Chinese or Japanese stop
/// ([`wide_stop`]) ends one with no space after it too, with the stops
/// and closing quotes that follow it ([`after_stop`]). When the
/// whitespace after a stop runs into a line that starts a list item
/// (`A.\n  - B.`), the two are one cut, at the start of that line: the
/// item keeps its indentation, as an item after no stop does, and no
/// piece is indentation alone. The `.` of a numbered item's marker
/// (`12. `) ends no sentence, so the number stays with the item's text
/// (#641).
///
/// In time proportional to `text`, whatever it holds (#471): each
/// character is looked at a bounded number of times, and the offsets come
/// out in order, with no sort. The stops a wide stop takes with it are
/// not looked at again (they would end the same sentence at the same
/// place, and a run of 100 000 `！` walked the rest of the run for each
/// one); the whitespace after a stop is walked by it at most three times
/// (past it, back to its last line break, that line's indentation once
/// more), and the loop goes on past it; a line is read up to its first
/// character that is not indentation, nor a digit of a numbered item.
fn sentence_ends(text: &str) -> Vec<usize> {
    let mut ends: Vec<usize> = Vec::new();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let next = |k: usize| chars.get(k + 1).map(|x| x.1);
    // Past the characters from `j` on that `keep` takes, each before the
    // one after it: the index there.
    let past = |mut j: usize, keep: &dyn Fn(char, Option<char>) -> bool| {
        while chars.get(j).is_some_and(|&(_, w)| keep(w, next(j))) {
            j += 1;
        }
        j
    };
    let space = |w: char, _: Option<char>| w.is_whitespace();
    let at = |j: usize| chars.get(j).map_or(text.len(), |x| x.0);
    // The byte of the last character of the list marker (the `-`, the `.`
    // of `12.`) on the line that starts at byte `i`, when it starts an
    // item; read past its indentation only: in a block, only blank lines
    // follow a blank one, so none of them starts an item further down.
    let item = |i: usize| {
        let t = text[i..].trim_start_matches(|w: char| w != '\n' && w.is_whitespace());
        let digits = t.len() - t.trim_start_matches(|d: char| d.is_ascii_digit()).len();
        let bullet = t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ ");
        let numbered = digits > 0 && t[digits..].starts_with(". ");
        (bullet || numbered).then_some(text.len() - t.len() + digits)
    };
    // The cut after a stop whose whitespace starts at `k`, and the index
    // past that whitespace. Of the lines that start in it, only the last
    // may start an item (the others are blank): then the cut is at the
    // start of that line, with its marker as `item` gives it, and else
    // past the whitespace.
    let cut_after = |k: usize| {
        let end = past(k, &space);
        let line = chars[k..end].iter().rev().find(|x| x.1 == '\n');
        let start = line.map(|x| x.0 + 1);
        match start.and_then(|l| Some((l, item(l)?))) {
            Some((l, m)) => (l, end, Some(m)),
            None => (at(end), end, None),
        }
    };
    // The marker of the last item the loop came to: its `.` is no stop.
    let mut marker = item(0);
    let mut k = 0;
    while let Some(&(i, c)) = chars.get(k) {
        let after = next(k);
        k += 1;
        if marker == Some(i) {
            continue;
        }
        let cut = if matches!(c, '.' | '!' | '?' | '…') && after.is_some_and(char::is_whitespace)
        {
            // Past the punctuation and the whitespace after it.
            let (cut, end, m) = cut_after(k);
            k = end;
            marker = m.or(marker);
            Some(cut)
        } else if wide_stop(c, after) {
            // Past the stop, what closes with it and any whitespace; the
            // offset where the next character starts, never `i + 1` (#470).
            let (cut, end, m) = cut_after(past(k, &after_stop));
            k = end;
            marker = m.or(marker);
            Some(cut)
        } else if c == '\n'
            && let Some(m) = item(i + 1)
        {
            marker = Some(m);
            Some(i + 1)
        } else {
            None
        };
        // The loop goes on past what the stop took, so each cut is past
        // the one before it.
        if let Some(e) = cut.filter(|&e| e < text.len()) {
            debug_assert!(
                ends.last().is_none_or(|&l| l < e),
                "{:?} then {e}",
                ends.last()
            );
            ends.push(e);
        }
    }
    ends
}

/// Cuts an oversized block into pieces of at most `max` characters where
/// it can: a paragraph after a sentence ends (a sentence longer than
/// `max` stays whole, up to [`HARD_FACTOR`] times it, and past that is
/// cut at a space, or anywhere with none), a code block between lines. In
/// time proportional to the block (#471): its characters are counted once
/// from cut to cut, and those of a piece cut at a space once more.
fn cut_block(b: &Block, max: usize) -> Vec<Block> {
    let text = &b.text;
    let cuts: Vec<usize> = if b.code {
        text.match_indices('\n')
            .map(|(i, _)| i + 1)
            .filter(|c| *c < text.len())
            .collect()
    } else {
        sentence_ends(text)
    };
    let len = |a: usize, z: usize| text[a..z].chars().count();
    // Each cut with the characters before it, so a piece's size is a
    // difference: counting it again for each cut took the square of the
    // block with a sentence every few characters.
    let mut counted = (0, 0);
    let cuts: Vec<(usize, usize)> = cuts
        .into_iter()
        .map(|c| {
            counted = (c, counted.1 + len(counted.0, c));
            counted
        })
        .collect();
    let total = counted.1 + len(counted.0, text.len());
    // Greedy: each piece runs to the last cut that keeps it within `max`;
    // with no such cut, to the next one (a long sentence stays whole).
    let mut bounds = vec![0];
    let mut start = (0, 0);
    let mut prev: Option<(usize, usize)> = None;
    for &(c, n) in &cuts {
        if n - start.1 > max
            && let Some(p) = prev.filter(|p| p.0 > start.0)
        {
            bounds.push(p.0);
            start = p;
        }
        prev = Some((c, n));
    }
    if total - start.1 > max
        && let Some(p) = prev.filter(|p| p.0 > start.0)
    {
        bounds.push(p.0);
    }
    bounds.push(text.len());
    // A piece still far past the limit (no sentence end in it): just past
    // a space, which may take more than one byte (NBSP, U+3000: #272).
    let mut fine = vec![0];
    for w in bounds.windows(2) {
        let (mut a, z) = (w[0], w[1]);
        let mut left = len(a, z);
        while left > max * HARD_FACTOR {
            let limit = text[a..z].char_indices().nth(max).map_or(z, |(i, _)| a + i);
            let cut = text[a..limit]
                .char_indices()
                .rfind(|(_, c)| c.is_whitespace())
                .map_or(limit, |(i, c)| a + i + c.len_utf8());
            left -= len(a, cut);
            fine.push(cut);
            a = cut;
        }
        fine.push(z);
    }
    fine.dedup();
    let mut line = b.first_line;
    fine.windows(2)
        .map(|w| {
            let piece = text[w[0]..w[1]].to_owned();
            let first_line = line;
            line += piece.matches('\n').count();
            Block {
                text: piece,
                first_line,
                heading: None,
                code: b.code,
                under: b.under.clone(),
            }
        })
        .collect()
}

/// Whether `text` has nothing to read: nothing but blank space, or
/// nothing (#354). It has no part.
pub(super) fn is_empty_text(text: &str) -> bool {
    text.trim().is_empty()
}

/// `text` in parts of about `max` characters (see the module docs).
/// Joined, the parts are `text`; one with nothing but blank space has none
/// (#354).
pub fn split_parts(text: &str, max: usize) -> Vec<Part> {
    if is_empty_text(text) {
        return Vec::new();
    }
    let mut all: Vec<Block> = Vec::new();
    for b in blocks(text) {
        if b.chars() > max {
            all.extend(cut_block(&b, max));
        } else {
            all.push(b);
        }
    }
    let mut parts: Vec<Vec<Block>> = Vec::new();
    let mut cur: Vec<Block> = Vec::new();
    let mut size = 0;
    for b in all {
        let n = b.chars();
        let full = size + n > max;
        let section = b.heading.is_some_and(|l| l <= 2) && size * 10 >= max * 6;
        // A part of headings alone is not closed: the block that follows
        // goes in with them even past `max`, which is only about (#349).
        if cur.iter().any(|x| x.heading.is_none()) && (full || section) {
            // A heading never ends a part: it goes with what follows.
            let mut carry = Vec::new();
            while cur.last().is_some_and(|x| x.heading.is_some()) {
                carry.insert(0, cur.pop().expect("checked"));
            }
            parts.push(std::mem::take(&mut cur));
            size = carry.iter().map(Block::chars).sum();
            cur = carry;
        }
        size += n;
        cur.push(b);
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
        .into_iter()
        .map(|blocks| {
            let first = &blocks[0];
            let last = blocks.last().expect("a part has blocks");
            let trailing_blank = last
                .text
                .lines()
                .rev()
                .take_while(|l| l.trim().is_empty())
                .count();
            Part {
                first_line: first.first_line,
                last_line: (last.first_line + last.lines() - 1)
                    .saturating_sub(trailing_blank)
                    .max(first.first_line),
                under: first.under.clone(),
                text: blocks.iter().map(|b| b.text.as_str()).collect(),
            }
        })
        .collect()
}
