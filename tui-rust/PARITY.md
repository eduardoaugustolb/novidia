# Paridade TS → Rust (`tui/` → `tui-rust/`)

Registro histórico do port: a TUI TypeScript foi removida e esta implementação
Rust é o padrão. Estado por módulo. “Idêntico” = mesmo comportamento observável
(telas, teclas, strings e protocolo) com teste cobrindo; “Parcial” = núcleo
igual com diferenças listadas; “Ausente” = não portado (com motivo).

## Evidência de verificação

- `cargo test` em `tui-rust/`: 79 testes unitários + 6 de integração
  (renderização da home, editor/submit/kill-yank, hints, CLI `--help`/`--version`
  do binário, cards/formatters, parser SSE, keybindings, stdin buffer).
- Comparação visual lado a lado via PTY (100×30, pyte) dirigindo TS e Rust com
  as mesmas teclas (`--model glm` nos dois):
  - home, digitação, Ctrl+W, `/help` e model picker: **telas idênticas**;
  - saída (after-exit): mesmo conteúdo despejado no scrollback, com offset de
    2 linhas (ver Desvios) e UUIDs de sessão distintos (esperado).

## Módulos do app (`tui/src/`)

| TS | Rust | Estado |
| --- | --- | --- |
| `index.ts` | `src/cli.rs` + `src/main.rs` | Idêntico (help diverge só na linha de uso: nome do binário) |
| `tui.ts` (caminho pi) | `src/app.rs` | Idêntico nas telas/teclas verificadas; ver Desvios |
| `tui.ts` (legado raw) | `src/legacy.rs` | Parcial: `MultilineInputState` + `parseTerminalKey` portados e testados; `drawPrompt` não (inalcançável no caminho pi, exceto picker de modelo, reproduzido em `app.rs`) |
| `home.ts` | `src/home.rs` | Idêntico (arte braille extraída literal do TS) |
| `commands.ts` | `src/commands.rs` | Idêntico (strings literais, incl. templates PT-BR de `/goal`) |
| `format.ts` | `src/format.rs` | Idêntico (cards, approval, diffs, Markdown) |
| `palette.ts` | `src/palette.rs` | Idêntico |
| `backend-client.ts` | `src/backend_client.rs` | Idêntico em endpoints/payloads/SSE; HTTP bloqueante (ureq) em vez de fetch assíncrono |
| `workspace-preferences.ts` | `src/workspace_preferences.rs` | Parcial: schema/valores/escrita atômica iguais; **nome do arquivo difere** (ver Desvios) |
| `clipboard.ts` | `src/clipboard.rs` | Parcial: wl-paste/xclip iguais; fallback nativo do pi-tui não portado (retorna `None`) |
| `update.ts` | `src/update.rs` | Parcial: status/apply do backend idênticos; check do GitHub idêntico; self-update baixa o asset `novidia-cli-<tag>-x86_64.tar.gz` e substitui o binário (sem cargo na máquina do usuário) |

## Biblioteca `pi-tui` (`tui/src/pi-tui/`)

