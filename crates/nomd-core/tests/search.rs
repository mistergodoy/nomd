use nomd_core::{Actor, ItemPatch, Kept, Kind, NewItem, Status, Store, search};

/// Closes work as the rules ask (#229): through in_progress, with a
/// summary.
fn done(s: &mut Store, id: i64) -> nomd_core::Result<()> {
    let i = s.get_item(id)?;
    if i.kind.is_work() && i.status != nomd_core::Status::InProgress {
        s.set_status(id, nomd_core::Status::InProgress, None)?;
    }
    s.finish_item(
        id,
        Some("done in a test"),
        Some(&nomd_core::Kept::Nothing(
            "nothing to keep in a test".into(),
        )),
    )
}

fn store_with(items: &[(&str, Option<&str>)]) -> (Store, Vec<i64>) {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let ids = items
        .iter()
        .map(|(title, body)| {
            let mut n = NewItem::new(Kind::Task, *title);
            n.body = body.map(str::to_owned);
            s.create_item(n).unwrap()
        })
        .collect();
    (s, ids)
}

fn ids(s: &Store, q: &str) -> Vec<i64> {
    s.search(q, 50)
        .unwrap()
        .into_iter()
        .map(|h| h.item.id)
        .collect()
}

#[test]
fn plural_singular_and_accents() {
    let (s, id) = store_with(&[
        ("Migrações do banco de dados", None),
        ("Sessão travada no Windows", None),
        ("Corrigir bugs do parser", None),
        ("Índice de configuração", None),
    ]);
    assert_eq!(ids(&s, "migracao"), vec![id[0]]);
    assert_eq!(ids(&s, "migração"), vec![id[0]]);
    assert_eq!(ids(&s, "sessoes"), vec![id[1]]);
    assert_eq!(ids(&s, "bug"), vec![id[2]]);
    assert_eq!(ids(&s, "parsers"), vec![id[2]]);
    assert_eq!(ids(&s, "indices configuracoes"), vec![id[3]]);
    assert_eq!(ids(&s, "BANCOS"), vec![id[0]]);
}

/// #602: the noun in -ção and the forms of its verb find each other, and a
/// prefix cut inside the ending still finds the noun.
#[test]
fn nouns_in_cao_and_their_verbs_meet() {
    let (s, id) = store_with(&[
        ("Sessão remarcada vira uma linha nova", None),
        ("Regra da remarcação", None),
        ("Banco lento", None),
    ]);
    for q in ["remarcação", "remarcacoes", "remarcar", "remarcada"] {
        let mut found = ids(&s, q);
        found.sort_unstable();
        assert_eq!(found, vec![id[0], id[1]], "{q}");
    }
    for q in ["remarc*", "remarcaç*", "remarcaçõ*", "remarcação*"] {
        assert!(ids(&s, q).contains(&id[1]), "{q}");
    }
}

/// The text decomposed (NFD): each accent a mark after its letter.
fn nfd(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    s.nfd().collect()
}

/// #367: text written decomposed (pasted from a PDF, a file name from
/// macOS) is found by the word typed on a keyboard, and the other way
/// round, phrases and prefixes too.
#[test]
fn decomposed_text_and_queries_meet_the_composed() {
    let (title, body) = (nfd("Migração do banco"), nfd("Juiz de relevância lento"));
    let (s, id) = store_with(&[
        (title.as_str(), Some(body.as_str())),
        ("Relevância do juiz", None),
    ]);
    assert_eq!(ids(&s, "migração"), vec![id[0]]);
    assert_eq!(ids(&s, "migracoes"), vec![id[0]]);
    assert_eq!(ids(&s, "\"juiz de relevância\""), vec![id[0]]);
    assert_eq!(ids(&s, "migraç*"), vec![id[0]]);
    let mut both = ids(&s, "relevância");
    both.sort();
    assert_eq!(both, vec![id[0], id[1]]);
    let mut both = ids(&s, &nfd("relevância"));
    both.sort();
    assert_eq!(both, vec![id[0], id[1]]);
    assert_eq!(ids(&s, &nfd("\"relevância do juiz\"")), vec![id[1]]);
    // The pieces the split used to leave are no words of it.
    assert!(ids(&s, "ncia").is_empty());
}

