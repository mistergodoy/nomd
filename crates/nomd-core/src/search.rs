//! Text normalization for full-text search.
//!
//! The FTS5 tables index the `search_*` shadow columns, which the core fills
//! with [`search_text`]; queries go through the same pipeline in
//! [`fts_query`]. Keeping the normalization in Rust (instead of a custom FTS5
//! tokenizer) means the database stays readable and repairable by any SQLite
//! tool. An item's `search_body` holds its body and its resolution
//! ([`search_body`]).
//!
//! Pipeline per word: lowercase → strip accents → fold common plurals → turn a
//! noun in -ção into its verb → Portuguese Snowball stemmer. Accents are
//! stripped *before* stemming so that "configuração" and "configuracao" reach
//! the same stem; the plural folding covers what Snowball misses (-ões/-ão,
//! -ens/-em, English -s), and the verb of the noun what it knows only by the
//! accent, and only in longer words (remarcação/remarcar, migração/migrar:
//! #602). A word is a run of letters, digits and combining marks: an accent
//! written apart from its letter (decomposed, NFD) stays in the word, and
//! stripping the accents drops it (#367).

use std::sync::LazyLock;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use rust_stemmers::{Algorithm, Stemmer};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::{Result, db};

/// Version of the normalization below. Bump it whenever [`search_text`]
/// changes, or what goes into the `search_*` columns: databases with
/// another version are reindexed when opened. 4: the resolution joined the
/// body in `search_body` (#288). 5: a decomposed accent no longer splits a
/// word (#367). 6: a noun in -ção has its verb's stem (#602).
pub const SEARCH_VERSION: i64 = 6;

/// What ranks an item found in `items_fts`, in SQL (lower is better): its
/// title weighs ten times its body.
pub(crate) const ITEMS_RANK: &str = "bm25(items_fts, 10.0, 1.0)";

static STEMMER: LazyLock<Stemmer> = LazyLock::new(|| Stemmer::create(Algorithm::Portuguese));

/// Words ignored in queries (still indexed, so phrases keep working).
/// Already lowercase and without accents. "todo" is not one: see
/// [`PROSE_STOPWORDS`].
#[rustfmt::skip]
const STOPWORDS: &[&str] = &[
    // Portuguese
    "a", "o", "as", "os", "um", "uma", "uns", "umas", "de", "do", "da", "dos", "das", "em", "no",
    "na", "nos", "nas", "por", "pelo", "pela", "pelos", "pelas", "para", "pra", "com", "sem",
    "sob", "sobre", "e", "ou", "mas", "que", "se", "nao", "sim", "ja", "mais", "menos", "muito",
    "muita", "ao", "aos", "ate", "entre", "como", "quando", "onde", "porque", "pois", "isso",
    "isto", "esse", "essa", "este", "esta", "aquele", "aquela", "ele", "ela", "eles", "elas", "eu",
    "voce", "seu", "sua", "seus", "suas", "meu", "minha", "ser", "ter", "foi", "ha", "tem", "sao",
    "estao", "vai", "vou", "deve", "pode", "so", "tambem", "ainda", "entao", "la", "aqui", "cada",
    "toda", "todos", "todas", "qual", "quais", "me", "te", "lhe",
    // English
    "the", "an", "and", "or", "of", "to", "in", "on", "at", "for", "with", "by", "from", "is",
    "are", "was", "were", "be", "been", "it", "its", "this", "that", "these", "those", "not",
    "but", "if", "then", "do", "does", "did", "can", "will", "should", "would", "has", "have",
    "had", "i", "we", "you", "they", "he", "she",
];

/// Stopwords of prose only (#366): [`terms`] and [`name_terms`] drop them
/// from a message, an item's text or a topic's description; a search
/// ([`fts_query`]) and a name ([`name_words`]) keep them. "todo", searched
/// for or a topic's name, is the product's list (`nomd todo`) or the marker
/// in code. In prose its stem is also that of toda, todos and todas (the
/// Portuguese "every", "whole"), which half the items have: as a term of
/// the message, even written TODO, it only brought items about none of it,
/// past the two matched terms the text score asks for.
const PROSE_STOPWORDS: &[&str] = &["todo"];

