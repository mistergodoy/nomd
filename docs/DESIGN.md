# nomd: substituir arquivos .md por banco de dados na gestão de trabalho com IA

> Documento de desenho. Ironia registrada: é o último .md do projeto.
> Revisão 2 (05/12/2026): incorpora a revisão do desenho e as decisões fechadas.
> Revisão 3 (05/12/2026): Fase 4 — seleção de contexto e hooks (seções 8 e 9.2).
> Revisão 4 (06/12/2026): Fase 5 — branches, verificação, backup, export e importação (seções 5, 7 e 11).
> Revisão 5 (06/12/2026): Fase 6 — métricas (`nomd stats`), memória automática desligada no piloto, procedimento de uso (seção 13).
> Revisão 6 (06/12/2026): Fase 7 — README em inglês, metadados de pacote, licenças, CI e release (seção 13).
> Identificadores (tabelas, colunas, comandos, ferramentas) em inglês; o texto
> deste documento segue em português.

## 1. Problema

Gerenciar memória, handoff, pendências e débitos técnicos em arquivos `.md` equivale a usar `.txt` como banco de dados:

- Sem esquema: cada sessão escreve de um jeito.
- Sem integridade: estados contraditórios, itens duplicados em vários arquivos.
- Sem consulta: para saber "o que está bloqueado" é preciso ler tudo.
- Sem atomicidade: atualização pela metade quando a sessão cai.
- Sem seleção: o arquivo é carregado inteiro ou não é carregado; o contexto incha.

## 2. Como o mercado resolve hoje (pesquisa, dez/2026)

### Padrões baseados em .md
- **CLAUDE.md / AGENTS.md**: regras do projeto na raiz. AGENTS.md virou padrão aberto.
- **Memory Bank (Cline, Roo, Cursor, Copilot)**: `projectbrief`, `productContext`, `activeContext` (handoff), `systemPatterns`, `techContext`, `progress`, `decisionLog`. Ritual: ler tudo no início, atualizar no fim.
- **Spec-driven (Kiro/AWS, cc-sdd)**: steering (`product.md`, `tech.md`, `structure.md`) + por feature `requirements.md`, `design.md`, `tasks.md` com anotações `_Depends:_` e `_Boundary:_`. Reinventa chaves estrangeiras em texto livre, sem validação.
- **Ad hoc**: TODO.md, HANDOFF.md, NOTES.md sem regra.

Ideia aproveitável: separar **contexto estável** (regras, arquitetura) de **estado volátil** (foco, progresso).

### Projetos que já substituem o .md
- **Beads (`bd`)**: issue tracker para agentes, grafo de dependências, `bd ready`, IDs por hash, compactação semântica, banco Dolt (branches de verdade). Ficou pesado. Ainda mantém AGENTS.md.
- **task-graph-mcp (Rust)**: MCP + SQLite com tarefas, agentes, dependências, locks de arquivo. Melhor referência técnica.
- **sqlite-memory-mcp**, **sqlew**, **lifecycle-mcp**, **mcp-task-manager-server**: variações MCP + SQLite.

Diferencial pretendido: (a) eliminar o .md do projeto por completo, (b) selecionar contexto por relevância com orçamento de tokens, (c) medir se a seleção funcionou, (d) acompanhar branches/worktrees, revertendo o trabalho de um branch descartado. Reverificada em 06/12/2026, para o README: há mais servidores MCP + SQLite de memória (Engram, passoff, memex, entre outros), com handoff estruturado e, no Engram, o branch no handoff; o Beads injeta contexto por hook (`bd prime`) e ainda cria AGENTS.md. Não achamos nenhum que selecione contexto por mensagem com orçamento, meça a seleção ou reverta o trabalho de um branch descartado.

## 3. Decisões

### Tecnologia
| Tema | Decisão | Motivo |
|---|---|---|
| Banco | SQLite + FTS5 (`rusqlite`, feature `bundled`) | Arquivo único, ACID, WAL, BM25, não depende do SQLite do sistema |
| Busca em português | Colunas-sombra (`search_*`) preenchidas pelo Rust; FTS5 com `unicode61` sobre elas; consulta passa pela mesma função (seção 9.1) | Sem tokenizador customizado: nada de FFI `unsafe` e o banco continua abrível e reparável por qualquer ferramenta. `nomd verify` detecta sombra desatualizada |
| Linguagem | Rust | Portfólio; binário único |
| Plataforma | Windows (PowerShell) primeiro; Linux/macOS compatíveis | |
| Plano B de busca | Tantivy como índice auxiliar | Só se o FTS5 não bastar |

