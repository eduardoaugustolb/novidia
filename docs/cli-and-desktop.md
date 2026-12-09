# CLI Interativa TUI, Desktop gpUI e Integração IDE

O Novidia oferece três interfaces locais conectadas ao mesmo backend em `http://127.0.0.1:8788`: a **CLI interativa TUI** em TypeScript (`bun run cli`), o **App Desktop nativo em Rust/gpUI** (`novidia-app`) e o **launcher Rust `novidia`** com suporte a ACP para IDEs.

## CLI Interativa TUI (`novidia` / `bun run cli`)

Inspirada na experiência de terminal do `MoonshotAI/kimi-code`, a CLI (`cli/src/`) oferece um editor multi-linha, detecção de paste-burst, cards estruturados de tool calls/results, diffs por turno e sincronização em tempo real com o backend. Se instalada via [`install-cli.sh`](../install-cli.sh), use diretamente o comando global `novidia` (ou `novidia-backend` para gerenciar/autenticar o backend compartilhado).

### Opções de linha de comando

```sh
bun run cli [opções]
bun run cli --prompt "Explique src/backend-hub.ts" --model orchestrator
```

| Flag | Descrição |
| --- | --- |
| `-p, --prompt <texto>` | Executa um único prompt em modo não interativo e encerra |
| `-m, --model <id>` | Modelo ou alias: `orchestrator`, `glm`, `minimax`, `inkling`, `kimi` |
| `--mode <modo>` | Modo de aprovação inicial: `normal`, `accept_edits` ou `yolo` |
| `-s, --session <id>` | Conecta a uma sessão existente pelo ID |
| `-r, --resume` | Retoma a sessão mais recente do diretório atual |
| `--backend <url>` | Conecta a uma URL específica do backend (padrão `http://127.0.0.1:8788`) |
| `--no-spawn` | Falha em vez de iniciar o backend local automaticamente |
| `-h, --help` / `-v, --version` | Exibe ajuda ou versão |

### Atalhos de teclado

| Tecla | Ação |
| --- | --- |
| `Shift+Tab` | Alterna o modo de aprovação (`Normal` → `Accept Edits` → `YOLO`) |
| `Ctrl+M` | Abre o seletor interativo de modelos |
| `Ctrl+C` | Cancela o turno ativo (pressione novamente ou quando ocioso para sair) |
| `Ctrl+L` | Redesenha a tela |
| `Shift+Enter` / `Alt+Enter` / `Ctrl+J` | Insere quebra de linha no prompt |
| `Tab` | Autocompleta comandos `/slash` |

### Comandos `/slash`

| Comando | Aliases | Finalidade |
| --- | --- | --- |
| `/new [título]` | — | Cria uma nova sessão no workspace atual |
| `/sessions [id]` | `/session` | Lista sessões do workspace ou troca para a sessão informada |
| `/model [id]` | `/m` | Troca o modelo ativo ou abre o seletor |
| `/mode [normal\|accept_edits\|yolo]` | `/approval` | Exibe ou altera o modo de aprovação de ferramentas |
| `/btw <pergunta>` | — | Faz uma pergunta lateral sem interromper a sessão principal |
| `/plan [on\|off\|tarefa]` | — | Alterna modo planejamento ou solicita um plano de implementação |
| `/compact` | — | Compacta o histórico de conversa da sessão |
| `/diff` | — | Mostra os diffs de arquivos gravados na sessão atual |
| `/backend` | `/status` | Inspeciona o estado do backend compartilhado e do orquestrador |
| `/update [apply]` | — | Verifica ou aplica atualização da CLI/backend via GitHub Releases |
| `/help` | `/h`, `/?` | Lista comandos `/slash` e atalhos |
| `/quit` | `/exit`, `/q` | Encerra a CLI |

## App Desktop Nativo (`desktop/app`, gpUI)

Construído em Rust com **gpUI** (sem Electron, sem navegador embutido) seguindo a estética **Warm Obsidian** (`#11100F` com acento creme `#F2E4CB`) e variante clara **Warm Parchment** (`#FAF7F2`):

- **Barra lateral de pastas de projeto:** gerencia múltiplos diretórios de workspace salvos em `~/.novidia/projects.json` e sincronizados em tempo real via `/api/projects`. Permite alternar rapidamente entre projetos e manter sessões agrupadas por pasta.
- **Aprovações em linguagem natural:** cada chamada pendente exibe título legível, descrição em linguagem natural (`format_tool_natural_summary`), alvo afetado, nível de risco (`read`, `edit`, `command`, `destructive`) e estatísticas de diff, com opções **Aprovar**, **Permitir na sessão** e **Negar**.
- **Modos de aprovação sincronizados:** pill interativa no compositor para alternar entre **Normal** (pergunta em mutações/comandos), **Accept Edits** (aprova edições de arquivo automaticamente, mantendo confirmação para shell/remoção) e **YOLO** (execução automática), sincronizada via `/api/approval-mode` com a CLI.
- **Terminal PTY integrado:** instâncias PTY reais (`novidia-terminal`, até 8 por host) com suporte a redimensionamento, entrada contínua e streaming de saída.
- **Heatmap de atividade estilo GitHub:** grade de `53×7` semanas na aba **Atividade**, com alternância entre **Gerações** e **Tokens**, seleção interativa de dia e escala de intensidade em 5 níveis.
- **Ferramentas do workspace e contexto:** DockKit com navegador real de arquivos, visão **Trajetória**, medidor de uso da janela (`ContextMeter`), popups instantâneos `/` e `@`, renderizador nativo de Markdown e blocos `<think>` colapsáveis, além das abas de monitoramento do proxy NVIDIA.

## Binário `novidia` e Integração IDE (ACP)

O binário Rust `novidia` (`desktop/crates/cli`) expõe subcomandos diretos e o **Agent Client Protocol (ACP)** via JSON-RPC sobre `stdin`/`stdout` para editores e IDEs compatíveis:

```sh
novidia acp [--profile <nome>] [--model <id>] [--base-url <url>]
```

Métodos suportados no loop ACP (`desktop/crates/cli/src/main.rs` + `desktop/crates/sdk/src/acp/`): `initialize`, `authenticate`, `session/new`, `session/list`, `session/resume`, `session/prompt`, `session/cancel`, `session/close` e notificações `session/update`.
