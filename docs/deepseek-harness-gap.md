# Parity Audit: DeepSeek Harness vs. Novidia Harness

<sub><b>English</b> · <a href="deepseek-harness-gap.pt-BR.md">Português (BR)</a></sub>

The Rust workspace in `desktop/` ports the modular plugin model of [deepseek-harness](https://github.com/deepseek-ai/deepseek-harness) to native Rust (no Electron/Node), adding direct integration with the NVIDIA backend and the gpUI shell.

For the complete map of crates and interface contracts, see [`desktop/ARCHITECTURE.md`](../desktop/ARCHITECTURE.md).

## Features implemented in the Novidia Harness

| Capability | Implementation in Novidia | Repository reference |
| --- | --- | --- |
| **Cordis plugin runtime** | Typed registry, `start`/`dispose` lifecycle, reversible effects (`ctx.effect()`), event bus and YAML overlays (`profiles`/`bundles`/`patches`) | `desktop/crates/cordis` |
| **Prefix-cache discipline** | Deterministic context assembly (`AGENTS.md`/`CLAUDE.md`, instruction blocks, system time) preserving a stable prefix | `desktop/crates/context-tools`, `desktop/crates/runtime/src/context.rs` |
| **Spill policy (> 16 KB)** | Tool outputs above `SPILL_THRESHOLD_BYTES` (`16 * 1024`) are written by SHA-256 to `$NOVIDIA_HOME/spill/<sha256>.txt` with a 4 KB head/tail preview | `desktop/crates/runtime/src/harness_features.rs`, `desktop/crates/lsp/src/spill.rs` |
| **Per-tool deadline** | Deadline enforcer per tool execution and per MCP call/job, preventing the agent loop from hanging | `desktop/crates/runtime/src/timeout.rs`, `desktop/crates/mcp/src/client.rs`, `desktop/crates/jobs/src/registry.rs` |
| **Per-turn diffs (`DiffRecorder`)** | Automatic recording of compact unified diffs on file mutations, exposed via `/sessions/:id/diffs` and the `/diff` command | `desktop/crates/runtime/src/harness_features.rs`, `desktop/crates/host/src/server.rs` |
| **Side question (`/btw`)** | Parallel question about the active session without polluting or interrupting the main history (`POST /sessions/:id/btw`) | `desktop/crates/host/src/server.rs`, `tui-rust/src/commands.rs` |
| **Lifecycle hooks** | Hooks configurable in `$NOVIDIA_HOME/hooks.json` (blocking `pre_tool`, `post_tool` and `on_stop` with timeout and per-tool filter) | `desktop/crates/runtime/src/harness_features.rs` |
| **Global SSE/WS bus** | `/events` on `novidia-host` and unified hub `/api/events` (SSE with `Last-Event-ID` replay) + `/api/ws` (WebSocket + PTY) | `desktop/crates/host/src/server.rs`, `backend-rust/src/backend_hub/` |
| **Full MCP client** | JSON-RPC 2.0, handshake, stdio/HTTP/SSE transports, supervisor with reconnection and aggregated tool registry | `desktop/crates/mcp` |
| **Subagents & Workflow/Team** | Hierarchical delegation with depth control, phase/step graph (`workflow`) and repetition reminder (`guard-tools`) | `desktop/crates/subagent`, `desktop/crates/team`, `desktop/crates/workflow-tools`, `desktop/crates/guard-tools` |
| **Context compaction** | Pruning of old results and summarization via LLM or deterministic fallback (`/compact`) | `desktop/crates/compaction`, `desktop/crates/agent/src/compaction.rs` |
| **Deliverables (`deliverables`)** | `present` and `workspace_changes` tools integrated with the deliverables panel (`/deliverables`) | `desktop/crates/deliverables`, `desktop/crates/runtime/src/deliverables.rs` |
| **Schedules (`schedules`)** | Native scheduler + `schedule_create/list/view/edit/cancel/run_now/history` tools and `/schedules*` routes | `desktop/crates/schedule-tools`, `desktop/crates/runtime/src/schedule.rs` |
| **Programmatic Tool Calling (PTC)** | Own lexer, parser and evaluator in Rust for the `run_code` tool (no Node dependency) | `desktop/crates/ptc` |
| **Agent Client Protocol (ACP)** | JSON-RPC server over stdio (`novidia acp`) and types in the SDK | `desktop/crates/sdk/src/acp`, `desktop/crates/cli/src/main.rs` |
| **Approval modes and summaries** | Dynamic `Normal`, `Accept Edits` and `YOLO` modes with `format_tool_natural_summary` | `desktop/crates/agent/src/approval.rs`, `desktop/crates/host/src/model.rs` |

## Remaining roadmap items / intentional differences

| Item in the original | State in Novidia | Note |
| --- | --- | --- |
| **Full remote worker via SSH** | Partial (blocks in `crates/lsp` and protocol in `crates/remote`) | The typed remote protocol (`/remote/call`, `/remote/events`) and SSH primitives exist; full orchestration of remote workers via SSH remains on the roadmap |
| **Hot creator mode in Cordis** | Not implemented | Plugin/bundle/patch loading happens at runtime startup, without interactive hot-reload of running plugin code |
| **Office document rendering** | Not implemented | The gpUI app's file browser and preview focus on text/code (up to 1 MiB); dedicated viewers for `.docx`/`.xlsx`/`.pdf` are left for future steps |
| **Item-by-item parity with `packages/experimental`** | Not applicable | The experimental modules of the reference repository are not replicated wholesale; only the capabilities used by the harness are ported |
