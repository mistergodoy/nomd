//! A hook matcher that is a JavaScript regular expression (Claude Code's and
//! ZCode's), read with the regex crate: only when the two read it alike
//! ([`read`]).

use regex_syntax::ast::{
    self, AssertionKind, Ast, ClassSetBinaryOp, ClassSetItem, GroupKind, HexLiteralKind, Literal,
    LiteralKind, SpecialLiteralKind, Visitor,
};

/// `pattern` as the regex crate reads it, when JavaScript (with no flag)
/// reads it so too for a name in ASCII. `None` for one the crate refuses (a
/// lookahead), and for one with syntax that JavaScript refuses or takes for
/// something else (#885): to it `^\x{61}uto$` is 61 `x`, not `auto`.
///
/// What is alike is listed, not what differs: one left out costs a note of
/// `init`'s or a second group, one taken by mistake a hook that never runs.
pub fn read(pattern: &str) -> Option<regex::Regex> {
    // JavaScript takes a character over U+FFFF for two.
    if pattern.chars().any(|c| c > '\u{FFFF}') {
        return None;
    }
    let ast = ast::parse::Parser::new().parse(pattern).ok()?;
    ast::visit(&ast, Alike { pattern }).ok()?;
    regex::Regex::new(pattern).ok()
}

/// Goes through an expression, and stops at what JavaScript reads otherwise.
struct Alike<'p> {
    pattern: &'p str,
}

/// `Ok` when `alike`.
fn only(alike: bool) -> Result<(), ()> {
    if alike { Ok(()) } else { Err(()) }
}

/// Not `\x{61}`, `\U00000061` or `\a`.
fn literal(l: &Literal) -> bool {
    match &l.kind {
        LiteralKind::Verbatim | LiteralKind::Meta | LiteralKind::Superfluous => true,
        LiteralKind::HexFixed(kind) => {
            matches!(kind, HexLiteralKind::X | HexLiteralKind::UnicodeShort)
        }
        LiteralKind::Special(kind) => !matches!(kind, SpecialLiteralKind::Bell),
        LiteralKind::Octal | LiteralKind::HexBrace(_) => false,
    }
}

impl Visitor for Alike<'_> {
    type Output = ();
    type Err = ();

    fn finish(self) -> Result<(), ()> {
        Ok(())
    }

    fn visit_pre(&mut self, ast: &Ast) -> Result<(), ()> {
        let text = |span: &ast::Span| &self.pattern[span.start.offset..span.end.offset];
        only(match ast {
            Ast::Empty(_)
            | Ast::Dot(_)
            | Ast::ClassPerl(_)
            | Ast::Alternation(_)
            | Ast::Concat(_) => true,
            // `(?i)`, `\pL`.
            Ast::Flags(_) | Ast::ClassUnicode(_) => false,
            Ast::Literal(l) => literal(l),
            // Not `\A`, `\z`, `\<` or `\b{start}`.
            Ast::Assertion(a) => matches!(
                a.kind,
                AssertionKind::StartLine
                    | AssertionKind::EndLine
                    | AssertionKind::WordBoundary
                    | AssertionKind::NotWordBoundary
            ),
            // To JavaScript `[]` and `[^]` are whole classes, and `[--a]` has
            // a range.
            Ast::ClassBracketed(c) => {
                let inside = &text(&c.span)[1..];
                let inside = inside.strip_prefix('^').unwrap_or(inside);
                !inside.starts_with(']') && !inside.starts_with("--")
            }
            // It refuses `a**` and `^*`, and takes `a{ 2 }` for the text.
            Ast::Repetition(r) => {
                let op = text(&r.op.span);
                !matches!(*r.ast, Ast::Repetition(_) | Ast::Assertion(_))
                    && !op.contains(char::is_whitespace)
            }
            Ast::Group(g) => match &g.kind {
                GroupKind::CaptureIndex(_) => true,
                // Not `(?P<name>a)`, nor a name it refuses (`a.b`).
                GroupKind::CaptureName {
                    starts_with_p,
                    name,
                } => {
                    !starts_with_p
                        && name
                            .name
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '_')
                }
                // Not `(?i:a)`.
                GroupKind::NonCapturing(flags) => flags.items.is_empty(),
            },
        })
    }

    fn visit_class_set_item_pre(&mut self, item: &ClassSetItem) -> Result<(), ()> {
        only(match item {
            ClassSetItem::Empty(_) | ClassSetItem::Perl(_) | ClassSetItem::Union(_) => true,
            ClassSetItem::Literal(l) => literal(l),
            ClassSetItem::Range(r) => literal(&r.start) && literal(&r.end),
            // `[[:alpha:]]`, `[\pL]`, `[a[b]]`.
            ClassSetItem::Ascii(_) | ClassSetItem::Unicode(_) | ClassSetItem::Bracketed(_) => false,
        })
    }

    /// `[a-z&&b]`, `[a-z--b]`, `[a~~b]`.
    fn visit_class_set_binary_op_pre(&mut self, _: &ClassSetBinaryOp) -> Result<(), ()> {
        Err(())
    }
}

#[cfg(test)]
mod tests {
    use super::read;

    /// Each was tried in JavaScript, where it matches `auto`.
    #[test]
    fn what_both_read_alike_is_read() {
        for pattern in [
            "",
            ".*",
            "^auto$",
            "^(?:manual|auto)$",
            "^(auto)$",
            "^(?<kind>auto)$",
            r"^\x61uto$",
            r"^\u0061uto$",
            "^[a-z]+$",
            r"^[^\d\-]{4}$",
            "^[-a-z]{2,}?$",
            r"\bauto\b",
            r"^\w{1,4}$",
        ] {
            assert!(
                read(pattern).is_some_and(|r| r.is_match("auto")),
                "{pattern}"
            );
        }
    }

    /// #885: the regex crate matches each with `auto`; JavaScript refuses it
    /// or does not match.
    #[test]
    fn what_only_rust_reads_so_is_not_read() {
        for pattern in [
            r"^\x{61}uto$",
            r"^\u{61}uto$",
            r"^\U00000061uto$",
            r"^[\x{61}]uto$",
            r"^[\x{61}-\x{62}]uto$",
            r"\Aauto\z",
            r"\<auto\>",
            r"\b{start}auto",
            "(?i)^AUTO$",
            "(?x)^ auto $",
            "^(?P<kind>auto)$",
            "^(?<a.b>auto)$",
            r"^\pLuto$",
            r"^\p{L}+$",
            r"^[\p{L}]+$",
            "^[[:alpha:]]+$",
            "^[a-z&&[^b]]+$",
            "^[^a-z--a]uto$",
            "^[a[b]]uto$",
            "^[]a]uto$",
            "^[^]b]uto$",
            "^[^--b]uto$",
            "^a{ 1 }uto$",
            "^a**uto$",
            "^*auto$",
            "^😀?auto$",
        ] {
            let rust = regex::Regex::new(pattern).unwrap();
            assert!(rust.is_match("auto"), "{pattern}");
            assert!(read(pattern).is_none(), "{pattern}");
        }
        // A lookahead, which the crate has not.
        assert!(read("^(?=auto$)").is_none());
    }
}