### Pendências da revisão 1, fechadas
| Tema | Decisão |
|---|---|
| Banco global para regras pessoais | Só por projeto na v1. O esquema já aceita `scope = 'global'` |
| Contagem de tokens | Aproximação conservadora (~chars/3, português tokeniza pior que inglês) atrás de uma trait; calibrada uma vez com a API de contagem de tokens |
| TUI | Fora da v1 |
| Vários agentes simultâneos | Claim atômico já na v1 (`claimed_by`, `claimed_at`, `UPDATE … WHERE claimed_by IS NULL`), WAL, `busy_timeout`, transações `BEGIN IMMEDIATE` |
| Onde fica o banco | `<git-common-dir>/nomd/state.db`: fora do Git e o mesmo para todos os worktrees. Fora de repositório Git: `.nomd/state.db` |
| Status `blocked` | Só para bloqueio externo (esperando pessoa/sistema), com `blocked_reason` obrigatório. Bloqueio entre itens é derivado de `links` |
| Branch descartado | Trabalho do branch é revertido; conhecimento (notas, decisões, bugs, regras) é mantido por padrão (seção 5) |

## 4. Arquitetura

Um único binário `nomd` com três papéis:

1. **CLI**: comandos para humano e para hooks.
2. **Servidor MCP** (`nomd mcp`): ferramentas tipadas para o agente.
3. **Gerador de contexto** (`nomd context`): chamado pelos hooks.

Workspace Cargo: `crates/nomd-core` (banco, migrações, operações, git) e `crates/nomd` (binário).

Regra fundamental: **um único caminho de escrita**. O agente nunca roda SQL cru; só ferramentas do MCP, que chamam as mesmas operações do núcleo que a CLI. Cada operação é uma transação `BEGIN IMMEDIATE` que valida, grava e registra os eventos.

Localização do banco, nesta ordem: `--db` / `NOMD_DB`; `<git-common-dir>/nomd/state.db` (via `git rev-parse --path-format=absolute --git-common-dir`); `.nomd/state.db` na pasta atual ou acima.

## 5. Branches e worktrees

Um banco por repositório, compartilhado por todos os worktrees. Cada escrita registra o **branch** em que foi feita (lido na hora da escrita, não do início da sessão). Isso vale também para quem troca de branch na mesma pasta.

- Branch base (`meta.base_branch`, gravado no `init`): escritas nele são definitivas.
- Outros branches são registrados em `branches` (`active` → `merged` | `discarded`). Enquanto `active`, o que eles mudaram é **pendente**: aparece para todos com a marca do branch ("feito em feat-y, aguardando merge"), e o claim impede outra sessão de pegar o mesmo item.

**Merge**: o branch vira `merged`; as mudanças deixam de ser pendentes. Nada mais muda.

**Descarte**: os eventos do branch são desfeitos em ordem reversa.
- Campo alterado volta ao valor anterior **só se ninguém mexeu nele depois**; se mexeu, é conflito: avisa e não sobrescreve.
- Item criado no branch vira `discarded` (não é apagado).
- Vínculos são desfeitos e claims liberados.
- Revertido automaticamente: `task`, `debt`, mudanças de status, vínculos.
- Mantido por padrão, mas listado para revisão com a marca "veio de feat-y, descartado": `note`, `decision`, `bug`, regras e qualquer item com `permanent = 1`.
- O evento revertido recebe `reverted_at`; o desfazer gera eventos próprios. Nada é apagado de `events`.

Como ficou na Fase 5 (`nomd_core::branch`):
- **Campos de fluxo** (`status`, `blocked_reason`, `claimed_by`, `archived`) voltam em **qualquer** item, inclusive nos mantidos: um bug criado no branch continua existindo, mas o "fechado" que o branch deu a ele volta a aberto. **Campos de conteúdo** (título, corpo, prioridade, kind, pai, `permanent`) só voltam em `task`/`debt` não permanentes.
- O valor restaurado é o `old_value` do primeiro evento do branch naquele campo. Conflito: um evento de outro lugar no mesmo campo depois disso, ou valor atual diferente do último que o branch gravou. Item criado no branch e mexido fora dele também é conflito (não é descartado).
- Os campos restaurados de um item vão num só `UPDATE`, com `closed_at`, `claimed_at` e colunas de busca recalculados; cada item, vínculo e descarte roda num savepoint: o que falhar (trigger, ciclo) vira conflito e o resto segue.
- Itens descartados em ordem de id decrescente (filhos antes dos pais). Referências e tags ficam.
- `nomd branch discard <nome>` só mostra o plano; `--yes` aplica.

Detecção como ficou:
- `branches.start_commit` guarda o HEAD da worktree na primeira escrita do branch. "Contido no base" só vale se o último commit conhecido **passou** desse ponto: um branch recém-criado a partir do base está contido nele e não foi mergeado.
- Último commit conhecido: a ponta do branch se ele existe; se não existe mais, o `commit_hash` da última sessão encerrada nele (gravado pelo `SessionEnd`). Assim um branch mergeado e apagado ainda é reconhecido.
- Base: o branch local e `origin/<base>`, se existir.
- A sugestão pelo estado do PR no `gh` ficou de fora: o `verify` roda no início de toda sessão e não deve depender de rede.

