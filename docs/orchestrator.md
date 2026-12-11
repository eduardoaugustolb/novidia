# Orchestrator, Smart Waiter, and Vision System

<sub><b>English</b> · <a href="orchestrator.pt-BR.md">Português (BR)</a></sub>

Novidia includes an adaptive multi-model router (`backend-rust/src/proxy/orchestrator/`) exposed as the virtual model `"orchestrator"` at `/v1/chat/completions`, `/v1/messages`, `/v1/models`, and `/api.json`.

## Supported models

| Model ID | Typical use in the Smart Waiter (Garçom Inteligente) | Native vision |
| --- | --- | --- |
| `z-ai/glm-5.3-flash` | Normal tasks and general fallback | No (uses Vision Bridge) |
| `minimaxai/minimax-m3.1-flash` | Lightweight alternative to GLM (simple tasks and when GLM is unstable) and fast multimodal chat | Yes (up to 8 recent images) |
| `thinkingmachines/inkling-2-mini` | Fast implementations, code editing, and tool calls | No (uses Vision Bridge) |
| `moonshotai/kimi-k3.1-pro` | Orchestrator decisions, planning, and complex tasks | No (uses Vision Bridge) |

Entry virtual model: `"orchestrator"` (or `--model orchestrator` in the CLI).

## Smart Waiter (per-task routing)

When `waiterEnabled` is active (default `true`) and the client requests `"model": "orchestrator"`, the `classifyRequestTask` function classifies the turn into three categories (`WaiterTaskKind`) and selects the model list of the corresponding tier (`defaultWaiterRouting`):

