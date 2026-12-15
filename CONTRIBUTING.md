# Contributing guide

<sub><b>English</b> · <a href="CONTRIBUTING.pt-BR.md">Português (BR)</a></sub>

Thank you for contributing to **Ivvo**. Before you start, read the [Code of conduct](CODE_OF_CONDUCT.md).

## How to contribute

You can report failures, propose improvements, improve the documentation and submit code changes. For large changes, open an issue first explaining the problem, the proposed solution and the possible impacts.

Do not send cookies, tokens, Chromium profiles, captures with personal data or private conversation content.

## Setting up the environment

Requirements:

- Rust 1.85+ (edition 2024) to build and test `backend/`, `tui/` and the workspace in `desktop/`.
- Bun 1.4.2, the same version used in CI (dashboard build and `bun run` scripts).
- Chromium installed on the system or through Playwright.
- Authorized access to the [NVIDIA Playground](https://build.nvidia.com/) for integration tests.

Installation:

```sh
git clone https://github.com/eduardoaugustolb/ivvo.git
cd ivvo
bun install --frozen-lockfile
bunx --bun playwright install chromium
cargo build --manifest-path backend/Cargo.toml
cargo build --manifest-path tui/Cargo.toml
```

## Workflow

1. Create a branch from an up-to-date `main`. Use a fork when you do not have write access.
2. Make small changes focused on a single goal.
3. Add or update tests when you change behavior.
4. Update the affected documentation and record relevant changes in the changelog.
5. Run the tests before opening the pull request.
6. Fill in the pull request template and clearly describe how you validated the change.

## Tests

Run the same gate as CI, which checks the documentation, validates the harness, runs the application tests and builds the dashboard:

```sh
bun run quality
```

Tests that require a real session must be identified in the pull request. Do not include credentials or session data in the tests.

For documentation-only changes, run `bun run quality:docs`. The gate checks local link destinations for files, Bun script names and skill metadata. Manually check CLI options, external destinations, anchors, defaults and privacy claims. List in the PR the examples you ran and the ones that depend on a login or another environment.

Use [README.md](README.md) for an overview and the guides in [docs/](docs/architecture.md) for technical details, [CHANGELOG.md](CHANGELOG.md) for noticeable changes and `AGENTS.md` for the rules that apply to work in the repository. Keep specialized steps in the skills and cite the shared rule in its source file.

For desktop changes, also follow `desktop/AGENTS.md` and report the Rust checks for the affected crates in the PR. The `bun run quality` gate covers the docs, the harness tests, the Rust backend/TUI tests and the dashboard build; CI also has the dedicated Rust modules workflow (`.github/workflows/rust.yml`).

## Documentation

English is the default language for the README and the guides in `docs/`. Every English document keeps a faithful Brazilian Portuguese translation next to it as `<name>.pt-BR.md` (for example, `docs/architecture.pt-BR.md`), with a language switcher under the title. A change to one language must update the other in the same pull request, keeping commands, paths, endpoints, tables and code blocks identical.

## Code organization

- `backend/src/cli.rs` parses commands and assembles the backend/proxy (`bun run backend`, `bun run ivvo`, `bun run playground` — all cargo scripts). `backend/src/playground/session.rs` manages profiles, login and the worker. Interaction with the page lives in `backend/src/playground/page.rs` over CDP.
- `backend/src/http/` registers HTTP/dashboard routes and integrates `backend/src/backend_hub/` (unified local hub, SSE `/api/events`, WebSocket `/api/ws` and the bridge to the Rust host). `backend/src/models.rs` defines the models accepted by the CLI, by the transports and by the vision system.
- `backend/src/proxy/protocol/` translates OpenAI and Anthropic requests and responses. `backend/src/proxy/orchestrator/` implements the **Smart Waiter** and failover through EWMA/circuit-breaker. `backend/src/proxy/generation.rs` runs generations and retries, `backend/src/proxy/gate.rs` controls the queue per account and `backend/src/proxy/flights.rs` shares generations between identical requests.
- `backend/src/proxy/transports/` contains the Playground and NVIDIA API clients. Both deliver incremental events defined in `backend/src/proxy/types.rs`. Key synchronization lives in `backend/src/proxy/keys.rs`.
- `tui/src/` contains the interactive TUI CLI in Rust (`bun run cli`), with a backend client, `/slash` commands and keyboard shortcuts. See `tui/PARITY.md` for the porting record.
- `desktop/` contains the Rust workspace (`crates/*` harness + native gpUI application in `desktop/app`).

To test the HTTP flow, inject a fake predict function into `ProxyCore::build` or provide a test NVIDIA source, as in `backend/tests/http_test.rs`. Page interaction tests use a real Chromium over CDP with local pages, as in `backend/tests/cdp_test.rs` and `backend/tests/shared_browser_test.rs`.

## Style

- Use Rust following the existing module layout (one file per responsibility, hexagonal core/ports/adapters in `backend/`); TypeScript remains only for the dashboard frontend, the harness gates and the release scripts.
- Follow the names, organization and patterns already present in the code.
- Avoid new dependencies when the current implementation is sufficient.
- Prefer clear and actionable error messages.
- Do not change the formatting of files that are not part of the change.

## Commits and pull requests

Use Conventional Commits, for example `fix(proxy): release the queue on cancel`. Each commit must represent an explainable change and include the relevant tests. The subject may have up to 100 characters.

Enable the versioned hooks in every clone. If you already use `core.hooksPath`, integrate the two hook commands into your existing flow.

```sh
git config --local core.hooksPath .harness/hooks
```

The `pre-commit` hook checks the index, `prepare-commit-msg` attaches `Co-authored-by: Ivvo <ivvo@eduardoaugusto.work>` (configurable with `IVVO_COAUTHOR_*` / `IVVO_NO_COAUTHOR=1`), and `commit-msg` ensures the co-author trailer on interactive commits and checks the Conventional Commits subject. CI checks each commit and the aggregated PR diff, in addition to running the application gate. The default budget is **25 files and 500 added or removed lines** per commit and per PR, and **8 commits** per PR. Both lockfiles count as files. Binaries count as files.

The limits are read from `.harness/scope.json`. The current file records the **landing budget** for the Rust desktop runtime delivery (500 files and 120,000 lines per PR, 8 commits per PR): it exists to accommodate the initial landing and must be tightened back to the default in the following PR, as soon as `main` absorbs the desktop.

Split large changes by verifiable behavior. When there are dependencies, open stacked PRs, state the order and adjust the base after the previous merge. Separate large renames or moves from the behavior change when that makes review easier. The gate counts renames as a removal and an addition.

```sh
git fetch origin
bun run quality:scope origin/main HEAD
```

For a stacked PR, pass the real base instead of `origin/main`. Each PR must document the expected behavior, the checks that were run and the relevant risks. Link the issue when there is one.

Keep `main` protected: require a PR and the **Application quality** (`Qualidade da aplicação`) check. For squash merge, use a Conventional Commits subject as the final title. Publish releases with annotated tags `vMAJOR.MINOR.PATCH` from `main`, linked to the `CHANGELOG.md` entry. Use major for a breaking change, minor for compatible functionality and patch for fixes.

## Security reports

Do not open public issues for vulnerabilities. Follow the guidance in [SECURITY.md](SECURITY.md).