**Detecção** (no `nomd verify`, no início de cada sessão; não há hook de "worktree descartado"):

| Situação | Ação |
|---|---|
| Branch contido no branch base | `merged`, automático |
| Worktree sumiu, branch existe | continua pendente (pode haver PR aberto) |
| Branch sumiu e não está contido no base | **pergunta**: pode ter sido squash merge, e reverter apagaria trabalho que entrou. Se o `gh` existir, sugere a resposta pelo estado do PR |

Comandos: `nomd branch merged <nome>`, `nomd branch discard <nome>` (mostra o que vai ser revertido antes de aplicar).

## 6. Esquema

Fonte da verdade: `crates/nomd-core/migrations/*.sql`. Resumo:

| Tabela | Papel |
|---|---|
| `meta` | chave/valor do banco (`base_branch`) |
| `items` | tarefas, débitos, decisões, notas, bugs (`kind`); status, prioridade 0–4, pai, arquivamento, `permanent`, `origin_branch`, claim, colunas `search_*` |
| `links` | `blocks`, `related`, `supersedes`, `duplicates` |
| `refs` | item → arquivo, commit, URL |
| `tags` | etiquetas |
| `rules` | substitui o CLAUDE.md: escopo (`global`, `project`, glob de caminho), `always`, `active`; indexada no FTS |
| `sessions` | uma linha por sessão do agente; `external_id` = `session_id` do Claude Code; resumo, próximo passo, branch, worktree, commit, fim; `context_epoch` e `handoff_event` (seção 9.2) |
| `branches` | branches não-base, seu estado e `start_commit` (HEAD na primeira escrita) |
| `events` | auditoria e base da reversão: alvo (tipo + id, sem FK), ação, campo, valor antigo/novo, sessão, branch, `reverted_at`. Só-anexa |
| `injections` | telemetria de contexto: o que foi injetado, de onde (`start`, `prompt`, `pulled`), pontuação, tokens, época |
| `items_fts`, `rules_fts` | FTS5 de conteúdo externo sobre as colunas `search_*` |
| view `ready` | "o que dá para fazer agora": `task`/`debt`/`bug` abertos, sem bloqueador aberto, sem filho aberto |

## 7. Consistência no longo prazo

Camadas, cada uma pega o que a anterior deixa passar:

1. **Banco recusa o inválido**: `CHECK`, `FOREIGN KEY`, `NOT NULL` e triggers.
   - `blocked` ⇔ `blocked_reason`; fechado (`done`/`discarded`) ⇔ `closed_at`; claim completo ou vazio; arquivado só se fechado.
   - Não fecha item com filho aberto (nem `done` nem `discarded`); não abre filho sob pai fechado.
   - `DELETE` em `items` e em `events` é recusado; `events` só aceita marcar `reverted_at`.
2. **Um único caminho de escrita** (núcleo): datas (`updated_at`, `closed_at`), detecção de ciclo em `blocks` e em `parent_id` (CTE recursiva dentro da transação: o SQLite não aceita `WITH` dentro de trigger), eventos.
3. **Migrações versionadas**: `PRAGMA user_version`; nunca editar migração antiga; recusar abrir banco com versão maior que o binário.
4. **Verificação** (`nomd verify`, no início da sessão): `integrity_check`, `foreign_key_check`, `integrity-check` do FTS (+ `rebuild`), colunas `search_*` desatualizadas, ciclos, `in_progress` parado há >14 dias, sessões sem fim, claims velhos, branches a resolver (seção 5).
5. **Higiene**: arquivamento de fechados antigos, `PRAGMA optimize`, `VACUUM` ocasional.
6. **Backup**: `VACUUM INTO` antes de migração e diário com rotação. Nunca copiar o `.db` direto com WAL ativo.

Datas gravadas em UTC (`YYYY-MM-DDTHH:MM:SSZ`); a CLI mostra em hora local (`2026-12-05 22:07`). O servidor MCP e os hooks mantêm UTC.