| Tier | Default models (preference order) | When it is chosen |
| --- | --- | --- |
| `planning` | `moonshotai/kimi-k3.1-pro`, `z-ai/glm-5.3-flash`, `minimaxai/minimax-m3.1-flash` | `/plan`, conceptual questions (`plan`, `architecture`, `design`, `explain`, `review`, `docs`, `compare`) without an active editing verb, or the default fallback |
| `coding` | `thinkingmachines/inkling-2-mini`, `z-ai/glm-5.3-flash`, `minimaxai/minimax-m3.1-flash` | Recent code tools (`edit_file`, `write_file`, `run_command`, `bash`, `delete_file`, `move_file`, `apply_patch`, `create_directory`, `edit`, `write`), code blocks (` ``` `), diff hunks, file paths, or implementation verbs/words (`implement`, `fix`, `refactor`, `compile`, `cargo`, `typescript`, `rust`, `patch`, `debug`) |
| `extreme` | `moonshotai/kimi-k3.1-pro`, `z-ai/glm-5.3-flash`, `minimaxai/minimax-m3.1-flash` | Serialized context >= `48,000` chars (`extremeContextChars`), history >= `16` messages, auto-escalation by error loop (`autoEscalateOnError`: >= 2 errors in the last 8 turns or a hard tool failure with `is_error`, `traceback`, `panic`, `RUST_BACKTRACE`, `exit code`, or `compilation failed`), or explicit markers (`deep debugging`, `security audit`, `reverse engineering`, `complex concurrency`, `algorithmic design`, `multi-file refactor`, `deadlock`, `race condition`, `memory leak`) |

You can also manually force the tier by sending the HTTP header `x-novidia-task-kind: planning | coding | extreme`.

The routes of each tier (`waiterRouting`), the `extremeContextChars` limit, `waiterEnabled`, and `autoEscalateOnError` can be adjusted in real time in the **Orquestrador** (Orchestrator) tab of the dashboard (or via `POST /dashboard/orchestrator`) and are persisted in `.playground/dashboard.sqlite`.

## EWMA ranking, Circuit Breaker, and Failover

For each candidate model, the orchestrator keeps a sliding window of up to `40` samples (`WINDOW_SIZE = 40`) and computes exponentially weighted moving averages (`EWMA_ALPHA = 0.35`) of TTFT (`ttft_ewma_ms`), duration (`duration_ewma_ms`), and throughput (`tokens_per_sec_ewma`):

- **Strategies:** `balanced` (default), `fastest` (prioritizes the lowest TTFT / highest speed), and `reliable` (prioritizes the recent success rate).
- **Default protection windows:** `responseTimeoutMs = 120,000` ms (leaves room for the NVIDIA queue in the Playground, which can hold the POST for ~60 s before the first event) and `stallTimeoutMs = 120,000` ms.
- **Circuit Breaker:** after `3` consecutive failures (`circuitBreakerFailures`), the model's circuit opens for `60,000` ms (`circuitBreakerCooldownMs`) before entering `half-open` for a recovery probe.
- **Automatic probes:** `benchStaleMs = 300,000` ms and `exploreEvery = 6` requests to re-evaluate idle or recovering models.
- **Transparent failover:** if the primary model fails before delivering usable content to the client, the proxy automatically tries the next available candidate (up to `maxFailovers`, default equal to the total number of configured models).

## GLM reasoning budget (`z-ai/glm-5.3-flash`)

To keep internal reasoning from consuming the whole token budget before the final answer:

- The proxy applies `reasoning_effort: "low"` from the first call, preserving `"none"` when the client explicitly turns reasoning off.
- The default minimum output is `16,384` tokens (`GLM_DEFAULT_MIN_OUTPUT_TOKENS`), adjustable via `--glm-min-output-tokens N` in `serve` or in the **Configurações** (Settings) tab. The proxy sends the greater of that minimum and the value requested by the client.
- If GLM finishes with `finish_reason: "length"` with no text and no tool calls, the proxy runs an automatic retry, raising the budget up to `32,768` tokens.
- During streaming, the first bytes are held until usable output arrives or `2,000,000` characters are reached, allowing the empty attempt to be discarded cleanly. Use `PLAYGROUND_GLM_STREAM_REASONING=on` to release `reasoning_content` during the stream.

## Vision system (Vision Bridge)

When an OpenAI (`/v1/chat/completions`) or Anthropic (`/v1/messages`) request carries image blocks (`image_url`, `input_image`, or `image`) intended for a model without native vision (detected by `supportsVision` / `specifications.inputModalities` from NVIDIA):

1. The proxy automatically translates the images into low-latency textual descriptions before forwarding the prompt to the target model.
2. **Models with native vision** (`minimaxai/minimax-m3.1-flash`) receive the images directly. In MiniMax M3.1 Flash, the proxy forwards the **8 most recent images**, marks the earlier ones in text, and moves images returned by tools into a user message after the result batch.
3. **Per-model policies:** each model accepts `auto` (detected via metadata), `bridge` (forces the textual bridge), or `native` (sends the image directly), configurable in the **Visão** (Vision) tab.

Models in the vision bridge rotation (`visionAdapters` in `backend-rust/src/models.rs`):

| Vision Model | Transport | Endpoint / Note |
| --- | --- | --- |
| `google/paligemma` | `nvidia-api` | `https://ai.api.nvidia.com/v1/vlm/google/paligemma` (inline images up to `180,000` chars base64) |
| `nvidia/nemotron-3-nano-omni-30b-a3b-reasoning` | `nvidia-api` and `playground` | `https://integrate.api.nvidia.com/v1/chat/completions` and Playground (any size or URL) |

The vision rotation measures TTFT and EWMA duration per model, supports the `fastest`, `balanced`, and `round_robin` strategies, applies a circuit breaker with failover, reuses repeated images via an in-memory TTL cache + in-flight deduplication, and publishes instant updates via `GET /dashboard/vision/stream`.

## Compatibility of compacted histories

Histories compacted by external clients may contain orphan `tool` messages (without the `assistant` turn with `tool_calls`) or a numeric `tool_call_id`. Because NVIDIA inference rejects that format with HTTP `400`, the proxy normalizes the IDs to text and converts orphan `tool` messages into user results before sending the request.
