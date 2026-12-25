//! The budgets of a context, how much of a hook's text a harness passes on,
//! and how many tokens a text costs.
//!
//! # The token estimate
//!
//! Tokens are characters over a ratio ([`DEFAULT_COUNTER`]): no network
//! and no key on the way of a message. The tokenizer changes with the
//! model, so the ratio is measured again now and then, by hand (#227):
//! `nomd calibrate` shows what it would count, and `nomd calibrate --send
//! --model MODEL`, with a key of the Claude Console in
//! `ANTHROPIC_API_KEY`, counts samples of `injections.text` with the API's
//! `count_tokens` and says the error by kind of text and the ratio to
//! write in [`DEFAULT_COUNTER`], whose comment keeps the date and the
//! model.

/// Estimates how many tokens a text costs. Behind a trait so a real
/// tokenizer can replace the estimate.
pub trait TokenCounter {
    fn tokens(&self, text: &str) -> usize;
}

/// `chars / ratio`, rounded up.
#[derive(Debug, Clone, Copy)]
pub struct CharRatio(pub f64);

impl TokenCounter for CharRatio {
    fn tokens(&self, text: &str) -> usize {
        (text.chars().count() as f64 / self.0).ceil() as usize
    }
}

/// 2.0 characters per token, calibrated on 25/12/2026 with
/// `claude-opus-5-6` (Haiku 5.5 and Sonnet 5.6 gave the same numbers) on
/// what nomd injected in this repository, about 6,000 characters a sample
/// (#785): handoffs came to 2.08 to 2.22 characters per token, items 2.20
/// to 2.46, the brief, the rules and the title lines 2.28 to 2.51, nomd's
/// own English 2.56 and up; Rust code 2.73, the English README 2.84.
/// Portuguese full of names, ids and paths tokenizes worst, and going over
/// the budget is worse than staying under, so the ratio sits just under
/// the lowest sample. It was 2.2 from 07/12/2026, and 3.0 before.
/// `nomd calibrate` measures it again (see the module doc).
pub const DEFAULT_COUNTER: CharRatio = CharRatio(2.0);
/// The brief with the objective (#668) and the pending handoffs together,
/// as the start of a session shows them: checked when they are written,
/// never cut when read (#172). A guide, not a ceiling on a branch's
/// discard, which puts back the other branches' handoffs it closed even
/// past it (#345).
pub const START_BUDGET: usize = 3500;
pub const PROMPT_BUDGET: usize = 2000;
/// Claude Code passes a hook's `additionalContext` on whole up to 10,000
/// characters; past that it saves the text to a file and gives the agent
/// the path and the first 2,000 characters, without asking it to read the
/// rest (#127, #244). The start of a session stays under this many
/// characters ([`utf16_len`]), the start hook's `nomd verify` notes
/// included, with room to spare: Portuguese text, about 2% of it
/// accented, stays under 10,000 even counted in UTF-8 bytes.
pub const START_CHARS: usize = 9_500;

/// A text's length as Claude Code measures it: JavaScript's, in UTF-16
/// units (a character outside the BMP counts two).
pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// What the harness that runs the hooks passes on whole of a hook's text,
/// and how it measures it (#244, #649): the start stays under
/// [`START_CHARS`] of its measure ([`HookLimit::len`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HookLimit {
    /// 10,000 characters as JavaScript counts them ([`utf16_len`]); past
    /// that the agent gets a file path and the first 2,000 characters.
    #[default]
    ClaudeCode,
    /// About 2,500 tokens by default (a hook's `additionalContextLimit`
    /// changes it), each counted as 4 bytes of UTF-8: 10,000 bytes. Past
    /// that the agent gets the head and tail of the text and the path of
    /// the whole (Codex's `output_spill.rs`, rust-v0.178.0). Accented
    /// Portuguese takes two bytes a letter, Chinese three: measured in
    /// characters, the start would go past it.
    Codex,
}

impl HookLimit {
    /// `text`'s length in this harness's measure.
    pub fn len(self, text: &str) -> usize {
        match self {
            HookLimit::ClaudeCode => utf16_len(text),
            HookLimit::Codex => text.len(),
        }
    }

    /// The limit, as the start's closing lines name it.
    pub(super) fn named(self) -> &'static str {
        match self {
            HookLimit::ClaudeCode => "the 10,000 characters Claude Code passes on in full",
            HookLimit::Codex => "the 2,500 tokens Codex passes on in full",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_ratio() {
        assert_eq!(CharRatio(3.0).tokens("abcd"), 2);
        assert_eq!(CharRatio(3.0).tokens("ção"), 1);
    }
}