Como ficou na Fase 5:
- **`nomd verify`**: `integrity_check` (`--quick`: `quick_check`), `foreign_key_check`, `integrity-check` dos dois FTS, colunas `search_*` desatualizadas, ciclos em `blocks` e em `parent_id`, `in_progress` parado há 14+ dias, sessões abertas há mais de 1 dia, reservas de sessões encerradas, reservas com 3+ dias, branches a resolver e branches que receberam escrita depois de resolvidos. Sai com erro só se sobrar `error`.
- **`--fix`** faz só o que é seguro: reconstrói a busca, encerra sessões esquecidas (liberando reservas), libera reservas de sessões encerradas, marca branches mergeados, `PRAGMA optimize`. O resto é relatado.
- **No `SessionStart`**: backup diário e `verify --quick --fix`; o que sobrar como aviso ou erro entra no contexto do agente em "needs attention" (por exemplo, perguntar ao usuário sobre um branch sumido).
- **Backup**: `VACUUM INTO` em `backups/` ao lado do banco: `daily-*` (no `SessionStart`, um por dia, guarda 7), `manual-*` (`nomd backup`, guarda 10), `pre-v<N>-*` (antes de migrar um banco que já tem dados, guarda 3).

## 8. Integração com Claude Code

Um subcomando só, `nomd hook <evento>`, lê o JSON do evento no stdin e responde em JSON no stdout (contexto em `hookSpecificOutput.additionalContext`). `nomd init --hooks` grava os quatro hooks em `.claude/settings.local.json` da worktree, sem mexer no que já está lá (outras chaves, outros hooks, ordem das chaves).

| Hook | `nomd hook …` | Ação |
|---|---|---|
| `SessionStart` | `session-start` | abre a sessão com o `session_id` do Claude Code (ou a retoma, reabrindo se tinha terminado); injeta o contexto de início (seção 9.2). Com `source: "compact"`, avança a época de contexto e reinjeta tudo |
| `UserPromptSubmit` | `prompt` | contexto da mensagem: citação `#N`, caminhos citados ou no diff do git, busca, grafo; só o que esta sessão ainda não recebeu. **Falha ruidosa mora aqui**: banco quebrado ou ausente sai com código 2 e a mensagem é barrada com o erro |
| `Stop` | `stop` | dispara a cada resposta; bloqueia (`decision: block`, pedindo `record_session`) só se a sessão escreveu no banco depois do último resumo. Respeita `stop_hook_active`, para não entrar em laço |
| `SessionEnd` | `session-end` | fecha a sessão mecanicamente (hora, commit do HEAD) e libera as reservas dela. Não envolve o modelo |

- **Falhas**: só o `UserPromptSubmit` bloqueia (código 2). Nos outros, erro sai com código 1: o Claude Code mostra ao usuário e segue.
- **`PreCompact` não é registrado**: não injeta contexto, e o `SessionStart` com `source: "compact"` já cobre a reinjeção.
- **Sessão do hook = sessão do MCP**: o Claude Code passa o `session_id` aos hooks, mas não ao servidor MCP (nem variável de ambiente, nem `_meta` no `initialize`; conferido na documentação de 12/2026). O servidor MCP entra na sessão aberta mais recente da mesma worktree que tenha `external_id` (aberta por hook); se a dele terminar (`/clear` fecha uma e abre outra), ele segue a nova na próxima chamada. Sem hooks, cria a própria sessão como na Fase 3. Limite conhecido: duas sessões do Claude Code na **mesma** worktree ao mesmo tempo se confundem; para trabalho paralelo, uma worktree por sessão (que já é o uso previsto na seção 5).
- **Memória automática**: `nomd init --hooks` também grava `autoMemoryEnabled: false` no mesmo arquivo (documentado pelo Claude Code como desligamento por projeto), para o banco ser a única memória. `--keep-auto-memory` não mexe; um valor já presente no arquivo nunca é sobrescrito. O `~/.claude/CLAUDE.md` global continua: a documentação só garante `claudeMdExcludes` para arquivos do projeto, e as regras pessoais desta máquina valem para todos os projetos.
- **Windows**: o comando é só `nomd hook …`, resolvido pelo PATH, e funciona tanto no Git Bash quanto no PowerShell. O teste real foi no Windows 11.

Para repositórios compartilhados: AGENTS.md de uma linha apontando para `nomd context` (opcional).

Atenção: a memória automática do Claude Code (`~/.claude/projects/.../memory/`) e o `~/.claude/CLAUDE.md` global competem com o banco. A primeira é desligada por projeto pelo `init --hooks` (acima); o segundo fica.

## 9. Seleção de contexto (o diferencial)

### Sinais de relevância
- **Escopo por caminho**: arquivos no diff ou citados no pedido → regras com escopo correspondente (glob via `globset`) + itens via `refs`.
- **Texto**: BM25 sobre o pedido, em itens, regras e resumos de sessão.
- **Grafo**: item citado traz bloqueadores e pais.
- **Recência/estado**: último resumo e itens `in_progress` sempre entram.
- **Prioridade**: P0/P1 abertos ganham peso.

### 9.1 Busca textual (Fase 2)
Cada palavra passa por: minúsculas → sem acento → junção de plurais → Snowball português.

