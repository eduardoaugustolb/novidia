# Endpoints HTTP, SSE, WebSocket, Telemetria e Privacidade

<sub><a href="api-and-telemetry.md">English</a> · <b>Português (BR)</b></sub>

O backend local unificado do Novidia escuta em `http://127.0.0.1:8788` (configurável por `PLAYGROUND_PORT`) e agrega as APIs de inferência compatíveis com OpenAI/Anthropic, o barramento em tempo real para múltiplos clientes, a ponte com o harness Rust e os endpoints de telemetria do dashboard.

## Endpoints de Inferência e Catálogo

| Método & Rota | Finalidade |
| --- | --- |
| `POST /v1/chat/completions` | API compatível com OpenAI Chat Completions (streaming SSE, tool calls, `"model": "orchestrator"`, Vision Bridge) |
| `POST /v1/messages` | API compatível com Anthropic Messages (streaming SSE, tool use, `cache_read_input_tokens` e `cache_creation_input_tokens`) |
| `GET /v1/models` | Lista modelos concretos + `"orchestrator"` com `context_length`, `parameters`, `input_modalities`, `output_modalities`, `supports_vision`, `vision_policy` e `vision_effective` |
| `GET /v1/accounts` | Estado em tempo real do pool (`available`, `in_flight`, `latency_ms`, `browser`, `queued`, `cooldown_ms`, `flights`) |
| `GET /api.json` | Catálogo custom registry pronto para importação no Kimi Code (`kimi provider add http://127.0.0.1:8788/api.json`) |

Exemplos de chamada direta:

```sh
curl http://127.0.0.1:8788/v1/chat/completions \
  -H 'Content-Type: application/json' \
  -d '{
    "model": "orchestrator",
    "messages": [{"role": "user", "content": "Olá"}],
    "stream": true
  }'
```

```sh
curl http://127.0.0.1:8788/v1/messages \
  -H 'Content-Type: application/json' \
  -d '{
    "model": "moonshotai/kimi-k3.1-pro",
    "max_tokens": 256,
    "messages": [{"role": "user", "content": "Olá"}],
    "stream": true
  }'
```

## Endpoints do Backend Unificado e Tempo Real

| Método & Rota | Finalidade |
| --- | --- |
| `GET /api/backend/info` | Metadados da instância (`url`, `pid`, `host_url`, `host_connected`, `version`, `started_at`) |
| `GET /api/events` | Stream SSE global com replay (`Last-Event-ID` / `?lastEventId=`) e keepalive de 15s |
| `WS /api/ws` | WebSocket para snapshots, `ping`/`pong` e terminal PTY ao vivo (`terminal.subscribe`, `terminal.input`, `terminal.resize`, `terminal.unsubscribe`) |
| `GET /api/projects` / `POST /api/projects` | Lista e cadastra/atualiza pastas de projetos compartilhadas entre CLI, Web e Desktop |
| `POST /api/projects/:id/touch` / `DELETE /api/projects/:id` | Atualiza `last_opened_at` ou remove projeto salvo |
| `/api/backend/*` | Aliases diretos para as rotas `/dashboard/*` (exceto `/api/backend/info`) |
| `GET /api/health` | Encaminha ao `/health` do host Rust (sondagem de saúde do supervisor desktop) |

### Rotas do Harness Rust repassadas pelo Hub (`/api/*`)

Quando o `novidia-host` está conectado, o hub encaminha com autenticação loopback:

- **Sessões:** `GET/POST /api/sessions`, `GET/PATCH/DELETE /api/sessions/:id`, `GET /api/sessions/:id/events` (SSE), `POST /api/sessions/:id/messages`, `POST /api/sessions/:id/cancel`, `GET /api/sessions/:id/diffs`, `POST /api/sessions/:id/btw`.
- **Subagentes.** `GET /api/sessions/:id/subagents` lista os filhos diretos. `GET /api/sessions/:id/subagents/:child_id` retorna o estado e a atividade recente do filho selecionado (até 24 KB de texto gerado e atividade de ferramentas). `POST /api/sessions/:id/subagents/:child_id/interrupt` solicita a interrupção. Use o ID retornado pela listagem. O host mantém o catálogo e a atividade em memória, e a TUI consulta esses dados pelo backend configurado enquanto o seletor ou a tela de atividade está aberta.
- **Aprovações e Perguntas:** `GET /api/approvals`, `POST /api/approvals/:id` (`approve`, `allow_session`, `deny`), `GET/POST /api/approval-mode` (`normal` | `accept_edits` | `yolo`), `GET /api/questions`, `POST /api/questions/:id/answer`.
- **Terminais PTY:** `GET/POST /api/terminals`, `GET /api/terminals/:id/output`, `POST /api/terminals/:id/input`, `POST /api/terminals/:id/kill`, `POST /api/terminals/:id/resize`.
- **Workspace & Harness:** `GET /api/workspace/files`, `GET /api/workspace/file`, `GET /api/workspace/search`, `GET /api/planner/state`, `GET/POST /api/schedules*`, `GET /api/deliverables`, `GET /api/skills`, `GET /api/tools*`, `GET /api/mcp/servers`, `GET/POST /api/rtk/*`, `GET/POST /api/settings`, `GET /api/host/identity`, `POST /api/host/shutdown`.

O catálogo de `GET /api/skills` usa `user_invocable` para indicar se uma skill aceita invocação direta. A CLI envia `/skill:<nome> [argumentos]` como mensagem da sessão. O runtime carrega a skill do catálogo, registra suas instruções no histórico da sessão e as inclui no contexto enviado ao modelo.

