//! `nomd export` (#247): what is written on purpose reaches the text, so
//! changing it changes the diff the export is for.

use nomd_core::export::export;
use nomd_core::topics::{NewTopic, NoJudge, TopicJudge, TopicPatch, Verdict};
use nomd_core::{Actor, ItemPatch, Kind, NewItem, RuleTrigger, Store};

/// Reads every proposed topic as close to `busca`: the core then asks why
/// it is different, and keeps the reason as the topic's distinctions.
struct CloseToBusca;

impl TopicJudge for CloseToBusca {
    fn judge(&self, existing: &[(String, String)], _: &str, _: &str) -> Result<Verdict, String> {
        Ok(Verdict {
            same_as: None,
            close: existing
                .iter()
                .filter(|(n, _)| n == "busca")
                .map(|(n, _)| n.clone())
                .collect(),
        })
    }
}

fn topics_version(s: &Store) -> Option<i64> {
    Some(s.list_topics().unwrap().0)
}

#[test]
fn triggers_due_dates_and_topics_are_exported() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let rule = s
        .create_rule_with(
            "project",
            "Notas de release em inglês",
            false,
            &[
                RuleTrigger::Words("release".into()),
                RuleTrigger::Command("gh release*".into()),
            ],
        )
        .unwrap();
    let item = s
        .create_item(NewItem {
            due: Some("2026-12-20".into()),
            every: Some(7),
            ..NewItem::new(Kind::Task, "Revisão semanal")
        })
        .unwrap();
    let version = topics_version(&s);
    s.create_topic(
        NewTopic {
            name: "busca".into(),
            description: "Índice de texto dos itens: FTS5, normalização e radicais".into(),
            aliases: vec!["pesquisa".into()],
            seen_version: version,
            ..Default::default()
        },
        &NoJudge,
    )
    .unwrap();
    let version = topics_version(&s);
    s.create_topic(
        NewTopic {
            name: "injecao".into(),
            description: "O que chega ao agente a cada mensagem do dono e quando".into(),
            distinct_from: vec![(
                "busca".into(),
                "busca é o índice; isto é a escolha do que injetar".into(),
            )],
            seen_version: version,
            ..Default::default()
        },
        &CloseToBusca,
    )
    .unwrap();

    let e1 = export(&s).unwrap();
    assert_eq!(e1, export(&s).unwrap(), "deterministic");
    assert!(
        e1.contains(
            "- R1 [project] Notas de release em inglês\n    \
             comes with: \"release\", `gh release*`\n"
        ),
        "{e1}"
    );
    assert!(e1.contains("\ndue: 2026-12-20 (every 7 days) · "), "{e1}");
    assert!(
        e1.contains(
            "\n## Topics\n\n### busca\naliases: pesquisa\n\n    \
             Índice de texto dos itens: FTS5, normalização e radicais\n"
        ),
        "{e1}"
    );
    assert!(
        e1.contains(
            "### injecao\n\n    O que chega ao agente a cada mensagem do dono e quando\n\n    \
             distinct from:\n    busca: busca é o índice; isto é a escolha do que injetar\n"
        ),
        "{e1}"
    );
    // The topic every database starts with.
    assert!(e1.contains("\n### imported\n"), "{e1}");

    // Each change of what was written on purpose shows in the diff.
    s.set_rule_triggers(rule, &[RuleTrigger::Words("nova versão".into())])
        .unwrap();
    let e2 = export(&s).unwrap();
    assert!(e2.contains("    comes with: \"nova versão\"\n"), "{e2}");

    s.update_item(
        item,
        ItemPatch {
            due: Some(Some("2026-12-27".into())),
            every: Some(None),
            ..Default::default()
        },
    )
    .unwrap();
    let e3 = export(&s).unwrap();
    assert!(e3.contains("\ndue: 2026-12-27 · "), "{e3}");

    let version = topics_version(&s);
    s.update_topic(
        "busca",
        TopicPatch {
            description: Some("Índice de texto: FTS5, radicais, acentos e prefixos".into()),
            add_aliases: vec!["indice".into()],
            seen_version: version,
            ..Default::default()
        },
        &NoJudge,
    )
    .unwrap();
    let e4 = export(&s).unwrap();
    assert!(
        e4.contains(
            "### busca\naliases: indice, pesquisa\n\n    \
             Índice de texto: FTS5, radicais, acentos e prefixos\n"
        ),
        "{e4}"
    );
    for (before, after) in [(&e1, &e2), (&e2, &e3), (&e3, &e4)] {
        assert_ne!(before, after);
    }
}