- **Sem acento antes do radical**: o Snowball dá radicais diferentes para "configuração" (`configur`) e "configuracao" (`configuraca`); tirando o acento antes, os dois lados chegam ao mesmo radical.
- **Junção de plurais**: o Snowball não junta -ão/-ões (`sessã` ≠ `sessõ`) nem plurais em inglês (`bugs`). Regras próprias, aplicadas igualmente no índice e na consulta: -ões/-ães/-ãos → -ão; -ais → -al; -eis → -el; -ens/-em → -en; -s final cai depois de consoante (bugs) e, em palavras com mais de 4 letras, depois de a/e/o (worktrees, análises); nunca depois de u/i/s (status, vírus, lápis).
- **Consulta**: palavras soltas viram termos ligados por OR (o BM25 ordena quem casa mais palavras), sem palavras vazias (pt + en); `palavra*` busca por prefixo; `"frase entre aspas"` exige as palavras em ordem e é obrigatória. Operadores do FTS5 digitados pelo usuário nunca viram sintaxe.
- **Pesos**: título 10, corpo 1.
- **Versão da normalização**: `meta.search_version`. Ao abrir um banco com versão diferente, todas as colunas `search_*` são recalculadas e o FTS é reconstruído (`nomd reindex` força).
- Tantivy não é necessário.
- **Comparação com o PostgreSQL 18** (05/12/2026; tabela + `tsvector` + GIN + `websearch_to_tsquery`; 10 documentos e 21 consultas de vocabulário do projeto: com e sem acento, plurais, termos técnicos em inglês): `portuguese` 5/21, `unaccent`+Snowball 8/21, Hunspell pt_BR + Snowball 12/21, nomd 21/21. O Hunspell acerta a forma de dicionário em português bem escrito, mas perde quando falta acento (a palavra não está no dicionário) e em termos técnicos (bugs, commits, worktrees). Custa ~300 ms para carregar o dicionário por conexão. O conjunto de teste foi montado por nós e favorece o vocabulário deste uso.
- **Possível melhoria (medir na Fase 6)**: dicionário pt_BR expandido offline numa tabela forma → forma de dicionário, com chave sem acento (crate `fst`), como camada antes das regras; termos fora do dicionário seguem o caminho atual. Verificar a licença do dicionário antes de distribuí-lo.

### Orçamento
1. Regras `always = 1`
2. Último resumo de sessão
3. Itens por pontuação até o limite (2–4 mil tokens)
4. O que não coube: só **título + ID** (índice)

### Deduplicação
O `UserPromptSubmit` roda a cada mensagem. Não reinjeta o que já entrou nesta sessão (consulta `injections`), a não ser que o item tenha mudado depois ou que tenha havido compactação.

### Medição
- **Falta**: item puxado pelo agente com `search`/`show` sem ter sido injetado na sessão.
- **Acerto**: item injetado que depois foi alterado na sessão.
- **Ruído**: item injetado e nunca tocado.

Esses três números, por sessão, alimentam o ajuste de pesos (Fase 6) e o README (Fase 7).

Como ficou (`nomd stats`, Fase 6), por sessão, contando só itens injetados no início ou por mensagem:
- **acerto** (`hit`): injetado e depois alterado pela sessão;
- **lido** (`read`): injetado, não alterado, mas puxado com `show`;
- **ruído** (`noise`): injetado e nunca tocado;
- **falta** (`miss`): item que a sessão puxou ou alterou sem tê-lo recebido antes. Itens criados na sessão não contam.
- Também: tokens injetados no início e por mensagem, mensagens que receberam contexto, regras injetadas. As linhas de prontos do início não são registradas e não entram na conta.
- `--baseline CLAUDE.md TODO.md …` estima os tokens que os `.md` custavam por sessão, para a comparação da Fase 7.

### 9.2 Implementação (Fase 4)

`nomd_core::context`: `Store::context_start` e `Store::context_prompt`. A CLI `nomd context [--prompt TEXTO]` mostra o que seria injetado, sem registrar nada.

**Tokens**: estimativa `caracteres / 3`, atrás do trait `TokenCounter`. Orçamento padrão: 2 500 no início, 2 000 por mensagem.

**Início de sessão**, nesta ordem: preâmbulo de uma frase (a memória está no banco; use as ferramentas, não `.md`), regras `always`, último resumo de sessão, itens `in_progress` (com corpo), itens prontos P0/P1 (uma linha cada, sem registrar em `injections`: são índice, e uma mensagem sobre um deles ainda traz o corpo) e a contagem dos outros prontos.

**Por mensagem**, pontuação por item:

| Sinal | Pontos |
|---|---|
| `#N` citado | 100 (traz até item fechado ou arquivado) |
| caminho citado na mensagem casa com `refs` do item | 8 |
| caminho só no diff do git (`git status`, inclusive não rastreados) | 4 |
| busca: 5 × (BM25 / melhor BM25) | só se a razão ≥ 0,25 **e** o item tiver pelo menos 2 termos da mensagem (ou o único, se ela só tiver um) |
| bloqueador aberto de item relevante | +6 |
| pai de item relevante | +4 |
| prioridade | +(4 − P) × 0,3 |
| `in_progress` | +0,5 |