/// Lowercase, without accents.
pub(crate) fn fold(word: &str) -> String {
    word.to_lowercase()
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .collect()
}

/// Whether `c` belongs to a word: a letter, a digit or a combining mark
/// (#367). Text that comes decomposed (NFD: the letter, then its accent
/// as a mark of its own, as in file names from macOS and text copied from
/// some PDFs) keeps the accent inside the word, where [`fold`] drops it;
/// split there, "relevância" would be "releva" and "ncia", found by
/// neither form of the word.
fn word_char(c: char) -> bool {
    c.is_alphanumeric() || is_combining_mark(c)
}

/// Lowercased, accent-free words of `text`. A run of marks alone folds to
/// nothing and is no word.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !word_char(c))
        .map(fold)
        .filter(|w| !w.is_empty())
}

/// Whether a search and a name leave out a folded word: [`STOPWORDS`].
fn stopword(w: &str) -> bool {
    STOPWORDS.contains(&w)
}

/// Whether prose leaves out a folded word: [`STOPWORDS`] and
/// [`PROSE_STOPWORDS`].
fn prose_stopword(w: &str) -> bool {
    stopword(w) || PROSE_STOPWORDS.contains(&w)
}

fn is_consonant(c: char) -> bool {
    c.is_ascii_alphabetic() && !matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 's')
}

/// Whether a final `s` after `before` is a plural mark worth dropping.
/// After a consonant: always (bugs, commits). After a, e, o: only in longer
/// words (worktrees, casas, análises), so short words like "pais" stay.
/// Never after u, i or s: status, vírus, lápis, class are not plurals.
fn plural_s(before: char, len: usize) -> bool {
    is_consonant(before) || (len > 4 && matches!(before, 'a' | 'e' | 'o'))
}

/// Brings common plural forms to a shared singular-ish form. Not linguistics:
/// it only has to map singular and plural to the same string, and does so
/// identically on the index and query sides.
fn fold_plural(w: &str) -> String {
    let n = w.chars().count();
    if n <= 3 {
        return w.to_owned();
    }
    // sessões/sessão, pães/pão, mãos/mão (accents already stripped)
    for suffix in ["oes", "aes", "aos"] {
        if let Some(r) = w.strip_suffix(suffix) {
            return format!("{r}ao");
        }
    }
    if n > 4 {
        // canais/canal, papéis/papel
        if let Some(r) = w.strip_suffix("ais") {
            return format!("{r}al");
        }
        if let Some(r) = w.strip_suffix("eis") {
            return format!("{r}el");
        }
    }
    // itens/item, mensagens/mensagem, tokens/token → *en
    let mut w = match w.strip_suffix("ens") {
        Some(r) => format!("{r}en"),
        None => w.to_owned(),
    };
    // bugs/bug, commits/commit, worktrees/worktree, análises/análise
    let len = w.chars().count();
    let mut rev = w.chars().rev();
    if rev.next() == Some('s') && rev.next().is_some_and(|c| plural_s(c, len)) {
        w.pop();
    }
    match w.strip_suffix("em") {
        Some(r) => format!("{r}en"),
        None => w,
    }
}

/// The infinitive of the verb a noun in -ção comes from (#602), given the
/// noun without its `cao`: remarca(ção) → remarcar, defini(ção) → definir,
/// instru(ção) → instruir. Stemmed in its place, the noun meets every form
/// of the verb. For an irregular one (edição, execução) it is no word, only
/// a form the noun shares with its plural. `None` with fewer than three
/// letters before the vowel (ação, nação, lição): too little to tell a verb.
fn verb_of_noun(before_cao: &str) -> Option<String> {
    let ending = match before_cao.chars().next_back()? {
        'a' | 'i' => "r",
        'u' => "ir",
        _ => return None,
    };
    (before_cao.chars().count() > 3).then(|| format!("{before_cao}{ending}"))
}

/// Normal form of one already-folded word.
fn stem(folded: &str) -> String {
    let w = fold_plural(folded);
    let verb = w.strip_suffix("cao").and_then(verb_of_noun);
    STEMMER.stem(verb.as_deref().unwrap_or(&w)).into_owned()
}

