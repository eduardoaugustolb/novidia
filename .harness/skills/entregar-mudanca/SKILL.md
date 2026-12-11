---
name: entregar-mudanca
description: Implemente uma mudança na aplicação e comprove o comportamento na entrada usada pelos clientes.
---

1. Confirme o comportamento atual e a mudança esperada na CLI, nas rotas ou no dashboard. Localize consumidores e fixtures do contrato afetado em `backend-rust/` (backend), `tui-rust/` (TUI) e `desktop/` (app gpUI).
2. Para rotas, prefira os pontos de injeção de `ProxyCore::build` (predict fake) e as fontes NVIDIA simuladas de `backend-rust/tests/http_test.rs`. Para interação com a página, siga os testes de Chromium real via CDP com páginas locais (`cdp_test.rs`, `shared_browser_test.rs`). Mantenha sessões e credenciais reais fora das fixtures.
3. Ao alterar streaming ou fallback, cubra cancelamento e o que acontece após o cliente receber o primeiro evento. Ao mudar persistência, verifique registros existentes (SQLite do dashboard, `storage-state.json`, `backend.json`). Em UI, valide o fluxo afetado com teclado.
4. Atualize exemplos e padrões junto com o contrato que mudou. Derive comandos da ajuda da CLI (`novidia-backend --help`) e confirme endpoints, valores padrão e persistência no código ou nos testes. Em privacidade, indique quais dados são gravados, onde ficam e quais trafegam pelo transporte. Registre mudanças observáveis no changelog.
5. Rode o teste focado (`cargo test --manifest-path backend-rust/Cargo.toml --test <nome>` ou o equivalente em `tui-rust/`) e depois `bun run quality`. Para mudanças só em documentação, rode `bun run quality:docs` e valide os exemplos alterados que puder executar.
