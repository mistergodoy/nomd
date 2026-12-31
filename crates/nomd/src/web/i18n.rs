//! The page in English or Portuguese (#94). English lives at `/`, the same
//! pages in Portuguese under `/pt/`: the language is part of the URL, like
//! every other view, so there is no script, cookie or header to read. A
//! link in the menu goes to the same page in the other language.
//!
//! The text of the pages is written in English in `web.rs` and the files of
//! `web/`, and goes through [`t`] (or [`tf`], for text around values): in
//! Portuguese it looks the English up in [`pt`]. The language is set per
//! request in a thread-local, since each request is answered by one thread
//! from start to end. What comes from the binary or the database stays as
//! it is: item titles and bodies, rules, handoffs, the usage guide and the
//! details of the command help on the Docs page (written in English with
//! the CLI and MCP; the summaries and examples there come translated from
//! `usage.rs`).
//!
//! In tests, a text missing from [`pt`] is remembered (`missing`), and the
//! test of the Portuguese pages fails on any; another test reads the
//! source and asks [`pt`] for every `t("…")` and `tf("…")` in it.

use std::cell::{Cell, RefCell};
use std::fmt::Display;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lang {
    En,
    Pt,
}

impl Lang {
    /// What the paths of its pages start with.
    pub(super) fn prefix(self) -> &'static str {
        match self {
            Lang::En => "",
            Lang::Pt => "/pt",
        }
    }

    /// Its code, for `lang` and `hreflang`.
    pub(super) fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Pt => "pt-BR",
        }
    }
}

/// The language of the page at `path`, and the path without its prefix.
pub(super) fn of_path(path: &str) -> (Lang, &str) {
    match path.strip_prefix(Lang::Pt.prefix()) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => (Lang::Pt, rest),
        _ => (Lang::En, path),
    }
}

thread_local! {
    static LANG: Cell<Lang> = const { Cell::new(Lang::En) };
    /// The page being answered, without the language prefix, with its
    /// query: where the language link goes. Already a path of this server
    /// (`query::link_path`, #400), never a link out of it.
    static HERE: RefCell<String> = const { RefCell::new(String::new()) };
    #[cfg(test)]
    static MISSING: RefCell<std::collections::BTreeSet<String>> =
        const { RefCell::new(std::collections::BTreeSet::new()) };
}

/// Sets the language and the page for the rest of this request.
pub(super) fn set(lang: Lang, here: String) {
    LANG.with(|l| l.set(lang));
    HERE.with(|h| *h.borrow_mut() = here);
}

pub(super) fn lang() -> Lang {
    LANG.with(Cell::get)
}

/// The same page in the other language, that language's code and its name in
/// it.
pub(super) fn other() -> (String, &'static str, &'static str) {
    let here = HERE.with(|h| h.borrow().clone());
    let (lang, name) = match lang() {
        Lang::En => (Lang::Pt, "Português"),
        Lang::Pt => (Lang::En, "English"),
    };
    (format!("{}{here}", lang.prefix()), lang.code(), name)
}