/// The stem of the nouns in -ção that a prefix cut inside that ending
/// begins (`migraç*`, `migraca*`, `migraçõe*`): they are indexed by their
/// verb's stem, shorter than the prefix (#602).
fn cut_noun_stem(folded: &str) -> Option<String> {
    let before_cao = ["c", "ca", "co", "coe"]
        .iter()
        .find_map(|cut| folded.strip_suffix(cut))?;
    Some(STEMMER.stem(&verb_of_noun(before_cao)?).into_owned())
}

/// Normalized form stored in the `search_*` columns: one stem per word,
/// stopwords included (phrase queries need them).
pub fn search_text(text: &str) -> String {
    words(text).map(|w| stem(&w)).collect::<Vec<_>>().join(" ")
}

/// What an item's `search_body` column holds: its body and its resolution,
/// what was done when it closed (#288). Until v17 that summary went into
/// the body under a `Done:` line; it is still found where it was, with the
/// body's weight. `None` when the item has neither.
pub fn search_body(body: Option<&str>, resolution: Option<&str>) -> Option<String> {
    match (body, resolution) {
        (None, None) => None,
        (Some(b), None) => Some(search_text(b)),
        (None, Some(r)) => Some(search_text(r)),
        (Some(b), Some(r)) => Some(search_text(&format!("{b}\n{r}"))),
    }
}

/// Builds a safe FTS5 MATCH expression from free text.
///
/// - Bare words: stemmed, stopwords dropped, joined with OR (BM25 ranks
///   documents matching more words higher).
/// - `word*`: prefix search.
/// - `"quoted phrase"`: words in that order; phrases are required.
///
/// Beside a phrase, bare words and prefixes only rank (#287): an item with the
/// phrases and none of them still comes. FTS5 has no optional operator, and
/// BM25 only weighs the phrases written in the query, so the words go in a
/// branch that adds nothing to what matches: `phrases OR (phrases AND
/// (words))`. A phrase in an AND branch that fails on a row weighs nothing
/// there, so an item without the words scores as on the phrases alone, and one
/// with some scores the phrases twice plus the words.
///
/// Returns `None` when there is nothing to search for.
pub fn fts_query(input: &str) -> Option<String> {
    let mut required = Vec::new();
    let mut optional = Vec::new();

    for (i, segment) in input.split('"').enumerate() {
        if i % 2 == 1 {
            let stems: Vec<String> = words(segment).map(|w| stem(&w)).collect();
            if !stems.is_empty() {
                required.push(format!("\"{}\"", stems.join(" ")));
            }
            continue;
        }
        for raw in segment.split(|c: char| !(word_char(c) || c == '*')) {
            let prefix = raw.ends_with('*');
            let parts: Vec<&str> = raw.split('*').filter(|p| !p.is_empty()).collect();
            for (j, part) in parts.iter().enumerate() {
                let folded = fold(part);
                if folded.is_empty() {
                    continue;
                }
                if prefix && j == parts.len() - 1 {
                    let s = stem(&folded);
                    optional.push(format!("\"{s}\"*"));
                    if s != folded {
                        optional.push(format!("\"{folded}\"*"));
                    }
                    if let Some(noun) = cut_noun_stem(&folded) {
                        optional.push(format!("\"{noun}\""));
                    }
                } else if !stopword(&folded) {
                    optional.push(format!("\"{}\"", stem(&folded)));
                }
            }
        }
    }
    optional.dedup();

    let optional = (!optional.is_empty()).then(|| optional.join(" OR "));
    let required = (!required.is_empty()).then(|| required.join(" AND "));
    match (required, optional) {
        (Some(r), Some(o)) => Some(format!("({r}) OR (({r}) AND ({o}))")),
        (Some(r), None) => Some(r),
        (None, o) => o,
    }
}

/// Distinct search terms of free text (a prompt): stems without stopwords,
/// those of prose included (`todo`, #366), in order of appearance, at most
/// `max`. No query syntax: quotes and `*` are plain characters here.
pub fn terms(text: &str, max: usize) -> Vec<String> {
    collect_terms(words(text), max, prose_stopword, stem)
}

