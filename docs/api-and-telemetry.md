# HTTP Endpoints, SSE, WebSocket, Telemetry, and Privacy

<sub><b>English</b> · <a href="api-and-telemetry.pt-BR.md">Português (BR)</a></sub>

Novidia's unified local backend listens on `http://127.0.0.1:8788` (configurable via `PLAYGROUND_PORT`) and aggregates the OpenAI/Anthropic-compatible inference APIs, the real-time bus for multiple clients, the bridge to the Rust harness, and the dashboard telemetry endpoints.

## Inference and catalog endpoints

| Method & Route | Purpose |
| --- | --- |
| `POST /v1/chat/completions` | API compatible with OpenAI Chat Completions (SSE streaming, tool calls, `"model": "orchestrator"`, Vision Bridge) |
| `POST /v1/messages` | API compatible with Anthropic Messages (SSE streaming, tool use, `cache_read_input_tokens` and `cache_creation_input_tokens`) |
| `GET /v1/models` | Lists concrete models + `"orchestrator"` with `context_length`, `parameters`, `input_modalities`, `output_modalities`, `supports_vision`, `vision_policy`, and `vision_effective` |
| `GET /v1/accounts` | Real-time pool state (`available`, `in_flight`, `latency_ms`, `browser`, `queued`, `cooldown_ms`, `flights`) |
| `GET /api.json` | Custom registry catalog ready to import into Kimi Code (`kimi provider add http://127.0.0.1:8788/api.json`) |

Direct call examples:

```sh
curl http://127.0.0.1:8788/v1/chat/completions \
  -H 'Content-Type: application/json' \
  -d '{
    "model": "orchestrator",
    "messages": [{"role": "user", "content": "Hello"}],
    "stream": true
  }'
```

```sh
curl http://127.0.0.1:8788/v1/messages \
  -H 'Content-Type: application/json' \
  -d '{
    "model": "moonshotai/kimi-k3.1-pro",
    "max_tokens": 256,
    "messages": [{"role": "user", "content": "Hello"}],
    "stream": true
  }'
```

## Unified backend and real-time endpoints

| Method & Route | Purpose |
| --- | --- |
| `GET /api/backend/info` | Instance metadata (`url`, `pid`, `host_url`, `host_connected`, `version`, `started_at`) |
| `GET /api/events` | Global SSE stream with replay (`Last-Event-ID` / `?lastEventId=`) and a 15s keepalive |
| `WS /api/ws` | WebSocket for snapshots, `ping`/`pong`, and live PTY terminal (`terminal.subscribe`, `terminal.input`, `terminal.resize`, `terminal.unsubscribe`) |
| `GET /api/projects` / `POST /api/projects` | Lists and registers/updates project folders shared between CLI, Web, and Desktop |
| `POST /api/projects/:id/touch` / `DELETE /api/projects/:id` | Updates `last_opened_at` or removes a saved project |
| `/api/backend/*` | Direct aliases for the `/dashboard/*` routes (except `/api/backend/info`) |
| `GET /api/health` | Forwards to the Rust host `/health` (desktop supervisor health probe) |

### Rust harness routes forwarded by the hub (`/api/*`)

When `novidia-host` is connected, the hub forwards with loopback authentication:

- **Sessions:** `GET/POST /api/sessions`, `GET/PATCH/DELETE /api/sessions/:id`, `GET /api/sessions/:id/events` (SSE), `POST /api/sessions/:id/messages`, `POST /api/sessions/:id/cancel`, `GET /api/sessions/:id/diffs`, `POST /api/sessions/:id/btw`.
- **Subagents.** `GET /api/sessions/:id/subagents` lists direct children. `GET /api/sessions/:id/subagents/:child_id` returns the selected child’s status and recent activity (up to 24 KB of streamed text and tool activity). `POST /api/sessions/:id/subagents/:child_id/interrupt` requests interruption. Use the ID returned by the list endpoint. The host keeps the catalog and activity in memory, and the TUI reads them through the configured backend while the picker or activity screen is open.
- **Approvals and questions:** `GET /api/approvals`, `POST /api/approvals/:id` (`approve`, `allow_session`, `deny`), `GET/POST /api/approval-mode` (`normal` | `accept_edits` | `yolo`), `GET /api/questions`, `POST /api/questions/:id/answer`.
- **PTY terminals:** `GET/POST /api/terminals`, `GET /api/terminals/:id/output`, `POST /api/terminals/:id/input`, `POST /api/terminals/:id/kill`, `POST /api/terminals/:id/resize`.
- **Workspace & harness:** `GET /api/workspace/files`, `GET /api/workspace/file`, `GET /api/workspace/search`, `GET /api/planner/state`, `GET/POST /api/schedules*`, `GET /api/deliverables`, `GET /api/skills`, `GET /api/tools*`, `GET /api/mcp/servers`, `GET/POST /api/rtk/*`, `GET/POST /api/settings`, `GET /api/host/identity`, `POST /api/host/shutdown`.

The `GET /api/skills` catalog uses `user_invocable` to indicate whether a skill accepts direct invocation. The CLI sends `/skill:<name> [arguments]` as a session message. The runtime loads the skill from the catalog, records its instructions in the session history, and includes them in the context sent to the model.

