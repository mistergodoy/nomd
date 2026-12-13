//! Which lines of a markdown text are code in a fence, read as CommonMark
//! reads them, so that a checkbox, a `#` line or a bullet shown as an
//! example in a code block is never taken for a task, a heading or an
//! item (#353). `import-md` ([`crate::import`]), the parts and the outline
//! of the `.md` files ([`crate::mdarchive`]) and the bodies `nomd web`
//! shows all read fences through [`Fences`].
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
//! The list item a line is in is the innermost one whose text starts at
//! or before the line's indentation. A marker (`-`, `+`, `*`, `1.`, `1)`)
//! followed by a space opens one, whose text starts after the spaces that
//! follow it (one space past the marker when five or more, or none,
//! follow). Simpler than CommonMark: a block quote is no container, a
//! line less indented than its item, even one lazily continuing a
//! paragraph, leaves the item, and a fence ends only at its closing fence
//! or at the end of the text, not when its list item ends, so a closing
//! fence written less indented than its opening still closes it.

/// What a line is, as [`Fences::read`] tells it.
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
    pub fn is_code(self) -> bool {
        self != Fenced::Outside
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
/// fenced code block. Every line goes through [`Fences::read`], blank
/// lines and headings included: they say which list item a fence is in.
#[derive(Debug, Clone, Default)]
pub struct Fences {
    /// The columns where the text of the open list items starts,
    /// outermost first.
    items: Vec<usize>,
    open: Option<Fence>,
}

impl Fences {
    /// What `line`, the next line of the text without its line ending,
    /// is.
    pub fn read(&mut self, line: &str) -> Fenced {
        let (indent, rest) = skip_blanks(line, 0);
        if let Some(f) = self.open {
            let run = run_of(rest, f.mark);
            let closes = indent.saturating_sub(f.base) <= 3
                && run >= f.len
                && rest[run..].trim_matches([' ', '\t']).is_empty();
            if closes {
                self.open = None;
                return Fenced::Close;
            }
            return Fenced::Inside;
        }
        if rest.is_empty() {
            return Fenced::Outside;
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
                // Indented code, or text continuing a paragraph.
                return Fenced::Outside;
            }
            if let Some(f) = opening(rest, base) {
                self.open = Some(f);
                return Fenced::Open;
            }
            let Some(n) = marker(rest) else {
                return Fenced::Outside;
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
                return Fenced::Outside;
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
        text.lines().map(|l| f.read(l)).collect()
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
}