/// Terms of a name, a topic's or an alias's: as [`terms`], with the
/// [`PROSE_STOPWORDS`] kept (#366): a topic `todo` is about the list.
pub(crate) fn name_words(name: &str, max: usize) -> Vec<String> {
    collect_terms(words(name), max, stopword, stem)
}

/// As [`name_words`], with the plurals joined but no stemmer: for a name
/// compared with words of both languages, the kinds and statuses a topic
/// must not repeat (#368). The stemmer is Portuguese: on an English word it
/// meets Portuguese ones that are no form of it (done and dono, note and
/// notar, progress and progresso).
pub(crate) fn name_words_unstemmed(name: &str, max: usize) -> Vec<String> {
    collect_terms(words(name), max, stopword, fold_plural)
}

/// The distinct normal forms of `words`, folded already, in order, at most
/// `max`: without those `left_out` says, nor those of one letter.
fn collect_terms(
    words: impl Iterator<Item = String>,
    max: usize,
    left_out: fn(&str) -> bool,
    normal: fn(&str) -> String,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in words.filter(|w| !left_out(w)) {
        let s = normal(&w);
        if s.len() > 1 && !out.contains(&s) {
            out.push(s);
            if out.len() == max {
                break;
            }
        }
    }
    out
}

/// Terms (as in [`terms`]) of the words of `text` written like a name
/// ([`written_as_name`]). Plain words, capitalized or not, are left out: a
/// sentence can start with any of them.
pub(crate) fn name_terms(text: &str) -> Vec<String> {
    let names = text
        .split(|c: char| !word_char(c))
        .filter(|w| written_as_name(w))
        .map(fold);
    collect_terms(names, usize::MAX, prose_stopword, stem)
}

/// Whether the word `w` is written like a name: two or more capitals
/// (PostgreSQL, SQLite, WAL) or letters mixed with digits (FTS5, BM25).
fn written_as_name(w: &str) -> bool {
    let capitals = w.chars().filter(|c| c.is_uppercase()).count();
    let letters = w.chars().any(char::is_alphabetic);
    let digits = w.chars().any(|c| c.is_ascii_digit());
    letters && (capitals >= 2 || digits)
}

/// Terms of a text looked for, at most, in what may be close to it.
pub(crate) const CLOSE_TERMS: usize = 48;
/// Terms a text shares with another, at least, to be close to it: all of
/// them, when it has fewer.
pub(crate) const CLOSE_MIN_TERMS: usize = 3;

/// The terms of a title and its body, to look for what is close to them.
pub(crate) fn text_terms(title: &str, body: Option<&str>) -> Vec<String> {
    terms(&format!("{title} {}", body.unwrap_or("")), CLOSE_TERMS)
}

/// FTS5 query matching any of `terms` (from [`terms`]).
pub(crate) fn any_of(terms: &[String]) -> Option<String> {
    (!terms.is_empty()).then(|| {
        terms
            .iter()
            .map(|t| format!("\"{t}\""))
            .collect::<Vec<_>>()
            .join(" OR ")
    })
}

/// Whether the `search_*` columns were built with this [`SEARCH_VERSION`].
pub(crate) fn index_current(conn: &Connection) -> Result<bool> {
    let stored = db::meta(conn, "search_version")?;
    Ok(stored.as_deref() == Some(SEARCH_VERSION.to_string().as_str()))
}

/// Reindexes when the stored normalization version differs from
/// [`SEARCH_VERSION`]. Returns whether it reindexed.
pub(crate) fn ensure_index(conn: &mut Connection) -> Result<bool> {
    if index_current(conn)? {
        return Ok(false);
    }
    reindex(conn)?;
    Ok(true)
}

