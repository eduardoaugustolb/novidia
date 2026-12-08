import { expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

test("o gate aceita documentação válida e denuncia divergências com arquivo e linha", async () => {
  const cwd = mkdtempSync(join(tmpdir(), "nvidia-docs-"));
  const skill = ".harness/skills/exemplo/SKILL.md";
  const run = () => Bun.spawnSync(["bun", ".harness/docs.ts"], { cwd, stderr: "pipe" });

  try {
    const init = Bun.spawnSync(["git", "init", "-q"], { cwd, stderr: "pipe" });
    expect(init.exitCode).toBe(0);
    mkdirSync(join(cwd, ".harness", "skills", "exemplo"), { recursive: true });
    await Bun.write(join(cwd, ".harness/docs.ts"), Bun.file(join(import.meta.dir, "docs.ts")));
    await Bun.write(join(cwd, "package.json"), JSON.stringify({ scripts: { quality: "bun test" } }));
    await Bun.write(join(cwd, skill), "---\nname: exemplo\ndescription: Valida uma documentação.\n---\n");
    await Bun.write(join(cwd, "README.md"), `[Skill](${skill})\n\`bun run quality\`\n`);
    expect(run().exitCode).toBe(0);

    await Bun.write(join(cwd, skill), "---\nname: outra-skill\n---\n");
    await Bun.write(join(cwd, "README.md"), "[Ausente](ausente.md)\n`bun run desconhecido`\n`bun playground serve`\n");
    const result = run();
    expect(result.exitCode).toBe(1);
    expect(result.stderr.toString()).toContain(`${skill}: o frontmatter`);
    expect(result.stderr.toString()).toContain("README.md:1: arquivo de destino");
    expect(result.stderr.toString()).toContain("README.md:2: script inexistente");
    expect(result.stderr.toString()).toContain("README.md:3: documente a CLI");
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});
