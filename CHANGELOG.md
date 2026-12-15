# Changelog

<sub><b>English</b> · <a href="CHANGELOG.pt-BR.md">Português (BR)</a></sub>

All notable changes to this project will be recorded in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/) and the project intends to adopt [Semantic Versioning](https://semver.org/lang/pt-BR/) when there are releases.

## [Unreleased]

### Added

- Git co-author hook (`.harness/hooks/prepare-commit-msg`, `.harness/hooks/commit-msg`, `.harness/coauthor.ts`) and built-in Ivvo harness `HarnessToolMiddleware` attribution that adds or normalizes `Co-authored-by: Ivvo <ivvo@eduardoaugusto.work>` on git commits (configurable via `IVVO_COAUTHOR_NAME`, `IVVO_COAUTHOR_EMAIL`, `IVVO_COAUTHOR_MODE` and `IVVO_NO_COAUTHOR=1`).

### Changed

- Full rebrand from **Novidia** to **Ivvo** (`eduardoaugustolb/ivvo`, `@withivvo`): new Pine & Mint design tokens and vector assets (`brand/icon.svg`, `brand/ivvo-dark.svg`, `brand/ivvo-light.svg`), updated binaries and identifiers (`ivvo`, `ivvo-backend`, `ivvo-app`), and backwards-compatible fallback to legacy `NOVIDIA_*` env vars, `~/.novidia/`, `novidia/backend/.playground` and `x-novidia-*` headers.

### Fixed

- The OpenAI adapter normalizes malformed tool arguments on history replay so an earlier tool error no longer blocks later turns.
- The Rust agent harness derives its context budget and output limits from the model catalog instead of a fixed 32k/4096 ceiling, auto-summarizes over-budget history before masking old tool results, surfaces repeated-tool-call reminders as visible content, hides workspace aliases from the model, caps MCP tools per session at 64, caches tool schemas per run, and stops text-only forced continuations instead of burning the whole iteration budget.

- In the TUI, `Esc` now honors the advertised priority while a turn is running: it closes the active picker, removes the last draft image, or jumps to the end of a scrolled transcript before it falls back to cancelling the active turn. Previously the cancel ran first, so `Esc` cancelled the stream even though the **↓ Latest** hint promised to scroll back to the end.
- Fixed the TUI losing live events when the hub could not reconnect to the host on its first attempt. Interrupted SSE frames are replayed from the last complete event.

### Added

- T3 Code can run the Ivvo harness as a local ACP provider. Use `bun run t3:setup` to build and register the launcher with streaming, model selection, session resumption, approvals, form questions, and cancellation.
- Active goals can extend a productive turn up to four iteration cycles. The planner can record criterion evidence and rejects completion with pending criteria or metrics. Subagent waits return after at most 60 seconds and include the final partial report when a child runs out of iterations.
- In the TUI, `Alt+A` opens the current session’s subagent picker. Select a child to follow live activity, press `Ctrl+C` to interrupt that child, and press `Esc` to go back.
- Interrupted turns can be resent without a new prompt: after a cancellation or error, `Ctrl+R` in the TUI resumes the session from its persisted history through the host's new `POST /sessions/{id}/continue` endpoint (the composer hint advertises this while resending is available). `Esc` also cancels reliably in kitty-protocol terminals, where the key no longer arrives as a raw ESC byte.
- The TUI event stream gained a 45s read timeout (above the hub's 15s heartbeat) and resyncs the open session after reconnecting, so a backend restart no longer leaves the chat frozen while the agent keeps running.
- The dashboard profiles tab gained a Stop button that interrupts the processing running on that profile without affecting the others or future requests.
- Separate `backend/` folder with a full Rust port of the TypeScript backend (OpenAI/Anthropic proxy, orchestrator, vision bridge, gate/flights, dashboard SQLite state, supervisor with graceful restart, backend hub, CDP-based Chromium automation replacing Playwright) developed with TDD and output-parity tests against the TS implementation (byte-identical CLI help/models/errors, `/v1/models`, boot configuration and supervisor restart). The TypeScript backend under `backend/` has been removed: the Rust port is now the only backend and the production default — see `backend/README.md`.
- Separate `tui/` folder reconstructing the full CLI/TUI in Rust (pi-tui port: alt-screen, editor, autocomplete, search, mouse; app: home, chat, slash commands, backend SSE client) with parity tests — see `tui/PARITY.md`. The TypeScript TUI under `tui/` has been removed: the Rust TUI is now the only CLI client.
- Rust is now the default everywhere: `bun run playground`/`backend`/`cli` compile and run the Rust binaries, the installers download/build the Rust backend and CLI by default, the desktop auto-starts the Rust backend binary, and CI builds/tests `backend/` and `tui/` (`.github/workflows/rust.yml`); releases publish `novidia-backend-<tag>-x86_64.tar.gz` and `novidia-cli-<tag>-x86_64.tar.gz`. Self-update now applies those release assets instead of rebuilding from the source tarball.
- Assistant replies render as visual Markdown in the CLI chat (headings, emphasis, code blocks, lists, quotes, links and tables), during streaming and when reopening a session.
- `/goal <objective>` sets the session goal (shown with `/goal`, ended with `/goal clear`); the goal lives in the shared planner state and is re-injected as context on every turn.
- New `wait` tool: block on a background job, a file, or a one-shot local webhook (`webhook_open`/`webhook_await`), always bounded by `timeout_ms`, instead of polling loops. `job_start` descriptions now teach the background pattern for long-running commands.
- Parallel subagents: `delegate(background=true)` spawns children that run concurrently and return a `child_id` immediately; the new `subagent_wait` tool collects results with a timeout, and `subagent_message` coordinates running children, including autonomously between siblings.

- After scrolling up, click **↓ Latest** or press **Alt+B** or **Esc** to jump to the end and follow incoming messages.

- The CLI derives default chat titles from the first prompt, shows chat IDs in `/sessions`, prints a resume command on exit, and remembers the model and Plan mode per working directory.

- The CLI/TUI gained its own home screen: the pocketknife engraving in braille, centered and aligned to the terminal baseline, the greeting `What should we build today?` and the tagline `A pocketknife for local AI.` The engraving is revealed line by line on opening as a visual signature (can be disabled with `NO_MOTION=1`).
- The composer has a rounded bronze frame, a placeholder and a shortcut row. User messages appear in blocks with a dark bronze background and the `You` label, and the brand in the status bar has a periodic glow that respects `NO_MOTION=1`.
- `Ctrl+V` pastes text or attaches PNG images in the composer. `Esc` removes the last image from the draft.
- The composer autocomplete covers files with `@` and skills with `$`.
- The shared harness loads skills, MCP servers, hooks and instructions from `.agents` and `.novidia`, with global configuration and per-workspace isolation.

- The CLI lists skills with `/skills`, offers `/skill:<name>` in autocomplete and uses the Desktop's shared runtime to apply the instructions to the session.

### Changed

- Aligned the web dashboard with the desktop app’s Warm Obsidian palette and navigation. Each section has its own heading, and profile actions live in Profiles.

### Fixed

- `serve` loads all local profiles at startup when no account selection is configured, including installations without a `default` profile. It loads configured NVIDIA keys so the dashboard can switch sources live, and applies the saved Chromium device-mask settings at startup.
- Desktop agents receive goal criteria and metrics, retain turn instructions on context overflow retries, and treat commands terminated by signals as failures.
- Loop warnings now guide the desktop agent back to the task. Goal mode allows one recovery round with tools within the existing turn budget.

- Resolve pending tab resets on success and failure so consecutive tool calls can continue. Release cancelled browser launches and allow Anthropic failover before the first emitted event.
- Release cancelled queue entries, preserve split UTF-8 stream events and saved IndexedDB, and report browser generation timings without opening extra tabs to save idle origins.

- Wait for a clickable Send button and retry through the existing fallback if the browser sends no generation request within 15 seconds of the click.

- Keep Chromium events queued during bursts and keep session naming off the TUI event loop.

- Kept the connection status inside the dashboard navigation at narrower widths and streamlined the Logs header.

- The TUI shows thinking, working and pending tool, MCP and subagent calls. Stream cancellation now interrupts silent requests and releases the profile. Stream readers no longer miss completion notifications.

- Pressing Esc now cancels the running generation in the TUI, as the composer hint promises. Before, only Ctrl+C cancelled.
- Clicking a tool group header now toggles its expansion in scrolled sessions. The click synthesis was skipped when the release had no handler, and the scroll offset was being counted twice in mouse dispatch.
- Dashboard in flight counts per profile now drop as soon as a generation ends, instead of lingering while the finished flight sits in the reuse window.
- Generations now finish as soon as the model sends its finish reason instead of waiting for the transport stream to close, which could hang in flight and hold the profile busy long after the answer was complete.
- Role based page locators now return matches again. The predicate query builder was missing its return statement, so the chat textbox and Send button never matched and every Playground generation stalled waiting for elements.
- Playground pages no longer fail with ERR_HTTP2_PROTOCOL_ERROR after restoring a saved session. Bot sensor cookies are now filtered out during restore because the server validates them against the browser session that created them, and every account now gets its own isolated browser context instead of sharing the default one.
- The session picker no longer comes up empty when the host sends null text fields such as model. Null values now decode as empty strings and each session parses independently.
- The TUI update notice now always revalidates against GitHub when the TUI opens, instead of showing the backend's 6-hour cached status.
- User message bubbles no longer bleed their background color into the following lines (the line reset was being sliced off at exact terminal width).
- Dashboard assets are now served with a `Content-Type` by file extension (HTML/CSS/JS/images). Without it, browsers showed the panel HTML as plain text instead of rendering it.
- Closing the Chromium window during a Playground login no longer hangs the backend: CDP sends now abort when the connection dies and pages report closed from the dead connection, so the assisted login ends with “O Chromium foi fechado antes de o Playground confirmar o login.” instead of spinning forever.
- The CLI now remembers the last model, Plan mode and goal per session workspace (saved immediately on change, also across `--session` resumes from other directories), and the approval mode persists in the host settings instead of resetting to Normal on every host restart.

- In the CLI, consecutive tool calls are collapsed during streaming and when reopening a session. Click the count to see calls and results, or press Ctrl+O to expand or collapse all groups.

- The `/sessions` command lists conversations by their latest user or assistant message, newest first. At the start of the input, ↑ recalls prompts sent in the active chat.

- The terminal keeps assistant replies and tool output in order, including the final reply after tools finish.

- The terminal approval panel displays valid colors, shows the full shell command, and makes the three decisions easier to scan.

- The interactive `/sessions` picker opens again and supports keyboard navigation.

- Kimi retries upstream HTTP 503 up to five times with at most five seconds of total retry delay before returning the error.

- The harness signals persistent empty responses, interrupted streams and the round limit. Distinct commands with identical output can advance, and checks can be repeated after another action in the shell.

- The TUI keeps the approval request out of the history and shows clickable actions with the `Y`, `A` and `N` shortcuts, including on terminals with the Kitty protocol. The composer returns after resolution and the request remains available to try again if sending fails.

- The installed `novidia-backend` command, when called without arguments, includes all local profiles in the rotation at startup.

- The proxy uses the model's known window and reserves space for the output. The runtime shrinks old observations in the prompt copy and preserves the saved history until the user requests `/compact`. Generation logs separate the first event from the first output.
- The agent identifies rounds without progress even when arguments or call IDs vary. The harness guides recovery, interrupts persistent cycles and allows checking again after an edit.
- The agent receives summaries of the invocable skills at the start of the turn and loads their instructions on demand. Skills with model invocation disabled stay out of that catalog.
- The Desktop follows the official Novidia palette in the dark theme, with a neutral light variant and previews that use the real colors of each theme.
- The Desktop shows button tooltips after 1.5 s, indicates ongoing conversations and groups session actions in the three-dot menu or on right click. The composer keeps the cursor visible in long drafts and accepts pasted images with a preview before sending. Error notifications preserve focus and the AppImage uses the app's square icon.
- The CLI/TUI keeps responses in real time in the conversation that originated them, even when another chat is open.

- The backend connects to the Rust host discovered after start and begins propagating session events on `/api/events`; the CLI no longer gets stuck at `Requesting...` when the backend comes up before the Desktop. If the host goes down or restarts, the next request rediscovers/relaunches the host and retries once.
- `/new` now clears the displayed history, discards turn state and returns to the new session home; before, it only created the session in the backend and left the previous conversation on screen. `/sessions <id>` also clears the screen and rehydrates up to 60 messages from the chosen session.
- The CLI engraving is no longer a PNG sent over the Kitty protocol in 16×5 cells. The misalignment relative to the border and to the text disappeared because the brand mark became braille/text, with width calculated by the TUI itself.

- CLI and Desktop send planning mode to the same harness, which applies the guidance to each turn's context.
- The harness blocks identical tool calls after two attempts in the turn and ends generation if the model keeps asking only for blocked calls.

- `/model` and `Alt+M` open the model selector in place of the editor. The arrow keys navigate, Enter confirms and Esc returns to the editor.

### Changed

- The CLI adopts Kimi Code's full-screen layout, with scrollable history, a fixed editor and a welcome screen with the Novidia brand and information.
- The `install-cli.sh` and `install-desktop.sh` installers update the shared backend when the source revision (commit, tag or branch) changes, instead of keeping an old copy; `--update-backend` still forces reinstallation.
- The Cargo cache in CI points to `desktop/target` (it previously restored `desktop/desktop/target`), reusing the compiled dependencies and shortening the AppImage build on GitHub Actions. The quality and AppImage workflows cancel outdated runs of the same branch.

### Added

- Recordable assisted login: the first `playground login` records the user's actions in `<account>/login-flow.json` (clicks, fields and typed values, with varied timing/position on replay) and the following renewals are replayed automatically, without interaction. If the replay fails, assisted login opens by itself and records the flow again. `login --record` forces a new recording from a clean session.
- Email per account: the `__ngc_ui` cookie (with a fallback to the Playground `localStorage`) identifies the email and the organization of each profile, persisted in `<account>/account.json` and shown only in the **Profiles** tab of the dashboard. `rename` preserves and `logout` removes these files.

### Changed

- Smart Waiter (Garçom Inteligente) routing: `planning` (planning, orchestrator decisions and complex tasks) now leads with `moonshotai/kimi-k3.1-pro`; `coding` (quick implementations) leads with `thinkingmachines/inkling-2-mini`; `z-ai/glm-5.3-flash` and `minimaxai/minimax-m3.1-flash` (an alternative when GLM is unstable) become fallbacks for all tiers. The `thinkingmachines/inkling-2-small` adapter was replaced by `thinkingmachines/inkling-2-mini` and `mistralai/mistral-large-4-1t-a52b` was removed from the adapter list and from the Vision Bridge.
- The scope gate (`.harness/scope.ts`) now reads the budgets from `.harness/scope.json` (default: 25 files, 500 lines, 8 commits). The file records the **landing budget** for the Rust desktop runtime delivery (500 files, 120,000 lines, 8 commits per PR) and must be tightened back to the default in a following PR. Details in `CONTRIBUTING.md`.
- The desktop now starts the managed backend with `--all-accounts --nvidia-api`, loading all local profiles and API keys. It can be turned off with `NOVIDIA_BACKEND_ALL_ACCOUNTS=0` and/or `NOVIDIA_BACKEND_NVIDIA_API=0`.

### Fixed

- The unified backend now exposes `GET /api/health` (forwarded to the Rust host's `/health`). Without it, the native app's supervisor probed `/api/health`, received `404` and restarted the connection in a continuous loop even with a healthy host.
- `cli/src/tui.ts`: the migration to the `pi-tui` engine is complete. Calls to methods/functions that did not exist remained (`this.dim`, `this.writeLine`, `this.submitPrompt`, `this.executeSlash`, `this.cycleApprovalMode`, `this.resolvePendingApproval`), which crashed the CLI on the update notice, on Enter in the editor, on Shift+Tab and on the approval keys. `redrawPrompt`/streaming also no longer writes raw ANSI to stdout when `pi-tui` is active. Also fixed the `Ctrl+M` shortcut, which collided with `Enter` (`\r`) and opened the model selector on every send; it now uses `parseKey` instead of `matchesKey`.

### Added

- Project rebrand to **Novidia** (`eduardoaugustolb/novidia`), with a logo at `brand/engraving.png`, new repository metadata and documentation modularized in `docs/` (`architecture.md`, `installation.md`, `orchestrator.md`, `configuration.md`, `api-and-telemetry.md`, `cli-and-desktop.md` and `deepseek-harness-gap.md`).
- Separate installers for each client (`install-cli.sh` and `install-desktop.sh`) that automatically check whether the shared backend (`~/.local/share/novidia/backend`) is already installed and only download it when needed.
- Simultaneous multi-project support in the Rust host (`POST /workspaces`, `GET /workspaces` and `?root=`) without restarting the host or terminating active agents when switching folders.
- Self-update system in the backend (`src/updater.ts`, `/api/update/*`, `NOVIDIA_AUTO_UPDATE`), in the CLI (`novidia update`, `/update`) and in the desktop AppImage (`desktop/app/src/updater.rs`), plus an automatic release workflow on `main` (`.github/workflows/release.yml`, always `v0.MINOR.PATCH`).
- Unified local backend at `http://127.0.0.1:8788` (`bun run backend` / legacy `novidia` script, now `bun run ivvo`), atomic discovery in `~/.novidia/backend.json`, real-time bus via SSE (`GET /api/events` with `Last-Event-ID`) and WebSocket (`WS /api/ws`), plus project folder management (`/api/projects`).
- **Smart Waiter** orchestrator (`"model": "orchestrator"`): classifies requests into `planning` (`z-ai/glm-5.3-flash`, `minimaxai/minimax-m3.1-flash`), `coding` (`thinkingmachines/inkling-2-small`) and `extreme` (`moonshotai/kimi-k3.1-pro`) by context, recent tools, keywords and automatic escalation in error loops, plus support for the `mistralai/mistral-large-4-1t-a52b` model.
- Interactive TUI CLI in TypeScript (`bun run cli`, inspired by `MoonshotAI/kimi-code`) with a multi-line editor, interactive model selector (`Ctrl+M`), approval mode toggle (`Shift+Tab`), one-shot execution (`--prompt`), resume (`--resume`) and the commands `/new`, `/sessions`, `/model`, `/mode`, `/btw`, `/plan`, `/compact`, `/diff`, `/backend`, `/help` and `/quit`.
- Rebuild of the native gpUI desktop app (`desktop/app`) and the Rust harness: project folder sidebar (`~/.novidia/projects.json` + `/api/projects`), approvals with natural-language summaries (`format_tool_natural_summary`), synchronized approval modes (`Normal`, `Accept Edits`, `YOLO`), integrated PTY terminal fixed with streaming via WebSocket/host, GitHub-style activity heatmap (`53×7` with a Generations/Tokens toggle), `spill` of outputs > 16 KB, `DiffRecorder`, hooks (`pre_tool`, `post_tool`, `on_stop`), `/btw` and ACP support (`novidia acp`).
- Local proxy compatible with OpenAI Chat Completions and Anthropic Messages.
- Z.ai GLM-5.3-Flash adapter (`z-ai/glm-5.3-flash`) through the same flow as the other models.
- Response streaming and tool conversion.
- Configurable queue, concurrency limits and automatic retries with backoff.
- Persistent Chromium profile and interactive authentication flow.
- Model listing and a command for direct questions.
- Automated tests for the command-line interface and the HTTP proxy.
- Documentation for installation, usage, contributing, conduct and security.
- Device mask per account and per API key (user agent, screen, timezone, language, WebGL, WebRTC).
- HTTP/SOCKS proxy support per account, per key or in a shared list.
- Priority of Playground profiles over API keys when choosing the executor.
- `PLAYGROUND_ACCOUNT_CONCURRENCY` to allow more than one simultaneous generation per account or key.
- Shared generations: an identical in-flight request is reused instead of entering the NVIDIA queue again.
- Automatic device mask rotation after a local stall in the Playground, with `PLAYGROUND_DEVICE_MASK_ROTATE` to turn it off.
- `PLAYGROUND_FLIGHT_REUSE` and `PLAYGROUND_FLIGHT_ABANDON` to control reuse and the survival of an abandoned generation.
- Routing by latency measured within each transport, exposed as `latency_ms` in `GET /v1/accounts`.
- `PLAYGROUND_GLM_STREAM_REASONING` to stream GLM reasoning during generation.
- **Sync API keys** button in the panel: re-reads `NVIDIA_API_KEY*` and the `PLAYGROUND_KEYS_FILE` file without restarting the proxy.
- `PLAYGROUND_KEYS_FILE` to connect and rotate keys outside the process environment.
- The reserve of pre-hydrated pages follows `PLAYGROUND_ACCOUNT_CONCURRENCY`.
- Panel reorganized into tabs (Activity, Telemetry, Tools, Profiles, Models and Logs), without page scrolling, with hand-built SVG charts.
- Local telemetry per model: consumed and generated tokens, tokens per prompt, tool, skill and MCP, usage indexes for tools and MCPs and execution time for each item.
- `POST /dashboard/telemetry` for clients to report the real execution time of tools, MCPs and skills.
- Anthropic-format responses now report `cache_read_input_tokens` and `cache_creation_input_tokens`, derived from the automatic prefix cache already done by Playground/NVIDIA; before, the client only saw the full `input_tokens` and no cache hits.
- Low-latency vision system for models without native image support (OpenAI `image_url`/`input_image` and Anthropic `image`), with extraction of `inputModalities`, `outputModalities` and `parameters` from the NVIDIA details page, rotation by response time and failover between `google/paligemma` (API) and `nvidia/nemotron-3-nano-omni-30b-a3b-reasoning` (API and Playground), in-memory description cache, SQLite persistence and a **Vision** tab in the dashboard updated in real time via SSE (`GET /dashboard/vision/stream`).
- UX parity and **Warm Obsidian & Warm Cream** redesign in the gpUI desktop app (`desktop/app`): dark theme `#11100F` with warm cream accent `#F2E4CB` (and a light Warm Parchment variant `#FAF7F2`), vector icons drawn natively via `gpui::canvas` + `PathBuilder` in `ui/icons.rs`, solid warm cream `+ New session` button, active session card in taupe `#9D907E`, outlined capsule for user messages, tabular `Turn activity` group, live execution bar with an 8-point radial spinner and a slanted bar of 12 parallelograms, 5-bar equalizer in the header and composer, native Markdown renderer and collapsible `<think>` blocks, New Session hero with composer and workspace chip, alternative **Trajectory** view, instant `/` and `@` popups on keyboard, `ContextMeter`, turn telemetry with real-time SSE streaming (`Last-Event-ID`, no 10s timeout), conversation column up to `1180px`, session pinning/archiving, DockKit with a real **Files** browser, shortcuts dialog (`Ctrl+/`), interactive settings, real **Plugins** panel, Bézier curves in `ui/motion.rs` and the `run-app.sh` script.
- Automatic, mature and secure backend startup in `novidia-app` for portable distribution (AppImage, `.tar.xz`, `.exe`): single multi-mode binary (`--internal-host`) with `BackendManager` attach-or-spawn under an exclusive lock (`host.lock`), bootstrap via `stdin`, atomic `host.json` (`0600` on Unix) with `instanceId` and `protocolVersion`, `GET /host/identity` and `POST /host/shutdown` routes, anti-DNS-rebinding and anti-cross-origin protection in `novidia-host`, anti-orphan watchdog via pipe, shared HTTP Keep-Alive pool with parallel polling, health/reconnection indicator in the sidebar and simplification of `run-app.sh`.
- GitHub Actions workflow (`.github/workflows/desktop-appimage.yml`) to build `novidia-app` and package the AppImage (`novidia-app-x86_64.AppImage`) on every `push`, automatically publishing a GitHub Release when the `push` happens on the `main` branch.
- MIT license.

### Changed

- TypeScript modules of the application reorganized under `src/` and automated tests grouped under `tests/`, keeping the repository root clean.

### Removed

- Lightpanda support and the `--lightpanda`, `--lightpanda-cdp` options and the CDP address field in the panel. Playwright uses only Chromium, with `chrome-headless-shell` in headless mode.
- Obsolete unused files: `brand/favicon.ico`, `brand/favicon-v2.ico`, `brand/symbol.png`, `dashboard/design-system.html` and the unused function `createContextLengthLookup` in `src/model-metadata.ts`.

### Fixed

- Compacted histories with an orphan `tool` message or with a numeric `tool_call_id` were rejected with `400` by the NVIDIA inference service. The proxy normalizes the ids to text and converts those messages into user results before forwarding the request, and shows the error `detail` even when the Playground wraps it in SSE.
- The Playground transport captures the body of HTTP errors before returning the response to the page, preserving the diagnosis when the site cancels the request.
- Images from tool results reach MiniMax M3.1 Flash in a user message after the results batch. Structured validation errors from the Playground report the field and the message to the client.
- Models with native vision receive the images directly, including when a bridge policy is configured. The proxy sends the eight most recent images to MiniMax M3.1 Flash and marks the earlier ones as omitted in the forwarded request.

- The orchestrator's default window went from 60 s to 120 s: the Playground can hold the POST in the NVIDIA queue for about 60 s before the first event, and the previous cutoff aborted the generation exactly when it would start.
- Mask rotation persists the session before closing the context, avoiding the `Target.createTarget: browserContextId` error when saving `storage-state.json`.
- 429/529 cooldown per connection, allowing the other eligible profiles and keys to keep serving.
- The NVIDIA API route now requests `stream_options.include_usage`, so the panel receives the actual token count.
- A generation abandoned due to a client timeout is no longer canceled on the spot and no longer restarts from the end of the queue.
