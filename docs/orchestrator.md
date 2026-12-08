# Orquestrador, Garçom Inteligente e Sistema de Visão

O Novidia inclui um roteador multi-modelo adaptativo (`src/proxy/orchestrator.ts`) exposto como o modelo virtual `"orchestrator"` em `/v1/chat/completions`, `/v1/messages`, `/v1/models` e `/api.json`.

## Modelos suportados

| ID do Modelo | Uso típico no Garçom | Visão nativa |
| --- | --- | --- |
| `z-ai/glm-5.3-flash` | Planejamento, arquitetura e explicações | Não (usa Vision Bridge) |
| `minimaxai/minimax-m3.1-flash` | Fallback de planejamento e chat multimodal rápido | Sim (até 8 imagens recentes) |
| `thinkingmachines/inkling-2-small` | Edição de código, refatoração e chamadas de ferramentas | Não (usa Vision Bridge) |
| `moonshotai/kimi-k3.1-pro` | Contextos extremos, depuração profunda e loops de erro | Não (usa Vision Bridge) |
| `mistralai/mistral-large-4-1t-a52b` | Modelo geral multimodal de grande porte | Sim |

Modelo virtual de entrada: `"orchestrator"` (ou `--model orchestrator` na CLI).

## Garçom Inteligente (roteamento por tarefa)

Quando `waiterEnabled` está ativo (padrão `true`) e o cliente solicita `"model": "orchestrator"`, a função `classifyRequestTask` classifica o turno em três categorias (`WaiterTaskKind`) e seleciona a lista de modelos do tier correspondente (`defaultWaiterRouting`):

