import { expect, test } from "bun:test";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { applyIvvoCoauthor } from "./coauthor";

test("adiciona trailer em commit simples sem confundir prefixo de subject com trailer", () => {
  const input = "feat(cli): add coauthor hook\n";
  expect(applyIvvoCoauthor(input)).toBe(
    "feat(cli): add coauthor hook\n\nCo-authored-by: Ivvo <ivvo@eduardoaugusto.work>\n",
  );
});

test("adiciona trailer após corpo multiparágrafo", () => {
  const input = "fix(proxy): preserva cancelamento\n\nGarante liberação da fila.\n";
  expect(applyIvvoCoauthor(input)).toBe(
    "fix(proxy): preserva cancelamento\n\nGarante liberação da fila.\n\nCo-authored-by: Ivvo <ivvo@eduardoaugusto.work>\n",
  );
});

test("preserva outros trailers e adiciona Ivvo no mesmo bloco sem linha em branco extra", () => {
  const input = [
    "feat(runtime): sync sessions",
    "",
    "Body line.",
    "",
    "Signed-off-by: Eduardo Augusto <eduardo@example.com>",
    "Co-authored-by: Alice <alice@example.com>",
    "",
  ].join("\n");

  expect(applyIvvoCoauthor(input)).toBe([
    "feat(runtime): sync sessions",
    "",
    "Body line.",
    "",
    "Signed-off-by: Eduardo Augusto <eduardo@example.com>",
    "Co-authored-by: Alice <alice@example.com>",
    "Co-authored-by: Ivvo <ivvo@eduardoaugusto.work>",
    "",
  ].join("\n"));
});

test("atualiza coautor antigo de Ivvo/Novidia no lugar e deduplica", () => {
  const input = [
    "chore: rebrand",
    "",
    "Co-authored-by: Alice <alice@example.com>",
    "Co-authored-by: Novidia <bot@novidia.local>",
    "Co-authored-by: Ivvo <old@example.com>",
    "Signed-off-by: Eduardo Augusto <eduardo@example.com>",
    "",
  ].join("\n");

  const once = applyIvvoCoauthor(input);
  expect(once).toBe([
    "chore: rebrand",
    "",
    "Co-authored-by: Alice <alice@example.com>",
    "Co-authored-by: Ivvo <ivvo@eduardoaugusto.work>",
    "Signed-off-by: Eduardo Augusto <eduardo@example.com>",
    "",
  ].join("\n"));

  // Idempotência
  expect(applyIvvoCoauthor(once)).toBe(once);
});

test("modo replace substitui coautores existentes preservando outros trailers", () => {
  const input = [
    "feat: replace mode",
    "",
    "Co-authored-by: Alice <alice@example.com>",
    "Co-authored-by: Bob <bob@example.com>",
    "Signed-off-by: Eduardo Augusto <eduardo@example.com>",
    "",
  ].join("\n");

  expect(applyIvvoCoauthor(input, { mode: "replace" })).toBe([
    "feat: replace mode",
    "",
    "Co-authored-by: Ivvo <ivvo@eduardoaugusto.work>",
    "Signed-off-by: Eduardo Augusto <eduardo@example.com>",
    "",
  ].join("\n"));
});

test("preserva comentários # e bloco scissors sem duplicar ou corromper", () => {
  const input = [
    "feat(tui): polish footer",
    "",
    "# Please enter the commit message for your changes.",
    "# On branch main",
    "# ------------------------ >8 ------------------------",
    "# Do not modify or remove the line above.",
    "diff --git a/README.md b/README.md",
    "index 1111111..2222222 100644",
  ].join("\n");

  expect(applyIvvoCoauthor(input)).toBe([
    "feat(tui): polish footer",
    "",
    "Co-authored-by: Ivvo <ivvo@eduardoaugusto.work>",
    "",
    "# Please enter the commit message for your changes.",
    "# On branch main",
    "# ------------------------ >8 ------------------------",
    "# Do not modify or remove the line above.",
    "diff --git a/README.md b/README.md",
    "index 1111111..2222222 100644",
  ].join("\n"));
});

