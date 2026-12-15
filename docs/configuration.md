# Configuration, Accounts, Keys, and Network

<sub><b>English</b> · <a href="configuration.pt-BR.md">Português (BR)</a></sub>

This page lists every environment variable checked in the code, multi-account management, hot sync of NVIDIA keys, sharing of in-flight generations, and the device/IP masks.

## Environment variables

### Proxy, browser pool, and limits

| Variable | Default | Purpose |
| --- | --- | --- |
| `PLAYGROUND_PORT` | `8788` | Local server port on `127.0.0.1` |
| `PLAYGROUND_STATE_DIR` | `.playground/` | State directory, profiles, keys, and `dashboard.sqlite` |
| `PLAYGROUND_ACCOUNTS` | All local profiles | Profiles to load on `serve`, comma-separated |
| `PLAYGROUND_CONCURRENCY` | Max. between `2` and the number of profiles | Global concurrency across connections |
| `PLAYGROUND_MODEL_CONCURRENCY` | `1` | Concurrency per model on each connection |
| `PLAYGROUND_ACCOUNT_CONCURRENCY` | `1` with multiple connections | Simultaneous generations per account or key |
| `PLAYGROUND_WARM_PAGES` | `1` (`0`–`6`) | Idle pages pre-hydrated per context (`0` disables) |
| `PLAYGROUND_WARM_POOL` | `-1` (auto, max `16`) | Global cap of warmed tabs in the shared Chromium (`-1` = max between `2` and `PLAYGROUND_WARM_PAGES`) |
| `PLAYGROUND_WARM_TTL` | `120000` | Time in ms that an idle warmed tab stays ready |
| `PLAYGROUND_CONTEXT_IDLE_TTL` | `300000` | Time in ms before saving `storage-state.json` and closing an idle context |
| `PLAYGROUND_FLIGHT_REUSE` | `30000` | Window in ms to reuse an identical recently completed generation (`0` disables) |
| `PLAYGROUND_FLIGHT_ABANDON` | `120000` | Time in ms that a generation stays active after the client disconnects |
| `PLAYGROUND_RESTART_DRAIN_TIMEOUT` | `600000` | Maximum time in ms waiting for in-flight generations during `restart` |
| `PLAYGROUND_KEYS_FILE` | `.playground/keys.env` | `NAME=value` file with NVIDIA keys read at boot and on sync |
| `PLAYGROUND_GLM_STREAM_REASONING` | disabled | Releases GLM `reasoning_content` during streaming |
| `PLAYGROUND_QUEUE` | `16` | Maximum number of requests waiting in the queue |
| `PLAYGROUND_QUEUE_TIMEOUT` | `60000` | Maximum wait in the queue, in ms |
| `PLAYGROUND_FIRST_BYTE_TIMEOUT` | `300000` | Maximum wait for the upstream generation headers, in ms |
| `PLAYGROUND_STALL_TIMEOUT` | `300000` | Maximum interval without upstream data after the headers, in ms |
| `PLAYGROUND_BLOCK_NOISE` | enabled | Controls the noise request filter in the Playground |
| `PLAYGROUND_SLIM_ASSETS` | enabled | Controls the heavy asset reduction in the Playground |
| `CHROMIUM_PATH` | Automatic detection | Optional path to the Chromium executable |

### Device mask and egress proxies

| Variable | Default | Purpose |
| --- | --- | --- |
| `PLAYGROUND_DEVICE_MASK` | `on` | Per-account device mask (`off` disables) |
| `PLAYGROUND_DEVICE_MASK_ROTATE` | `on` | Rotates the mask after a local stall in the Playground (`off` disables) |
| `PLAYGROUND_PROXY` | — | Single proxy (`http://`, `https://`, `socks5://`, or `host:port`) |
| `PLAYGROUND_PROXIES` | — | Comma-separated proxy list distributed across accounts |
| `PLAYGROUND_PROXY_<ACCOUNT>` | — | Proxy specific to an account or key (e.g. `PLAYGROUND_PROXY_EQUIPE_B`) |
| `PLAYGROUND_TIMEZONE` / `_<ACCOUNT>` | Randomized | Identity timezone to align with the proxy IP |
| `PLAYGROUND_LOCALE` / `_<ACCOUNT>` | Randomized | Identity language (`pt-BR`, `en-US`) |