/// #367: a database indexed when a decomposed accent split the word is
/// reindexed when opened.
#[test]
fn decomposed_text_indexed_before_is_reindexed_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    {
        let mut s = Store::open(&path, Actor::default()).unwrap();
        s.create_item(NewItem::new(Kind::Bug, nfd("Migração lenta")))
            .unwrap();
    }
    // As search version 4 left it: the word in pieces.
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(
            "UPDATE items SET search_title = 'migrac a o lent';
             INSERT INTO items_fts(items_fts) VALUES ('rebuild');
             UPDATE meta SET value = '4' WHERE key = 'search_version';",
        )
        .unwrap();
    }
    let s = Store::open(&path, Actor::default()).unwrap();
    assert_eq!(ids(&s, "migração"), vec![1]);
}

#[test]
fn stopwords_do_not_match_everything() {
    let (s, id) = store_with(&[
        ("Configurar o banco", None),
        ("Testes da CLI", None),
        ("Documentação de uso", None),
    ]);
    assert!(ids(&s, "de o da").is_empty());
    assert_eq!(ids(&s, "testes de integração"), vec![id[1]]);
}

/// #366: `todo` is searched for, in any case, alone or beside other
/// words; it shares its stem with todos, so that item comes too, below.
#[test]
fn todo_is_searched_for() {
    let (s, id) = store_with(&[
        ("Lista TODO esconde os bloqueados", None),
        ("Foco da worktree", None),
        ("Revisar o parser", Some("Rodar todos os testes antes")),
    ]);
    assert_eq!(ids(&s, "todo"), vec![id[0], id[2]]);
    assert_eq!(ids(&s, "TODO"), vec![id[0], id[2]]);
    let got = ids(&s, "TODO foco");
    assert!(got.contains(&id[0]) && got.contains(&id[1]), "{got:?}");
}

#[test]
fn prefix_search() {
    let (s, id) = store_with(&[
        ("Configuração do hook", None),
        ("Configurar o MCP", None),
        ("Conflito de merge", None),
    ]);
    let mut got = ids(&s, "config*");
    got.sort();
    assert_eq!(got, vec![id[0], id[1]]);
    let mut got = ids(&s, "con*");
    got.sort();
    assert_eq!(got, vec![id[0], id[1], id[2]]);
}

#[test]
fn phrase_is_ordered_and_required() {
    let (s, id) = store_with(&[
        ("Banco de dados lento", None),
        ("Dados do banco", None),
        ("Parser lento", None),
    ]);
    assert_eq!(ids(&s, "\"banco de dados\""), vec![id[0]]);
    // Accents and plurals inside phrases too.
    assert_eq!(ids(&s, "\"bancos de dado\""), vec![id[0]]);
    // The phrase is required; the bare word only ranks.
    assert_eq!(ids(&s, "\"banco de dados\" lento"), vec![id[0]]);
    let mut both = ids(&s, "banco lento");
    both.sort();
    assert_eq!(both, vec![id[0], id[1], id[2]]);
}

/// #287: beside a phrase, a bare word no item has does not empty the
/// result, and one some items have puts them first.
#[test]
fn bare_words_beside_a_phrase_only_rank() {
    let (s, id) = store_with(&[
        ("Juiz de relevância", None),
        ("Relevância do juiz", None),
        ("Timeout do hook", None),
        ("Parser lento", None),
        ("Banco de dados", None),
        ("Juiz de relevância estoura o timeout da sessão", None),
    ]);
    // The shorter item ranks first on the phrase alone...
    assert_eq!(ids(&s, "\"juiz de relevância\""), vec![id[0], id[5]]);
    let mut absent = ids(&s, "\"juiz de relevância\" xyzzyqq");
    absent.sort();
    assert_eq!(absent, vec![id[0], id[5]], "the bare word only ranks");
    // ...and the word puts the one that has it first; the item with the
    // word and not the phrase stays out.
    assert_eq!(
        ids(&s, "\"juiz de relevância\" timeout"),
        vec![id[5], id[0]]
    );
    let mut prefix = ids(&s, "\"juiz de relevância\" xyz*");
    prefix.sort();
    assert_eq!(prefix, vec![id[0], id[5]], "a prefix beside a phrase too");
}

#[test]
fn title_outweighs_body_and_more_words_rank_higher() {
    let (s, id) = store_with(&[
        (
            "Revisar documentação",
            Some("menciona o tokenizador de passagem"),
        ),
        ("Tokenizador em português", None),
        (
            "Tokenizador português com stemmer",
            Some("tokenizador e stemmer"),
        ),
    ]);
    let got = ids(&s, "tokenizador");
    assert_eq!(
        got.last(),
        Some(&id[0]),
        "body-only match ranks last: {got:?}"
    );
    assert_eq!(ids(&s, "tokenizador stemmer")[0], id[2]);
}