| Tier | Modelos padrão (ordem de preferência) | Quando é escolhido |
| --- | --- | --- |
| `planning` | `z-ai/glm-5.3-flash`, `minimaxai/minimax-m3.1-flash` | `/plan`, perguntas conceituais (`plan`, `architecture`, `design`, `explain`, `review`, `docs`, `compare`) sem verbo ativo de edição, ou fallback padrão |
| `coding` | `thinkingmachines/inkling-2-small` | Ferramentas recentes de código (`edit_file`, `write_file`, `run_command`, `bash`, `delete_file`, `move_file`, `apply_patch`, `create_directory`, `edit`, `write`), blocos de código (` ``` `), hunks de diff, caminhos de arquivo ou verbos/palavras de implementação (`implement`, `fix`, `refactor`, `compile`, `cargo`, `typescript`, `rust`, `patch`, `debug`) |
| `extreme` | `moonshotai/kimi-k3.1-pro` | Contexto serializado >= `48.000` chars (`extremeContextChars`), histórico >= `16` mensagens, auto-escalonamento por loop de erro (`autoEscalateOnError`: >= 2 erros nos últimos 8 turnos ou falha dura de tool com `is_error`, `traceback`, `panic`, `RUST_BACKTRACE`, `exit code` ou `compilation failed`), ou marcadores explícitos (`deep debugging`, `security audit`, `reverse engineering`, `complex concurrency`, `algorithmic design`, `multi-file refactor`, `deadlock`, `race condition`, `memory leak`) |

Você também pode forçar manualmente o tier enviando o cabeçalho HTTP `x-novidia-task-kind: planning | coding | extreme`.

As rotas de cada tier (`waiterRouting`), o limite `extremeContextChars`, `waiterEnabled` e `autoEscalateOnError` podem ser ajustados em tempo real na aba **Orquestrador** do dashboard (ou via `POST /dashboard/orchestrator`) e são persistidos em `.playground/dashboard.sqlite`.

## Ranking EWMA, Circuit Breaker e Failover

Para cada modelo candidato, o orquestrador mantém uma janela deslizante de até `40` amostras (`WINDOW_SIZE = 40`) e calcula médias móveis exponenciais (`EWMA_ALPHA = 0.35`) de TTFT (`ttft_ewma_ms`), duração (`duration_ewma_ms`) e vazão (`tokens_per_sec_ewma`):

- **Estratégias:** `balanced` (padrão), `fastest` (prioriza menor TTFT / maior velocidade) e `reliable` (prioriza taxa de sucesso recente).
- **Janelas de proteção padrão:** `responseTimeoutMs = 120.000` ms (dá margem à fila da NVIDIA no Playground, que pode segurar o POST por ~60 s antes do primeiro evento) e `stallTimeoutMs = 120.000` ms.
- **Circuit Breaker:** após `3` falhas consecutivas (`circuitBreakerFailures`), o circuito do modelo abre por `60.000` ms (`circuitBreakerCooldownMs`) antes de entrar em `half-open` para sonda de recuperação.
- **Sondas automáticas:** `benchStaleMs = 300.000` ms e `exploreEvery = 6` requisições para reavaliar modelos ociosos ou em recuperação.
- **Failover transparente:** se o modelo primário falhar antes de entregar conteúdo utilizável ao cliente, o proxy tenta automaticamente o próximo candidato disponível (até `maxFailovers`, padrão igual ao total de modelos configurados).

## Orçamento de raciocínio do GLM (`z-ai/glm-5.3-flash`)

Para evitar que o raciocínio interno consuma todo o orçamento de tokens antes da resposta final:

- O proxy aplica `reasoning_effort: "low"` desde a primeira chamada, preservando `"none"` quando o cliente desliga explicitamente o raciocínio.
- O mínimo padrão de saída é `16.384` tokens (`GLM_DEFAULT_MIN_OUTPUT_TOKENS`), ajustável via `--glm-min-output-tokens N` em `serve` ou na aba **Configurações**. O proxy envia o maior valor entre esse mínimo e o solicitado pelo cliente.
- Se o GLM terminar com `finish_reason: "length"` sem texto nem chamadas de ferramentas, o proxy executa uma retentativa automática aumentando o orçamento até `32.768` tokens.
- Durante o streaming, os primeiros bytes ficam retidos até chegar saída utilizável ou atingir `2.000.000` de caracteres, permitindo descartar a tentativa vazia de forma limpa. Use `PLAYGROUND_GLM_STREAM_REASONING=on` para liberar `reasoning_content` durante o stream.

## Sistema de visão (Vision Bridge)

Quando uma requisição OpenAI (`/v1/chat/completions`) ou Anthropic (`/v1/messages`) traz blocos de imagem (`image_url`, `input_image` ou `image`) destinada a um modelo sem visão nativa (detectado por `supportsVision` / `specifications.inputModalities` da NVIDIA):

1. O proxy traduz automaticamente as imagens em descrições textuais de baixa latência antes de encaminhar o prompt ao modelo de destino.
2. **Modelos com visão nativa** (`minimaxai/minimax-m3.1-flash` e `mistralai/mistral-large-4-1t-a52b`) recebem as imagens diretamente. No MiniMax M3.1 Flash, o proxy encaminha as **8 imagens mais recentes**, marca as anteriores em texto e move imagens retornadas por ferramentas para uma mensagem de usuário após o lote de resultados.
3. **Políticas por modelo:** cada modelo aceita `auto` (detectado via metadados), `bridge` (força ponte textual) ou `native` (envia imagem direta) configuráveis na aba **Visão**.

Modelos no rodízio da ponte de visão (`visionAdapters` em `src/models.ts`):

| Modelo de Visão | Transporte | Endpoint / Observação |
| --- | --- | --- |
| `google/paligemma` | `nvidia-api` | `https://ai.api.nvidia.com/v1/vlm/google/paligemma` (imagens inline até `180.000` chars base64) |
| `nvidia/nemotron-3-nano-omni-30b-a3b-reasoning` | `nvidia-api` e `playground` | `https://integrate.api.nvidia.com/v1/chat/completions` e Playground (qualquer tamanho ou URL) |
| `mistralai/mistral-large-4-1t-a52b` | `nvidia-api` e `playground` | `https://integrate.api.nvidia.com/v1/chat/completions` e Playground |

O rodízio da visão mede TTFT e duração EWMA por modelo, suporta estratégias `fastest`, `balanced` e `round_robin`, aplica circuit breaker com failover, reutiliza imagens repetidas via cache TTL em memória + deduplicação em voo, e publica atualizações instantâneas via `GET /dashboard/vision/stream`.

## Compatibilidade de históricos compactados

Históricos compactados por clientes externos podem conter mensagens `tool` órfãs (sem o turno `assistant` com `tool_calls`) ou `tool_call_id` numérico. Como a inferência da NVIDIA rejeita esse formato com HTTP `400`, o proxy normaliza os IDs para texto e converte mensagens `tool` órfãs em resultados de usuário antes de enviar o pedido.
