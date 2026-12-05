import { dirname, resolve, sep } from "node:path";

const root = resolve(import.meta.dir, "..");
const result = Bun.spawnSync([
  "git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--",
  "*.md", ":(exclude)desktop/vendor/**", ":(exclude)**/tests/fixtures/**",
], { cwd: root, stderr: "inherit" });
if (result.exitCode !== 0) process.exit(1);

const { scripts } = await Bun.file(resolve(root, "package.json")).json();
const paths = new Set(result.stdout.toString().split("\0").filter(Boolean));
const errors: string[] = [];
for (const path of paths) {
  const file = Bun.file(resolve(root, path));
  // O índice ainda lista arquivos removidos na workdir.
  if (!await file.exists()) continue;
  const markdown = await file.text();
  const skill = /^\.harness\/skills\/([^/]+)\/SKILL\.md$/.exec(path);
  if (skill) {
    const metadata = /^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)/.exec(markdown)?.[1] ?? "";
    if (!metadata.split(/\r?\n/).includes(`name: ${skill[1]}`) || !/^description: [^\s].*$/m.test(metadata)) {
      errors.push(`${path}: o frontmatter precisa de name igual à pasta e description.`);
    }
  }

  for (const [index, line] of markdown.split(/\r?\n/).entries()) {
    const location = `${path}:${index + 1}`;
    if (/\bbun\s+playground\b/.test(line)) {
      errors.push(`${location}: documente a CLI como bun run playground.`);
    }
    for (const [, script] of line.matchAll(/\bbun run ([\w:-]+)/g)) {
      if (!Object.hasOwn(scripts, script)) errors.push(`${location}: script inexistente: ${script}`);
    }
    for (const [, destination] of line.matchAll(/\]\(<?([^>\s)]+)>?/g)) {
      if (/^(?:[a-z][a-z\d+.-]*:|#)/i.test(destination)) continue;
      const target = resolve(root, dirname(path), destination.split("#")[0]);
      if (!target.startsWith(root + sep) || !await Bun.file(target).exists()) {
        errors.push(`${location}: arquivo de destino inexistente ou fora do repo: ${destination}`);
      }
    }
  }
}
if (errors.length) {
  console.error(errors.join("\n"));
  process.exit(1);
}
console.log(`Documentação validada (${paths.size} arquivos Markdown listados pelo Git).`);
