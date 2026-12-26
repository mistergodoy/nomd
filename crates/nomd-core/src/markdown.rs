//! Which lines of a markdown text are code in a fence and which are
//! headings, read as CommonMark reads them, so that a checkbox, a `#` line
//! or a bullet shown as an example in a code block is never taken for a
//! task, a heading or an item (#353, #358). `import-md`
//! ([`crate::import`]), the parts and the outline of the `.md` files
//! ([`crate::mdarchive`]) and the bodies `nomd web` shows all read lines
//! through [`Fences`].
//!
//! A fence is a run of three or more backticks or of three or more
//! tildes, indented at most three columns past the text of the list item
//! it is in (a tab counts up to the next multiple of four); after
//! backticks, the rest of the line has no backtick (```` ```x``` ```` is
//! inline code). Its block ends at a line holding only a run of the same
//! character at least as long, indented the same way, or at the end of
//! the text: a shorter run, the other character or a run with text after
//! it is code.
//!
//! A heading is one to six `#` followed by a space, a tab or the end of
//! the line, outside a fence and indented, like a fence, at most three
//! columns past the text of its list item. A line indented more
//! (`    # install` at the margin: a shell comment in an indented code
//! block) is indented code, or text continuing a paragraph; neither is a
//! fence or a heading. Which of the two it is says
//! [`Line::indented_code`] (#566): code after a blank line, a heading, a
//! fenced block or a line of indented code, or at the start of the text;
//! right under a line of text, that line going on.
//!
//! The list item a line is in is the innermost one whose text starts at
//! or before the line's indentation. A marker (`-`, `+`, `*`, `1.`, `1)`)
//! followed by a space opens one, whose text starts after the spaces that
//! follow it (one space past the marker when five or more, or none,
//! follow). Simpler than CommonMark: a block quote is no container; a
//! line less indented than its item, even one lazily continuing a
//! paragraph, leaves the item; a marker opens an item even where
//! CommonMark reads it as text going on with a paragraph (a number other
//! than 1, or nothing after it, right under a line of the paragraph); a
//! `#` right after a marker (`- # x`) is the item's text, not a heading,
//! and a line underlined with `===` or `---` (a setext heading) is text;
//! and a fence ends only at its closing fence or at the end of the text,
//! not when its list item ends, so a closing fence written less indented
//! than its opening still closes it.

/// Where a line is, as to fenced code: [`Line::fenced`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fenced {
    /// Not in a fenced code block.
    Outside,
    /// The fence that opens a block.
    Open,
    /// A line of code inside the block.
    Inside,
    /// The fence that closes it.
    Close,
}

impl Fenced {
    /// Whether the line is part of a fenced code block, its fences
    /// included.
    pub(crate) fn is_code(self) -> bool {
        self != Fenced::Outside
    }
}

/// What a line is, as [`Fences::read`] tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line<'a> {
    /// Whether it is in a fenced code block.
    pub fenced: Fenced,
    /// The heading it is, outside code: its level (1 to 6) and its text,
    /// trimmed, without the `#`s.
    pub heading: Option<(usize, &'a str)>,
    /// Whether it is code in an indented block: what looks like a list
    /// item in it is none (#566).
    pub indented_code: bool,
}

impl Line<'_> {
    /// A line that is no heading.
    fn no_heading(fenced: Fenced) -> Self {
        Line {
            fenced,
            heading: None,
            indented_code: false,
        }
    }
}

/// The fence a block opened with.
#[derive(Debug, Clone, Copy)]
struct Fence {
    mark: char,
    len: usize,
    /// The column the text of its list item starts at (0 outside one).
    base: usize,
}

/// Reads a text line by line, in order, and says which lines are in a
/// fenced code block and which are headings. Every line goes through
/// [`Fences::read`], blank lines and headings included: they say which
/// list item a fence or a heading is in.
#[derive(Debug, Clone, Default)]
pub struct Fences {
    /// The columns where the text of the open list items starts,
    /// outermost first.
    items: Vec<usize>,
    open: Option<Fence>,
    /// The line before is text that an indented one goes on with, not a
    /// blank line, a heading or code.
    text_above: bool,
}

