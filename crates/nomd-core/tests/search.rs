use nomd_core::{Actor, ItemPatch, Kind, NewItem, Store, search};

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
