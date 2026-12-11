# Contributing guide

<sub><b>English</b> · <a href="CONTRIBUTING.pt-BR.md">Português (BR)</a></sub>

Thank you for contributing to **Novidia**. Before you start, read the [Code of conduct](CODE_OF_CONDUCT.md).

## How to contribute

You can report failures, propose improvements, improve the documentation and submit code changes. For large changes, open an issue first explaining the problem, the proposed solution and the possible impacts.

Do not send cookies, tokens, Chromium profiles, captures with personal data or private conversation content.

## Setting up the environment

Requirements:

- Bun 1.4.2, the same version used in CI.
- Rust 1.85+ (edition 2024) to build and test the workspace in `desktop/`.
- Chromium installed on the system or through Playwright.
- Authorized access to the [NVIDIA Playground](https://build.nvidia.com/) for integration tests.

Installation:

```sh
git clone https://github.com/eduardoaugustolb/novidia.git
cd novidia
bun install --frozen-lockfile
bunx --bun playwright install chromium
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

For desktop changes, also follow `desktop/AGENTS.md` and report the Rust checks for the affected crates in the PR. The Bun workflow covers the CLI, the unified proxy/backend and the dashboard.

## Documentation

English is the default language for the README and the guides in `docs/`. Every English document keeps a faithful Brazilian Portuguese translation next to it as `<name>.pt-BR.md` (for example, `docs/architecture.pt-BR.md`), with a language switcher under the title. A change to one language must update the other in the same pull request, keeping commands, paths, endpoints, tables and code blocks identical.

## Code organization

- `backend/cli.ts` parses commands and assembles the backend/proxy (`bun run backend`, `bun run novidia`, `bun run playground`). `backend/playground/session.ts` manages profiles, login and the worker. Interaction with the page lives in `backend/playground/page.ts`.
- `backend/http.ts` registers HTTP/dashboard routes and integrates `backend/backend-hub.ts` (unified local hub, SSE `/api/events`, WebSocket `/api/ws` and the bridge to the Rust host). `backend/models.ts` defines the models accepted by the CLI, by the transports and by the vision system.
- `backend/proxy/protocol.ts` translates OpenAI and Anthropic requests and responses. `backend/proxy/orchestrator.ts` implements the **Smart Waiter** and failover through EWMA/circuit-breaker. `backend/proxy/generation.ts` runs generations and retries, `backend/proxy/gate.ts` controls the queue per account and `backend/proxy/flights.ts` shares generations between identical requests.
- `backend/proxy/transports/` contains the Playground and NVIDIA API clients. Both deliver incremental events defined in `backend/proxy/types.ts`. Key synchronization lives in `backend/proxy/keys.ts`.
- `tui/src/` contains the interactive TUI CLI in TypeScript (`bun run cli`), with a backend client, `/slash` commands and keyboard shortcuts.
- `desktop/` contains the Rust workspace (`crates/*` harness + native gpUI application in `desktop/app`).

To test the HTTP flow, inject a generator into `createHandler` or provide a test NVIDIA source, as in `tests/account-pool.test.ts`. Page interaction tests use Chromium with simulated responses, as in `tests/streaming.test.ts`.

## Style

- Use TypeScript and native ECMAScript modules.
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

The pre-commit hook checks the index and the commit-msg hook checks the subject. CI checks each commit and the aggregated PR diff, in addition to running the application gate. The default budget is **25 files and 500 added or removed lines** per commit and per PR, and **8 commits** per PR. Both lockfiles count as files. Binaries count as files.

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