test("ignora mensagem vazia, apenas comentários, autosquash e opt-out", () => {
  const emptyTemplate = "\n# Please enter the commit message.\n# ------------------------ >8 ------------------------\ndiff --git a/x b/x\n";
  expect(applyIvvoCoauthor(emptyTemplate)).toBe(emptyTemplate);
  expect(applyIvvoCoauthor("   \n")).toBe("   \n");
  expect(applyIvvoCoauthor("fixup! feat: old\n")).toBe("fixup! feat: old\n");
  expect(applyIvvoCoauthor("squash! feat: old\n")).toBe("squash! feat: old\n");
  expect(applyIvvoCoauthor("amend! feat: old\n")).toBe("amend! feat: old\n");
  expect(applyIvvoCoauthor("feat: disabled\n", { disabled: true })).toBe("feat: disabled\n");
});

test("integração git: aplica prepare-commit-msg/commit-msg, evita duplicar no amend e mantém gate de mensagem", () => {
  const cwd = mkdtempSync(join(tmpdir(), "ivvo-coauthor-hook-"));
  try {
    mkdirSync(join(cwd, ".harness", "hooks"), { recursive: true });
    writeFileSync(join(cwd, ".harness", "coauthor.ts"), readFileSync(join(import.meta.dir, "coauthor.ts"), "utf8"));
    writeFileSync(join(cwd, ".harness", "scope.ts"), readFileSync(join(import.meta.dir, "scope.ts"), "utf8"));
    writeFileSync(join(cwd, ".harness", "scope.json"), JSON.stringify({ maxFiles: 25, maxLines: 500, maxCommits: 8 }));
    for (const hookName of ["pre-commit", "prepare-commit-msg", "commit-msg"]) {
      const target = join(cwd, ".harness", "hooks", hookName);
      writeFileSync(target, readFileSync(join(import.meta.dir, "hooks", hookName), "utf8"));
      chmodSync(target, 0o755);
    }

    const run = (cmd: string[], env: Record<string, string> = {}) =>
      Bun.spawnSync(cmd, { cwd, stderr: "pipe", stdout: "pipe", env: { ...process.env, ...env } });
    const git = (...args: string[]) => {
      const res = run(["git", ...args]);
      if (res.exitCode !== 0) {
        throw new Error(`git ${args.join(" ")} failed: ${res.stderr.toString()}`);
      }
      return res.stdout.toString();
    };

    git("init", "-q");
    git("config", "user.email", "eduardo@example.invalid");
    git("config", "user.name", "Eduardo Augusto");
    git("config", "commit.gpgsign", "false");
    git("config", "core.hooksPath", ".harness/hooks");

    writeFileSync(join(cwd, "a.txt"), "hello\n");
    git("add", "a.txt");
    git("commit", "-m", "feat(cli): add coauthor");
    const firstMsg = git("log", "-1", "--format=%B").trim();
    expect(firstMsg).toBe("feat(cli): add coauthor\n\nCo-authored-by: Ivvo <ivvo@eduardoaugusto.work>");

    // Amend não duplica o trailer
    git("commit", "--amend", "--no-edit");
    const amendedMsg = git("log", "-1", "--format=%B").trim();
    expect(amendedMsg).toBe(firstMsg);

    // Preserva coautor existente junto com o Ivvo
    writeFileSync(join(cwd, "b.txt"), "world\n");
    git("add", "b.txt");
    git("commit", "-m", "fix(runtime): keep existing coauthor\n\nCo-authored-by: Dev <dev@example.com>");
    const secondMsg = git("log", "-1", "--format=%B").trim();
    expect(secondMsg).toBe(
      "fix(runtime): keep existing coauthor\n\nCo-authored-by: Dev <dev@example.com>\nCo-authored-by: Ivvo <ivvo@eduardoaugusto.work>",
    );

    // Gate continua rejeitando commit fora do padrão Conventional Commits
    writeFileSync(join(cwd, "c.txt"), "bad\n");
    git("add", "c.txt");
    const bad = run(["git", "commit", "-m", "mensagem sem tipo"]);
    expect(bad.exitCode).not.toBe(0);
    expect(bad.stderr.toString()).toContain("Conventional Commits");
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});
