# Interactive CLI TUI, gpUI Desktop and IDE Integration

<sub><b>English</b> · <a href="cli-and-desktop.pt-BR.md">Português (BR)</a></sub>

Ivvo offers three local interfaces connected to the same backend at `http://127.0.0.1:8788`: the **interactive CLI TUI** in Rust (`bun run cli`, `tui/`), the **native Desktop App in Rust/gpUI** (`ivvo-app`) and the **Rust `ivvo` launcher** with ACP support for IDEs.

## Interactive CLI TUI (`ivvo` / `bun run cli`)

Inspired by the terminal experience of `MoonshotAI/kimi-code`, the CLI (`tui/src/`) offers a multi-line editor, paste-burst detection, structured tool call/result cards, per-turn diffs and real-time synchronization with the backend. If installed via [`install-cli.sh`](../install-cli.sh), use the global `ivvo` command directly (or `ivvo-backend` to manage/authenticate the shared backend).

The interactive interface opens full screen, with scrollable history above the editor. The CLI and the Desktop are clients of the [Ivvo shared harness](architecture.md#shared-rust-harness-ivvo-host--ivvo-runtime), which controls sessions, assembles the context and runs the agent loop.

The start screen centers the braille `i` monogram, the **Ivvo** brand, the tagline *Your coding partner.* and the greeting *What should we build today?*, with the directory, branch, model and mode below. The monogram is revealed line by line on opening; set `NO_MOTION=1` to open it already complete. The brand is text (it does not depend on the terminal's image protocol), so it follows the alignment of the rest of the TUI.

The interface uses the Deep Pine & Mint palette (`#0b1918` canvas, `#102320` surface, `#a3ead3` mint accent, `#f3faf7` frost text). The composer has a rounded frame, a placeholder and a shortcut line, and the brand in the status bar has a periodic glow, which also respects `NO_MOTION=1`.

`Ctrl+V` pastes text or adds PNG images to the draft, with a total limit of 1 MiB per send. On Linux, the TUI uses `wl-paste` on Wayland or `xclip` on X11. The image only leaves the TUI when the message is sent, when it travels as base64 to the configured backend. The host writes the files to `attachments/` in the workspace and makes the path and metadata available to the agent.

`/new` opens a fresh conversation. A conversation with a default title takes up to 150 characters from the first user prompt. The `/sessions` picker shows each title with its session ID. `/sessions <id>` switches directly to that conversation. On exit, the CLI prints `ivvo --session <id>` to reopen the active chat with its saved history.

The `/sessions` command lists conversations by their latest user or assistant message, newest first. At the start of the input, ↑ recalls prompts sent in the active chat.

In the CLI, consecutive tool calls are collapsed during streaming and when reopening a session. Click the count to see calls and results, or press Ctrl+O to expand or collapse all groups.

After scrolling up, click **↓ Latest** or press **Alt+B** or **Esc** to jump to the end and follow incoming messages.

Assistant replies render as visual Markdown in the chat, during streaming and when a session is reopened: headings, bold/italic/strikethrough, inline code, fenced code blocks with a side bar, lists and task lists, blockquotes, rules, links and tables wrap to the current terminal width (`NO_COLOR` disables styling right away, structure stays).

`/goal <objective>` sets the current session goal, `/goal` shows it and `/goal clear` ends it. The goal is kept in the shared planner state, shown in the Desktop **Plano** panel, and re-injected as context on every turn, so the agent keeps working toward it across messages and records progress with the `progress` tool only with real evidence.

Long-running work no longer needs polling loops. `job_start` runs a command in the background and returns a job id right away; `wait` blocks on events instead of polling — `wait(mode="job", job_id=…)`, `wait(mode="file", path=…, contains=…)`, or a one-shot local webhook (`wait(mode="webhook_open")` returns a loopback URL to hand to the external service, then `wait(mode="webhook_await", id=…)`). Every wait takes `timeout_ms`: on timeout it returns the current state so the agent can inspect, change strategy or declare the blocker instead of staying stuck. `job_inspect` reads output so far and `job_kill` stops a job.

Delegation runs in parallel. `delegate` with `background=true` spawns a subagent and returns its `child_id` immediately; several `delegate(background=true)` calls run at the same time while the parent keeps working. `subagent_wait` (also time-bounded) collects each child's final answer, `subagent_message` delivers follow-ups to a running child — including between sibling subagents, which coordinate autonomously through the ids in `subagent_list` and report to the parent through their final answers — and `subagent_interrupt` stops a child's current turn. The tool descriptions teach this pattern to the model.

An active goal can extend a productive turn up to four cycles of 32 rounds. The planner reads current goal state each round. Use `set_goal` with `criterion_evidence` (criterion IDs mapped to verification summaries) before completing a goal. A subagent has 48 rounds by default. Synchronous `delegate` returns the existing child ID if it is still running after 60 seconds. Use `delegate(background=true)` for long tasks and `subagent_wait` to collect the result, with each wait capped at 60 seconds.

The CLI saves the interactive model, Plan mode and goal for the session's workspace — not just the launch directory — whenever they change, so resuming with `--session` from another directory and even a killed terminal keep them. Preferences live locally in `$IVVO_HOME/cli/workspaces/` (`~/.ivvo/cli/workspaces/` by default). `--model` overrides the saved model. Approval mode is a shared backend setting persisted in the host settings (`approvalMode` in `~/.ivvo/settings.json`), so Normal/Accept Edits/YOLO also survives host restarts.

### Command-line options

```sh
bun run cli [options]
bun run cli --prompt "Explain backend/src/backend_hub/mod.rs" --model orchestrator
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
| `Alt+A` | Opens the current session’s subagent picker. Use ↑/↓ and Enter to follow a child’s live activity. In the activity view, `Ctrl+C` interrupts the selected child and `Esc` returns to the picker. Press `Esc` again to return to the chat |
| `Ctrl+C` | Cancels the active turn (press again, or while idle, to quit) |
| `Ctrl+L` | Redraws the screen |
| `Ctrl+V` | Pastes text or adds a PNG image to the draft |
| `Esc` | Contextual, in this order: closes the open autocomplete or picker, removes the last image from the draft, jumps to the end of a scrolled transcript, and only then cancels the active turn |
| `Shift+Enter` / `Alt+Enter` / `Ctrl+J` | Inserts a line break in the prompt |
| `Tab` | Autocompletes `/slash` commands, files with `@` and skills with `$` |

### `/slash` commands

| Command | Aliases | Purpose |
| --- | --- | --- |
| `/new [title]` | — | Creates a new session in the current workspace |
| `/sessions [id]` | `/session` | Opens the workspace session picker (↑/↓, Enter, Esc) or switches by ID or list number |
| `/model [id]` | `/m` | Switches the active model or opens the picker |
| `/skills` | — | Refreshes and lists the skills that accept direct invocation |
| `/skill:<name> [arguments]` | — | Sends the invocation to the current session with the active model |
| `/mode [normal\|accept_edits\|yolo]` | `/approval` | Shows or changes the tool approval mode |
| `/btw <question>` | — | Asks a side question without interrupting the main session |
| `/plan [on\|off\|task]` | — | Toggles plan mode or requests an implementation plan |
| `/goal [objective\|show\|clear]` | — | Sets, shows or clears the current session goal |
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

Built in Rust with **gpUI** (no Electron, no embedded browser), using the [Ivvo palette](../brand/README.md): Deep Pine (`#0B1918` canvas, `#102320` surface, `#A3EAD3` mint accent) by default, and a Frost & Deep Pine light theme (`#F3FAF7` canvas, `#EAF5F0` surface, `#093E39` pine accent):

- **Images in the composer:** `Ctrl+V` places PNG, JPEG, GIF or WebP images in the queue above the field, with a total limit of 1.4 MB. Click the thumbnail to open the preview, press `Esc` to close it or use **×** to remove the image. The queue stays in memory until sending. Images are sent as base64 to the host, which writes the files to `attachments/` in the workspace and gives the agent the path and metadata.
- **Conversations in progress:** the sidebar shows three dots next to the name. Click **⋯** or right-click the conversation to open the actions.
- **Project folder sidebar:** manages multiple workspace directories saved in `~/.ivvo/projects.json` and synchronized in real time via `/api/projects`. Lets you switch quickly between projects and keep sessions grouped by folder.
- **Natural-language approvals:** each pending call shows a readable title, a natural-language description (`format_tool_natural_summary`), the affected target, the risk level (`read`, `edit`, `command`, `destructive`) and diff statistics, with **Aprovar**, **Permitir na sessão** and **Negar** options.
- **Synchronized approval modes:** an interactive pill in the composer to switch between **Normal** (asks on mutations/commands), **Accept Edits** (approves file edits automatically, keeping confirmation for shell/removal) and **YOLO** (automatic execution), synchronized via `/api/approval-mode` with the CLI.
- **Integrated PTY terminal:** real PTY instances (`ivvo-terminal`, up to 8 per host) with resize support, continuous input and output streaming.
- **GitHub-style activity heatmap:** a `53×7` week grid in the **Atividade** (Activity) tab, with a toggle between **Gerações** (Generations) and **Tokens**, interactive day selection and a 5-level intensity scale.
- **Workspace tools and context:** DockKit with a real file browser, a **Trajetória** (Trajectory) view, a window usage meter (`ContextMeter`), instant `/` and `@` popups, a native Markdown renderer and collapsible `<think>` blocks, plus the NVIDIA proxy monitoring tabs.
- **Profiles and keys at boot:** when starting the shared backend, the app uses `--all-accounts --nvidia-api`, loading all profiles from `.playground/accounts` and the keys from `.playground/keys.env`. Set `IVVO_BACKEND_ALL_ACCOUNTS=0` to allow `PLAYGROUND_ACCOUNTS` to select profiles. If the list is unset, all local profiles are loaded. Set `IVVO_BACKEND_NVIDIA_API=0` to disable API keys at boot.

## `ivvo` Binary and IDE Integration (ACP)

The Rust `ivvo` binary (`desktop/crates/cli`) exposes direct subcommands and the **Agent Client Protocol (ACP)** via JSON-RPC over `stdin`/`stdout` for compatible editors and IDEs:

```sh
ivvo acp [--profile <name>] [--model <id>] [--base-url <url>]
```

### T3 Code

On the server where T3 Code runs its agents, set up the Ivvo backend at `http://127.0.0.1:8788` using the [setup guide](../README.md). From the root of this checkout, run:

```sh
bun run t3:setup
```

This builds the launcher and registers **Ivvo** in T3 Code v0.1.13 or later with local ACP support. It writes the absolute executable path and the `acp` argument to `$T3CODE_HOME/userdata/settings.json` (default `~/.t3/userdata/settings.json`). If the server uses another `--base-dir`, set `T3CODE_HOME` to that path when running setup. Then select **Ivvo** and a model when starting a thread.

By default, the launcher reuses a running harness host or starts one in the ACP process. To select another profile, add `--profile` and the profile name on separate argument rows. `--base-url` sets the NVIDIA proxy address and `--model` selects the initial model. The thread or worktree directory becomes the harness workspace. The harness stores local history in `$IVVO_HOME/<profile>/sessions.db` and sends prompts and selected context to the configured backend.

ACP v1 exposes model discovery and selection, session listing, resumption and message and tool history replay, streaming replies, tool calls, approvals, form questions, and cancellation. A model selection made during a session applies to the active connection. Configure MCP in the harness itself. The transport accepts text and embedded text context. Images, audio, client MCP forwarding and structured questions remain outside this integration.

Run `bun run t3:test` to exercise the ACP bridge with a local mock backend.

[T3 Code ACP provider setup](https://github.com/pingdotgg/t3code/blob/v0.1.13/docs/user/providers-acp.md)
