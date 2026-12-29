//! What the Docs page adds for each MCP tool.

use super::{Entry, ex};

/// The MCP tools, by name; `code` is the arguments, in JSON.
pub(super) const MCP: &[Entry] = &[
    Entry {
        name: "create_item",
        pt: "Cria um item: task, debt (dívida técnica), decision, note ou bug; recusa o que um juiz lê como já registrado",
        examples: &[
            ex(
                r#"{"title": "Retry the upload on 503", "kind": "bug", "priority": 1, "files": ["src/upload.rs"], "tags": ["upload"]}"#,
                "A P1 bug about a file, with a topic.",
                "Um bug P1 sobre um arquivo, com um assunto.",
            ),
            ex(
                r#"{"title": "Retry uploads on 503", "kind": "bug", "not_same_as": [12]}"#,
                "Refused as the same as #12; looked at, it is not: create it anyway.",
                "Recusado como o mesmo que o #12; conferido, não é: cria assim mesmo.",
            ),
            ex(
                r#"{"title": "Only Claude Code is supported", "kind": "decision", "objective": "diverges", "objective_version": "1a2b3c4d"}"#,
                "No judge runs and the project has an objective: your reading of the decision against it, and the version of the objective you read. diverges records it with a question to the owner.",
                "Sem juiz e com objetivo no projeto: sua leitura da decisão contra ele e a versão do objetivo que você leu. diverges grava com uma pergunta ao dono.",
            ),
        ],
    },
    Entry {
        name: "create_plan",
        pt: "Grava um plano antes da execução: uma task com o texto do plano e cada passo uma task filha, na ordem, tudo de uma vez ou nada",
        examples: &[ex(
            r#"{"title": "Move the uploads to a queue", "body": "Why, how, what was ruled out.", "tags": ["upload"], "steps": [{"title": "Create the queue"}, {"title": "Send the uploads through it"}, {"title": "Document it", "after": [1]}]}"#,
            "Each step waits on the one before it; the third, only on the first.",
            "Cada passo espera o anterior; o terceiro, só o primeiro.",
        )],
    },
    Entry {
        name: "update_item",
        pt: "Muda campos de um item (prazo e período incluídos), põe ou tira arquivos e assuntos; ou marca um recorrente como revisado",
        examples: &[
            ex(
                r#"{"id": 12, "priority": 0, "add_files": ["src/retry.rs"]}"#,
                "Now P0, and about one more file.",
                "Agora P0, e sobre mais um arquivo.",
            ),
            ex(
                r#"{"id": 2, "remove_files": ["docs/DESIGN.md"]}"#,
                "No longer about a file that is gone.",
                "Deixa de ser sobre um arquivo que não existe mais.",
            ),
            ex(
                r#"{"id": 2, "due": "2026-12-13", "every": 7}"#,
                "Due on the 13th, then every 7 days: the start of a session warns 3 days before.",
                "Vence no dia 13, depois a cada 7 dias: o início da sessão avisa 3 dias antes.",
            ),
            ex(
                r#"{"id": 2, "reviewed": true}"#,
                "The review is done: the due date moves on by its period.",
                "A revisão foi feita: o prazo avança pelo período.",
            ),
            ex(
                r#"{"id": 2, "reviewed": true, "body": "Reviewed on 12/13: all current."}"#,
                "Reviewed, with what the review found: both in one write.",
                "Revisado, com o que a revisão achou: os dois numa escrita só.",
            ),
            ex(
                r#"{"id": 9, "kind": "decision", "objective": "diverges", "objective_version": "1a2b3c4d", "item_version": "5e6f7a8b"}"#,
                "A note made a decision is checked against the objective as a new one is: with no judge, your reading of it, the version of the objective you read and that of the note's text (the refusal shows both). diverges makes it a decision with a question to the owner.",
                "Uma nota que vira decisão é conferida contra o objetivo como uma nova: sem juiz, sua leitura dela, a versão do objetivo que você leu e a do texto da nota (a recusa mostra as duas). diverges a faz decisão com uma pergunta ao dono.",
            ),
        ],
    },
    Entry {
        name: "md_read",
        pt: "Lê os markdown que o `nomd md scan` arquivou, em partes e na ordem da conversão, que é imposta, para convertê-los para o banco",
        examples: &[
            ex(
                "{}",
                "The inventory in the order to convert, and how.",
                "O inventário na ordem da conversão, e como fazê-la.",
            ),
            ex(
                r#"{"id": 3, "part": 2}"#,
                "The second part of md #3.",
                "A segunda parte do md #3.",
            ),
            ex(
                r#"{"id": 5, "skim": true}"#,
                "Outline and opening, to classify it; not counted as read.",
                "Sumário e começo, para classificá-lo; não conta como lido.",
            ),
        ],
    },
    Entry {
        name: "md_classify",
        pt: "Registra o que a leitura rápida de um markdown arquivado achou: a categoria, que ordena a conversão, e um resumo",
        examples: &[ex(
            r#"{"id": 5, "category": "todo", "summary": "the backlog of the 0.2 release"}"#,
            "Converted after the rules and the decisions.",
            "Convertido depois das regras e das decisões.",
        )],
    },
    Entry {
        name: "md_done",
        pt: "Fecha um markdown arquivado depois de convertido; com keep, o devolve a pedido do usuário",
        examples: &[
            ex(
                r#"{"id": 3, "note": "rules R6-R9, items #40-#44"}"#,
                "Converted: what it became, in one line.",
                "Convertido: no que virou, numa linha.",
            ),
            ex(
                r#"{"id": 4, "keep": true, "note": "the user wants it back"}"#,
                "Only when the user asks: back where it was.",
                "Só quando o usuário pede: volta ao lugar.",
            ),
        ],
    },
    Entry {
        name: "set_status",
        pt: "Move um item para open, in_progress, review (pronto, à espera de outra conversa aprovar), awaiting_owner (pergunta e alternativas para o dono), blocked (com motivo), done (com resumo e as notas tiradas dele, ou por que não há) ou discarded",
        examples: &[
            ex(
                r#"{"id": 12, "status": "review", "summary": "Fixed the parser (abc1234, src/parse.rs)", "notes": [30]}"#,
                "Finished, for another conversation to approve (review is on in a new project): what was done and the notes recorded from it, required on a task, bug or debt.",
                "Terminado, para outra conversa aprovar (a revisão vem ligada em projeto novo): o que foi feito e as notas tiradas dele, obrigatórios em task, bug ou dívida.",
            ),
            ex(
                r#"{"id": 13, "status": "review", "summary": "Renamed the flag (def5678)", "no_notes": "a rename, nothing found"}"#,
                "The same with nothing to keep: say why.",
                "O mesmo sem nada a guardar: diga por quê.",
            ),
            ex(
                r#"{"id": 12, "status": "blocked", "reason": "the vendor's API key"}"#,
                "Waiting on something outside; another item is a blocks link instead.",
                "Esperando algo de fora; outro item é um link blocks.",
            ),
            ex(
                r#"{"id": 12, "status": "done", "summary": "Parser rewritten (abc1234)", "notes": [30]}"#,
                "Closes it directly, only where review is off (nomd review off): refused where it is on.",
                "Fecha direto, só onde a revisão está desligada (nomd review off): recusado onde está ligada.",
            ),
            ex(
                r#"{"id": 12, "status": "done", "summary": "Read the diff, ran the tests"}"#,
                "Approves work in review: what the review checked.",
                "Aprova o trabalho em revisão: o que a revisão conferiu.",
            ),
            ex(
                r#"{"id": 12, "status": "in_progress", "reason": "no test for empty input"}"#,
                "Returns work from review, with what is missing; Jev picks the priority of what is left from it.",
                "Devolve da revisão, com o que falta; o Jev escolhe dele a prioridade do que sobrou.",
            ),
            ex(
                r#"{"id": 12, "status": "in_progress", "reason": "no test for empty input", "priority": 3}"#,
                "Returns it with your priority of what is left instead of Jev's: the urgent part is often what was fixed.",
                "Devolve com a sua prioridade do que sobrou no lugar da do Jev: a parte urgente costuma ser a que foi corrigida.",
            ),
            ex(
                r#"{"id": 12, "status": "awaiting_owner", "reason": "Which storage?", "choices": [{"label": "SQLite", "text": "one file"}, {"label": "Postgres", "text": "a server"}]}"#,
                "Waits on the owner's choice: show them the alternatives, then record the answer.",
                "Espera a escolha do dono: mostre as alternativas, depois registre a resposta.",
            ),
            ex(
                r#"{"id": 12, "status": "awaiting_owner", "reason": "Publish now?", "choices": [{"label": "publish", "text": "today"}, {"label": "wait", "text": "not for now", "wait": true}]}"#,
                "An alternative marked wait only defers it: picked, the item is blocked, out of the to-do list.",
                "Uma alternativa marcada wait só adia: escolhida, o item fica bloqueado, fora da lista A Fazer.",
            ),
            ex(
                r#"{"id": 12, "status": "in_progress", "choice": "a", "answer": "keep it simple"}"#,
                "Records the owner's choice and takes the work back.",
                "Registra a escolha do dono e retoma o trabalho.",
            ),
            ex(
                r#"{"id": 12, "status": "open", "answer": "the licenses are in"}"#,
                "On an item the owner told to wait: their go-ahead, back to the to-do list.",
                "Num item que o dono mandou esperar: a liberação dele, de volta à lista A Fazer.",
            ),
        ],
    },
    Entry {
        name: "archive_item",
        pt: "Arquiva um item pronto ou descartado: sai das listas, e a busca e o show ainda o acham",
        examples: &[
            ex(
                r#"{"id": 12}"#,
                "#12 leaves the lists and the topic counts.",
                "O #12 sai das listas e da contagem dos assuntos.",
            ),
            ex(
                r#"{"id": 12, "undo": true}"#,
                "Back in the lists, closed as it was.",
                "Volta às listas, fechado como estava.",
            ),
        ],
    },
    Entry {
        name: "link",
        pt: "Liga dois itens (src blocks/related/supersedes/duplicates dst) ou remove o link",
        examples: &[ex(
            r#"{"src": 3, "kind": "blocks", "dst": 5}"#,
            "5 leaves the to-do list until 3 is done.",
            "O 5 sai da lista A Fazer até o 3 terminar.",
        )],
    },
    Entry {
        name: "start",
        pt: "Começa o trabalho: o item dado ou o próximo da lista A Fazer, com claim e in_progress",
        examples: &[
            ex(
                "{}",
                "The next to-do item, claimed and in progress, shown whole.",
                "O próximo item da lista A Fazer, com claim e em andamento, mostrado inteiro.",
            ),
            ex(r#"{"id": 12}"#, "Item 12.", "O item 12."),
            ex(
                r#"{"tags": ["contexto"]}"#,
                "The next to-do item about one topic, whatever the worktree's focus.",
                "O próximo item da lista A Fazer de um assunto, qualquer que seja o foco da worktree.",
            ),
            ex(
                r#"{"review": true}"#,
                "Work in review this conversation did not submit, to approve or return.",
                "Trabalho em revisão que esta conversa não enviou, para aprovar ou devolver.",
            ),
            ex(
                r#"{"review": true, "tags": ["contexto"]}"#,
                "The same, only work in review about one topic.",
                "O mesmo, só trabalho em revisão de um assunto.",
            ),
        ],
    },
    Entry {
        name: "claim",
        pt: "Pega um item para esta sessão antes de trabalhar nele (o aberto vai para em andamento), ou o solta",
        examples: &[ex(
            r#"{"id": 12}"#,
            "Answers with the decisions and notes the work needs, one title each.",
            "Responde com as decisões e notas de que o trabalho precisa, um título cada.",
        )],
    },
    Entry {
        name: "todo",
        pt: "Comece aqui: o resumo do projeto, os handoffs pendentes, o que está em andamento, em revisão e esperando, e a lista A Fazer",
        examples: &[
            ex(
                "{}",
                "What the start of the session would give, without repeating what it gave.",
                "O que o início da sessão daria, sem repetir o que já deu.",
            ),
            ex(
                r#"{"limit": 3}"#,
                "Only the next 3 to-do items, and how many more there are.",
                "Só as 3 próximas tarefas, e quantas mais há.",
            ),
            ex(
                r#"{"limit": 3, "tags": ["contexto"]}"#,
                "The next 3 about one topic.",
                "As 3 próximas de um assunto.",
            ),
        ],
    },
    Entry {
        name: "list_items",
        pt: "Lista itens por status, tipo ou assunto (padrão: tudo o que não está fechado)",
        examples: &[ex(
            r#"{"kind": ["decision"], "tags": ["contexto"]}"#,
            "The open decisions about one topic.",
            "As decisões em aberto de um assunto.",
        )],
    },
    Entry {
        name: "search",
        pt: "Busca de texto nos itens (fechados inclusive), mais relevantes primeiro",
        examples: &[ex(
            r#"{"query": "upload retr*", "limit": 5}"#,
            "Search before creating an item: `word*` is a prefix.",
            "Busque antes de criar um item: `palavra*` é prefixo.",
        )],
    },
    Entry {
        name: "show",
        pt: "Mostra um item inteiro: corpo, filhos, links, arquivos, assuntos e datas; o histórico só quando pedido",
        examples: &[
            ex(
                r#"{"id": 12}"#,
                "The item without its history; if this conversation already has it, only what changed since.",
                "O item sem o histórico; se a conversa já o tem, só o que mudou desde então.",
            ),
            ex(
                r#"{"id": 12, "history": true}"#,
                "When something changed, who changed it, and what it was before.",
                "Quando algo mudou, quem mudou e o que era antes.",
            ),
            ex(
                r#"{"id": 12, "full": true}"#,
                "Whole again: by default an item this conversation already has comes as its changes.",
                "Inteiro de novo: por padrão, um item que a conversa já tem vem só com o que mudou.",
            ),
        ],
    },
    Entry {
        name: "record_session",
        pt: "Grava o handoff desta sessão: o que foi feito e o próximo passo",
        examples: &[ex(
            r#"{"summary": "Fixed #12; #14 half done", "next_step": "Finish #14: the retry test"}"#,
            "Before ending: it takes over the handoffs this session received.",
            "Antes de terminar: assume os handoffs que esta sessão recebeu.",
        )],
    },
    Entry {
        name: "close_handoff",
        pt: "Fecha o handoff pendente de uma sessão cujo próximo passo foi feito ou abandonado",
        examples: &[ex(
            r#"{"id": 20}"#,
            "Session 20's handoff stops coming at the start.",
            "O handoff da sessão 20 deixa de vir no início.",
        )],
    },
    Entry {
        name: "set_brief",
        pt: "Troca o resumo do projeto, lido no início de toda sessão",
        examples: &[ex(
            r#"{"text": "nomd: context manager for AI coding agents. Rust, two crates..."}"#,
            "The whole brief: what the project is, its stack, where things are.",
            "O resumo inteiro: o que é o projeto, a stack, onde fica cada coisa.",
        )],
    },
    Entry {
        name: "set_objective",
        pt: "Troca o objetivo do projeto (aonde ele quer chegar), lido abaixo do brief no início de \
             toda sessão; uma decisão nova que diverge dele vai para o dono como pergunta",
        examples: &[ex(
            r#"{"text": "A memory for coding agents that any harness can use, local and private."}"#,
            "The whole objective, in the owner's words.",
            "O objetivo inteiro, nas palavras do dono.",
        )],
    },
    Entry {
        name: "list_rules",
        pt: "Lista as regras ativas (ou todas)",
        examples: &[ex(
            r#"{"include_inactive": true}"#,
            "Deactivated ones included.",
            "Com as desativadas.",
        )],
    },
    Entry {
        name: "create_rule",
        pt: "Cria uma regra: uma instrução permanente para o agente",
        examples: &[ex(
            r#"{"text": "Run cargo test before every commit", "always": true}"#,
            "Goes into the start of every session.",
            "Entra no início de toda sessão.",
        )],
    },
    Entry {
        name: "update_rule",
        pt: "Muda o texto, o escopo ou o always de uma regra; o que não for dado fica como está",
        examples: &[ex(
            r#"{"id": 4, "text": "Run cargo test and clippy before every commit"}"#,
            "R4 has the new text; its scope and triggers stay.",
            "A R4 fica com o texto novo; o escopo e os gatilhos continuam.",
        )],
    },
    Entry {
        name: "set_rule_triggers",
        pt: "Troca o que traz uma regra na hora certa: when, palavras ou frases da mensagem do dono (pelo radical); when_command, padrões do comando do shell que o agente vai rodar. Os dois vazios: a regra vem só pela busca",
        examples: &[ex(
            r#"{"id": 11, "when": ["release", "nova versão"], "when_command": ["git tag*", "gh release*"]}"#,
            "R11 comes with those words, and before those commands run.",
            "A R11 vem com essas palavras, e antes desses comandos rodarem.",
        )],
    },
    Entry {
        name: "set_rule_active",
        pt: "Desativa ou reativa uma regra (regras nunca são apagadas)",
        examples: &[ex(
            r#"{"id": 4, "active": false}"#,
            "Rule R4 stops.",
            "A regra R4 para.",
        )],
    },
    Entry {
        name: "list_topics",
        pt: "Lista os assuntos do projeto, com a versão que create_topic pede",
        examples: &[ex(
            "{}",
            "Read before tagging an item or creating a topic.",
            "Leia antes de pôr assunto num item ou criar um assunto.",
        )],
    },
    Entry {
        name: "create_topic",
        pt: "Cria um assunto (recusado se for igual ou próximo de um existente)",
        examples: &[ex(
            r#"{"name": "upload", "description": "Sending files: uploads, retries, multipart", "seen_version": 7}"#,
            "After reading version 7 of the list.",
            "Depois de ler a versão 7 da lista.",
        )],
    },
    Entry {
        name: "update_topic",
        pt: "Muda a descrição ou os sinônimos de um assunto",
        examples: &[ex(
            r#"{"name": "upload", "add_aliases": ["uploads"], "seen_version": 8}"#,
            "One more alias.",
            "Mais um sinônimo.",
        )],
    },
    Entry {
        name: "merge_topic",
        pt: "Junta um assunto em outro: os itens passam, o nome vira sinônimo",
        examples: &[ex(
            r#"{"from": "envio", "into": "upload"}"#,
            "Items tagged envio move to upload.",
            "Os itens com envio passam para upload.",
        )],
    },
];
