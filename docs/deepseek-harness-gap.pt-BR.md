# Auditoria de Paridade: DeepSeek Harness vs. Novidia Harness

<sub><a href="deepseek-harness-gap.md">English</a> · <b>Português (BR)</b></sub>

O workspace Rust em `desktop/` porta o modelo modular de plugins do [deepseek-harness](https://github.com/deepseek-ai/deepseek-harness) para Rust nativo (sem Electron/Node), adicionando integração direta com o backend NVIDIA e o shell gpUI.

Para o mapa completo de crates e contratos de interface, consulte [`desktop/ARCHITECTURE.md`](../desktop/ARCHITECTURE.md).

## Recursos implementados no Novidia Harness

| Capacidade | Implementação no Novidia | Referência no repositório |
| --- | --- | --- |
| **Runtime de plugins Cordis** | Registry tipado, ciclo de vida `start`/`dispose`, efeitos reversíveis (`ctx.effect()`), event bus e overlays YAML (`profiles`/`bundles`/`patches`) | `desktop/crates/cordis` |
| **Disciplina de prefix-cache** | Montagem determinística de contexto (`AGENTS.md`/`CLAUDE.md`, blocos de instrução, hora do sistema) preservando prefixo estável | `desktop/crates/context-tools`, `desktop/crates/runtime/src/context.rs` |
| **Spill policy (> 16 KB)** | Saídas de tools acima de `SPILL_THRESHOLD_BYTES` (`16 * 1024`) são gravadas por SHA-256 em `$NOVIDIA_HOME/spill/<sha256>.txt` com preview head/tail de 4 KB | `desktop/crates/runtime/src/harness_features.rs`, `desktop/crates/lsp/src/spill.rs` |
| **Deadline por tool** | Enforcer de prazo por execução de ferramenta e por chamada MCP/job, evitando travamento do agent loop | `desktop/crates/runtime/src/timeout.rs`, `desktop/crates/mcp/src/client.rs`, `desktop/crates/jobs/src/registry.rs` |
| **Diffs por turno (`DiffRecorder`)** | Registro automático de diffs unificados compactos em mutações de arquivo, exposto via `/sessions/:id/diffs` e comando `/diff` | `desktop/crates/runtime/src/harness_features.rs`, `desktop/crates/host/src/server.rs` |
| **Pergunta lateral (`/btw`)** | Pergunta paralela sobre a sessão ativa sem poluir ou interromper o histórico principal (`POST /sessions/:id/btw`) | `desktop/crates/host/src/server.rs`, `cli/src/commands.ts` |
| **Hooks de ciclo de vida** | Hooks configuráveis em `$NOVIDIA_HOME/hooks.json` (`pre_tool` bloqueante, `post_tool` e `on_stop` com timeout e filtro por ferramenta) | `desktop/crates/runtime/src/harness_features.rs` |
| **Barramento SSE/WS global** | `/events` no `novidia-host` e hub unificado `/api/events` (SSE com replay `Last-Event-ID`) + `/api/ws` (WebSocket + PTY) | `desktop/crates/host/src/server.rs`, `src/backend-hub.ts` |
| **Cliente MCP completo** | JSON-RPC 2.0, handshake, transportes stdio/HTTP/SSE, supervisor com reconexão e registro agregado de tools | `desktop/crates/mcp` |
| **Subagentes & Workflow/Team** | Delegação hierárquica com controle de profundidade, grafo de fases/etapas (`workflow`) e lembrete de repetição (`guard-tools`) | `desktop/crates/subagent`, `desktop/crates/team`, `desktop/crates/workflow-tools`, `desktop/crates/guard-tools` |
| **Compactação de contexto** | Poda de resultados antigos e resumo via LLM ou fallback determinístico (`/compact`) | `desktop/crates/compaction`, `desktop/crates/agent/src/compaction.rs` |
| **Entregáveis (`deliverables`)** | Tools `present` e `workspace_changes` integradas ao painel de entregáveis (`/deliverables`) | `desktop/crates/deliverables`, `desktop/crates/runtime/src/deliverables.rs` |
| **Agendamentos (`schedules`)** | Scheduler nativo + tools `schedule_create/list/view/edit/cancel/run_now/history` e rotas `/schedules*` | `desktop/crates/schedule-tools`, `desktop/crates/runtime/src/schedule.rs` |
| **Programmatic Tool Calling (PTC)** | Lexer, parser e avaliador próprio em Rust para a tool `run_code` (sem dependência de Node) | `desktop/crates/ptc` |
| **Agent Client Protocol (ACP)** | Servidor JSON-RPC sobre stdio (`novidia acp`) e tipos no SDK | `desktop/crates/sdk/src/acp`, `desktop/crates/cli/src/main.rs` |
| **Modos e resumos de aprovação** | Modos dinâmicos `Normal`, `Accept Edits` e `YOLO` com `format_tool_natural_summary` | `desktop/crates/agent/src/approval.rs`, `desktop/crates/host/src/model.rs` |

## Itens restantes no roadmap / diferenças intencionais

| Item no original | Estado no Novidia | Observação |
| --- | --- | --- |
| **Worker remoto completo via SSH** | Parcial (blocos em `crates/lsp` e protocolo em `crates/remote`) | O protocolo remoto tipado (`/remote/call`, `/remote/events`) e primitivas SSH existem; a orquestração completa de workers remotos via SSH segue no roadmap |
| **Modo criador quente no Cordis** | Não implementado | O carregamento de plugins/bundles/patches ocorre na inicialização do runtime sem hot-reload interativo de código de plugin em execução |
| **Renderização de documentos Office** | Não implementado | O navegador de arquivos e preview do app gpUI foca texto/código (até 1 MiB); visualizadores dedicados para `.docx`/`.xlsx`/`.pdf` ficam para etapas futuras |
| **Paridade item a item com `packages/experimental`** | Não aplicável | Os módulos experimentais do repositório de referência não são replicados em bloco; apenas capacidades utilizadas pelo harness são portadas |
