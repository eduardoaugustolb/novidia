# Convenções do workspace NOVIDIA Harness (Rust)

- O workspace vive em `desktop/`. Cada crate é dono de um diretório e **não
  altera arquivos de outro crate** (evita conflito entre agentes paralelos).
- Contratos entre crates estão em `desktop/ARCHITECTURE.md`. Se um contrato
  precisar mudar, documente a mudança no relatório final em vez de editar
  outro crate.
- Async: tokio em todos os crates; apenas `app` (gpUI/smol) usa a fronteira
  HTTP. Erros: `thiserror` em libs, `anyhow` em binários; sem `unwrap` em libs.
- Todo crate novo precisa de testes (`cargo test -p <crate>`) e compilar
  isoladamente (`cargo check -p <crate>`).
- Style: segue Rustfmt (`cargo fmt`) e Clippy razoável. Código e nomes em
  inglês; comentários e strings de UI em português do Brasil.
- Não usar `sleep` em testes; use tokio::time::pause quando possível.
- O clone de referência do harness original está em `/tmp/dsh-research`
  (read-only). Portar a semântica, não copiar TypeScript literalmente.
