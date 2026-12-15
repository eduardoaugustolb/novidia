# Ivvo Harness — arquitetura do clone em Rust

Clone integral do [deepseek-harness](https://github.com/deepseek-ai/deepseek-harness)
(clone de referência em `/tmp/dsh-research`), reescrito em Rust com UI nativa gpUI.

## Princípio central (igual ao original)

**Tudo é plugin.** Não existe núcleo privilegiado: adapter de LLM, registry de
tools, agent loop e persistência de sessão são plugins montados em um runtime.
Registro = efeito reversível (`ctx.effect()`), desfeito no unload.

## Crates e fronteiras

| Crate | Equivalente no original | Responsabilidade |
| --- | --- | --- |
| `crates/cordis` | `vendor/cordis` | Runtime de plugins: registry, ciclo de vida (start/dispose), efeitos reversíveis, event bus, profiles/bundles/patches (YAML). |
| `crates/llm` | `packages/llm` | Trait `LlmAdapter` + adapters (OpenAI/Anthropic-compat, NVIDIA proxy). Streaming de eventos. |
| `crates/session` | `packages/session` | Modelo de sessão (mensagens, eventos, estado), store persistente (SQLite), projeção para a UI. |
| `crates/agent` | `packages/core` (agent, agent-loop, tools) | Registry de tools, agent loop (chamadas de LLM, execução de tools, approvals), compaction. |
| `crates/host` | `packages/host` + `apps/desktop-host` | Servidor local (HTTP + SSE) que expõe sessões, eventos e ações; credencial em memória. |
| `crates/runtime` | composição dos plugins do harness | Integra cordis, llm, session, agent, tools e skill; monta o host real e o arquivo de endpoint. |
| `crates/cli` | `apps/cli` | Binário `ivvo`: perfis, serve, headless, plugins, market, doctor. |
| `crates/jobs` | `packages/jobs`, `packages/api/job-controller` | Jobs em background: registro, output retido com cursor, kill, completion notice. |
| `crates/subagent` | `packages/subagent`, `packages/tool-subagent` | Delegação: provider de filhos, profundidade, catálogo e tools de delegação. |
| `crates/mcp` | `packages/mcp` | Cliente MCP completo: JSON-RPC 2.0, handshake, transports stdio/HTTP/SSE, supervisor com reconexão e registro agregado de tools. |
| `crates/terminal` | `packages/terminal` | Terminais (PTY), sessões de shell e leitura incremental de output. |
| `crates/browser` | `packages/browser-use`, `packages/computer-use` | Automação de navegador e uso de computador. |
| `crates/lsp` | `packages/lsp`, `packages/shell`, `packages/ssh` | Integração de LSP, shell e SSH. |
| `crates/storage` | `packages/storage`, `packages/util` | Persistência auxiliar, cache e utilitários. |
| `crates/remote` | `packages/typert` (protocol/registry), `packages/api/remotes`, `packages/api/remote-access` | Protocolo remoto tipado: envelopes, registry por namespace, projeções, cliente com reconexão e catálogo de remotes. |
| `crates/ptc` | `packages/ptc-runtime` | Execução de programas: lexer, parser, bindings e avaliador próprio (tool `run_code`). |
| `crates/deliverables` | `packages/deliverables/tool-present`, `packages/deliverables/workspace-changes` | Tool `present` (entrega de arquivos ao usuário) e tool `workspace_changes` (mudanças do workspace via git). |
| `crates/interaction-tools` | `packages/interaction/commands`, `packages/interaction/user-questions` | Comandos de slash (`/goal`, `/plan`, `/compact`, …) e tool `ask_user` com perguntas estruturadas. |
| `crates/sessionquery` | `packages/session-query` | Tools `list_workspace` e `list_session`: consulta das sessões e do histórico pela própria tool. |
| `crates/guard-tools` | `packages/guard/tool-repeat-reminder` | Lembrete de tool repetida (limites por contagem, com forma detalhada progressiva). |
| `crates/workflow-tools` | `packages/workflow` (tool) | Tool `workflow`: script de fases/etapas executado sobre o grafo de etapas do `ivvo-team`. |
| `crates/context-tools` | `packages/context` | Montagem do contexto do modelo (hora do sistema, `AGENTS.md`/`CLAUDE.md`, blocos de instrução). |
| `crates/compaction` | `packages/compaction` | Poda de resultados de tool e compactação de histórico (`/compact`, resumo por LLM ou fallback determinístico). |
| `crates/schedule-tools` | `packages/schedule` (tool) | Tools `schedule_create/list/view/edit/cancel/run_now/history` sobre o `Scheduler` do `ivvo-team`. |
| `app` | `apps/desktop` + SPA | Shell nativo gpUI (sem Electron): chat/sessões, terminal, aprovações, dashboard do proxy NVIDIA. |

## Mapa de cobertura dos pacotes do original

Cada pacote do `deepseek-harness` tem um crate Rust correspondente. A coluna
"status" reflete o andamento da portagem: "portado" significa que a
funcionalidade central do pacote existe em Rust e está coberta por testes;
"parcial" significa que o essencial existe, mas com menos casos ou sem as
integrações acessórias do original.

| Pacote original | Crate Rust | Status |
| --- | --- | --- |
| `core` (scope, agent, agent-loop, tools) | `crates/agent` | portado |
| `cordis` (runtime de plugins) | `crates/cordis` | portado |
| `llm` | `crates/llm` | portado |
| `session`, `session-query` | `crates/session` | portado |
| `host` | `crates/host` | portado |
| `terminal` | `crates/terminal` | portado |
| `fs`, `subprocess`, `sandbox` | `crates/tools` | portado |
| `mcp` | `crates/mcp` | portado |
| `skill` | `crates/skill` | portado |
| `settings`, `credentials`, `account`, `identity` | `crates/config` | portado |
| `workspace`, `document`, `attachment`, `deliverables` | `crates/workspace` | portado |
| `plan`, `todo`, `goal` | `crates/planner` | portado |
| `client`, `sdk`, `api`, `acp` | `crates/sdk` | parcial: o cliente HTTP/SSE do host, o SDK e o protocolo ACP (JSON-RPC) existem; a CLI web completa do original não |
| `boot`, `bundle`, `preset` | `crates/boot` | portado |
| `telemetry`, `feedback` | `crates/telemetry` | portado |
| `team`, `workflow`, `schedule`, `guard`, `context`, `interaction` | `crates/team` | portado |
| `subagent` (delegação), `tool-subagent`, `tool-subagent-control` | `crates/subagent` | portado |
| `jobs`, `jobs-local`, `tool-jobs`, `api/job-controller` | `crates/jobs` | portado |
| `browser-use`, `computer-use`, `web` | `crates/browser` | portado |
| `lsp`, `shell`, `ssh`, `spill`, `connector` | `crates/lsp` | portado |
| `storage`, `experimental`, `extensions`, `util` | `crates/storage` | parcial: KV, blobs, filas e extensões; o pacote `experimental` do original (centenas de módulos) não foi replicado item a item |
| `typert` (protocol, registry), `api/remotes`, `api/remote-access` | `crates/remote` | portado |
| `ptc-runtime` | `crates/ptc` | portado |
| `apps/desktop` (Electron + SPA) | `app` (gpUI nativo) | portado |
| `apps/cli` | `crates/cli` | portado |

### Famílias do original sem crate dedicado (decisão explícita)

| Família original | Decisão |
| --- | --- |
| `shared-texture` | Não portado: é a ponte de textura compartilhada entre o renderer Electron e o host. O app gpUI desenha localmente e não compartilha textura. |
| `test-support` | Não portado como crate: cada crate do workspace tem seus próprios dublês (adapter LLM falso, harness de teste), suficientes para os testes do próprio workspace. |
| `typert/generator` | Não portado: o gerador de grafo de tipos em build time é específico do TypeScript; em Rust os tipos são do compilador. O restante da família está em `crates/remote`. |
| `ptc-runtime-node` | O runtime de execução de programas está em `crates/ptc`, com avaliador próprio em vez de Node. |
| `apps/web` e `packages/client` | A interface web do harness não foi reescrita: o playground web existente (`dashboard/` na raiz do repositório) continua sendo a interface web; o clone Rust entrega a experiência nativa em `app`. |
| `packages/experimental` | Não replicado item a item: são módulos experimentais do original sem equivalente direto; as capacidades que o harness usa de fato estão nos crates correspondentes listados acima. |

## Contratos entre crates (estáveis — mudar exige atualizar este arquivo)

### cordis

```rust
pub trait Plugin: Send + Sync + 'static {
    fn name(&self) -> &str;
    fn setup(&self, ctx: &mut SetupContext) -> Result<()>;
}

pub struct SetupContext { /* registry de serviços, efeitos, listeners */ }
impl SetupContext {
    pub fn provide<S: Send + Sync + 'static>(&mut self, service: S);
    pub fn effect(&mut self, dispose: impl FnOnce() + Send + 'static);
    pub fn on<E: Event>(&mut self, handler: impl Fn(&E) + Send + Sync + 'static);
}
```

- A composição é resolvida antes do load:
  `composition::resolve(&Profile, &BTreeMap<String, Bundle>, Option<&Path>, &[PathBuf]) -> Vec<PluginEntry>`
  e o carregamento é `Registry::load_entries(&[PluginEntry], &mut dyn PluginResolver) -> LoadReport`.
- `Registry::unload(name)` desfaz efeitos em ordem inversa; `dispose()` descarrega
  tudo em LIFO.
- Profiles/bundles: YAML (`cordis.patch.yml` no original), camadas na ordem
  bundle → patch do profile → patch da home → overlays `--patch`.
- Serviços são indexados por tipo Rust (`ServiceMap` com downcast por `TypeId`).

### llm

```rust
#[async_trait]
pub trait LlmAdapter: Send + Sync {
    fn id(&self) -> &str;
    async fn models(&self) -> LlmResult<Vec<ModelInfo>>;
    async fn stream(&self, request: ChatRequest) -> LlmResult<BoxStream<'static, StreamEvent>>;
}
```

`StreamEvent`: `TextDelta`, `ToolCall`, `Usage`, `Done { finish_reason }`, `Error`.
Adapters prontos: OpenAI-compat, Anthropic-compat e o proxy NVIDIA local
(`src/nvidia.rs`, base `http://127.0.0.1:8788`).

### agent

- `ChatProvider` (trait próprio do crate) é o ponto de integração com `llm`:
  `async fn stream(&self, request: ChatRequest) -> Result<BoxStream<'static, Result<ProviderEvent, ProviderError>>, ProviderError>`.
- `ToolRegistry` registra tools por plugin; `Tool` expõe `name`, `description`,
  `input_schema` e execução assíncrona com `ToolContext`.
- `AgentLoop` recebe sessão + provider, itera: LLM → tool calls → resultados → LLM,
  emitindo eventos; `ApprovalResolver`/`ApprovalPolicy` controlam as aprovações;
  `Compactor`/`CompactionConfig` cuidam da compactação de contexto.

O contexto de Goal inclui os critérios e métricas do planner no início do turno.
A ferramenta `progress` consulta o estado. Resultados mais recentes têm prioridade.
Na recuperação por excesso de contexto, as instruções temporárias de Goal e Plan
são reaplicadas após o resumo sem gravá-las no histórico.

Com objetivo ativo, após duas rodadas totalmente bloqueadas ou quatro sem progresso,
o agente tenta outra estratégia por uma rodada dentro do orçamento restante.
As chamadas duplicadas continuam bloqueadas. Se nenhuma ferramenta tiver sucesso
nessa rodada, o turno termina com `ToolLoop`.

### host

- HTTP em `127.0.0.1` (porta 0 por padrão), SSE para eventos de sessão.
- Credencial aleatória por processo, só em memória (nunca em disco).
- `Host::bind(HostConfig, HostDependencies) -> Result<Host, HostError>`;
  `Host::{port, local_addr, base_url, credential, state, serve, serve_with_shutdown, spawn}`.
- Traits de integração (com implementações default em memória):
  `SessionProvider`, `EventPublisher`, `AgentLauncher`, `ModelProvider`, `ApprovalProvider`.
- Rotas: `POST /sessions`, `GET /sessions`, `GET /sessions/:id`,
  `GET /sessions/:id/events` (SSE com `Last-Event-ID` e heartbeat),
  `POST /sessions/:id/messages`, `POST /sessions/:id/cancel`, `GET /models`,
  `POST /tools/:name/approve`, `POST /approvals/:id`, `GET /health` (público),
  `GET /host/identity` e `POST /host/shutdown` (protegidos).
- O launcher ACP usa o `messageId` em `agent.started` ou no erro de
  lançamento para identificar o turno entre os eventos em replay.
  `agent.ready` sinaliza que o runtime já aceita o cancelamento.
  `approval.requested` com `requestReady: true` indica que a decisão já
  pode ser enviada à rota de aprovação. `question.requested` informa
  `timeoutSeconds` quando a pergunta expira.
- Proteção local no router: bloqueia cabeçalho `Host` não-loopback (anti-DNS
  rebinding) e qualquer cabeçalho `Origin` cross-origin com `403 Forbidden`,
  aplicando `x-content-type-options: nosniff` e `cache-control: no-store`.
- Controladores adicionais:
  - Workspace confinado a `HostConfig::workspace_root`:
    `GET /workspace/files?path=&depth=`, `GET /workspace/file?path=`
    (1 MiB, binários → 413) e `GET /workspace/search?q=&path=&limit=`.
  - Terminais (PTY via `ivvo-terminal`, no máximo 8 por host):
    `POST /terminals`, `GET /terminals`, `GET /terminals/:id/output?since=`,
    `POST /terminals/:id/input`, `POST /terminals/:id/kill`,
    `POST /terminals/:id/resize`.
  - Settings: `GET /settings` e `POST /settings`, persistidos em
    `<HostConfig::home>/settings.json`.
  - Capacidades do harness (providers plugáveis, `Host::bind_with_capabilities`):
    `GET /skills` → `{"skills":[{name,description,source,enabled,path}]}`,
    `GET /mcp/servers` → `{"servers":[{name,transport,command,url,status,tools}]}`,
    `GET /tools` → `{"tools":[{name,description,source}]}` (fontes: `builtin`
    para as tools do workspace, `session` para as tools registradas em toda
    sessão, `planner:workspace` para as tools do planner e `mcp:<servidor>`
    para as tools de servidores MCP).
  - Estado do planner:
    `GET /planner/state` →
    `{"todos":[{id,title,description,status,priority,dependencies,tags,createdAt,updatedAt}],
      "plan":{id,title,steps:[{id,title,status,notes}],notes,revisions,createdAt,updatedAt}|null,
      "goals":[{id,objective,criteria,metrics:[{name,target,current,unit}],status,progress,deadline,parentId,createdAt,updatedAt}],
      "currentGoalId":null}`.
  - Aprovações pendentes e perguntas ao usuário:
    `GET /approvals` → `{"approvals":[{id,tool,arguments,createdAt,sessionId}]}`,
    `POST /approvals/:id` com `{"approved":true|false}`,
    `GET /questions` → `{"questions":[{id,sessionId,questions:[{id,question,header,options,multiSelect}]}]}`,
    `POST /questions/:id/answer` com `{"answers":[{id,selected,custom}]}`.
  - Gateway do protocolo remoto (`crates/remote`):
    `POST /remote/call` recebe um `RemoteRequest` e devolve um `RemoteResponse`;
    `GET /remote/events` publica os eventos do harness em SSE.
  - Agenda e entregáveis (leitura, para a UI nativa):
    `GET /schedules` → `{"schedules":[{id,title,prompt,status,rule,scheduledAt,createdAt,sessionId}],"total":N}`,
    `GET /deliverables` → `{"deliverables":[{path,description}]}`.
- Headers de credencial: `x-ivvo-host-token`, `x-dsh-auth-token` (legado) ou
  `Authorization: Bearer`.

### runtime (crate de integração)

- `HarnessBuilder::new().home(..).profile(..).workspace(..).nvidia_base(..).model(..).port(..).build().await -> Result<Harness>`.
- `Harness::start()` sobe o host com as dependências reais (session store SQLite,
  adapter LLM do proxy NVIDIA, agent loop, tools e catálogo de skills) e expõe
  `base_url()`, `credential()`, `port()`, `serve()`, `jobs()` e
  `write_endpoint(path)`.
- O endpoint é gravado de forma atômica em `$IVVO_HOME/host.json` (com
  permissões `0700`/`0600` em Unix) no formato
  `{ "url": ..., "token": ..., "pid": ..., "instanceId": ..., "protocolVersion": 1, "startedAt": ... }`,
  consumido pelo app nativo gpUI; `remove_endpoint_if_owned` remove o arquivo
  apenas quando `instanceId` corresponde à instância dona.
- Cada sessão monta seu próprio registro de tools (`toolbridge::build_session_tools`):
  as tools de workspace de `ivvo-tools` são adaptadas ao contrato de
  `ivvo-agent` e as aprovações das tools destravam o mesmo
  `ApprovalResolver` da sessão (evento `approval.requested`).
- Por sessão também são registradas as tools de jobs (`job_start`, `job_inspect`,
  `job_kill`), as tools de delegação (`delegate`, `subagent_list`,
  `subagent_message`, `subagent_interrupt`), a tool de skills (`skill`, com
  `action: "list" | "load"`) e as tools dos servidores MCP conectados
  (`mcp__<servidor>__<tool>`) e a tool de execução de programas (`run_code`),
  que roda um pequeno programa determinístico contra os bindings do workspace
  (`read_file`, `write_file`, `list_dir`, `run_command`) com política de
  arquivos e timeout.
- O runtime combina as raízes globais e as do workspace para instruções,
  skills, hooks e servidores MCP. Para MCP, a configuração do projeto
  prevalece em nomes duplicados. O host publica o estado dos servidores do
  workspace inicial a cada 2 s. Para os outros workspaces, abre conexões
  para o turno da sessão e as fecha ao terminar.
- `crates/runtime/src/capabilities.rs` implementa os providers do host
  (`SkillProvider`, `McpProvider`, `ToolCatalogProvider`) com o catálogo de
  skills, o estado dos servidores MCP e o catálogo de tools reais.
- `crates/runtime/src/remote.rs` registra no gateway remoto os namespaces
  `session` (`list`, `create`, `get`, `cancel`) e `job` (`list`, `get`,
  `output`, `kill`), e republica no stream SSE os eventos publicados pelas
  sessões.
- `crates/runtime/src/session_extras.rs` concentra o registro das tools extras
  de cada sessão (jobs, delegação, skills, MCP e `run_code`), o que mantém o
  launcher legível e permite testar o conjunto sem subir um host.
- `crates/runtime/src/planner.rs` mantém o estado do planner compartilhado entre
  o agente e a UI nativa (`PlannerRuntime`): as seis tools do planner
  (`create_todo`, `update_todo`, `list_todos`, `set_plan`, `set_goal`,
  `progress`) são registradas em cada sessão e o estado é persistido em
  `<workspace>/planner.yaml`.
- `crates/runtime/src/timeout.rs` implementa a política de timeout do original
  (`guard/timeout-policy`): cada chamada de tool é limitada a 120 s por padrão
  (`DEFAULT_TOOL_TIMEOUT`) e pode ser sobreposta por tool (`TOOL_TIMEOUT`). As
  tools que esperam o usuário (`ask_user`) ficam de fora do orçamento padrão
  (`apply_timeout_except`), como no original.
- `crates/runtime/src/questions.rs` liga a tool `ask_user` ao host: a pergunta é
  publicada como evento `question.requested` da sessão e fica pendente até a
  resposta chegar pela rota `POST /questions/:id/answer`. A espera é
  bloqueante por padrão (como a tool bloqueante do original) e pode receber um
  prazo em segundos pelo argumento `timeout` da tool; o cancelamento do turno
  remove a pergunta da fila.
- As tools de entregáveis (`present`, `workspace_changes`), de perguntas
  (`ask_user`), de consulta de sessões (`list_workspace`, `list_session`), de
  workflow (`workflow`), de agendamento (`schedule_*`) e o lembrete de tool
  repetida são registradas em cada sessão por
  `crates/runtime/src/session_extras.rs`.
- `crates/runtime/src/compaction.rs` liga o crate `ivvo-compaction`: os
  resultados de tool grandes são podados antes de cada requisição ao modelo
  (evento `context.pruned`), o slash command `/compact` resume o histórico
  antigo (evento `context.compacted`) e a compactação automática roda quando o
  orçamento de contexto é excedido.
- `crates/runtime/src/schedule.rs` mantém o `Scheduler` do `ivvo-team`
  compartilhado entre as sessões: as tasks agendadas registram o vínculo com a
  sessão que as criou e, ao vencer, são entregues como nova mensagem de
  usuário nessa sessão, iniciando um novo turno do agente.

### cli

- Binário `ivvo`, parsing em `ivvo_boot::Cmdline`:
  `serve`, `ask`, `profiles`, `plugins <install|enable|disable|remove|list>`,
  `market <list|search|install>`, `doctor`.
- Flags globais: `--profile`, `--patch` (repetível), `--port`, `--model`,
  `--base-url`, `--verbose`, `--json`.
- O modelo e a URL base podem vir do preset do profile
  (`settings.model` e `settings.baseUrl`); as flags têm precedência.

### app

- gpUI 0.2.2 (crate `gpui`), sem Electron. Fala com o host via HTTP/SSE com pool Keep-Alive compartilhado (`HostClient` e `api::Client`).
- Binário único multi-modo (`ivvo-app --internal-host`): quando não há um host saudável em `$IVVO_HOME/host.json`, `BackendManager` adquire `$IVVO_HOME/host.lock`, inicia o próprio executável como subprocesso isolado passando o bootstrap via `stdin` e mantém o pipe aberto como watchdog anti-órfão (além de `POST /host/shutdown` no encerramento). Se já houver um host saudável (ex.: `ivvo serve`), conecta em modo anexado sem derrubá-lo ao fechar a janela.
- O dashboard do proxy NVIDIA vira uma seção do shell (já implementada).
- Seções: Sessões, Terminal, Atividade, Telemetria, Recursos, Ferramentas,
  Perfis, Modelos, Logs, Configurações, Orquestrador, Benchmarks, Harness,
  Plano, Aprovações, Agenda e Entregáveis. As duas do grupo do proxy consomem
  `GET /dashboard/orchestrator` e `GET /dashboard/benchmarks` do proxy NVIDIA;
  a seção Harness consome `GET /skills`, `GET /mcp/servers` e `GET /tools` do
  host local, com estados distintos de carregamento, vazio e erro e foco por
  teclado em cada item.
- A seção Plano consome `GET /planner/state` do host local e mostra o objetivo
  atual (com métricas e progresso), os demais objetivos, os passos do plano
  (destacando o passo em andamento) e a lista de tarefas com status e
  prioridade; o último retrato válido é preservado quando uma atualização
  falha.
- A seção Aprovações consome `GET /approvals` e `GET /questions` do host local
  e permite aprovar/recusar uma tool (`POST /approvals/:id`) e responder a uma
  pergunta do agente (`POST /questions/:id/answer`), com opções de escolha
  única ou múltipla, texto livre e prévia da resposta antes do envio.
- A seção Agenda consome `GET /schedules` e lista as tarefas agendadas com
  status, próxima ocorrência e a regra em texto legível; a seção Entregáveis
  consome `GET /deliverables` e lista os arquivos entregues ao usuário.

## Convenções

- Async: **tokio** em todos os crates exceto `app` (gpui usa smol; a fronteira
  é o cliente HTTP do app).
- Erros: `thiserror` em libs, `anyhow` em binários. Sem `unwrap` em libs.
- Cada crate precisa de testes (`cargo test -p <crate>`) e compilar isoladamente.
- Nenhum crate importa outro além dos declarados aqui (cordis ← todos; llm,
  session, agent ← cordis; agent ← llm + session; host ← agent + session + llm;
  cli ← host; app ← host + runtime para o modo `--internal-host`, falando HTTP/SSE com o host em execução).