Entra quem chega a 2. Tarefa/débito/bug fechados e itens arquivados só entram citados. Caminhos casam por sufixo (`store.rs` casa `crates/nomd-core/src/store.rs`); `arquivo.rs:42` vale como `arquivo.rs`.

Regras por mensagem: `always` (se ainda não entraram), regras com escopo de caminho (glob via `globset`: `src/parser/**`, `*.rs`) que casam caminho citado (8) ou do diff (4), e regras `global`/`project` achadas pela busca com o mesmo critério dos itens.

**O que não cabe** no orçamento vira índice (título + ID, até 12 linhas, depois "… e mais N") e **não** é registrado: pode entrar inteiro numa mensagem seguinte.

**Deduplicação por época**: `sessions.context_epoch` começa em 0 e avança quando a conversa perde o que foi injetado (compactação). Não se reinjeta o que já está em `injections` na sessão e época atuais, a não ser que o item ou a regra tenha mudado depois (`updated_at` posterior). O que o agente puxou com `show` também conta como já visto.

**Resumo pendente**: `sessions.handoff_event` guarda o último evento coberto pelo resumo; o `Stop` só bloqueia se a sessão tem evento (fora os da própria sessão) depois dele.

**Teste real** (05/12/2026; Claude Code 2.1 em modo `-p` com o Haiku, Windows 11, projeto de teste com `nomd init --hooks` e MCP pelo `--mcp-config`):
- Sessão 1, pedido "Corrija o problema do BOM em src/parser.rs": o início trouxe a regra `always` (o agente respondeu em português), a mensagem trouxe o bug #1 com o corpo e a regra `src/**` "toda mudança no parser precisa de teste" (o agente escreveu 4 testes e citou a regra). Reservou o #1, registrou o resumo por conta própria; o `Stop` rodou e não precisou bloquear. O `SessionEnd` fechou a sessão com o commit e liberou a reserva. Uma linha só em `sessions`: o MCP entrou na sessão do hook. 15 turnos, US$ 0,014.
- Sessão 2, pedido "crie um item de dívida e responda só 'ok'": o início trouxe o resumo da sessão 1. O agente criou o item e tentou parar; o `Stop` bloqueou, o agente chamou `record_session` e o segundo `Stop` passou. 6 turnos, US$ 0,007. Custo do bloqueio: um turno a mais, e a resposta final virou o aviso do resumo em vez do "ok".
- O teste achou um bug: a saída do `git status` era aparada e o primeiro caminho perdia uma letra (` M src/parser.rs` → `rc/parser.rs`), então o diff não trazia nada. Corrigido, com teste em repositório git real.
- Observado para a Fase 6: o Haiku errou o nome/tipo do parâmetro de `claim` duas vezes (`item`, `"1"` como texto) antes de acertar.

## 10. Servidor MCP (Fase 3)

`nomd mcp`, com `rmcp` 3.12 sobre stdio. 13 ferramentas, que chamam as mesmas operações do núcleo que a CLI e devolvem o mesmo texto (`nomd_core::render`):

| Ferramenta | Função |
|---|---|
| `ready` | **ponto de partida**: último resumo de sessão + itens prontos. Sem hooks, é o único jeito de uma sessão nova ver o resumo de sessão |
| `create_item` | kind, título, corpo, prioridade, pai, arquivos, tags, `permanent` |
| `update_item` | campos, `clear_parent`, `add_files`, `add_tags` |
| `set_status` | `blocked` exige motivo; respeita triggers |
| `link` | cria ou remove (`remove`) vínculo; checa ciclo |
| `claim` | reserva atômica para a sessão (`session-<id>`), ou libera (`release`) |
| `list_items` | filtro por status, kind, tag |
| `search` | FTS da seção 9.1 |
| `show` | item completo; registra `injections` com origem `pulled` |
| `record_session` | resumo + próximo passo |
| `list_rules` / `create_rule` / `set_rule_active` | gestão de regras |