impl Fences {
    /// What `line`, the next line of the text without its line ending,
    /// is.
    pub fn read<'a>(&mut self, line: &'a str) -> Line<'a> {
        let read = self.next(line);
        self.text_above = !(read.fenced.is_code()
            || read.heading.is_some()
            || read.indented_code
            || skip_blanks(line, 0).1.is_empty());
        read
    }

    /// [`Fences::read`], but for what the line leaves for the next one.
    fn next<'a>(&mut self, line: &'a str) -> Line<'a> {
        let (indent, rest) = skip_blanks(line, 0);
        if let Some(f) = self.open {
            let run = run_of(rest, f.mark);
            let closes = indent.saturating_sub(f.base) <= 3
                && run >= f.len
                && rest[run..].trim_matches([' ', '\t']).is_empty();
            if closes {
                self.open = None;
                return Line::no_heading(Fenced::Close);
            }
            return Line::no_heading(Fenced::Inside);
        }
        if rest.is_empty() {
            return Line::no_heading(Fenced::Outside);
        }
        while self.items.last().is_some_and(|&text| text > indent) {
            self.items.pop();
        }
        // The line, then the text after each list marker it starts with
        // (`- ```sh` opens a fence in a list item).
        let (mut col, mut rest) = (indent, rest);
        loop {
            let base = self.items.last().copied().unwrap_or(0);
            if col - base > 3 {
                // Indented code, or text continuing a paragraph (#358);
                // past a marker of its own, the item's text.
                return Line {
                    indented_code: col == indent && !self.text_above,
                    ..Line::no_heading(Fenced::Outside)
                };
            }
            if let Some(f) = opening(rest, base) {
                self.open = Some(f);
                return Line::no_heading(Fenced::Open);
            }
            let Some(n) = marker(rest) else {
                // Only the line's own `#`, not one after a marker.
                let heading = heading(rest).filter(|_| col == indent);
                return Line {
                    heading,
                    ..Line::no_heading(Fenced::Outside)
                };
            };
            let end = col + n;
            let (after, text) = skip_blanks(&rest[n..], end);
            let starts = if text.is_empty() || after - end > 4 {
                end + 1
            } else {
                after
            };
            self.items.push(starts);
            if text.is_empty() {
                return Line::no_heading(Fenced::Outside);
            }
            (col, rest) = (after, text);
        }
    }
}

/// Past the spaces and tabs `s` starts with, `s` being at column `col`:
/// the column reached (a tab goes to the next multiple of four) and the
/// rest of `s`.
fn skip_blanks(s: &str, mut col: usize) -> (usize, &str) {
    let rest = s.trim_start_matches([' ', '\t']);
    for b in s[..s.len() - rest.len()].bytes() {
        col = if b == b'\t' {
            col + 4 - col % 4
        } else {
            col + 1
        };
    }
    (col, rest)
}

/// How many `mark`s `s` starts with (each one byte).
fn run_of(s: &str, mark: char) -> usize {
    s.len() - s.trim_start_matches(mark).len()
}

/// The fence `s` (a line past its indentation) opens.
fn opening(s: &str, base: usize) -> Option<Fence> {
    let mark = s.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let len = run_of(s, mark);
    let backtick_after = mark == '`' && s[len..].contains('`');
    (len >= 3 && !backtick_after).then_some(Fence { mark, len, base })
}

/// The heading `s` (a line past its indentation) is: one to six `#` and
/// a space, a tab or the end of the line (`#12` is a reference). Its
/// level and its text.
fn heading(s: &str) -> Option<(usize, &str)> {
    let level = run_of(s, '#');
    let text = &s[level..];
    let ends = text.is_empty() || text.starts_with([' ', '\t']);
    ((1..=6).contains(&level) && ends).then(|| (level, text.trim()))
}

