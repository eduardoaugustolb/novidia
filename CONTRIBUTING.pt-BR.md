# Guia de contribuição

<sub><a href="CONTRIBUTING.md">English</a> · <b>Português (BR)</b></sub>

Obrigado por contribuir com o **Ivvo**. Antes de começar, leia o [Código de conduta](CODE_OF_CONDUCT.pt-BR.md).

## Como contribuir

Você pode relatar falhas, propor melhorias, aprimorar a documentação e enviar alterações de código. Para mudanças grandes, abra primeiro uma issue explicando o problema, a solução proposta e os possíveis impactos.

Não envie cookies, tokens, perfis do Chromium, capturas com dados pessoais ou conteúdo privado de conversas.

## Preparação do ambiente

Requisitos:

- Rust 1.85+ (edition 2024) para compilar e testar `backend/`, `tui/` e o workspace em `desktop/`.
- Bun 1.4.2, a mesma versão usada no CI (build do dashboard e scripts `bun run`).
- Chromium instalado no sistema ou pelo Playwright.
- Acesso autorizado ao [NVIDIA Playground](https://build.nvidia.com/) para testes de integração.

Instalação:

```sh
git clone https://github.com/eduardoaugustolb/ivvo.git
cd ivvo
bun install --frozen-lockfile
bunx --bun playwright install chromium
cargo build --manifest-path backend/Cargo.toml
cargo build --manifest-path tui/Cargo.toml
```

## Fluxo de trabalho

1. Crie uma branch a partir de `main` atualizada. Use um fork quando não tiver acesso de escrita.
2. Faça alterações pequenas e focadas em um único objetivo.
3. Adicione ou atualize testes quando alterar comportamento.
4. Atualize a documentação afetada e registre mudanças relevantes no changelog.
5. Execute os testes antes de abrir o pull request.
6. Preencha o modelo de pull request e descreva claramente como validou a alteração.

## Testes

Execute o mesmo gate do CI, que verifica a documentação, valida o harness, roda os testes da aplicação e compila o dashboard:

```sh
bun run quality
```

Testes que exigem uma sessão real devem ser identificados no pull request. Não inclua credenciais nem dados de sessão nos testes.

Em mudanças só de documentação, rode `bun run quality:docs`. O gate confere destinos de links locais para arquivos, nomes de scripts Bun e metadados das skills. Confira manualmente opções de CLI, destinos externos, âncoras, padrões e alegações de privacidade. Liste no PR os exemplos executados e os que dependem de login ou de outro ambiente.

Use o [README.pt-BR.md](README.pt-BR.md) para visão geral e os guias em [docs/](docs/architecture.pt-BR.md) para detalhes técnicos, o [CHANGELOG.pt-BR.md](CHANGELOG.pt-BR.md) para mudanças perceptíveis e o `AGENTS.md` para regras aplicáveis ao trabalho no repositório. Mantenha os passos especializados nas skills e cite a regra compartilhada em seu arquivo de origem.

Para mudanças no desktop, siga também `desktop/AGENTS.md` e informe no PR os checks Rust dos crates afetados. O gate `bun run quality` cobre os docs, os testes do harness, os testes Rust do backend/TUI e o build do dashboard; o CI tem ainda o workflow dedicado de módulos Rust (`.github/workflows/rust.yml`).

## Documentação

O inglês é o idioma padrão do README e dos guias em `docs/`. Todo documento em inglês mantém ao lado uma tradução fiel em pt-BR como `<nome>.pt-BR.md` (por exemplo, `docs/architecture.pt-BR.md`), com um seletor de idioma abaixo do título. Uma mudança em um idioma deve atualizar o outro no mesmo pull request, mantendo comandos, caminhos, endpoints, tabelas e blocos de código idênticos.

## Organização do código

- `backend/src/cli.rs` interpreta comandos e monta o backend/proxy (`bun run backend`, `bun run ivvo`, `bun run playground` — todos scripts cargo). `backend/src/playground/session.rs` gerencia perfis, login e o worker. A interação com a página fica em `backend/src/playground/page.rs` via CDP.
- `backend/src/http/` registra rotas HTTP/dashboard e integra `backend/src/backend_hub/` (hub local unificado, SSE `/api/events`, WebSocket `/api/ws` e ponte com o host Rust). `backend/src/models.rs` define os modelos aceitos pela CLI, pelos transportes e pelo sistema de visão.
- `backend/src/proxy/protocol/` traduz as requisições e respostas OpenAI e Anthropic. `backend/src/proxy/orchestrator/` implementa o **Garçom Inteligente** e failover por EWMA/circuit-breaker. `backend/src/proxy/generation.rs` executa gerações e retentativas, `backend/src/proxy/gate.rs` controla a fila por conta e `backend/src/proxy/flights.rs` compartilha gerações entre pedidos idênticos.
- `backend/src/proxy/transports/` contém os clientes do Playground e da API NVIDIA. Ambos entregam eventos incrementais definidos em `backend/src/proxy/types.rs`. O sincronismo de chaves fica em `backend/src/proxy/keys.rs`.
- `tui/src/` contém a CLI interativa TUI em Rust (`bun run cli`), com cliente de backend, comandos `/slash` e atalhos de teclado. Ver `tui/PARITY.md` para o registro do port.
- `desktop/` contém o workspace Rust (harness `crates/*` + aplicativo nativo gpUI em `desktop/app`).

Para testar o fluxo HTTP, injete uma função predict falsa em `ProxyCore::build` ou forneça uma fonte NVIDIA de teste, como em `backend/tests/http_test.rs`. Os testes de interação com a página usam Chromium real via CDP com páginas locais, como em `backend/tests/cdp_test.rs` e `backend/tests/shared_browser_test.rs`.

## Estilo

- Use Rust seguindo o layout de módulos existente (um arquivo por responsabilidade, núcleo/portas/adaptadores hexagonal em `backend/`); TypeScript permanece apenas no frontend do dashboard, nos gates do harness e nos scripts de release.
- Siga os nomes, a organização e os padrões já presentes no código.
- Evite dependências novas quando a implementação atual for suficiente.
- Prefira mensagens de erro claras e acionáveis.
- Não altere formatação de arquivos que não fazem parte da mudança.

## Commits e pull requests

Use Conventional Commits, por exemplo `fix(proxy): libera a fila ao cancelar`. Cada commit deve representar uma mudança explicável e incluir os testes pertinentes. O assunto pode ter até 100 caracteres.

Ative os hooks versionados em cada clone. Se já usar `core.hooksPath`, integre os dois comandos dos hooks ao fluxo existente.

```sh
git config --local core.hooksPath .harness/hooks
```

O `pre-commit` verifica o índice, o `prepare-commit-msg` adiciona `Co-authored-by: Ivvo <ivvo@eduardoaugusto.work>` (configurável via `IVVO_COAUTHOR_*` / `IVVO_NO_COAUTHOR=1`) e o `commit-msg` garante o trailer de coautoria em commits interativos e valida o assunto Conventional Commits. O CI verifica cada commit e o diff agregado do PR, além de rodar o gate da aplicação. O orçamento padrão é de **25 arquivos e 500 linhas adicionadas ou removidas** por commit e por PR, e **8 commits** por PR. Os dois lockfiles contam como arquivos. Binários contam como arquivos.

Os limites são lidos de `.harness/scope.json`. O arquivo atual registra o **orçamento de pouso** da entrega do runtime desktop Rust (500 arquivos e 120.000 linhas por PR, 8 commits por PR): ele existe para acomodar o pouso inicial e deve ser reapertado para o padrão em PR seguinte, assim que a `main` absorver o desktop.

Divida mudanças grandes por comportamento verificável. Quando houver dependências, abra PRs empilhados, indique a ordem e ajuste a base após o merge anterior. Separe renomes ou movimentações grandes da mudança de comportamento quando isso facilitar a revisão. O gate conta renomes como remoção e adição.

```sh
git fetch origin
bun run quality:scope origin/main HEAD
```

Para PR empilhado, passe a base real no lugar de `origin/main`. Cada PR deve documentar o comportamento esperado, os checks executados e os riscos relevantes. Relacione a issue quando houver.

Mantenha `main` protegida com PR obrigatório e o check **Qualidade da aplicação** obrigatório. Para squash merge, use no título final um assunto Conventional Commits. Publique releases com tags anotadas `vMAJOR.MINOR.PATCH` a partir de `main`, vinculadas à entrada de `CHANGELOG.md`. Use major para quebra de compatibilidade, minor para funcionalidade compatível e patch para correções.

## Relatos de segurança

Não abra issues públicas para vulnerabilidades. Siga as orientações em [SECURITY.pt-BR.md](SECURITY.pt-BR.md).