/// Recomputes every `search_*` column and rebuilds the FTS indexes.
/// Derived data: no events are recorded.
pub(crate) fn reindex(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    remake_unreadable(&tx)?;
    {
        let rows: Vec<(i64, String, Option<String>, Option<String>)> = db::rows(
            &tx,
            "SELECT id, title, body, resolution FROM items",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let mut up =
            tx.prepare("UPDATE items SET search_title = ?1, search_body = ?2 WHERE id = ?3")?;
        for (id, title, body, resolution) in rows {
            up.execute(params![
                search_text(&title),
                search_body(body.as_deref(), resolution.as_deref()),
                id
            ])?;
        }

        let rows: Vec<(i64, String)> = db::rows(&tx, "SELECT id, text FROM rules", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
        let mut up = tx.prepare("UPDATE rules SET search_text = ?1 WHERE id = ?2")?;
        for (id, text) in rows {
            up.execute(params![search_text(&text), id])?;
        }
    }
    rebuild_fts(&tx)?;
    db::set_meta(&tx, "search_version", Some(&SEARCH_VERSION.to_string()))?;
    tx.commit()?;
    Ok(())
}

/// The FTS indexes.
pub(crate) const FTS_TABLES: [&str; 2] = ["items_fts", "rules_fts"];

/// Makes the FTS indexes anew from the `search_*` columns.
fn rebuild_fts(conn: &Connection) -> Result<()> {
    for table in FTS_TABLES {
        rebuild_one(conn, table)?;
    }
    Ok(())
}

fn rebuild_one(conn: &Connection, table: &str) -> Result<()> {
    conn.execute(
        &format!("INSERT INTO {table}({table}) VALUES ('rebuild')"),
        [],
    )?;
    Ok(())
}

/// Whether `e`, from a use of an FTS index, is about the index itself:
/// corruption (`SQLITE_CORRUPT_VTAB` where it does not match its table), or
/// FTS5's own plain `SQLITE_ERROR` (an index format it does not read, a table
/// of the index gone).
pub(crate) fn index_broken(e: &rusqlite::Error) -> bool {
    e.sqlite_error().is_some_and(|f| {
        f.code == rusqlite::ErrorCode::DatabaseCorrupt
            || f.extended_code == rusqlite::ffi::SQLITE_ERROR
    })
}

/// Whether FTS5 cannot even search the index `table` (#884): one that only
/// does not match its table is readable.
pub(crate) fn unreadable(conn: &Connection, table: &str) -> Result<bool> {
    let looked = conn
        .prepare(&format!(
            "SELECT rowid FROM {table} WHERE {table} MATCH 'a' LIMIT 1"
        ))
        .and_then(|mut s| s.exists([]));
    match looked {
        Ok(_) => Ok(false),
        Err(e) if index_broken(&e) => Ok(true),
        Err(e) => Err(e.into()),
    }
}

/// Drops and creates again, as the schema has them, the FTS indexes that
/// cannot be read (#884), and fills them from the `search_*` columns as they
/// are. FTS5 refuses everything on such an index, `'rebuild'` and the writes
/// of the triggers included, so this comes before any change to the rows.
fn remake_unreadable(conn: &Connection) -> Result<()> {
    for table in FTS_TABLES {
        if !unreadable(conn, table)? {
            continue;
        }
        let sql: Option<String> = conn
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = ?1",
                [table],
                |r| r.get(0),
            )
            .optional()?;
        // Not there at all: `rebuild_fts` says so.
        let Some(sql) = sql else { continue };
        // `DROP TABLE` opens the index first, and FTS5 opens none without a
        // format it reads in its configuration: any does, as all of it goes.
        conn.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS {table}_config(k PRIMARY KEY, v) WITHOUT ROWID;
             DELETE FROM {table}_config;
             INSERT INTO {table}_config(k, v) VALUES ('version', 4);
             DROP TABLE {table};
             {sql};"
        ))?;
        rebuild_one(conn, table)?;
    }
    Ok(())
}

/// Rows whose `search_*` columns are outdated, each with the text they
/// come from as it was read.
#[derive(Default)]
pub(crate) struct StaleRows {
    /// Id, title, body and resolution.
    pub(crate) items: Vec<(i64, String, Option<String>, Option<String>)>,
    /// Id and text.
    pub(crate) rules: Vec<(i64, String)>,
}

impl StaleRows {
    pub(crate) fn len(&self) -> usize {
        self.items.len() + self.rules.len()
    }
}

