<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="brand/ivvo-dark.svg">
  <img src="brand/ivvo-light.svg" alt="Ivvo" width="280">
</picture>

# Ivvo

**Your coding companion. Any model.**

A local-first coding companion and workspace for AI models: an OpenAI- and Anthropic-compatible proxy,<br>adaptive multi-model routing, and three clients kept in sync by one local backend.

[Quick start](#quick-start) · [Documentation](docs/installation.md) · [Architecture](docs/architecture.md) · [Português (BR)](README.pt-BR.md)

[![Rust](https://img.shields.io/badge/Rust-1.85%2B-093E39?style=flat-square&logo=rust&logoColor=A3EAD3)](backend/Cargo.toml) [![Linux](https://img.shields.io/badge/Linux-x86__64-093E39?style=flat-square&logo=linux&logoColor=A3EAD3)](install-desktop.sh) [![@withivvo](https://img.shields.io/badge/GitHub-%40withivvo-093E39?style=flat-square&logo=github&logoColor=A3EAD3)](https://github.com/withivvo) [![MIT](https://img.shields.io/badge/license-MIT-093E39?style=flat-square)](LICENSE)

</div>

## What it is

Ivvo turns an authorized [NVIDIA Playground](https://build.nvidia.com/) session — or your NVIDIA API keys — into a single local endpoint at `http://127.0.0.1:8788` that speaks both the OpenAI and Anthropic APIs.

Around that endpoint it adds the pieces needed to work with those models every day: adaptive routing, a full coding-agent harness, and three clients that stay in sync. History, approvals, project folders and terminals remain on your machine; only inference requests leave it.

## What you get

| Capability | Details |
| --- | --- |
| **Two APIs, one port** | `POST /v1/chat/completions`, `POST /v1/messages`, `GET /v1/models` and the `/api.json` catalog, plus a web dashboard — all on loopback. |
| **Smart Waiter routing** | Send `"model": "orchestrator"` and each turn is classified as Planning, Coding or Extreme, ranked by EWMA latency, protected by a circuit breaker and retried on another model before the client sees a failure. |
| **Rust agent harness** | Sessions, workspace tools, natural-language approvals, MCP servers, skills, PTY terminals, context compaction and schedules in `ivvo-host` / `ivvo-runtime`. |
| **Three synchronized clients** | Native gpUI desktop, a full-screen TUI and the web dashboard share sessions, project folders, approval modes and terminals over SSE and WebSocket. |
| **Vision bridge** | Images sent to text-only models are described by a vision model first; models with native vision, such as MiniMax M3.1 Flash, receive them directly. |
| **Local by default** | State lives in `.playground/` and `~/.ivvo/`, discovery is atomic in `~/.ivvo/backend.json`, and the backend rejects cross-origin and DNS-rebinding requests. |

## Architecture

```mermaid
flowchart TB
  subgraph clients["Clients"]
    desktop["Desktop · gpUI"]
    tui["Terminal · TUI"]
    web["Web dashboard"]
  end

  hub["Unified local backend<br/>127.0.0.1:8788<br/>HTTP · SSE · WebSocket"]

  subgraph routing["Routing and transports"]
    api["OpenAI + Anthropic API"]
    waiter["Smart Waiter<br/>EWMA · circuit breaker"]
    vision["Vision bridge"]
  end

  harness["Rust agent harness<br/>sessions · tools · MCP · PTY"]
  nvidia["NVIDIA<br/>Playground · API keys"]

  desktop & tui & web --> hub
  hub --> api --> waiter --> nvidia
  api --> vision --> nvidia
  hub <--> harness
```

The backend runs one shared Chromium process with one isolated `BrowserContext` per Playground profile, or calls the official NVIDIA API when `--nvidia-api` is enabled. A pool of pre-hydrated pages keeps navigation overhead low. See [Architecture](docs/architecture.md) for the event envelope, host discovery and security model.

## Quick start

### 1. Install dependencies

```sh
git clone https://github.com/eduardoaugustolb/ivvo.git
cd ivvo
cargo build --release --manifest-path backend/Cargo.toml
cargo build --release --manifest-path tui/Cargo.toml
bun install --frozen-lockfile   # only needed to build the web dashboard
bunx --bun playwright install chromium
```

Requires Rust 1.85+ (backend and TUI are Rust), [Bun](https://bun.sh/) `1.4.2` for the dashboard build and the `bun run` convenience scripts, Chromium (system-installed or Playwright-managed) and an authorized NVIDIA Playground account and/or `NVIDIA_API_KEY*` keys.

### 2. Sign in and start the backend

```sh
bun run playground login   # opens Chromium; click Login and finish the NVIDIA flow
bun run backend            # builds the dashboard and serves http://127.0.0.1:8788
```

To load every local profile and NVIDIA API key:

```sh
bun run ivvo serve --all-accounts --nvidia-api
```

### 3. Pick a client

```sh
bun run cli                # interactive TUI
./run-app.sh               # build and open the native desktop app (Rust)
```

The web dashboard is already available at `http://127.0.0.1:8788`. You can also point existing tools at the proxy:

```sh
curl http://127.0.0.1:8788/v1/chat/completions \
  -H 'Content-Type: application/json' \
  -d '{
    "model": "orchestrator",
    "messages": [{ "role": "user", "content": "Explain this repository." }]
  }'
```

Use `http://127.0.0.1:8788/v1` as the OpenAI base URL, or `http://127.0.0.1:8788` for Anthropic-compatible clients.

### Prebuilt clients

Each installer checks for the shared backend in `~/.local/share/ivvo/backend` and downloads it only when missing or outdated:

```sh
# TUI only (installs ivvo and ivvo-cli)
curl -fsSL https://raw.githubusercontent.com/eduardoaugustolb/ivvo/main/install-cli.sh | bash

# Desktop only (AppImage, Linux x86_64)
curl -fsSL https://raw.githubusercontent.com/eduardoaugustolb/ivvo/main/install-desktop.sh | bash
```

## Model routing

When the requested model is `orchestrator`, the Smart Waiter picks a tier and tries its models in order:

| Tier | Preference order | Selected when |
| --- | --- | --- |
| **Planning** | `moonshotai/kimi-k3.1-pro` → `z-ai/glm-5.3-flash` → `minimaxai/minimax-m3.1-flash` | `/plan`, architecture, explanations, reviews and docs; the default fallback |
| **Coding** | `thinkingmachines/inkling-2-mini` → `z-ai/glm-5.3-flash` → `minimaxai/minimax-m3.1-flash` | Recent file/shell tools, diffs, code blocks, file paths or implementation verbs |
| **Extreme** | `moonshotai/kimi-k3.1-pro` → `z-ai/glm-5.3-flash` → `minimaxai/minimax-m3.1-flash` | Context ≥ 48,000 chars, ≥ 16 messages, error loops or complex debugging/auditing |

You can bypass classification by naming a model directly (`moonshotai/kimi-k3.1-pro`, `z-ai/glm-5.3-flash`, `thinkingmachines/inkling-2-mini`, `minimaxai/minimax-m3.1-flash`) or force a tier with the `x-ivvo-task-kind` header. Routing, EWMA weights and timeouts are editable in the dashboard's **Orquestrador** (Orchestrator) tab. Details: [Orchestrator and vision](docs/orchestrator.md).

## Clients

| Client | Start it with | Highlights |
| --- | --- | --- |
| **Desktop** | `./run-app.sh`, or `ivvo-app` after the AppImage install | Native gpUI, image paste, approval cards, PTY terminal, activity heatmap, light and dark themes |
| **Terminal** | `bun run cli`, or `ivvo` after the CLI install | Full-screen TUI, `/slash` commands, `@file` and `$skill` completion, model picker, `/plan` |
| **Web** | `http://127.0.0.1:8788` | Profiles, accounts and keys, Smart Waiter tuning, vision policies, telemetry |
| **IDE / ACP** | `ivvo acp` | Agent Client Protocol over stdio for compatible editors |
| **T3 Code** | `bun run t3:setup` | [Local ACP provider for threads and worktrees](docs/cli-and-desktop.md#t3-code) |

The desktop app is Linux x86_64 (Wayland). The Rust workspace lives in [`desktop/`](desktop/README.md). CLI shortcuts and `/slash` commands are documented in [CLI and desktop](docs/cli-and-desktop.md).

## Documentation

| Guide | Contents |
| --- | --- |
| [Installation](docs/installation.md) | Requirements, Playground sign-in, installers, desktop build, self-update |
| [Architecture](docs/architecture.md) | Unified backend, SSE/WebSocket hub, host discovery, browser transports |
| [Orchestrator and vision](docs/orchestrator.md) | Model tiers, EWMA ranking, circuit breaker, GLM budget, Vision Bridge |
| [Configuration](docs/configuration.md) | `PLAYGROUND_*` / `IVVO_*` variables, multi-account, `keys.env`, proxies |
| [API and telemetry](docs/api-and-telemetry.md) | HTTP/SSE/WS endpoints, `dashboard.sqlite`, resource tree, privacy guarantees |
| [CLI and desktop](docs/cli-and-desktop.md) | Shortcuts, `/slash` commands, project folders, approvals, ACP |
| [DeepSeek harness audit](docs/deepseek-harness-gap.md) | Implemented parity vs. remaining roadmap |
| [Playground benchmark](docs/benchmark-playground.md) | Latency measurements with MiniMax M3.1 Flash (cold vs. warm tab) |
| [Browser extension](docs/extensao-navegador.md) | Feasibility and decision on reusing your main browser |

Also: [Design system](DESIGN.md) · [Rust workspace](desktop/README.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [Changelog](CHANGELOG.md).

## Development

```sh
bun run quality       # docs gate, harness tests, Rust tests (backend + TUI) and dashboard build
bun run quality:docs  # documentation and link validation only
```

Commits follow Conventional Commits. The `pre-commit`, `prepare-commit-msg` (Ivvo co-author trailer) and `commit-msg` gates live in `.harness/hooks`; enable them with `git config --local core.hooksPath .harness/hooks`. See [CONTRIBUTING.md](CONTRIBUTING.md) for the review and scope rules.

## Privacy and scope

Ivvo is an experimental project, not affiliated with NVIDIA, OpenAI or Anthropic. The Playground UI can change without notice. Use it only with accounts you are authorized to use, and respect the platform's terms and rate limits.

Do not commit or share `.playground/`, `storage-state.json`, `login-flow.json`, `account.json` or `keys.env`: they contain session cookies and, in the recorded login flow, the values you typed. See [SECURITY.md](SECURITY.md) for the full policy and [API and telemetry](docs/api-and-telemetry.md#privacy-and-security) for what is stored and what is sent to NVIDIA.

## License

MIT. See [LICENSE](LICENSE).
