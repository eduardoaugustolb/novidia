# Security policy

<sub><b>English</b> · <a href="SECURITY.pt-BR.md">Português (BR)</a></sub>

## Supported versions

The `main` branch receives the security fixes. There are no published stable versions and no guaranteed support for previous versions.

## How to report a vulnerability

Do not open public issues to report vulnerabilities. Use the **Report a vulnerability** feature on the repository's **Security** tab to create a private report through a GitHub Security Advisory.

Include, when possible:

- Description of the problem and its impact.
- Affected version or commit.
- Minimal steps to reproduce.
- Expected behavior and observed behavior.
- Suggested mitigation, if any.

Remove cookies, tokens, private prompts and personal data from the examples. Do not send the Chromium profile.

The maintainer will analyze the report, confirm receipt when possible and inform the next steps. There is no contractual response deadline or financial reward.

## Scope

Especially relevant to this project:

- Exposure of cookies, tokens or other session data.
- Unauthorized remote access to the local proxy.
- Leakage of prompts, responses or diagnostic captures.
- Code execution or navigation outside the required domains.
- Failures that allow bypassing concurrency limits and causing unauthorized use.

## Safe use

- Keep the server restricted to `127.0.0.1` and do not expose it to the internet.
- Protect the state directory and never include it in commits.
- Review diagnostic captures before sharing them.
- Use only accounts and sessions you are authorized to use.
- Keep Bun, Chromium, Playwright and the dependencies up to date.

## Disclosure

Wait for the analysis and the availability of a fix before disclosing technical details that could facilitate exploitation.