/// Recomputes the search columns of `stale`, and with `rebuild` the FTS
/// indexes too. Unlike [`reindex`], the text is normalized before the
/// write lock is taken (#706: it runs in the background, beside a
/// session's first turn), and only those rows are written; one that
/// changed since it was read is left alone, for whoever changed it wrote
/// its columns.
pub(crate) fn repair(conn: &mut Connection, stale: &StaleRows, rebuild: bool) -> Result<()> {
    let items: Vec<_> = stale
        .items
        .iter()
        .map(|(id, title, body, resolution)| {
            let columns = (
                search_text(title),
                search_body(body.as_deref(), resolution.as_deref()),
            );
            (id, title, body, resolution, columns)
        })
        .collect();
    let rules: Vec<_> = stale
        .rules
        .iter()
        .map(|(id, text)| (id, text, search_text(text)))
        .collect();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if rebuild {
        remake_unreadable(&tx)?;
    }
    {
        let mut up = tx.prepare(
            "UPDATE items SET search_title = ?1, search_body = ?2
              WHERE id = ?3 AND title = ?4 AND body IS ?5 AND resolution IS ?6",
        )?;
        for (id, title, body, resolution, (st, sb)) in &items {
            up.execute(params![st, sb, id, title, body, resolution])?;
        }
        let mut up = tx.prepare("UPDATE rules SET search_text = ?1 WHERE id = ?2 AND text = ?3")?;
        for (id, text, st) in &rules {
            up.execute(params![st, id, text])?;
        }
    }
    if rebuild {
        rebuild_fts(&tx)?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(a: &str, b: &str) {
        assert_eq!(search_text(a), search_text(b), "{a:?} vs {b:?}");
    }

    #[test]
    fn names_are_capitalized_inside_or_carry_digits() {
        let n =
            name_terms("SQLite + FTS5 embutido, não PostgreSQL nem Dolt; Banco WAL OR x86 2025");
        assert_eq!(n, terms("sqlite fts5 postgresql wal x86", 10));
    }

    /// #366: "todo" is a word of a search and of a name; prose leaves it
    /// out, written TODO too (its stem is that of todos).
    #[test]
    fn todo_is_a_stopword_of_prose_only() {
        let todo = stem("todo");
        assert_eq!(fts_query("todo"), Some(format!("\"{todo}\"")));
        assert_eq!(fts_query("TODO"), Some(format!("\"{todo}\"")));
        assert_eq!(
            fts_query("TODO foco"),
            Some(format!("\"{todo}\" OR \"{}\"", stem("foco")))
        );
        assert_eq!(name_words("todo", 16), [todo]);
        assert_eq!(
            terms("a lista TODO, o código todo, Todo dia", 10),
            terms("lista código dia", 10)
        );
        assert!(name_terms("Lista TODO do foco").is_empty());
        // The other forms stay stopwords everywhere.
        assert_eq!(fts_query("todos todas toda"), None);
        assert!(name_words("todos", 16).is_empty());
    }

    #[test]
    fn singular_and_plural_meet() {
        for (a, b) in [
            ("sessão", "sessões"),
            ("migração", "migrações"),
            ("decisão", "decisões"),
            ("configuração", "configurações"),
            ("pendência", "pendências"),
            ("banco", "bancos"),
            ("item", "itens"),
            ("mensagem", "mensagens"),
            ("canal", "canais"),
            ("papel", "papéis"),
            ("bug", "bugs"),
            ("parser", "parsers"),
            ("commit", "commits"),
            ("token", "tokens"),
            ("problem", "problems"),
            ("worktree", "worktrees"),
            ("casa", "casas"),
            ("análise", "análises"),
            ("funcionalidade", "funcionalidades"),
            ("dado", "dados"),
            ("país", "países"),
            ("mês", "meses"),
        ] {
            same(a, b);
        }
    }

    #[test]
    fn accents_and_case_do_not_matter() {
        for (a, b) in [
            ("configuração", "configuracao"),
            ("Configurações", "CONFIGURACOES"),
            ("índice", "indice"),
            ("sessão", "sessao"),
            ("lentidão", "lentidao"),
        ] {
            same(a, b);
        }
    }

    /// #367: an accent written apart from its letter (NFD) stays in the
    /// word, in the index, the query, the terms and the names; a mark on
    /// its own is no word.
    #[test]
    fn decomposed_accents_do_not_split_words() {
        use unicode_normalization::UnicodeNormalization;
        for w in [
            "migração",
            "relevância",
            "Configurações",
            "índice",
            "pendências do usuário",
        ] {
            let nfd: String = w.nfd().collect();
            assert_ne!(nfd, w);
            same(&nfd, w);
            assert_eq!(fts_query(&nfd), fts_query(w), "{w}");
            assert_eq!(
                fts_query(&format!("\"{nfd}\"")),
                fts_query(&format!("\"{w}\""))
            );
            assert_eq!(fts_query(&format!("{nfd}*")), fts_query(&format!("{w}*")));
            assert_eq!(terms(&nfd, 10), terms(w, 10), "{w}");
            assert_eq!(name_words(&nfd, 16), name_words(w, 16), "{w}");
        }
        let nfd: String = "MIGRAÇÃO do ÍNDICE".nfd().collect();
        assert_eq!(name_terms(&nfd), name_terms("MIGRAÇÃO do ÍNDICE"));
        assert_eq!(name_terms(&nfd), terms("migracao indice", 10));
        // A mark with no letter before it.
        assert_eq!(
            search_text("banco \u{301} lento"),
            search_text("banco lento")
        );
        assert_eq!(fts_query("\u{301} \u{303}*"), None);
        assert!(terms("\u{301}", 10).is_empty());
        assert!(name_terms("\u{301}\u{301}").is_empty());
    }

    #[test]
    fn invariant_words_keep_their_s() {
        for w in ["status", "virus", "lapis", "pais", "class"] {
            assert_eq!(fold_plural(w), w);
        }
    }

    #[test]
    fn verb_forms_share_stem() {
        same("buscar", "buscando");
        same("busca", "buscas");
        same("testes", "testar");
    }

    /// #602: Snowball knows -ação by its accent, stripped by then, and only
    /// in longer words.
    #[test]
    fn nouns_in_cao_share_the_stem_of_the_verb() {
        for (noun, forms) in [
            ("remarcação", ["remarcar", "remarcada", "remarcações"]),
            (
                "configuração",
                ["configurar", "configurado", "configuracao"],
            ),
            ("migração", ["migrar", "migrou", "migrações"]),
            ("criação", ["criar", "criado", "CRIAÇÕES"]),
            ("medição", ["medir", "medido", "medicoes"]),
            ("definição", ["definir", "definida", "definições"]),
            (
                "reconstrução",
                ["reconstruir", "reconstruindo", "reconstrucao"],
            ),
        ] {
            for form in forms {
                same(noun, form);
            }
        }
        // Too short to tell a verb, or not the ending.
        for w in ["acao", "nacao", "licao", "funcao", "sessao"] {
            assert_eq!(stem(w), STEMMER.stem(w), "{w}");
        }
    }

    /// #602: the noun is indexed by a stem shorter than the prefix.
    #[test]
    fn a_prefix_cut_inside_cao_finds_the_noun() {
        let noun = format!("\"{}\"", stem("migracao"));
        for q in ["migraç*", "migrac*", "migracã*", "migraçõ*", "migraçõe*"] {
            let query = fts_query(q).unwrap();
            assert!(query.split(" OR ").any(|t| t == noun), "{q}: {query}");
        }
    }

    #[test]
    fn query_syntax() {
        assert_eq!(fts_query("  ;; "), None);
        assert_eq!(fts_query("de para o"), None, "only stopwords");
        assert_eq!(
            fts_query("bugs no parser").as_deref(),
            Some("\"bug\" OR \"pars\"")
        );
        // FTS5 operators in the input are plain words, never syntax.
        assert_eq!(
            fts_query("NEAR(x) -y").as_deref(),
            Some("\"near\" OR \"x\" OR \"y\"")
        );
        assert_eq!(fts_query("config*").as_deref(), Some("\"config\"*"));
        assert_eq!(
            fts_query("\"banco de dados\" lento").as_deref(),
            Some("(\"banc de dad\") OR ((\"banc de dad\") AND (\"lent\"))")
        );
        assert_eq!(
            fts_query("\"banco de dados\" \"parser\" lento config*").as_deref(),
            Some(
                "(\"banc de dad\" AND \"pars\") OR ((\"banc de dad\" AND \"pars\") \
                 AND (\"lent\" OR \"config\"*))"
            )
        );
        assert_eq!(fts_query("\"Banco\"").as_deref(), Some("\"banc\""));
    }
}