/// The text in the current language.
pub(super) fn t(en: &'static str) -> &'static str {
    match lang() {
        Lang::En => en,
        Lang::Pt => match pt(en) {
            Some(text) => text,
            None => {
                #[cfg(test)]
                MISSING.with(|m| m.borrow_mut().insert(en.to_owned()));
                en
            }
        },
    }
}

/// [`t`] of a template whose `{}` take `args` in order.
pub(super) fn tf(template: &'static str, args: &[&dyn Display]) -> String {
    let mut out = String::new();
    let mut args = args.iter();
    let mut parts = t(template).split("{}").peekable();
    while let Some(part) = parts.next() {
        out.push_str(part);
        if parts.peek().is_some()
            && let Some(a) = args.next()
        {
            out.push_str(&a.to_string());
        }
    }
    out
}

/// Texts asked in Portuguese that the table does not have (tests).
#[cfg(test)]
pub(super) fn missing() -> Vec<String> {
    MISSING.with(|m| m.borrow().iter().cloned().collect())
}

/// Portuguese for an English text of the page. The vocabulary follows the
/// project's: TODO is "A Fazer" and done is "pronto" (#90); hit, read,
/// noise and miss are acerto, lido, ruído and falta; a topic is an assunto.
fn pt(en: &str) -> Option<&'static str> {
    Some(match en {
        // Menu and tabs.
        "Start" => "Início",
        "Rules" => "Regras",
        "Workflows" => "Workflows",
        // The workflows (#906).
        "Prompts saved once instead of written again at every session. In Claude Code each is a command, /mcp__nomd__NAME (a new one, once nomd is reconnected in /mcp); elsewhere, ask the agent to follow nomd workflow show NAME." => {
            "Prompts gravados uma vez em vez de reescritos a cada sessão. No Claude Code cada um é um comando, /mcp__nomd__NOME (um novo, depois de reconectar o nomd no /mcp); nos outros, peça ao agente que siga nomd workflow show NOME."
        }
        "built into nomd" => "de fábrica",
        "changed here" => "alterado aqui",
        "Back to the one nomd brings" => "Voltar ao de fábrica",
        "Remove this workflow" => "Remover este workflow",
        "New workflow" => "Novo workflow",
        "The text as it is now" => "O texto como está agora",
        "Name: lowercase letters, digits and hyphens" => {
            "Nome: letras minúsculas, dígitos e hifens"
        }
        "{} saved." => "{} salvo.",
        "{} removed." => "{} removido.",
        "{} is back to the one nomd brings." => "{} voltou ao de fábrica.",
        "Nothing changed: the form had {} as it is." => {
            "Nada mudou: o formulário tinha {} como está."
        }
        "Handoff" => "Handoff",
        "Sessions" => "Sessões",
        "Items" => "Itens",
        "Topics" => "Assuntos",
        "Docs" => "Docs",
        "All" => "Todos",
        "TODO" => "A Fazer",
        "In review" => "Em revisão",
        "Tasks" => "Tarefas",
        "Bugs" => "Bugs",
        "Debts" => "Dívidas",
        "Decisions" => "Decisões",
        "Notes" => "Notas",
        "Search items" => "Buscar itens",
        "Item views" => "Visões dos itens",
        "writes only through its forms" => "grava só pelos formulários",
        // The owner's answers (#554).
        "Waiting on you" => "Esperando você",
        "Awaiting review" => "Esperando revisão",
        "Answer them →" => "Responder →",
        "Answer it →" => "Responder →",
        "Done and submitted: another conversation approves or returns each (start with review)." => {
            "Feitos e enviados: outra conversa aprova ou devolve cada um (start com review)."
        }
        "Each waits on a question only the owner answers: answer it on Waiting on you." => {
            "Cada um espera uma pergunta que só o dono responde: responda em Esperando você."
        }
        "Asks the owner" => "Pergunta ao dono",
        "Returned from review" => "Devolvido pela revisão",
        "Why discarded" => "Por que foi descartado",
        "Submitted for review" => "Enviado para revisão",
        "asks the owner: {}" => "pergunta ao dono: {}",
        "returned from review: {}" => "devolvido pela revisão: {}",
        "why discarded: {}" => "por que foi descartado: {}",
        "The answer was not recorded:" => "A resposta não foi gravada:",
        "Answer recorded: {} goes back to the to-do list, with your answer in its body." => {
            "Resposta gravada: {} volta para a lista, com a sua resposta no corpo."
        }
        "Answer recorded: {} waits, out of the to-do list until you release it below, with your answer in its body." => {
            "Resposta gravada: {} espera, fora da lista até você liberar aqui embaixo, com a sua \
             resposta no corpo."
        }
        "keeps it waiting, out of the to-do list" => "deixa esperando, fora da lista",
        "Nothing waits on you." => "Nada espera você.",
        // What the owner told to wait (#664).
        "Told to wait" => "Você mandou esperar",
        "Items you told to wait, out of the to-do list until you release them. Released, an item goes back to the to-do list, with what you add in its body." => {
            "Itens que você mandou esperar, fora da lista até você liberar. Liberado, o item volta \
             para a lista, com o que você acrescentar no corpo."
        }
        "What you add, for whoever takes it (optional)" => {
            "O que você acrescenta, para quem pegar (opcional)"
        }
        "Release" => "Liberar",
        "Released: {} goes back to the to-do list, with your release in its body." => {
            "Liberado: {} volta para a lista, com a sua liberação no corpo."
        }
        "Release it on Waiting on you →" => "Liberar em Esperando você →",
        "asked by {}" => "perguntado por {}",
        "Something else" => "Outra coisa",
        "What you add to it, or what you want instead" => {
            "O que você acrescenta, ou o que quer no lugar"
        }
        "Your answer" => "Sua resposta",
        "Answer" => "Responder",
        "Questions the agents left for you, each with its alternatives. Your answer is written to the item, which goes back to the to-do list, or waits out of it with an alternative that keeps it waiting, until you release it; something else sends the proposal back to be made again." => {
            "Perguntas que os agentes deixaram para você, cada uma com as alternativas. A sua resposta é gravada no item, que volta para a lista, ou espera fora dela com uma alternativa que o deixa esperando, até você liberar; outra coisa manda a proposta de volta para ser refeita."
        }
        "Waiting on another item" => "Esperando outro item",
        "{} waiting on another item →" => "{} esperando outro item →",
        "context manager for AI coding agents" => "gerenciador de contexto para agentes de IA",

        // Kinds, statuses, outcomes, links.
        "task" => "tarefa",
        "bug" => "bug",
        "debt" => "dívida",
        "decision" => "decisão",
        "note" => "nota",
        "Task" => "Tarefa",
        "Bug" => "Bug",
        "Debt" => "Dívida",
        "Decision" => "Decisão",
        "Note" => "Nota",
        "open" => "aberto",
        "in progress" => "em andamento",
        "in review" => "em revisão",
        "waiting on the owner" => "esperando o dono",
        "blocked" => "bloqueado",
        "done" => "pronto",
        "discarded" => "descartado",
        "hit" => "acerto",
        "read" => "lido",
        "noise" => "ruído",
        "miss" => "falta",
        "blocks" => "bloqueia",
        "blocked by" => "bloqueado por",
        "related to" => "relacionado a",
        "supersedes" => "substitui",
        "superseded by" => "substituído por",
        "duplicates" => "duplica",
        "duplicated by" => "duplicado por",

        // Start.
        "What an agent gets when a session starts: the usage guide, the project brief and objective, the always-on rules and the pending handoffs in full; the other open sessions; the work in progress, in review, waiting on you or on something outside and the first to-do items (at least 5, most urgent, then oldest) as one title line each. Not shown here: the current time, what is due soon, the \"needs attention\" section (what nomd verify found), the Markdown files to convert and one line for each rule that is not always on (they are on Rules)." => {
            "O que um agente recebe quando a sessão começa: o guia de uso, o brief e o objetivo do \
             projeto, as regras sempre ativas e os handoffs pendentes, inteiros; as outras \
             sessões abertas; o trabalho em andamento, em revisão, à sua espera ou à espera de \
             algo de fora e os primeiros itens a fazer (pelo menos 5, os mais urgentes e, \
             depois, os mais antigos), uma linha de título cada. Não aparecem aqui: a hora, o \
             que está para vencer, a seção \"needs attention\" (o que o nomd verify achou), os \
             arquivos Markdown a converter e uma linha para cada regra que não é sempre ativa \
             (elas estão em Regras)."
        }
        "Usage guide" => "Guia de uso",
        "Built into this nomd version, the same in every project: it opens every session and is the MCP server's instructions." => {
            "Embutido nesta versão do nomd, igual em todo projeto: abre toda sessão e é a \
             instrução do servidor MCP."
        }
        "Project" => "Projeto",
        "Shown as {}, the name of its folder: <code>nomd name \"…\"</code> gives it another." => {
            "Aparece como {}, o nome da pasta dele: <code>nomd name \"…\"</code> lhe dá outro."
        }
        "No project brief yet: <code>nomd brief --set \"…\"</code> or the MCP tool <code>set_brief</code>." => {
            "Ainda não há brief do projeto: <code>nomd brief --set \"…\"</code> ou a ferramenta \
             MCP <code>set_brief</code>."
        }
        "Objective" => "Objetivo",
        "Where the project wants to go. A new decision that diverges from it goes to you as a question (Waiting on you)." => {
            "Aonde o projeto quer chegar. Uma decisão nova que diverge dele vai para você como \
             pergunta (Esperando você)."
        }
        "No objective yet: <code>nomd objective --set \"…\"</code> or the MCP tool <code>set_objective</code>. Where the project wants to go: a new decision that diverges from it goes to you as a question." => {
            "Ainda não há objetivo: <code>nomd objective --set \"…\"</code> ou a ferramenta MCP \
             <code>set_objective</code>. Aonde o projeto quer chegar: uma decisão nova que diverge \
             dele vai para você como pergunta."
        }
        "Always-on rules" => "Regras sempre ativas",
        "No always-on rule." => "Nenhuma regra sempre ativa.",
        "All rules →" => "Todas as regras →",
        "Pending handoffs" => "Handoffs pendentes",
        "No pending handoff." => "Nenhum handoff pendente.",
        "Earlier sessions →" => "Sessões anteriores →",
        "In progress" => "Em andamento",
        "Nothing in progress." => "Nada em andamento.",
        "Nothing to do." => "Nada a fazer.",
        "All {} to-do items →" => "Todos os {} itens a fazer →",
        "Waiting on something outside" => "Esperando algo de fora",
        "{} item(s) waiting on something outside the project; each says what." => {
            "{} item(ns) esperando algo de fora do projeto; cada um diz o quê."
        }

        // Rules.
        "Standing instructions for the agent: what AGENTS.md and CLAUDE.md used to hold." => {
            "Instruções permanentes para o agente: o que o AGENTS.md e o CLAUDE.md guardavam."
        }
        "R{} saved." => "R{} salva.",
        "Nothing changed: the form had R{} as it is." => {
            "Nada mudou: o formulário estava igual à R{}."
        }
        "Scope: project, global or a path glob (src/parser/**)" => {
            "Escopo: project, global ou um glob de caminho (src/parser/**)"
        }
        "Words of a message that bring it, one per line" => {
            "Palavras de uma mensagem que a trazem, uma por linha"
        }
        "Shell commands that bring it, one pattern per line (they need the hook on shell commands, which this page does not install: nomd init --hooks does)" => {
            "Comandos do shell que a trazem, um padrão por linha (precisam do hook dos \
             comandos do shell, que esta página não instala: o nomd init --hooks instala)"
        }
        "Always: goes into the start of every session" => "Sempre: entra no início de toda sessão",
        "Active" => "Ativa",
        "Include inactive rules" => "Incluir regras inativas",
        "Every session (always)" => "Toda sessão (sempre)",
        "Project and global (found by text or by their triggers)" => {
            "Projeto e globais (achadas pelo texto ou pelos gatilhos)"
        }
        "By path (glob)" => "Por caminho (glob)",
        "No rules." => "Nenhuma regra.",
        "always" => "sempre",
        "inactive" => "inativa",
        "on {}" => "no branch {}",
        "updated {}" => "atualizada em {}",
        "Comes with these words in a message: {}" => "Vem com estas palavras numa mensagem: {}",
        "Comes before these shell commands run: {}" => {
            "Vem antes de rodarem estes comandos de shell: {}"
        }

        // Handoff and sessions.
        "What each session did and the next step, newest first: what HANDOFF.md used to hold." => {
            "O que cada sessão fez e o próximo passo, das mais novas para as mais antigas: o que \
             o HANDOFF.md guardava."
        }
        "Show {} sessions" => "Mostrar {} sessões",
        "Pending" => "Pendentes",
        "Given at the start of every session until a session that received them records its own handoff, or they are closed (<code>nomd handoff --close N</code>)." => {
            "Entregues no início de toda sessão até que uma sessão que os recebeu grave o próprio \
             handoff, ou até serem fechados (<code>nomd handoff --close N</code>)."
        }
        "Taken over" => "Assumidos",
        "None among the sessions shown." => "Nenhum entre as sessões mostradas.",
        "Open sessions" => "Sessões abertas",
        "No handoff yet. One that ends without recording it gets an automatic handoff from this draft." => {
            "Ainda sem handoff. A que terminar sem gravar o seu recebe um handoff automático \
             feito deste rascunho."
        }
        "No open session." => "Nenhuma sessão aberta.",
        "Session {}" => "Sessão {}",
        "session {}" => "sessão {}",
        "pending" => "pendente",
        "no handoff" => "sem handoff",
        "taken over by {} {}" => "assumido pela {} em {}",
        "closed {}" => "fechado em {}",
        "left out {}: no room at the start" => "deixado de fora em {}: sem espaço no início",
        "automatic" => "automático",
        "by the agent" => "pelo agente",
        "none" => "nenhum",
        "Done" => "Feito",
        "Next" => "Próximo passo",
        "So far" => "Até agora",
        "(nomd's draft, last seen {})" => "(rascunho do nomd, visto por último em {})",
        "What each session was given and what became of it: hit (changed), read (pulled with show), noise (never touched), miss (looked up without being given). Tokens are estimated." => {
            "O que cada sessão recebeu e o que foi feito disso: acerto (alterado), lido (puxado \
             com show), ruído (nunca tocado), falta (consultado sem ter sido entregue). Os tokens \
             são estimados."
        }
        "No session yet: they start with the hooks or the MCP server." => {
            "Nenhuma sessão ainda: elas começam com os hooks ou com o servidor MCP."
        }
        "{} session(s): ~{} tokens of context per session; of {} items given, {} changed ({}%), {} read ({}%), {} noise ({}%); {} looked up without being given." => {
            "{} sessão(ões): ~{} tokens de contexto por sessão; dos {} itens entregues, {} \
             alterados ({}%), {} lidos ({}%), {} ruído ({}%); {} consultados sem terem sido \
             entregues."
        }
        "Session" => "Sessão",
        "Started" => "Começo",
        "Ended" => "Fim",
        "Start tokens" => "Tokens no início",
        "Message tokens" => "Tokens nas mensagens",
        "Pulled tokens" => "Tokens pedidos",
        "Other tokens" => "Outros tokens",
        "Messages" => "Mensagens",
        "Hit" => "Acerto",
        "Read" => "Lido",
        "Noise" => "Ruído",
        "Miss" => "Falta",
        "Numbers" => "Números",
        "Context" => "Contexto",
        "~{} tokens: {} at start, {} over {} message(s), {} pulled by the agent, {} from the Stop hook and compactions" => {
            "~{} tokens: {} no início, {} em {} mensagem(ns), {} pedidos pelo agente, {} do hook \
             Stop e das compactações"
        }
        "; {} to subagents" => "; {} para subagentes",
        "; the relevance judge failed on {} of the messages" => {
            "; o juiz de relevância falhou em {} das mensagens"
        }
        "Items given" => "Itens entregues",
        "{}: {} hit, {} read, {} noise" => "{}: {} acerto(s), {} lido(s), {} ruído",
        "Missed" => "Faltas",
        "Signal" => "Sinal",
        "(not recorded)" => "(não gravado)",
        "Log" => "Log",
        "Everything that happened in this session, in order. Calls: each nomd tool the agent called over MCP (<code>MCP show</code>) with its arguments, each command it ran (<code>nomd show</code>) and each hook (<code>SessionStart</code> with its source, the message, <code>Stop</code> at the end of a turn, a compaction, a subagent's start and end), with what it failed with, what its answer weighed and the commits a hook saw; calls that only read are here too. Context: everything nomd put into the conversation (entries, and pieces of text such as the guide, a heading, the Stop request or the one-line hints the MCP tools give on starting and closing work), under what brought it; What shows exactly the text that went in (a title line only, or the whole entry: open it to read), and a title line does not count as given, neither hit nor noise. An item is not given twice in one context window; after a compaction the window starts over. Changes: everything the session wrote, and the claims nomd let go when it or a subagent ended. Calls are recorded from schema v24 on; entries of the same second from two conversations may interleave." => {
            "Tudo o que aconteceu nesta sessão, em ordem. Chamadas: cada ferramenta do nomd que \
             o agente chamou pelo MCP (<code>MCP show</code>) com os seus argumentos, cada \
             comando que rodou (<code>nomd show</code>) e cada hook (<code>SessionStart</code> \
             com a sua origem, a mensagem, <code>Stop</code> no fim de um turno, uma \
             compactação, o início e o fim de um subagente), com o erro que deu, quanto pesou a \
             resposta e os commits que um hook viu; as chamadas que só leem também estão aqui. \
             Contexto: tudo o que o nomd pôs na conversa (entradas e pedaços de texto como o \
             guia, um cabeçalho, o pedido do Stop ou as dicas de uma linha que as ferramentas \
             MCP dão ao começar e ao fechar trabalho), abaixo do que o trouxe; O quê mostra \
             exatamente o texto que entrou (só uma linha de título ou a entrada inteira: abra \
             para ler), e uma linha de título não conta como entregue, nem acerto nem ruído. Um \
             item não é entregue duas vezes na mesma janela de contexto; depois de uma \
             compactação, a janela recomeça. Mudanças: tudo o que a sessão gravou, e os claims \
             que o nomd soltou quando ela ou um subagente terminou. As chamadas são gravadas \
             a partir do esquema v24; entradas do mesmo segundo de duas conversas podem \
             se intercalar."
        }
        "{} calls, {} context entries, {} changes" => {
            "{} chamadas, {} entradas de contexto, {} mudanças"
        }
        "{} match the filter" => "{} passam no filtro",
        "page {} of {}" => "página {} de {}",
        "Page" => "Página",
        "Show" => "Mostrar",
        "calls" => "chamadas",
        "context" => "contexto",
        "changes" => "mudanças",
        "About item" => "Sobre o item",
        "main conversation" => "conversa principal",
        "subagent {}" => "subagente {}",
        "Conversation" => "Conversa",
        "Nothing was recorded in this session." => "Nada foi gravado nesta sessão.",
        "Nothing in this session matches the filter." => "Nada nesta sessão passa no filtro.",
        "automatic message" => "mensagem automática",
        "failed" => "falhou",
        "Commits seen since the previous hook:" => "Commits vistos desde o hook anterior:",
        "link" => "link",
        "released by nomd at the end" => "solto pelo nomd no fim",
        "change" => "mudança",
        "usage guide" => "guia de uso",
        "opening line" => "linha de abertura",
        "heading" => "cabeçalho",
        "project brief" => "brief do projeto",
        "open session" => "sessão aberta",
        "index line" => "linha do índice",
        "current time" => "hora atual",
        "waiting line" => "linha dos que esperam outro item",
        "nomd verify" => "nomd verify",
        "Stop hook request" => "pedido do hook Stop",
        "compaction instructions" => "instruções para a compactação",
        "MCP server instructions" => "instruções do servidor MCP",
        "claim with nothing related" => "claim sem nada relacionado",
        "notice of a start that did not come" => "aviso de início que não chegou",
        "notice that the relevance judge failed" => "aviso de falha do juiz de relevância",
        "hint to start the work" => "dica de começar o trabalho",
        "hint to close the work" => "dica de fechar o trabalho",
        "hint to review the work" => "dica de revisar o trabalho",
        "text" => "texto",
        "When" => "Quando",
        "How" => "Como",
        "What" => "O quê",
        "Signals" => "Sinais",
        "Score" => "Pontos",
        "Tokens" => "Tokens",
        "Outcome" => "Resultado",
        "Message" => "Mensagem",
        "Context window {}: the conversation was compacted, everything may come again" => {
            "Janela de contexto {}: a conversa foi compactada, tudo pode voltar"
        }
        "rule R{}" => "regra R{}",
        "handoff of {}" => "handoff da {}",
        "(text not recorded)" => "(texto não gravado)",
        "title line only" => "só a linha de título",
        "{} lines, {} characters" => "{} linhas, {} caracteres",
        "MCP todo or nomd handoff" => "MCP todo ou nomd handoff",
        "MCP show or nomd show" => "MCP show ou nomd show",
        "subagent" => "subagente",
        "recorded before nomd kept the exact source" => {
            "gravado antes de o nomd guardar a origem exata"
        }

        // TODO and items.
        "What can be done now: open tasks, debts and bugs with no open blocker and no open child. The to-do list." => {
            "O que dá para fazer agora: tarefas, dívidas e bugs abertos, sem bloqueador aberto e \
             sem filho aberto. A lista A Fazer."
        }
        "{} item(s)" => "{} item(ns)",
        "Work to do." => "Trabalho a fazer.",
        "Defects found." => "Defeitos encontrados.",
        "Technical debt: what a TECH_DEBT.md used to hold." => {
            "Dívida técnica: o que um TECH_DEBT.md guardava."
        }
        "Decisions and their reasons: the decision log (ADRs)." => {
            "Decisões e os seus porquês: o registro de decisões (ADRs)."
        }
        "Notes and lessons: what NOTES.md used to hold." => {
            "Notas e lições: o que o NOTES.md guardava."
        }
        "Every item, filtered." => "Todos os itens, filtrados.",
        "Text" => "Texto",
        "words, prefix*, &quot;a phrase&quot;" => "palavras, prefixo*, &quot;uma frase&quot;",
        "Kind" => "Tipo",
        "Status" => "Status",
        "Priority" => "Prioridade",
        "Topic" => "Assunto",
        "Branch" => "Branch",
        "any" => "qualquer",
        "{} (not a topic)" => "{} (não é assunto)",
        "Order" => "Ordem",
        "priority" => "prioridade",
        "last updated" => "última atualização",
        "newest" => "mais novos",
        "relevance" => "relevância",
        "Include closed" => "Incluir fechados",
        "Include archived" => "Incluir arquivados",
        "Filter" => "Filtrar",
        "Apply" => "Aplicar",
        "Clear" => "Limpar",
        "Nothing here." => "Nada aqui.",
        "Title" => "Título",
        "Updated" => "Atualizado",
        "waiting on: {}" => "esperando: {}",
        "claimed by {}" => "pego por {}",
        "due: {}" => "prazo: {}",
        "{}, every {} days" => "{}, a cada {} dias",
        "Due" => "Prazo",
        "due dates" => "prazos",
        "markdown files to convert" => "arquivos markdown a converter",
        "waits on {}" => "espera {}",
        "{} of {} done" => "{} de {} concluídos",
        "open children: {}" => "filhos abertos: {}",
        "{} item(s) that will come into the list when what holds them is done: an open blocker (a blocks link) or an open child." => {
            "{} item(ns) que entram na lista quando o que os segura terminar: um bloqueador aberto (link blocks) ou um filho aberto."
        }
        "{} item(s) already started: not in the list of what can be started." => {
            "{} item(ns) já começados: fora da lista do que dá para começar."
        }
        "archived" => "arquivado",
        "permanent" => "permanente",

        // One item.
        "Waiting on" => "Esperando",
        "Parent" => "Pai",
        "Claimed by" => "Pego por",
        "Created on" => "Criado no branch",
        "Created" => "Criado",
        "Closed" => "Fechado",
        "No body." => "Sem corpo.",
        "How it ended" => "Como terminou",
        "How it ended (before it was reopened)" => "Como terminou (antes de ser reaberto)",
        "Submitted for review (not approved)" => "Enviado para revisão (não aprovado)",
        "What was done (before it was discarded)" => "O que foi feito (antes de ser descartado)",
        "Images" => "Imagens",
        "References" => "Referências",
        "Links" => "Links",
        "Children" => "Filhos",
        "History" => "Histórico",
        "No events." => "Nenhum evento.",
        // Changing an item (#667).
        "Not changed:" => "Não foi alterado:",
        "Saved." => "Salvo.",
        "Nothing changed: the form had the item as it is." => {
            "Nada mudou: o formulário estava igual ao item."
        }
        "Status changed: now {}." => "Status alterado: agora {}.",
        "Link added." => "Link adicionado.",
        "Link removed." => "Link removido.",
        "Archived: out of the lists; the search still finds it." => {
            "Arquivado: fora das listas; a busca ainda o acha."
        }
        "Taken out of the archive." => "Tirado do arquivo.",
        "Claim released: no one holds it." => "Claim solto: ninguém está com ele.",
        "The new text cites {} with no link: link the ones it bears on, below." => {
            "O texto novo cita {} sem link: ligue abaixo os que têm a ver com ele."
        }
        "{} no longer waits on {}, as it did through this item. To keep that order, add a link on its page: blocked by {}." => {
            "{} não espera mais {}, como esperava por meio deste item. Para manter essa ordem, \
             adicione um link na página dele: bloqueado por {}."
        }
        "Edit" => "Editar",
        "Written as you, with no session, as the CLI writes: each change goes in the history below." => {
            "Gravado como você, sem sessão, como a CLI grava: cada mudança vai para o histórico \
             abaixo."
        }
        "Remove this link" => "Remover este link",
        "Add a link" => "Adicionar um link",
        "item #" => "item nº",
        "Add" => "Adicionar",
        "Block" => "Bloquear",
        "What it waits on, outside the project (one line)" => {
            "O que ele espera, fora do projeto (uma linha)"
        }
        "Back to the to-do list" => "Voltar para A Fazer",
        "Close as done" => "Fechar como pronto",
        "What was done, fixed or implemented (commits, files)" => {
            "O que foi feito, corrigido ou implementado (commits, arquivos)"
        }
        "Notes recorded from it, by number: 12 15" => "Notas gravadas dele, pelo número: 12 15",
        "Or why nothing in it is worth keeping" => "Ou por que nada dele vale guardar",
        "Unblock" => "Desbloquear",
        "Approve" => "Aprovar",
        "What you checked" => "O que você conferiu",
        "Notes the review leaves, by number (optional): 12 15" => {
            "Notas que a revisão deixa, pelo número (opcional): 12 15"
        }
        "keep P{}" => "manter P{}",
        "Return" => "Devolver",
        "What the review found missing (one line)" => "O que a revisão achou faltando (uma linha)",
        "to whoever submitted it, if they are still on it" => {
            "para quem enviou, se ainda estiver nele"
        }
        "to the to-do list" => "para A Fazer",
        "Priority of what is left" => "Prioridade do que sobra",
        "priority of what is left: P{} kept" => "prioridade do que sobra: P{} mantida",
        "priority of what is left: P{} -> P{}" => "prioridade do que sobra: P{} -> P{}",
        "approved at the terminal, no session" => "aprovado pelo terminal, sem sessão",
        "answered at the terminal, no session" => "respondido pelo terminal, sem sessão",
        ", given with the return" => ", dada com a devolução",
        ", Jev's pick ({})" => ", escolha do Jev ({})",
        "Reopen" => "Reabrir",
        "Discard" => "Descartar",
        "Archive" => "Arquivar",
        "Unarchive" => "Desarquivar",
        "Release the claim" => "Soltar o claim",
        "Every (days)" => "A cada (dias)",
        "Permanent: kept if its branch is discarded" => {
            "Permanente: fica mesmo se o branch for descartado"
        }
        "Reviewed: the due date moves on by its period" => "Revisado: o prazo anda um período",
        "Files, one path per line" => "Arquivos, um caminho por linha",
        "Body (Markdown)" => "Corpo (Markdown)",
        "Save" => "Salvar",
        "Change" => "Mudança",
        "long text changed" => "texto longo alterado",

        // Topics.
        "The project's vocabulary: the only values item tags take." => {
            "O vocabulário do projeto: os únicos valores que as tags dos itens aceitam."
        }
        "{} topic(s)" => "{} assunto(s)",
        "What belongs under it" => "O que entra nele",
        "Aliases" => "Apelidos",

        // Docs: the help of each command stays as the binary writes it.
        "Every command of this binary, read from its own definitions: click one for the details." => {
            "Todos os comandos deste binário, lidos das próprias definições: clique em um para \
             ver os detalhes. A ajuda de cada comando fica em inglês, como na CLI e no MCP."
        }
        "Command line" => "Linha de comando",
        "MCP tools" => "Ferramentas MCP",
        "Expand all" => "Abrir todos",
        "Collapse all" => "Fechar todos",
        "Every command also takes {}: {} ({})." => "Todo comando também aceita {}: {} ({}).",
        "What the agent calls through <code>nomd mcp</code>; most have a command-line twin above." => {
            "O que o agente chama pelo <code>nomd mcp</code>; a maioria tem um equivalente na \
             linha de comando, acima."
        }
        "Subcommands:" => "Subcomandos:",
        "No arguments." => "Sem argumentos.",
        "Examples" => "Exemplos",
        "The summary and the examples of each command are translated; \
         its details and arguments are in English, as the binary defines them." => {
            "O resumo e os exemplos de cada comando estão traduzidos; \
         os detalhes e os argumentos estão em inglês, como o binário os define."
        }
        "No parameters." => "Sem parâmetros.",
        "Argument" => "Argumento",
        "Parameter" => "Parâmetro",
        "Type" => "Tipo",
        "What it is" => "O que é",
        "required" => "obrigatório",
        "repeatable" => "repetível",
        "default {}" => "padrão {}",
        "one of {}" => "um de {}",
        "environment variable {}" => "variável de ambiente {}",

        // Errors.
        "Not found" => "Não encontrado",
        "There is no item #{}." => "Não existe o item #{}.",
        "No page at {}." => "Não há página em {}.",
        "Error" => "Erro",
        // Review rounds (#431).
        "Rounds" => "Rodadas",
        "Review rounds" => "Rodadas de revisão",
        "No review round yet: an agent opens one with nomd round open." => {
            "Nenhuma rodada de revisão ainda: um agente abre uma com nomd round open."
        }
        "What review rounds by agents found: candidates out of the items until promoted." => {
            "O que as rodadas de revisão por agentes acharam: candidatos fora dos itens até a \
             promoção."
        }
        "Round" => "Rodada",
        "For" => "Para",
        "State" => "Estado",
        "Candidates" => "Candidatos",
        "Candidate" => "Candidato",
        "To check" => "A conferir",
        "to check" => "a conferir",
        "Confirmed" => "Confirmados",
        "Promoted" => "Promovidos",
        "For {}, opened {} by {}; {} candidate(s), {} to check, {} promoted, {} confirmed to promote." => {
            "Para {}, aberta em {} por {}; {} candidato(s), {} a conferir, {} promovido(s), {} \
             confirmado(s) a promover."
        }
        "Batches" => "Lotes",
        "Batch" => "Lote",
        "Units" => "Unidades",
        "Held by" => "Com",
        "Severity" => "Gravidade",
        "Unit" => "Unidade",
        "Verdict" => "Veredito",
        "Item" => "Item",
        "lead" => "pista",
        "Review round {}: {}" => "Rodada de revisão {}: {}",
        "Refactoring round {}: {}" => "Rodada de refatoração {}: {}",
        "refactoring" => "refatoração",
        "round {}" => "rodada {}",
        "batch B{}" => "lote B{}",
        "candidate C{}" => "candidato C{}",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// The literal of every `t("…")` and `tf("…")` call in `src`, as Rust
    /// reads it (a `\` at a line end drops the break and the indentation),
    /// but for the tests at its end.
    fn keys(src: &str) -> Vec<String> {
        let src = src.split("\nmod tests {").next().unwrap_or(src);
        let mut out = Vec::new();
        for (at, _) in src.match_indices('t') {
            // `t(` or `tf(`, as a name of its own (not `print(`, `get(`).
            let named = src[..at]
                .chars()
                .next_back()
                .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
            let args = src[at + 1..]
                .strip_prefix('(')
                .or_else(|| src[at + 1..].strip_prefix("f("));
            let (true, Some(args)) = (named, args) else {
                continue;
            };
            let Some(rest) = args.trim_start().strip_prefix('"') else {
                continue;
            };
            let mut key = String::new();
            let mut chars = rest.chars().peekable();
            while let Some(c) = chars.next() {
                match c {
                    '"' => break,
                    '\\' => match chars.next() {
                        Some('\n') => {
                            while chars.peek().is_some_and(|c| c.is_whitespace()) {
                                chars.next();
                            }
                        }
                        Some('\r') => {
                            chars.next();
                            while chars.peek().is_some_and(|c| c.is_whitespace()) {
                                chars.next();
                            }
                        }
                        Some(other) => key.push(other),
                        None => {}
                    },
                    c => key.push(c),
                }
            }
            out.push(key);
        }
        out
    }

    #[test]
    fn every_text_of_the_page_has_portuguese() {
        // Every file of the page, at any depth, but for this one and the
        // tests.
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut all = keys(&std::fs::read_to_string(src.join("web.rs")).unwrap());
        let mut folders = vec![src.join("web")];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if !path.ends_with("i18n.rs") && !path.ends_with("tests.rs") {
                    all.extend(keys(&std::fs::read_to_string(path).unwrap()));
                }
            }
        }
        assert!(all.len() > 150, "{}", all.len());
        // Texts that reach `t` from a list, not as a literal.
        for k in [
            "Start",
            "Rules",
            "Workflows",
            "Handoff",
            "Sessions",
            "Items",
            "Topics",
            "Docs",
            "All",
            "TODO",
            "In review",
            "Tasks",
            "Bugs",
            "Debts",
            "Decisions",
            "Notes",
            "task",
            "bug",
            "debt",
            "decision",
            "note",
            "open",
            "in progress",
            "blocked",
            "done",
            "discarded",
            "hit",
            "read",
            "noise",
            "miss",
            "blocks",
            "blocked by",
            "related to",
            "supersedes",
            "superseded by",
            "duplicates",
            "duplicated by",
            "Every session (always)",
            "Project and global (found by text or by their triggers)",
            "By path (glob)",
        ] {
            all.push(k.to_owned());
        }
        let missing: Vec<&String> = all.iter().filter(|k| pt(k).is_none()).collect();
        assert!(missing.is_empty(), "{missing:#?}");
        // Same placeholders on both sides.
        for k in &all {
            let pt = pt(k).unwrap();
            assert_eq!(k.matches("{}").count(), pt.matches("{}").count(), "{k}");
        }
    }

    #[test]
    fn templates_fill_in_order() {
        set(Lang::En, "/".into());
        assert_eq!(tf("{} of {}", &[&1, &"two"]), "1 of two");
        assert_eq!(tf("none", &[&1]), "none");
    }
}
