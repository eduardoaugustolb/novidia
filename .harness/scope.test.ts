import { expect, test } from "bun:test";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

test("valida staged, histórico e tamanho agregado do PR", () => {
  const cwd = mkdtempSync(join(tmpdir(), "nvidia-quality-"));
  const scopeConfig = join(cwd, "scope.json");
  writeFileSync(scopeConfig, JSON.stringify({ maxFiles: 25, maxLines: 500, maxCommits: 8 }));
  const run = (...args: string[]) =>
    Bun.spawnSync(args, { cwd, stderr: "pipe", env: { ...process.env, SCOPE_CONFIG: scopeConfig } });
  const git = (...args: string[]) => {
    const result = run("git", ...args);
    if (result.exitCode !== 0) throw new Error(result.stderr.toString());
  };
  const gate = (...args: string[]) => run("bun", join(import.meta.dir, "scope.ts"), ...args);
  const write = (name: string, contents: string) => writeFileSync(join(cwd, name), contents);

  try {
    git("init", "-q");
    git("config", "user.email", "quality@example.invalid");
    git("config", "user.name", "Quality");
    git("config", "commit.gpgsign", "false");
    git("config", "core.hooksPath", join(cwd, "hooks"));
    git("commit", "--allow-empty", "-m", "chore: base");
    git("branch", "base");

    write("mensagem", "mensagem sem tipo\n");
    expect(gate("message", "mensagem").exitCode).toBe(1);
    write("mensagem", "fix(proxy): preserva o cancelamento\n");
    expect(gate("message", "mensagem").exitCode).toBe(0);

    write(".env.local", "EXAMPLE=placeholder\n");
    git("add", ".env.local");
    expect(gate("staged").exitCode).toBe(1);
    git("restore", "--staged", ".env.local");

    write("primeiro.ts", "// linha\n".repeat(300));
    git("add", "primeiro.ts");
    expect(gate("staged").exitCode).toBe(0);
    git("commit", "-m", "feat: primeira entrega");
    expect(gate("range", "base", "HEAD").exitCode).toBe(0);

    write("segundo.ts", "// linha\n".repeat(300));
    git("add", "segundo.ts");
    expect(gate("staged").exitCode).toBe(0);
    git("commit", "-m", "test: segunda entrega");
    const result = gate("range", "base", "HEAD");
    expect(result.exitCode).toBe(1);
    expect(result.stdout.toString()).toContain("600/500 linhas");
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});