/// The length of the list marker `s` (a line past its indentation)
/// starts with: `-`, `+` or `*`, or up to nine digits and `.` or `)`,
/// followed by a space, a tab or the end of the line.
fn marker(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let n = match b.first()? {
        b'-' | b'+' | b'*' => 1,
        _ => {
            let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
            if !(1..=9).contains(&digits) || !matches!(b.get(digits), Some(b'.' | b')')) {
                return None;
            }
            digits + 1
        }
    };
    matches!(b.get(n), None | Some(b' ' | b'\t')).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::Fenced::{Close, Inside, Open, Outside};
    use super::*;

    fn read(text: &str) -> Vec<Fenced> {
        let mut f = Fences::default();
        text.lines().map(|l| f.read(l).fenced).collect()
    }

    /// The level of each line that is a heading.
    fn headings(text: &str) -> Vec<Option<usize>> {
        let mut f = Fences::default();
        text.lines()
            .map(|l| f.read(l).heading.map(|h| h.0))
            .collect()
    }

    #[test]
    fn backticks_and_tildes_close_with_the_same_mark_at_least_as_long() {
        assert_eq!(
            read("text\n~~~md\n- [ ] x\n```\n~~\n~~~\nafter"),
            [Outside, Open, Inside, Inside, Inside, Close, Outside]
        );
        assert_eq!(
            read("````md\n```\n~~~~\n`````\nafter"),
            [Open, Inside, Inside, Close, Outside]
        );
        // A run with text after it is code; spaces after it are not text.
        assert_eq!(
            read("```\n```rust\n```  \t\nafter"),
            [Open, Inside, Close, Outside]
        );
        // Unclosed: code to the end.
        assert_eq!(read("~~~\n# a\n\n- b"), [Open, Inside, Inside, Inside]);
        // Two marks are not a fence; backticks after the run make inline
        // code; tildes take anything after them.
        assert_eq!(
            read("``\n```x```\n``` a`b\n~~~ a`b\n~~~"),
            [Outside, Outside, Outside, Open, Close]
        );
    }

    #[test]
    fn indentation_counts_from_the_text_of_the_list_item() {
        // At the margin, up to three spaces; four are indented code, also
        // for the closing fence.
        assert_eq!(read("   ```\n    ```\n   ```"), [Open, Inside, Close]);
        assert_eq!(read("    ```\n- [ ] x"), [Outside, Outside]);
        assert_eq!(read("\t```"), [Outside]);
        // In a nested item, from where its text starts.
        assert_eq!(
            read("- [ ] a\n  - [ ] b\n\n    ~~~\n    # c\n    ~~~\n- d"),
            [Outside, Outside, Outside, Open, Inside, Close, Outside]
        );
        assert_eq!(
            read("1. a\n\n      ```\n      x\n      ```\n       ```"),
            [Outside, Outside, Open, Inside, Close, Outside]
        );
        // A line less indented leaves the item: six spaces past the
        // margin, no longer past the item's text, are indented code.
        assert_eq!(read("- a\n  - b\n      ```"), [Outside, Outside, Open]);
        assert_eq!(
            read("- a\n  - b\nc\n      ```"),
            [Outside, Outside, Outside, Outside]
        );
        // A closing fence less indented than its opening closes it.
        assert_eq!(
            read("- a\n  ```\n  b\n```\nc"),
            [Outside, Open, Inside, Close, Outside]
        );
    }

    #[test]
    fn a_fence_can_follow_list_markers_on_their_line() {
        assert_eq!(
            read("- ```sh\n  # x\n  ```\n- [ ] y"),
            [Open, Inside, Close, Outside]
        );
        assert_eq!(
            read("1. - ~~~\n     - [ ] x\n     ~~~"),
            [Open, Inside, Close]
        );
        // Five spaces after the marker: the text is indented code.
        assert_eq!(read("-     ```\nx"), [Outside, Outside]);
        // Not a marker: no space after it, or a thematic break.
        assert_eq!(read("-```\n---\nx"), [Outside, Outside, Outside]);
        // A tab after the marker goes to the next multiple of four.
        assert_eq!(read("-\t```\n    x\n    ```"), [Open, Inside, Close]);
    }

    /// #358: a `#` line indented four columns past the text of its list
    /// item (past the margin, outside one) is indented code, or text
    /// going on with a paragraph, never a heading; nor is one in a fence.
    #[test]
    fn a_heading_is_indented_at_most_three_columns_past_its_list_item() {
        let mut f = Fences::default();
        assert_eq!(
            f.read("  ## Setup  ").heading,
            Some((2, "Setup")),
            "trimmed, without the #s"
        );
        // One to six `#`, then a space, a tab or the end of the line.
        assert_eq!(
            headings("# a\n######\tb\n#\n####### c\n#12\n#x"),
            [Some(1), Some(6), Some(1), None, None, None]
        );
        // At the margin: indented code after a blank line, text going on
        // with the paragraph right under one; a tab is four columns.
        assert_eq!(
            headings("Texto.\n\n   # a\n    # b\n\t# c\nMais.\n    # d"),
            [None, None, Some(1), None, None, None, None]
        );
        // In a list item, from where its text starts, however deep.
        assert_eq!(
            headings("- a\n    # b\n  - c\n\n      # d\n        # e"),
            [None, Some(1), None, None, Some(1), None]
        );
        assert_eq!(
            headings("1. a\n\n      # b\n       # c"),
            [None, None, Some(1), None]
        );
        // A line less indented than the item's text leaves the item.
        assert_eq!(headings("- a\nb\n    # c"), [None, None, None]);
        // After a marker, `#` is the item's text; in a fence, code.
        assert_eq!(
            headings("- # a\n```\n# b\n```\n~~~~\n    # c\n~~~~"),
            [None; 7]
        );
    }

    /// #566: an indented line is code after a blank line, a heading, a
    /// block of code or nothing, and text right under a line of text.
    #[test]
    fn an_indented_line_is_code_but_under_a_line_of_text() {
        let code = |text: &str| -> Vec<bool> {
            let mut f = Fences::default();
            text.lines().map(|l| f.read(l).indented_code).collect()
        };
        assert_eq!(code("    a\n    b\n\n    c"), [true, true, false, true]);
        assert_eq!(code("Text.\n    a\n    b"), [false; 3]);
        assert_eq!(code("Text.\n\n\ta\nb"), [false, false, true, false]);
        assert_eq!(code("# T\n    a"), [false, true]);
        assert_eq!(code("```\nx\n```\n    a"), [false, false, false, true]);
        // In a list item, from where its text starts.
        assert_eq!(
            code("- a\n\n    - b\n\n          c\n        d"),
            [false, false, false, false, true, false]
        );
        assert_eq!(code("- a\n\n      - b"), [false, false, true]);
    }
}
