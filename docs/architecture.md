# Novidia Architecture

<sub><b>English</b> · <a href="architecture.pt-BR.md">Português (BR)</a></sub>

**Novidia** runs on a **local-first** architecture with **no cloud of its own**: all session, profile, telemetry, approval, and terminal state stays on your machine, and only inference traffic is sent to the NVIDIA transports you authorize (Playground via Chromium over CDP or the official NVIDIA API).

## Overview

```text
  ┌─────────────────────┐   ┌─────────────────────┐   ┌─────────────────────┐
  │  Native Desktop     │   │ Interactive CLI TUI │   │  Dashboard Web SPA  │
  │  gpUI (novidia-app) │   │  bun run cli        │   │  Vite / Browser     │
  └──────────┬──────────┘   └──────────┬──────────┘   └──────────┬──────────┘
             │ HTTP + SSE + WS         │ HTTP + SSE + WS         │ HTTP + SSE
             └─────────────────────────┼─────────────────────────┘
                                       ▼
             ┌───────────────────────────────────────────────────┐
             │  Unified Local Backend (http://127.0.0.1:8788)    │
             │  Supervisor + Rust core (backend + hub)      │
             │  ~/.novidia/backend.json                          │
             └───────────┬───────────────────────────┬───────────┘
                         │                           │
         ┌───────────────▼─────────────┐   ┌─────────▼─────────────────────┐
         │  Routing & Transports       │   │  Shared Rust Harness          │
         │  - Smart Waiter             │   │  novidia-host / novidia-runtime│
         │  - Vision Bridge            │   │  $NOVIDIA_HOME/host.json      │
         │  - Chromium Pool / API Key  │   │  Sessions, Tools, MCP, PTY    │
         └─────────────────────────────┘   └───────────────────────────────┘
```

## Unified local backend (`http://127.0.0.1:8788`)

When you start `bun run backend` (or `bun run playground serve` / `bun run novidia serve`), Novidia brings up a local supervisor on `127.0.0.1:8788` in front of the HTTP core and the synchronization hub (`backend/src/backend_hub/`).

- **No cloud of its own:** the server listens exclusively on loopback (`127.0.0.1`) and validates the `Host`, `Origin`, and `Sec-Fetch-Site` headers against DNS rebinding and cross-site requests.
- **Local discovery (`~/.novidia/backend.json`):** written atomically with `0600` permission at `$NOVIDIA_HOME/backend.json` (default `~/.novidia/backend.json`). It contains `url`, `pid`, `host_url`, `host_connected`, `version`, and `started_at`, allowing the gpUI desktop app, the TUI CLI, and external clients to automatically discover the active instance.
- **Restart without downtime (`restart`):** the supervisor validates the modules and rebuilds the dashboard before touching traffic. With `bun run playground restart` (or `SIGUSR2` / the **Reiniciar** (Restart) menu), it drains active requests, holds new requests in the queue without rejecting them, shuts down the old core (Chromium/SQLite), and hands pending connections to the new core. With `--dashboard-only`, only the web interface is rebuilt and reloaded on the spot.

## Real-time synchronization (SSE + WebSocket)

Inspired by OpenCode's real-time event architecture, the hub (`backend/src/backend_hub/`) connects multiple simultaneous clients (TUI CLI, gpUI desktop, and web dashboard) to the same state:

- **SSE bus (`GET /api/events`):** keeps a circular buffer of up to `1024` events with replay on reconnection via `Last-Event-ID` (or the `?lastEventId=` / `?last_event_id=` query) and a keepalive every `15s`. It emits differential snapshots every `2s` (`backend.state`, `backend.resources`, `backend.telemetry`, `backend.orchestrator`, `backend.logs`), project events (`project.changed`), and events forwarded from the Rust harness, such as `agent.*`, `session.*`, `approval.*`, `question.*`, and `schedule.*`. When the host identifies the conversation, the envelope includes `sessionId` in both SSE and WebSocket. The hub retries host discovery while the host is unavailable and reconnects when 45 seconds pass without upstream SSE data. Replay is limited to events still in memory.
- **WebSocket (`ws://127.0.0.1:8788/api/ws`):** receives the same real-time snapshots, answers `ping`/`pong`, and manages interactive PTY terminal sessions (`terminal.subscribe`, `terminal.unsubscribe`, `terminal.input`, `terminal.resize`, receiving `terminal.output`, `terminal.ack`, and `terminal.error`).

## Shared Rust harness (`novidia-host` / `novidia-runtime`)

The CLI and the Desktop are two frontends of the same Novidia harness. The CLI renders the TUI, and the Desktop renders the gpUI interface. Both send messages and decisions to the same local host, where the runtime assembles the context, runs the agent loop, applies approvals, and records sessions. The CLI reaches the host through the local hub. The Desktop can use the hub or access the same host directly, discovered from the endpoint file.

Kimi Code is the reference for the terminal interface. Execution behaviors that must hold in both interfaces belong to the shared harness.

The agent loop allows up to two attempts of the same tool call per turn. For shell, `bash` and `run_command` share the limit per command and directory. Blocked calls receive a result that guides the model to use the previous output or change approach. The turn ends when the model insists for two rounds in which every call is blocked.

The agent engine, sessions, workspace tools, approvals, PTY terminals, MCP, compaction, skills, and schedules live in the Rust workspace under [`desktop/`](../desktop/README.md) (see crate details in [`desktop/ARCHITECTURE.md`](../desktop/ARCHITECTURE.md)):

- **`novidia-host` (`desktop/crates/host`):** Axum server on `127.0.0.1` with a random credential generated in memory per process (sent via `x-novidia-host-token` or `Authorization: Bearer`).
- **`novidia-runtime` (`desktop/crates/runtime`):** composes the plugins `novidia-cordis`, `novidia-agent`, `novidia-llm`, `novidia-session`, `novidia-tools`, `novidia-mcp`, `novidia-terminal`, `novidia-ptc`, `novidia-deliverables`, `novidia-compaction`, and `novidia-team`.
- **Host discovery (`$NOVIDIA_HOME/host.json`):** when `backend-hub` needs to forward `/api/sessions*`, `/api/approvals*`, `/api/terminals*`, or `/api/workspace/*` routes, it discovers a healthy host via `NOVIDIA_HOST_URL` / `host.json` or automatically starts `novidia-app --internal-host` (or the `novidia` binary) with an anti-orphan `stdin` watchdog.

## Browser engine and NVIDIA transports

Inference calls arrive through OpenAI-compatible (`/v1/chat/completions`) and Anthropic-compatible (`/v1/messages`) endpoints and are served by two interchangeable transports:

1. **Playground profiles (Chromium via CDP):** all accounts run in a single shared Chromium process, with each profile isolated in its own browser context (its own cookies, storage, proxy, and device mask). A pool of pre-hydrated pages reduces navigation latency.
2. **Official NVIDIA API (`--nvidia-api`):** uses `NVIDIA_API_KEY*` keys exported or read from `.playground/keys.env` against `integrate.api.nvidia.com` and `ai.api.nvidia.com`.

To learn more:

- [Installation and getting started](installation.md)
- [Smart Waiter (Garçom Inteligente) and Orchestrator](orchestrator.md)
- [HTTP endpoints, SSE, WebSocket, and Telemetry](api-and-telemetry.md)