- **Uma sessão por processo**: na primeira chamada de ferramenta (não no `initialize`, para não criar sessão em verificação de saúde) o servidor entra na sessão que os hooks abriram para a worktree (seção 8) ou, sem hooks, cria a própria; todo evento dele leva esse `session_id`.
- **Branch lido a cada escrita**: o processo dura a sessão inteira e o branch pode mudar.
- **Ids flexíveis** (Fase 6): ids aceitam número ou texto (`12`, `"12"`, `"#12"`), e `id` aceita os apelidos `item`/`item_id`; o schema continua dizendo inteiro. Motivo: no teste real da Fase 4 o Haiku errou o `claim` duas vezes assim.
- **Recusas viram erro de ferramenta** (`isError: true`) com a mensagem do núcleo ou do banco, para o agente ler e corrigir. Erro de protocolo só para falha de infraestrutura.
- **Falha ruidosa**: sem banco, `nomd mcp` sai com erro no stderr antes de servir, e nada vai para o stdout.
- **Custo de contexto medido**: a lista de ferramentas tem ~6,9 KB (~2 mil tokens por sessão), mais as instruções do servidor.
- **Teste real** (05/12/2026; Claude Code em modo `-p` com o Haiku, só o MCP do nomd permitido, pedido em linguagem natural sem citar ferramentas): a sessão 1 começou pelo `ready`, buscou antes de criar, registrou decisão (`permanent`), débito, tarefa com 3 subtarefas e bloqueios em ordem, e fechou com `record_session` (22 turnos, US$ 0,014). A sessão 2 leu o resumo no `ready`, reservou o próximo item, liberou a reserva quando não pôde escrever código e registrou o resumo dela (11 turnos, US$ 0,008). Nenhuma tentativa de escrever `.md`.

## 11. Comandos da CLI

```
nomd init [--hooks [--keep-auto-memory]]  # cria o banco; --hooks grava os hooks (e desliga a memória automática) em .claude/settings.local.json
nomd add / ls / ready / show / status / link / unlink / search / reindex
nomd rule add|ls|on|off      # regras
nomd handoff                 # último resumo de sessão
nomd context [--prompt TXT]  # mostra o contexto de início ou de uma mensagem (não registra)
nomd hook <evento>           # entrada dos hooks: session-start|prompt|stop|session-end (JSON no stdin)
nomd mcp                     # servidor MCP (stdio)
nomd release <id>            # libera a reserva de um item
nomd stats [--baseline .md…] # métricas de contexto por sessão (seção 9)
nomd verify [--fix] [--quick] # integridade + invariantes + branches a resolver (seção 7)
nomd branch ls|merged|discard # seção 5; discard mostra o plano, --yes aplica
nomd backup [--list]         # VACUUM INTO com rotação
nomd export [-o arquivo]     # texto determinístico para revisão/git (nunca relido)
nomd import-md <arq|dir> [--apply]  # migra .md antigos para o banco (sem --apply só mostra)
```

`import-md` decide pelo nome do arquivo: `CLAUDE`/`AGENTS`/`rules` → regras `always` (uma por item de lista ou parágrafo); `TODO`/`backlog`/`roadmap`, `debt`, `bug` → um item por linha de lista (`[x]` ou seção "feito/done" fecham; aninhamento vira subtarefa); `decision`/`adr` → uma decisão por seção; `HANDOFF`/`progress`/`status` → resumo de uma sessão passada (a seção "próximo passo" vira o próximo passo), que o `ready` e o início de sessão mostram; o resto → uma nota por seção. Caixas de seleção viram tarefas em qualquer arquivo. Tudo leva a tag `imported` e a referência ao arquivo; importar de novo não duplica (mesmo kind e título, mesmo texto de regra). Diretórios: só os `*.md` do nível, sem README/CHANGELOG/LICENSE/CONTRIBUTING. Os `.md` nunca são alterados.

## 12. Custos aceitos ao eliminar o .md

- Diff de regras no git deixa de ser legível → `nomd export`.
- Edição humana exige CLI.
- Outro agente/pessoa sem o binário não vê nada → AGENTS.md de uma linha se necessário.
- O banco fica fora do Git → não viaja entre máquinas sozinho; `export` resolve a leitura, sincronização fica fora da v1.

## 13. Plano de execução

### Fase 0 — Preparação
- [x] Criar o repositório (workspace Cargo).
- [ ] Ler código do `task-graph-mcp` como referência (pontual, quando surgir dúvida).

### Fase 1 — Núcleo do banco
- [x] `rusqlite` com `bundled`; migrações com `user_version`.
- [x] Esquema da seção 6 + regras da seção 7 (camadas 1 e 2).
- [x] Eventos com branch em toda escrita.
- [x] Testes: constraints, triggers, view `ready`, ciclos, claim, migrações, FTS.
- [x] CLI mínima: `init`, `add`, `ls`, `ready`, `show`, `status`, `link`, `search`.

### Fase 2 — Busca em português
- [x] `search_text()` com remoção de acento, junção de plurais e `rust-stemmers` (português); reindexação automática por versão.
- [x] Testes de busca: plural/singular, acentos, prefixo, frase, palavras vazias, pesos, reindexação de banco antigo.
- [x] Tantivy descartado.

