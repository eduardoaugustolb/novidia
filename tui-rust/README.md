# tui-rust — TUI Novidia em Rust

A CLI/TUI interativa do Novidia em Rust (baseada na `pi-tui` do projeto pi).
Port completo da antiga TUI TypeScript em `tui/`, que foi removida — esta é
agora a única CLI e o padrão de produção. O backend continua sendo o mesmo
serviço HTTP+SSE do `backend-rust/`.

Objetivo: paridade visual e de teclado com a TUI em TypeScript — mesmo layout
em alt-screen, viewport com scroll e busca, editor multilinha, seletores,
paleta/tema e os mesmos comandos de barra.

## Como rodar

```sh
cargo run --manifest-path tui-rust/Cargo.toml
cargo test --manifest-path tui-rust/Cargo.toml
```

## Mapa TS → Rust

| TypeScript (`tui/src/`) | Rust (`tui-rust/src/`) |
| --- | --- |
| `index.ts` (antigo `tui/src/`) | `main.rs` + `cli.rs` |
| `tui.ts` | `app.rs` |
| `home.ts` | `home.rs` |
| `commands.ts` | `commands.rs` |
| `format.ts` | `format.rs` |
| `palette.ts` | `palette.rs` |
| `backend-client.ts` | `backend_client.rs` |
| `workspace-preferences.ts` | `workspace_preferences.rs` |
| `clipboard.ts` | `clipboard.rs` |
| `update.ts` | `update.rs` |
| `pi-tui/*` | `pi_tui/*` |
| `pi-tui/components/*` | `pi_tui/components/*` |

## Estado da paridade

Ver `PARITY.md` nesta pasta: cada módulo lista o que já é idêntico ao TS, o
que é parcial e o que ainda falta. Nada é dado como idêntico sem teste.