### Unified backend, CLI, and Rust harness

| Variable | Default | Purpose |
| --- | --- | --- |
| `IVVO_HOME` | `~/.ivvo` (or `$XDG_STATE_HOME/ivvo` in the Rust CLI) | Directory for `backend.json`, `host.json`, `projects.json`, sessions, and spills |
| `IVVO_BACKEND_URL` / `PLAYGROUND_ORIGIN` | `http://127.0.0.1:8788` | Unified backend URL used by the TUI CLI |
| `IVVO_HOST_URL` | — | Explicit URL of a running `ivvo-host` |
| `IVVO_HOST_TOKEN` | — | Authentication token for the Rust host |
| `IVVO_HOST_BIN` | Auto-detected in `desktop/target/` or `PATH` | Explicit path to the `ivvo-app` or `ivvo` binary |
| `IVVO_MODEL` | `moonshotai/kimi-k3.1-pro` | Default model passed through by the [`run-app.sh`](../run-app.sh) script |
| `IVVO_COAUTHOR_NAME` | `Ivvo` | Display name used in the automatic `Co-authored-by` commit trailer (git hook and harness middleware) |
| `IVVO_COAUTHOR_EMAIL` | `ivvo@eduardoaugusto.work` | Email used in the `Co-authored-by` commit trailer |
| `IVVO_COAUTHOR_MODE` | `append` | `append` (keeps other co-authors and updates Ivvo in place) or `replace` (replaces existing `Co-authored-by` lines) |
| `IVVO_NO_COAUTHOR` | unset | Set to `1` (or `IVVO_COAUTHOR=0`) to disable automatic Ivvo co-author attribution |
| `NVIDIA_API_KEY`, `NVIDIA_API_KEY_2`, ... | — | Official NVIDIA API keys loaded with `--nvidia-api` |

> Limits and preferences changed in the dashboard **Configurações** (Settings) tab are stored in `.playground/dashboard.sqlite` and take precedence over defaults and environment variables on subsequent starts. The public port and `PLAYGROUND_KEYS_FILE` are set at startup.

Example startup with custom limits:

```sh
PLAYGROUND_CONCURRENCY=6 \
PLAYGROUND_MODEL_CONCURRENCY=2 \
PLAYGROUND_ACCOUNT_CONCURRENCY=2 \
PLAYGROUND_PORT=8788 \
bun run playground serve --all-accounts --nvidia-api
```

Raising `PLAYGROUND_MODEL_CONCURRENCY` can increase the frequency of `429` and `529` responses and invalidate captchas. The default (`1`) prioritizes stability.

## Per-user and per-project harness configuration

The CLI and the Desktop read configuration through the same Rust host. In a standard installation, `~/.agents` and `~/.ivvo` are global. `<workspace>/.agents` and `<workspace>/.ivvo` apply to the sessions of that workspace. A custom `IVVO_HOME` uses that directory and the neighboring `.agents` folder to isolate the test or the installation.

| Entry | Behavior |
| --- | --- |
| `skills/<name>/SKILL.md` or `skills/<name>.md` | Adds the skill to the catalog. On collisions, the project version wins. |
| `mcp.json` or `mcp.yaml` | Configures MCP servers. The project version wins for a server with the same name. Restart the host to reload the initial workspace connections. |
| `hooks.json` | Loads global `preTool`, `postTool`, and `onStop` hooks, then the project ones. |
| `AGENTS.md` | Adds the directory instructions to the agent context. |

Within the same scope, `.ivvo` takes precedence over `.agents` for duplicate skill and MCP server names. Reading `.dsh/skills` and `.mcp.json` at the project root remains available. Hooks and stdio MCP servers can run local commands. Use project configurations you trust.

## Multi-account and profile lifecycle

Authenticate each profile before starting the server:

```sh
bun run playground login --account equipe-a
bun run playground login --account equipe-b
bun run playground serve --all-accounts
```

To select a specific subset of accounts (takes precedence over `PLAYGROUND_ACCOUNTS`):

```sh
bun run playground serve --account default --account equipe-b
```

Rename or remove a local session (with the proxy stopped):

```sh
bun run playground rename equipe-b equipe-c
bun run playground logout --account equipe-c
```

