# Ivvo Harness in Rust (gpUI)

<sub><b>English</b> · <a href="README.pt-BR.md">Português (BR)</a></sub>

A clone of [deepseek-harness](https://github.com/deepseek-ai/deepseek-harness)
rewritten in Rust, with a native [gpUI](https://gpui.rs/) interface — no
Electron, no browser. The architecture, the contracts between crates and the
coverage map of the original packages are in [`ARCHITECTURE.md`](ARCHITECTURE.md).

## Requirements

- Rust 1.85+ (edition 2024)
- Linux with Wayland (the app uses gpUI) and `XDG_RUNTIME_DIR` set
- For the model: the local NVIDIA proxy at `http://127.0.0.1:8788` (the web
  playground at the repository root) or any OpenAI-compatible endpoint

## Build

```bash
cd desktop
cargo build --workspace
cargo build -p ivvo-app        # native app (gpUI)
cargo build -p ivvo-cli --bin ivvo   # harness binary
```

To generate a portable AppImage locally at `dist/ivvo-app-x86_64.AppImage`:

```bash
./build-appimage.sh
```

To install the AppImage published on GitHub Releases (with an icon and a `.desktop` shortcut at `~/.local/share/applications/ivvo.desktop`):

```bash
curl -fsSL https://raw.githubusercontent.com/eduardoaugustolb/ivvo/main/install-desktop.sh | bash
```

Or from the local repository (`./install-desktop.sh --from-file dist/ivvo-app-x86_64.AppImage`). Use `--uninstall` to remove it.

## Run

The `ivvo-app` executable is a single multi-mode binary ready for portable distribution (AppImage, `.tar.xz`, `.exe`): on opening the window, it detects whether there is already a healthy local host in the profile (`$IVVO_HOME/host.json`) and, if there is none, automatically starts an isolated child process via `--internal-host`, shutting it down safely when the window closes (with an anti-orphan watchdog).

At the repository root, the [`run-app.sh`](../run-app.sh) shortcut builds, starts the NVIDIA proxy (if it is not active yet) and opens the window:

```bash
./run-app.sh             # starts proxy + app (host managed automatically)
./run-app.sh --ui-only   # opens only ivvo-app (which starts/attaches the local host on its own)
```

To open only the compiled interface directly (as happens in an AppImage, `.tar.xz` or `.exe`):

```bash
WAYLAND_DISPLAY=wayland-1 XDG_RUNTIME_DIR=/run/user/$(id -u) ./target/debug/ivvo-app
```

To start the local host manually and separately (`ivvo serve`, which the window attaches to without bringing it down when it closes):

```bash
# starts the local host (HTTP + SSE) and writes the endpoint to $IVVO_HOME/host.json
IVVO_HOME=/tmp/ivvo-home \
  ./target/debug/ivvo serve --port 8798 \
  --model moonshotai/kimi-k3.1-pro --base-url http://127.0.0.1:8788
```

The `ivvo` binary also serves terminal commands and IDE integration via ACP:

```bash
ivvo ask "explique este repositório" --model moonshotai/kimi-k3.1-pro
ivvo acp
ivvo profiles
ivvo plugins list
ivvo market list
ivvo doctor
```

## Tests

```bash
cd desktop
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## Structure

- `app/` — native gpUI shell (sessions, terminal, plan, approvals, schedule,
  deliverables, harness and the NVIDIA proxy dashboard sections)
- `crates/runtime/` — integration: assembles the real host, the agent loop and
  each session's tools (jobs, skills, MCP, deliverables, questions, workflow,
  scheduling, compaction)
- `crates/host/` — local server: sessions, events, approvals, questions,
  planner, harness capabilities, schedule and deliverables
- `crates/agent/`, `crates/llm/`, `crates/session/`, `crates/tools/` — core of the
  agent loop, LLM adapters, sessions and workspace tools
- remaining `crates/` — plugins from the original ported one by one (mcp, browser, lsp,
  jobs, subagent, team, planner, skill, ptc, remote, compaction, schedule,
  deliverables, interaction, guard, context, session-query, storage, config,
  boot, telemetry, sdk, workspace)