`GET /api/skills` and `GET /api/mcp/servers` accept `root` to select a workspace known to the host. `$skill` mentions are resolved in the session workspace catalog. `@file` mentions go through the local attachment storage and the existing context budget. The content included in the context is sent to the provider with the turn.

`POST /api/sessions/<id>/messages` accepts `planMode: true` to instruct the model to investigate and propose a plan during the turn. The default is `false`. The harness includes the instruction in the context sent to the provider and stores the user's original text in the history.

## Dashboard and telemetry endpoints

| Method & Route | Purpose |
| --- | --- |
| `GET /` | Dashboard web interface (`dashboard/dist`) |
| `GET /dashboard/state` | Consolidated snapshot (pool, settings, profiles, usage, mascots) |
| `POST /dashboard/settings` | Saves settings persisted in `dashboard.sqlite` |
| `POST /dashboard/accounts` | `add`, `rename`, `remove`, `validate`, `mascot`, and `sync` actions (API keys) |
| `POST /dashboard/restart` | Graceful restart (`scope: "all"` or `"dashboard"`) |
| `GET /dashboard/logs` | Up to 150 recent operations of the current process in memory |
| `GET /dashboard/resources` / `POST /dashboard/resources` | CPU/RAM tree of the system and of the proxy (`action: "reset_peaks"`) |
| `GET /dashboard/telemetry` / `POST /dashboard/telemetry` | Per-model/day metrics and ingestion of durations reported by the client |
| `GET /dashboard/benchmarks` / `POST /dashboard/benchmarks` | Latency benchmark history and execution |
| `GET /dashboard/orchestrator` / `POST /dashboard/orchestrator` | State and configuration of the Smart Waiter (Garçom Inteligente) and the circuits |
| `GET /dashboard/vision` / `GET /dashboard/vision/stream` / `POST /dashboard/vision` | Vision Bridge configuration, metrics, and real-time SSE stream |
| `GET /dashboard/chats/:id` / `GET /dashboard/chats/:id/stream` | Live inspection of generations in progress in the pool |

### Client telemetry reporting

Clients that run tools, MCPs, or skills locally can report the observed time:

```sh
curl -X POST http://127.0.0.1:8788/dashboard/telemetry \
  -H 'content-type: application/json' \
  -d '{"events":[{"kind":"tool","name":"Read","model":"moonshotai/kimi-k3.1-pro","duration_ms":420,"tokens":900}]}'
```

`kind` accepts `tool`, `mcp`, and `skill`. The events enter the usage index and the execution list with origin `cliente` (client).

### Collection sources and resource tree

1. **Provider numbers (`usage`):** when NVIDIA reports the real tokens of the generation (including `stream_options.include_usage` in the official API).
2. **Request classification:** identifies tool names (`mcp__server__tool` → MCP, `skill__name` → skill), skill blocks, and the size of definitions/results.
3. **Observed time:** measures the interval between the tool call emitted by the model and the result received in the following turn.

The **Recursos** (Resources) tab (`GET /dashboard/resources`) details CPU (total and per logical core) and RAM (PSS, RSS, private, shared, and swap memory) of the machine and of the proxy process tree: **HTTP proxy in Rust**, **CDP driver**, **main Chromium**, **Renderers/Tabs**, **GPU**, and **Network/Storage** services.

## Privacy and security

### What is persisted locally

- **`.playground/dashboard.sqlite`:** daily usage and token counts per model/account, mascots, proxy/orchestrator/vision settings, names and counts/durations of `tool`/`mcp`/`skill`, aggregated benchmark/orchestrator/vision metrics (without storing payloads or image bytes), and the list of project folders.
- **`.playground/storage-state.json` and `.playground/accounts/<name>/`:** cookies, IndexedDB, and Chromium session state.
- **`.playground/accounts/<name>/login-flow.json`:** assisted login actions (clicks, fields, and typed values), regenerated on each `login --record` and used to replay the renewal without interaction. It may contain the typed password.
- **`.playground/accounts/<name>/account.json`:** email and organization derived from the `__ngc_ui` cookie, used only for identification in the **Perfis** (Profiles) tab.
- **`.playground/keys.env`:** NVIDIA API keys configured by the user.
- **`~/.novidia/` (`$NOVIDIA_HOME`):** `backend.json` discovery file, `host.json`, `projects.json`, Rust harness SQLite sessions, spills >16 KB (`spill/<sha256>.txt`), `settings.json`, and `hooks.json`.
- **`/dashboard/logs`:** kept only in memory (up to 150 recent entries) and does **not** record prompts, responses, or key values.

### What travels over the external network (NVIDIA)

- Prompts, tool definitions and results, responses, and images (when sent to native vision models or to the Vision Bridge) travel directly through the NVIDIA authorized endpoints you choose (`build.nvidia.com` in the Playground or `integrate.api.nvidia.com` / `ai.api.nvidia.com` via `NVIDIA_API_KEY*`).
- Novidia has no cloud server of its own, does not collect external telemetry, and its local port must not be exposed to the internet.

To report vulnerabilities, see [SECURITY.md](../SECURITY.md).