| TS | Rust | Estado |
| --- | --- | --- |
| `tui.ts` (base, Container, foco, overlays) | `pi_tui/tui.rs` | Idêntico em comportamento; foco por id numérico e callbacks por `Rc<RefCell<..>>` por limitação do Rust |
| `tui-alt-screen.ts` | `pi_tui/tui_alt_screen.rs` | Idêntico nas telas verificadas (viewport, busca, mouse, seleção, scrollbar, indicador, flashes); upload Kitty sem LRU (reenvia linhas alteradas) |
| `tui-main-screen.ts` | `pi_tui/tui_main_screen.rs` | Idêntico na lógica de diff/full-render; writer limitado a 1 MiB portado |
| `terminal.ts` | `pi_tui/terminal.rs` | Idêntico (raw, bracketed paste, negociação Kitty; resize por polling de tamanho) |
| `keys.ts` / `keybindings.ts` | `pi_tui/keys.rs` / `keybindings.rs` | Idêntico (47 ações, parse/match, kitty CSI-u, modifyOtherKeys, legado) |
| `stdin-buffer.ts` | `pi_tui/stdin_buffer.rs` | Idêntico (fatiamento, paste, headers de reply, timeouts, supressão de duplicata) |
| `utils.ts` | `pi_tui/utils.rs` | Idêntico nos casos cobertos; largura de grafemas via `unicode-width` (divergências possíveis em clusters exóticos/ZWJ) |
| `colors.ts` / `oklab.ts` | `pi_tui/colors.rs` / `oklab.rs` | Hex/oklch exatos; **okhsl aproximado** (app só usa hex truecolor) |
| `components/*` | `pi_tui/components/*` | Idêntico (editor, input, select/settings list, box, stacks, scroll-view, loader, image…) |
| `layout.ts` / `layout-node.ts` | `pi_tui/layout.rs` | Parcial: pintura/alocação/scrollbar para a árvore do app; efeitos executam após cada passada (sem reuso de cache), saída idêntica |
| `autocomplete.ts` | `pi_tui/autocomplete.rs` | Idêntico (slash, `$skill`, `@` via fd ou listagem síncrona, paths); pedidos síncronos com debounce preservado via tick |
| `terminal-image.ts` | `pi_tui/terminal_image.rs` | Idêntico (Kitty/iTerm2, dimensões PNG/JPEG/GIF/WebP, fallback) |
| `alt-screen-search.ts` | `pi_tui/alt_screen_search.rs` | Idêntico (corpus, spans multilinha, highlights, navegação) |
| `fuzzy.ts`, `word-navigation.ts`, `kill-ring.ts`, `undo-stack.ts`, `paste-burst.ts`, `wheel-scroll.ts`, `animation-frame.ts` | mesmo nome em `pi_tui/` | Idêntico (animation-frame dirigido pelo loop principal) |
| `terminal-colors.ts` | `pi_tui/terminal_colors.rs` | Idêntico (parse OSC 10/11/4 e DEC 997) |
| `program-status.ts` / `program-resume.ts` | `pi_tui/program_status.rs` / `program_resume.rs` | Idêntico (OSC 7501/7577 com mac SHA-256) |
| `editor-component.ts` | `pi_tui/editor_component.rs` | Trait espelhada; app usa o tipo concreto `Editor` |
| `latex.ts` | — | **Ausente**: não usado pelo app (só exportado); renderização LaTeX→Unicode não portada |
| `native-platform.ts` / `native-module-path.ts` / `native-modifiers.ts` | — | **Ausente**: helpers de plataforma do runtime Node/Bun sem equivalente (clipboard nativo incluso) |

## Desvios conhecidos

1. **`workspace-preferences` (nome de arquivo)**: o TS nomeia com
   `Bun.hash(workspace)`; o algoritmo do Bun não foi reproduzido (testados
   wyhash final3 em várias sementes/formas, rapidhash, xxHash64 e FNV-1a
   contra o oráculo `Bun.hash` — nenhum casou). O Rust usa wyhash final3.
   Efeito: preferências gravadas por um binário não são lidas pelo outro
   (schema e valores são os mesmos; cada um grava o seu arquivo).
2. **Aviso de update**: o TS imprime com `console.log` durante o alt-screen
   (a linha cai onde o cursor estiver — timing-dependente e dessincroniza o
   diff). O Rust anexa ao transcript (posição consistente com o scroll).
   Mecanismo e delay (~300 ms) equivalentes.
3. **Dump de saída**: conteúdo idêntico ao TS; o scrollback final difere por
   2 linhas de offset (quantidade de `\r\n` durante a saída do alt-screen).
4. **Self-update da CLI**: ver tabela (`update.ts`) — via asset de release, sem compilação local.
5. **HTTP bloqueante**: chamadas ao backend travam o loop principal pelo
   tempo da resposta (loopback); o SSE roda em thread separada com
   reconexão/backoff iguais (300 ms → 5 s).
6. **Clipboard nativo**: sem `wl-paste`/`xclip` (ou fora do Linux) o Rust
   retorna `None` em vez do fallback nativo do pi-tui.
