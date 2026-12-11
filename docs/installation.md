# Installation and First Steps

<sub><b>English</b> · <a href="installation.pt-BR.md">Português (BR)</a></sub>

This guide covers the requirements, installing from source, authenticating in the NVIDIA Playground, and running the unified backend, the interactive CLI, and the native gpUI desktop app.

## Requirements

- **Rust `1.85+`** — the backend (`backend-rust/`), the TUI (`tui-rust/`) and the desktop workspace are Rust. Required to build from source; not required for the prebuilt installers.
- **[Bun](https://bun.sh/) `1.4.2`** (same version used in CI) — only to build the web dashboard and run the `bun run` convenience scripts.
- **Chromium** installed on the system (via `CHROMIUM_PATH`, `PATH`, or the Playwright cache). The Rust backend drives it over CDP directly.
- A **Linux session with Wayland** (`XDG_RUNTIME_DIR` set) if you want to compile or run the native gpUI application (`novidia-app`).
- An account with authorized access to [NVIDIA Playground](https://build.nvidia.com/) and/or `NVIDIA_API_KEY*` keys.

## Repository installation

```sh
git clone https://github.com/eduardoaugustolb/novidia.git
cd novidia
cargo build --release --manifest-path backend-rust/Cargo.toml
cargo build --release --manifest-path tui-rust/Cargo.toml
bun install --frozen-lockfile   # dashboard build only
bunx --bun playwright install chromium
```

If a Chromium is already installed on the system, point `CHROMIUM_PATH` to the executable when needed.

## Playground authentication

To use Playground profiles, log in interactively in a terminal:

```sh
bun run playground login
```

Click **Login** in the Chromium window and complete authentication with NVIDIA. The window closes automatically when the Playground shows the profile menu.

The first login is **assisted and recorded**: every click and every field filled become a flow in `.playground/accounts/<name>/login-flow.json` (mode `0600`). On the next renewals, `login` replays that flow on its own, with variation in the timing and position of the clicks, without asking for interaction. If the replay fails (for example, a new screen or a verification code), the assisted login opens automatically and records a new flow.

```sh
bun run playground login --record            # ignores the old flow and records a new one
bun run playground login --account equipe-a  # replays the recorded flow of equipe-a
```

- The default session is saved in `.playground/storage-state.json` (or in `.playground/accounts/<name>/storage-state.json` for additional accounts).
- The account email is extracted from the `__ngc_ui` cookie and saved in `.playground/accounts/<name>/account.json` to appear in the **Perfis** (Profiles) tab of the dashboard.
- Legacy profiles in the `nvidia-playground/` subdirectory of each account are migrated automatically on first open.
- Use `PLAYGROUND_STATE_DIR` to move the state directory.

> **Security warning:** never share `.playground/` or the `storage-state.json`, `login-flow.json`, `account.json`, or `keys.env` files. `login-flow.json` keeps the values typed during recording — including the password, when it was typed — and `storage-state.json` keeps session cookies. Both files are left with mode `0600`, but they are still local credentials.

To authenticate additional accounts:

```sh
bun run playground login --account equipe-a
bun run playground login --account equipe-b
```

See the loading and submission times in the [Playground benchmark with MiniMax](benchmark-playground.md) and the analysis on the browser extension in [docs/extensao-navegador.md](extensao-navegador.md).

## Starting the unified local backend

Start the local server (`http://127.0.0.1:8788`), which builds the dashboard with Vite and exposes the OpenAI/Anthropic endpoints, the web dashboard, and the real-time hub:

```sh
bun run backend
```

Equivalent commands and useful options:

```sh
bun run novidia serve --all-accounts
bun run playground serve --all-accounts --nvidia-api
bun run playground ask "Explain what this project does"
bun run playground models
```

Consult all available commands with `bun run novidia --help` (or `bun run playground --help`).

## Separate client installers (CLI and Desktop)

Novidia offers two independent scripts — [`install-cli.sh`](../install-cli.sh) and [`install-desktop.sh`](../install-desktop.sh) — to install each client separately without duplicating the local backend.

Before installing the chosen client, **both scripts automatically check** whether the shared backend already exists in `~/.local/share/novidia/backend` (`$NOVIDIA_BACKEND_DIR`):

- If the backend **is already installed at the same revision** (commit, tag, or branch SHA), the script reuses it without downloading again.
- If it **is not installed yet or is out of date**, the script downloads the Rust backend from the latest GitHub release (`novidia-backend-<tag>-x86_64.tar.gz`, SHA-256 verified unless `--skip-checksum`), builds the web dashboard when compiling from source, ensures a Chromium binary is available (except with `--skip-chromium`), and creates the helper command `~/.local/bin/novidia-backend`. With `--branch` or `--from-repo`, the backend is compiled from source with cargo instead. The previous installation is replaced in place and the `.playground/` directory is preserved.

### Installing the CLI client (`install-cli.sh`)

Installs the interactive TUI CLI in `~/.local/share/novidia/cli` and creates the commands `~/.local/bin/novidia` and `~/.local/bin/novidia-cli` (plus `~/.local/bin/novidia-backend` if the backend was downloaded):

```sh
curl -fsSL https://raw.githubusercontent.com/eduardoaugustolb/novidia/main/install-cli.sh | bash
```

Useful options:

- `--update-backend`: forces an update of the shared backend even when the installed revision is already the latest.
- `--skip-backend`: installs only the CLI client without checking or downloading the backend.
- `--skip-chromium`: does not download Playwright's Chromium during the backend setup.
- `--tag <tag>`: installs the assets of a specific release.
- `--branch <branch>`: compiles the backend/CLI from that branch with cargo.
- `--skip-checksum`: skips the SHA-256 verification of the release assets.
- `--from-repo <dir>`: installs from a local clone (compiles with cargo) instead of downloading from GitHub.
- `--uninstall` / `--uninstall-all`: removes only the CLI (keeping the backend for the Desktop) or removes CLI + shared backend.

### Installing the Desktop client (`install-desktop.sh`)

Checks/installs the shared backend in `~/.local/share/novidia/backend`, downloads the official AppImage (`novidia-app-x86_64.AppImage`) from the GitHub Releases, validates the SHA-256, installs it in `~/.local/bin/novidia-app`, registers the square icon included in the AppImage, and creates the shortcut `~/.local/share/applications/novidia.desktop` already pointing `NOVIDIA_BACKEND_DIR` to the shared backend:

```sh
curl -fsSL https://raw.githubusercontent.com/eduardoaugustolb/novidia/main/install-desktop.sh | bash
```

Use `--from-file dist/novidia-app-x86_64.AppImage` to install a local build, `--update-backend` / `--skip-backend` to control the shared backend, or `--uninstall` / `--uninstall-all` to remove only the Desktop or the Desktop + backend.

## Self-update (Backend, CLI, and Desktop)

All components support automatic updates from the GitHub Releases (`v0.MINOR.PATCH`):

- **Backend**: `bun run novidia update [--check] [--tag v0.x.y] [--force]` or via API (`GET /api/update/status`, `POST /api/update/apply`). Controlled in the background by `NOVIDIA_AUTO_UPDATE=off|check|apply` (default `check`, check every 6h).
- **CLI**: `novidia update [--check] [--backend]` or the `/update [apply]` command inside the TUI.
- **Desktop (AppImage)**: automatic check in the background on open and the **Verificar / Atualizar** (Check / Update) button in **Configurações → Geral** (Settings → General).

> Releases are published automatically on push to `main` by the `.github/workflows/release.yml` workflow using `scripts/next-version.ts`, always in the `v0.MINOR.PATCH` range (never `1.x.x` or higher).

## Interactive TUI CLI (via repository)

With the repository cloned locally, run the interactive terminal interface:

```sh
bun run cli
```

If the local backend (`http://127.0.0.1:8788`) is not running yet, the CLI can start it automatically in the background from the repository or from `~/.local/share/novidia/backend` (use `--no-spawn` to require an already active instance). It also supports direct (one-shot) execution:

```sh
bun run cli --prompt "Summarize the files in backend-rust/" --model orchestrator
```

See all shortcuts and `/slash` commands in [CLI TUI and Desktop App](cli-and-desktop.md).

## Native Desktop App (local gpUI build)

### Building and running locally

From the repository root, use [`run-app.sh`](../run-app.sh):

```sh
./run-app.sh             # builds, ensures the proxy/backend, and opens novidia-app
./run-app.sh --ui-only   # opens novidia-app only
```

Or build manually inside `desktop/`:

```sh
cd desktop
cargo build --workspace
cargo build -p novidia-app
cargo build -p novidia-cli --bin novidia
./build-appimage.sh      # generates dist/novidia-app-x86_64.AppImage
```

The `novidia-app` executable detects a healthy backend/host or starts its own isolated `--internal-host`, shutting it down safely when the window closes.

## Rust `novidia` binary

After building `novidia-cli`, you can also use the Rust binary directly to bring up the standalone host, run headless questions, inspect plugins, or connect IDEs via ACP:

```sh
novidia serve --port 8798 --model moonshotai/kimi-k3.1-pro --base-url http://127.0.0.1:8788
novidia ask "Explain this repository" --model moonshotai/kimi-k3.1-pro
novidia acp
novidia profiles
novidia plugins list
novidia market list
novidia doctor
```

See also [`desktop/README.md`](../desktop/README.md) for details of the Rust workspace.