The `rename` command preserves cookies, `storage-state.json`, the login flow, the email, and the mascot in SQLite. The `logout` command deletes the cookies, the login flow, the email, and the local data of the selected profile. You can also add, validate, rename, remove, and customize mascots from the dashboard **Perfis** (Profiles) tab.

### Assisted login and automatic replay

The first `login` for an account opens Chromium and records the user's actions in `<account>/login-flow.json`. Subsequent renewals try to replay that flow without interaction; if the page changes and the replay fails, assisted login opens on its own and re-records the flow. Use `--record` to ignore the current flow and record a new one from a clean session.

The account email is read from the `__ngc_ui` cookie (with a fallback to the Playground `localStorage`) and stored in `<account>/account.json`. It appears only in the **Perfis** (Profiles) tab, next to the account name, and is never sent to an NVIDIA transport.

> **Privacy:** `login-flow.json` contains the values typed during recording, including the password when it was typed. `login-flow.json`, `account.json`, `storage-state.json`, and `keys.env` are kept with mode `0600` and must not be shared or versioned.

## Hot sync of API keys

On `serve`, Ivvo reads `NVIDIA_API_KEY`, `NVIDIA_API_KEY_2`, etc. from the environment and also from the file pointed to by `PLAYGROUND_KEYS_FILE` (default `.playground/keys.env`, which takes precedence and can be edited without restarting the server). The dashboard controls which sources handle new requests and preserves the selection across restarts. Set `IVVO_BACKEND_NVIDIA_API=0` to disable automatic key loading. Use `--nvidia-api` to request it explicitly.

```sh
mkdir -p -m 700 .playground
cat > .playground/keys.env <<'EOF'
NVIDIA_API_KEY_3=nvapi-...
NVIDIA_API_KEY_4=nvapi-...
EOF
chmod 600 .playground/keys.env
```

When you click **Sincronizar API keys** (Sync API keys) in the panel (or send `POST /dashboard/accounts` with `{"action":"sync"}`), the backend re-reads the file and the environment: it adds new keys, updates rotated keys, and withdraws keys that were removed without interrupting ongoing generations (a removed key only leaves the pool after finishing its last active request).

In **Origens para novas requisições** (Origins for new requests, `transportMode`) and **Prioridade de transporte** (Transport priority, `priority`), you choose to use only Playground profiles, only API keys, or both (preferring Playground, NVIDIA API, or the same priority).

## Shared generations (in-flight reuse)

Since the NVIDIA queue in the Playground can take tens of seconds before the first event, the proxy deduplicates identical requests (`backend/src/proxy/flights.rs`):

- If the client hits the timeout and repeats exactly the same request (same model and body), the second attempt connects to the generation already in flight without opening a new page or going back to the end of the queue.
- If all clients disconnect, the generation stays alive for `PLAYGROUND_FLIGHT_ABANDON` ms (`120,000` ms by default) before being canceled.
- Once completed, the response remains available for `PLAYGROUND_FLIGHT_REUSE` ms (`30,000` ms by default; `0` disables) for identical retries.

## Device mask, proxies, and failure recovery

Each Playground account and each `NVIDIA_API_KEY*` key receives a deterministic identity derived from its name, consistent across user agent, platform, language, `Accept-Language`, screen, viewport, DPR, cores/RAM, timezone, WebGL/Client Hints, hidden `navigator.webdriver`, and WebRTC restricted to proxied traffic.

- **Per-account proxy:** set `PLAYGROUND_PROXY_<ACCOUNT>` (e.g. `PLAYGROUND_PROXY_EQUIPE_B=http://user:password@proxy.example:8080`), `PLAYGROUND_PROXY`, or `PLAYGROUND_PROXIES`.
- **429/529 cooldown:** puts only the affected connection into exponential cooldown with jitter, respecting the `Retry-After` header, allowing the other profiles and keys to keep serving.
- **503/504 failure:** if no content has been sent to the client yet, the proxy tries once on the alternative transport. Two failures of this kind on the same model within `15 s` pause new submissions for `15 s` until a test generation confirms recovery. For an upstream HTTP 503 before any output is sent, Kimi retries on the same connection up to five times with at most five seconds of total retry delay. The final 503 counts toward the model circuit.
- **Automatic mask rotation:** after a local stall in the Playground, the context is closed after persisting the session and reopened with another identity variant (disable with `PLAYGROUND_DEVICE_MASK_ROTATE=off`).