`GET /api/skills` e `GET /api/mcp/servers` aceitam `root` para selecionar um workspace conhecido pelo host. Menções `$skill` são resolvidas no catálogo do workspace da sessão. Menções `@arquivo` passam pelo armazenamento local de anexos e pelo orçamento de contexto existente. O conteúdo incluído no contexto é enviado ao provedor com o turno.

`POST /api/sessions/<id>/messages` aceita `planMode: true` para orientar o modelo a investigar e propor um plano durante o turno. O padrão é `false`. O harness inclui a orientação no contexto enviado ao provedor e grava o texto original do usuário no histórico.

## Endpoints do Dashboard e Telemetria

| Método & Rota | Finalidade |
| --- | --- |
| `GET /` | Interface web do dashboard (`dashboard/dist`) |
| `GET /dashboard/state` | Snapshot consolidado (pool, configurações, perfis, uso, mascotes) |
| `POST /dashboard/settings` | Salva configurações persistidas em `dashboard.sqlite` |
| `POST /dashboard/accounts` | Ações `add`, `rename`, `remove`, `validate`, `mascot` e `sync` (API keys) |
| `POST /dashboard/restart` | Reinício gracioso (`scope: "all"` ou `"dashboard"`) |
| `GET /dashboard/logs` | Até 150 operações recentes do processo atual em memória |
| `GET /dashboard/resources` / `POST /dashboard/resources` | Árvore de CPU/RAM do sistema e do proxy (`action: "reset_peaks"`) |
| `GET /dashboard/telemetry` / `POST /dashboard/telemetry` | Métricas por modelo/dia e ingestão de durações reportadas pelo cliente |
| `GET /dashboard/benchmarks` / `POST /dashboard/benchmarks` | Histórico e execução de benchmarks de latência |
| `GET /dashboard/orchestrator` / `POST /dashboard/orchestrator` | Estado e configuração do Garçom Inteligente e circuitos |
| `GET /dashboard/vision` / `GET /dashboard/vision/stream` / `POST /dashboard/vision` | Configuração, métricas e stream SSE em tempo real do Vision Bridge |
| `GET /dashboard/chats/:id` / `GET /dashboard/chats/:id/stream` | Inspeção ao vivo de gerações em andamento no pool |

### Relato de telemetria pelo cliente

Clientes que executam tools, MCPs ou skills localmente podem reportar o tempo observado:

```sh
curl -X POST http://127.0.0.1:8788/dashboard/telemetry \
  -H 'content-type: application/json' \
  -d '{"events":[{"kind":"tool","name":"Read","model":"moonshotai/kimi-k3.1-pro","duration_ms":420,"tokens":900}]}'
```

`kind` aceita `tool`, `mcp` e `skill`. Os eventos entram no índice de uso e na lista de execuções com origem `cliente`.

### Fontes de coleta e árvore de recursos

1. **Números do provedor (`usage`):** quando a NVIDIA informa os tokens reais da geração (incluindo `stream_options.include_usage` na API oficial).
2. **Classificação da requisição:** identifica nomes de tools (`mcp__servidor__ferramenta` → MCP, `skill__nome` → skill), blocos de skill e tamanho das definições/resultados.
3. **Tempo observado:** mede o intervalo entre a chamada de ferramenta emitida pelo modelo e o resultado recebido no turno seguinte.

A aba **Recursos** (`GET /dashboard/resources`) detalha CPU (total e por núcleo lógico) e RAM (PSS, RSS, memória privada, compartilhada e swap) da máquina e da árvore de processos do proxy: **Proxy HTTP em Rust**, **Driver CDP**, **Chromium principal**, **Renderers/Abas**, **GPU** e serviços de **Rede/Armazenamento**.

## Privacidade e segurança

### O que é persistido localmente

- **`.playground/dashboard.sqlite`:** contagens diárias de uso e tokens por modelo/conta, mascotes, configurações do proxy/orquestrador/visão, nomes e contagens/durações de `tool`/`mcp`/`skill`, métricas agregadas de benchmarks/orquestrador/visão (sem armazenar payloads ou bytes de imagens) e lista de pastas de projetos.
- **`.playground/storage-state.json` e `.playground/accounts/<nome>/`:** cookies, IndexedDB e estado de sessão do Chromium.
- **`.playground/accounts/<nome>/login-flow.json`:** ações do login assistido (cliques, campos e valores digitados), regeneradas a cada `login --record` e usadas para reproduzir a renovação sem interação. Pode conter a senha digitada.
- **`.playground/accounts/<nome>/account.json`:** email e organização derivados do cookie `__ngc_ui`, usados apenas para identificação na aba **Perfis**.
- **`.playground/keys.env`:** chaves da API NVIDIA configuradas pelo usuário.
- **`~/.novidia/` (`$NOVIDIA_HOME`):** arquivo de descoberta `backend.json`, `host.json`, `projects.json`, sessões SQLite do harness Rust, spills >16 KB (`spill/<sha256>.txt`), `settings.json` e `hooks.json`.
- **`/dashboard/logs`:** mantido apenas em memória (até 150 entradas recentes) e **não** registra prompts, respostas nem valores de chaves.

### O que trafega pela rede externa (NVIDIA)

- Prompts, definições e resultados de ferramentas, respostas e imagens (quando enviados a modelos de visão nativa ou ao Vision Bridge) trafegam diretamente pelos endpoints autorizados da NVIDIA escolhidos por você (`build.nvidia.com` no Playground ou `integrate.api.nvidia.com` / `ai.api.nvidia.com` via `NVIDIA_API_KEY*`).
- O Novidia não possui servidor de nuvem próprio, não coleta telemetria externa e não deve ter sua porta local exposta à internet.

Para relatar vulnerabilidades, consulte [SECURITY.md](../SECURITY.pt-BR.md).