#[test]
fn updates_and_closed_items_are_searchable() {
    let (mut s, id) = store_with(&[("Hook de sessão", Some("detalhes"))]);
    s.update_item(
        id[0],
        ItemPatch {
            body: Some(Some("Falha ruidosa no UserPromptSubmit".into())),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(ids(&s, "ruidosas"), vec![id[0]]);
    assert!(ids(&s, "detalhes").is_empty());
    done(&mut s, id[0]).unwrap();
    assert_eq!(ids(&s, "falhas"), vec![id[0]]);
}

/// Closes work with `summary` as what was done (its resolution).
fn done_with(s: &mut Store, id: i64, summary: &str) {
    s.set_status(id, Status::InProgress, None).unwrap();
    s.finish_item(
        id,
        Some(summary),
        Some(&Kept::Nothing("nada a guardar".into())),
    )
    .unwrap();
}

/// #288: what was done when an item closed (its resolution, out of the body
/// since v18) is searched with the body, and stays so when the body
/// changes or the item reopens.
#[test]
fn the_resolution_is_searched_with_the_body() {
    let (mut s, id) = store_with(&[
        ("Busca sem resultado", Some("Detalhes do defeito")),
        ("Outro item", None),
    ]);
    done_with(
        &mut s,
        id[0],
        "Corrigido em store.rs, commit afb8b30; a causa era o gatilho",
    );
    assert_eq!(ids(&s, "afb8b30"), vec![id[0]]);
    assert_eq!(ids(&s, "gatilhos"), vec![id[0]]);
    assert_eq!(ids(&s, "\"causa era o gatilho\""), vec![id[0]]);
    assert_eq!(ids(&s, "defeitos"), vec![id[0]], "the body is still there");

    // A body written after it does not drop the resolution, nor does none.
    for body in [Some("Texto novo".to_owned()), None] {
        s.update_item(
            id[0],
            ItemPatch {
                body: Some(body),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ids(&s, "afb8b30"), vec![id[0]]);
        assert!(ids(&s, "defeito").is_empty());
    }
    // Reopened, it keeps its last resolution; closed again, the new one.
    s.set_status(id[0], Status::Open, None).unwrap();
    assert_eq!(ids(&s, "afb8b30"), vec![id[0]]);
    done_with(&mut s, id[0], "Refeito no commit cf07733");
    assert_eq!(ids(&s, "cf07733"), vec![id[0]]);
    assert!(ids(&s, "afb8b30").is_empty());
    // The title still weighs more than the resolution.
    done_with(&mut s, id[1], "Busca refeita");
    assert_eq!(ids(&s, "busca"), vec![id[0], id[1]]);
}

/// #288: a database indexed before the resolution was searched gets it in
/// when opened.
#[test]
fn resolutions_indexed_before_are_reindexed_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    {
        let mut s = Store::open(&path, Actor::default()).unwrap();
        let id = s.create_item(NewItem::new(Kind::Bug, "Busca")).unwrap();
        done_with(&mut s, id, "commit afb8b30");
    }
    // As search version 3 left it: the body only, here none.
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(
            "UPDATE items SET search_body = NULL;
             UPDATE meta SET value = '3' WHERE key = 'search_version';",
        )
        .unwrap();
    }
    let s = Store::open(&path, Actor::default()).unwrap();
    assert_eq!(ids(&s, "afb8b30"), vec![1]);
}

#[test]
fn old_normalization_is_reindexed_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    {
        let mut s = Store::open(&path, Actor::default()).unwrap();
        s.create_item(NewItem::new(Kind::Bug, "Sessões duplicadas"))
            .unwrap();
    }
    // Simulate a database written by Phase 1: raw text in the shadow column,
    // no search_version.
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(
            "UPDATE items SET search_title = title;
             INSERT INTO items_fts(items_fts) VALUES ('rebuild');
             DELETE FROM meta WHERE key = 'search_version';",
        )
        .unwrap();
        let stale: i64 = c
            .query_row(
                "SELECT count(*) FROM items_fts WHERE items_fts MATCH 'sessao'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stale, 0, "stems are not indexed yet");
    }
    let s = Store::open(&path, Actor::default()).unwrap();
    assert_eq!(ids(&s, "sessão"), vec![1]);
    let version: String = s
        .connection()
        .query_row(
            "SELECT value FROM meta WHERE key = 'search_version'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(version, search::SEARCH_VERSION.to_string());
    s.connection()
        .execute(
            "INSERT INTO items_fts(items_fts) VALUES ('integrity-check')",
            [],
        )
        .unwrap();
}