### Fase 3 — Servidor MCP
- [x] `rmcp` sobre stdio; ferramentas da seção 10; núcleo com regras, sessões e telemetria de `show`.
- [x] Teste de protocolo (JSON-RPC por stdio, duas sessões seguidas).
- [x] `claude mcp add --scope local nomd -- nomd mcp` neste repositório; teste real com duas sessões só com o MCP.

### Fase 4 — Contexto e hooks
- [x] Contexto de início e por mensagem com orçamento, sinais, deduplicação por época e `injections` (seção 9.2); `nomd context` para inspecionar.
- [x] `nomd hook` para os quatro eventos da seção 8, `nomd init --hooks`, sessão do MCP ligada à do hook; testado no Windows com sessões reais.
- [x] CLAUDE.md do projeto piloto: este repositório não tem um; o global da máquina (`~/.claude/CLAUDE.md`) e a memória automática do Claude Code continuam e ficam fora do escopo do nomd.

### Fase 5 — Robustez e branches
- [x] `verify` (com `--fix` seguro e versão rápida no `SessionStart`), `backup` (manual, diário, antes de migração), `export`, `import-md`.
- [x] `branch ls|merged|discard` com reversão e detecção da seção 5 (`start_commit`, commit da última sessão).
- [x] Hora local na CLI.

### Fase 6 — Uso e ajuste (contínuo)
- [x] Instrumentação: `nomd stats` (acerto, lido, ruído, falta, tokens por sessão; `--baseline` com os `.md` antigos).
- [x] Correções do que o teste real mostrou: ids como texto no MCP; memória automática desligada por `init --hooks`.
- [x] Piloto montado (06/12/2026): por decisão do dono, só neste repositório (o próprio desenvolvimento do nomd é o uso). Hooks e memória automática desligada em `.claude/settings.local.json` (fora do git), MCP local. Sem `.md` de memória a importar, então a linha de base é zero; o trabalho restante (Fases 6 e 7, calibração de tokens) foi registrado no banco.
- [ ] Usar por um mês; ajustar pesos pelas métricas da seção 9. Outros projetos do dono ficam para depois, se o piloto for bem.
- [ ] Métrica: tokens injetados por sessão vs. antes (com .md).

Procedimento por projeto piloto:
1. `nomd init --hooks` na raiz e `claude mcp add --scope local nomd -- nomd mcp`.
2. Antes de importar, registrar a linha de base: `nomd stats --baseline` com os `.md` que o projeto carregava (anotar o número).
3. `nomd import-md <pasta>` (conferir o plano) e `--apply`. Tirar os `.md` importados do caminho do agente (mover para fora do repositório ou apagar, a critério do dono).
4. Trabalhar normalmente. Uma vez por semana: `nomd stats` e `nomd verify`.
5. Sinais para ajustar (constantes em `crates/nomd-core/src/context.rs`):
   - ruído alto (> ~50% dos injetados) → subir o limiar (2,0) ou o mínimo da busca (razão 0,25, dois termos);
   - faltas frequentes → olhar quais itens faltaram (`nomd show`), ver qual sinal teria pego e baixar o limiar ou dar peso a esse sinal;
   - tokens por mensagem altos sem acerto → baixar o orçamento por mensagem (2 000).
6. Cada ajuste vira um commit com os números de antes e depois na mensagem.

### Fase 7 — Portfólio
- [x] README em inglês com o problema, como funciona, a comparação com Beads/Memory Bank e os números medidos até aqui (busca vs. PostgreSQL, sessões reais, custo fixo). Os números do mês de piloto entram quando a Fase 6 fechar.
- [x] Pacotes prontos para o crates.io: palavras-chave, categorias, README por crate, `nomd-core` com versão na dependência; `LICENSE-MIT` (titular: "The nomd contributors") e `LICENSE-APACHE`. `cargo publish --workspace --dry-run` passa.
- [x] `.github/workflows/ci.yml`: fmt, clippy `-D warnings` e testes em Linux, Windows e macOS; checagem da versão mínima (1.89). Testes e clippy conferidos em Linux num contêiner antes do commit.
- [x] `.github/workflows/release.yml`: com a tag `v*` (igual à versão do `Cargo.toml`), compila para Linux x86_64 (musl, estático) e aarch64, Windows x86_64, macOS arm64 e x86_64, e publica o release com os arquivos e `SHA256SUMS`. O build musl foi conferido em Linux.
- [x] Repositório público no GitHub (`repository` no `Cargo.toml`) e primeiro push (06/12/2026). Antes do push, o histórico foi reescrito para o e-mail noreply do GitHub e sem nomes de outros projetos do dono.
- [x] Primeira tag, `v0.1.0` (06/12/2026): o release saiu com os cinco binários e o `SHA256SUMS`; o de Windows foi baixado, conferido e executado.
- [ ] `cargo publish --workspace` (decisão e token do dono; irreversível).
