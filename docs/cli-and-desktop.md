# Interactive CLI TUI, gpUI Desktop and IDE Integration

<sub><b>English</b> · <a href="cli-and-desktop.pt-BR.md">Português (BR)</a></sub>

Novidia offers three local interfaces connected to the same backend at `http://127.0.0.1:8788`: the **interactive CLI TUI** in TypeScript (`bun run cli`), the **native Desktop App in Rust/gpUI** (`novidia-app`) and the **Rust `novidia` launcher** with ACP support for IDEs.

## Interactive CLI TUI (`novidia` / `bun run cli`)

Inspired by the terminal experience of `MoonshotAI/kimi-code`, the CLI (`tui/src/`) offers a multi-line editor, paste-burst detection, structured tool call/result cards, per-turn diffs and real-time synchronization with the backend. If installed via [`install-cli.sh`](../install-cli.sh), use the global `novidia` command directly (or `novidia-backend` to manage/authenticate the shared backend).

The interactive interface opens full screen, with scrollable history above the editor. The CLI and the Desktop are clients of the [Novidia shared harness](architecture.md#shared-rust-harness-novidia-host--novidia-runtime), which controls sessions, assembles the context and runs the agent loop.

The start screen centers the braille pocketknife engraving, the brand, the tagline *A pocketknife for local AI.* and the greeting *What should we build today?*, with the directory, branch, model and mode below. The engraving is revealed line by line on opening; set `NO_MOTION=1` to open it already complete. The brand is text (it does not depend on the terminal's image protocol), so it follows the alignment of the rest of the TUI.

The composer has a rounded bronze frame, a placeholder and a shortcut line. Sent messages appear in blocks with a dark bronze background, inner margins and the `You` label in a warm tone. The brand in the status bar has a periodic glow, which also respects `NO_MOTION=1`.

`Ctrl+V` pastes text or adds PNG images to the draft, with a total limit of 1 MiB per send. On Linux, the TUI uses `wl-paste` on Wayland or `xclip` on X11. The image only leaves the TUI when the message is sent, when it travels as base64 to the configured backend. The host writes the files to `attachments/` in the workspace and makes the path and metadata available to the agent.

`/new` clears the displayed history and returns to the new session home. `/sessions <id>` does the same and rehydrates the messages of the chosen session.

### Command-line options

```sh
bun run cli [options]
bun run cli --prompt "Explain backend/backend-hub.ts" --model orchestrator
```

| Flag | Description |
| --- | --- |
| `-p, --prompt <text>` | Runs a single prompt in non-interactive mode and exits |
| `-m, --model <id>` | Model or alias: `orchestrator`, `glm`, `minimax`, `inkling`, `kimi` |
| `--mode <mode>` | Initial approval mode: `normal`, `accept_edits` or `yolo` |
| `-s, --session <id>` | Connects to an existing session by ID |
| `-r, --resume` | Resumes the most recent session in the current directory |
| `--backend <url>` | Connects to a specific backend URL (default `http://127.0.0.1:8788`) |
| `--no-spawn` | Fails instead of starting the local backend automatically |
| `-h, --help` / `-v, --version` | Shows help or version |

### Keyboard shortcuts

| Key | Action |
| --- | --- |
| `Shift+Tab` | Cycles the approval mode (`Normal` → `Accept Edits` → `YOLO`) |
| `Y` / `A` / `N` | In the approval panel, approves once, allows in the session or denies. All three actions also accept a click |
| `Alt+M` | Opens the interactive model picker. `Ctrl+M` also works in terminals with extended key support |
| `Ctrl+C` | Cancels the active turn (press again, or while idle, to quit) |
| `Ctrl+L` | Redraws the screen |
| `Ctrl+V` | Pastes text or adds a PNG image to the draft |
| `Esc` | Removes the last image from the draft, or closes the model picker when open |
| `Shift+Enter` / `Alt+Enter` / `Ctrl+J` | Inserts a line break in the prompt |
| `Tab` | Autocompletes `/slash` commands, files with `@` and skills with `$` |

### `/slash` commands

| Command | Aliases | Purpose |
| --- | --- | --- |
| `/new [title]` | — | Creates a new session in the current workspace |
| `/sessions [id]` | `/session` | Lists workspace sessions or switches to the given session |
| `/model [id]` | `/m` | Switches the active model or opens the picker |
| `/skills` | — | Refreshes and lists the skills that accept direct invocation |
| `/skill:<name> [arguments]` | — | Sends the invocation to the current session with the active model |
| `/mode [normal\|accept_edits\|yolo]` | `/approval` | Shows or changes the tool approval mode |
| `/btw <question>` | — | Asks a side question without interrupting the main session |
| `/plan [on\|off\|task]` | — | Toggles plan mode or requests an implementation plan |
| `/compact` | — | Compacts the session's conversation history |
| `/diff` | — | Shows the file diffs recorded in the current session |
| `/backend` | `/status` | Inspects the shared backend and orchestrator state |
| `/update [apply]` | — | Checks or applies a CLI/backend update via GitHub Releases |
| `/help` | `/h`, `/?` | Lists `/slash` commands and shortcuts |
| `/quit` | `/exit`, `/q` | Exits the CLI |

In the model picker, use ↑ and ↓ to navigate, Enter to confirm and Esc to return to the editor. Type `/` in the editor to see command and skill suggestions.

Use `@file` to include a workspace file in the context and `$skill` to load a skill in the same turn. Suggestions appear as you type. For paths with spaces, the autocomplete inserts the form `@"folder with spaces/file.md"`.

The CLI's `/plan` command and the Desktop's **Plano** (Plan) button send the same planning option to the harness. The option accompanies every send. It guides the model to investigate and propose a plan with read actions. Tool permissions follow the session's approval mode.

At the start of a turn in the CLI or the Desktop, the model receives the names and summaries of the skills available for automatic invocation in the workspace. When a skill applies, the model can load its full instructions through the `skill` tool. A skill with `disable-model-invocation: true` stays out of that catalog and can be invoked by the user if it accepts direct invocation.

The runtime prunes large tool outputs in the copy sent to the model and masks old observations when the estimated history exceeds 32 thousand tokens. The saved history remains available. Use `/compact` to intentionally replace the history with a summarized version. The proxy uses 32 thousand estimated tokens as a reduction target and, when it knows the model's window, reserves room for the output and uses the model's remaining capacity. The proxy logs record input size, queue, first event and first output after dispatch.

The runtime blocks duplicate calls in the same batch and limits repetitions across the turn. After two rounds without successful calls, it guides the model to change approach or explain the blockage. If stagnation continues, it ends the turn as incomplete. After an edit or another successful shell command, the agent may repeat reads and checks.

The harness repeats an empty response once. If it remains empty, the turn ends with an error. On reaching the model's output limit, the agent asks for a concise continuation up to two times in a row, within the turn's budget. Items the agent created or updated during the turn must be completed, canceled or marked as blocked before the final response in execution mode. An interruption after partial output preserves the text already displayed and discards pending tool calls. On reaching the round limit, the session records that the task was left incomplete.

## Native Desktop App (`desktop/app`, gpUI)

Built in Rust with **gpUI** (no Electron, no embedded browser), using the [Novidia palette](../brand/README.md): charcoal (`#171717`), graphite surfaces (`#202020`) and a light-gray accent (`#C6C6C6`). The light variant uses the same neutral scale with inverted contrast:

- **Images in the composer:** `Ctrl+V` places PNG, JPEG, GIF or WebP images in the queue above the field, with a total limit of 1.4 MB. Click the thumbnail to open the preview, press `Esc` to close it or use **×** to remove the image. The queue stays in memory until sending. Images are sent as base64 to the host, which writes the files to `attachments/` in the workspace and gives the agent the path and metadata.
- **Conversations in progress:** the sidebar shows three dots next to the name. Click **⋯** or right-click the conversation to open the actions.
- **Project folder sidebar:** manages multiple workspace directories saved in `~/.novidia/projects.json` and synchronized in real time via `/api/projects`. Lets you switch quickly between projects and keep sessions grouped by folder.
- **Natural-language approvals:** each pending call shows a readable title, a natural-language description (`format_tool_natural_summary`), the affected target, the risk level (`read`, `edit`, `command`, `destructive`) and diff statistics, with **Aprovar**, **Permitir na sessão** and **Negar** options.
- **Synchronized approval modes:** an interactive pill in the composer to switch between **Normal** (asks on mutations/commands), **Accept Edits** (approves file edits automatically, keeping confirmation for shell/removal) and **YOLO** (automatic execution), synchronized via `/api/approval-mode` with the CLI.
- **Integrated PTY terminal:** real PTY instances (`novidia-terminal`, up to 8 per host) with resize support, continuous input and output streaming.
- **GitHub-style activity heatmap:** a `53×7` week grid in the **Atividade** (Activity) tab, with a toggle between **Gerações** (Generations) and **Tokens**, interactive day selection and a 5-level intensity scale.
- **Workspace tools and context:** DockKit with a real file browser, a **Trajetória** (Trajectory) view, a window usage meter (`ContextMeter`), instant `/` and `@` popups, a native Markdown renderer and collapsible `<think>` blocks, plus the NVIDIA proxy monitoring tabs.
- **Profiles and keys at boot:** when starting the shared backend, the app uses `--all-accounts --nvidia-api`, loading all profiles from `.playground/accounts` and the keys from `.playground/keys.env`. Disable with `NOVIDIA_BACKEND_ALL_ACCOUNTS=0` and/or `NOVIDIA_BACKEND_NVIDIA_API=0`.

## `novidia` Binary and IDE Integration (ACP)

The Rust `novidia` binary (`desktop/crates/cli`) exposes direct subcommands and the **Agent Client Protocol (ACP)** via JSON-RPC over `stdin`/`stdout` for compatible editors and IDEs:

```sh
novidia acp [--profile <name>] [--model <id>] [--base-url <url>]
```

Methods supported in the ACP loop (`desktop/crates/cli/src/main.rs` + `desktop/crates/sdk/src/acp/`): `initialize`, `authenticate`, `session/new`, `session/list`, `session/resume`, `session/prompt`, `session/cancel`, `session/close` and `session/update` notifications.
