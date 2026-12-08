import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const configPath = process.env.SCOPE_CONFIG ?? fileURLToPath(new URL("./scope.json", import.meta.url));
const config = (() => {
  try {
    return JSON.parse(readFileSync(configPath, "utf8")) as {
      maxFiles?: number;
      maxLines?: number;
      maxCommits?: number;
    };
  } catch {
    return {};
  }
})();

const MAX_FILES = config.maxFiles ?? 25;
const MAX_LINES = config.maxLines ?? 500;
const MAX_COMMITS = config.maxCommits ?? 8;
const subjectPattern = /^(feat|fix|refactor|perf|test|docs|build|ci|chore|style|revert)(\([\w./-]+\))?!?: \S.*$/;
const localPath = /(^|\/)(node_modules|\.playground)(\/|$)|^dashboard\/dist\/|^desktop\/target[^/]*\/|(^|\/)\.env(?!\.(example|sample|template)$)(\.|$)/;
const lockfiles = new Set(["bun.lock", "desktop/Cargo.lock"]);

function fail(message: string): never {
  console.error(message);
  process.exit(1);
}

function git(...args: string[]) {
  const result = Bun.spawnSync(["git", ...args], { stderr: "inherit" });
  if (result.exitCode !== 0) fail(result.stdout.toString().trim() || "Falha ao executar git.");
  return result.stdout.toString();
}

function checkSubject(subject: string) {
  if (!subjectPattern.test(subject) || [...subject].length > 100) {
    fail("Use Conventional Commits com até 100 caracteres. Exemplo: fix(proxy): preserva o cancelamento");
  }
}

function checkDiff(label: string, ...refs: string[]) {
  git("diff", "--check", ...refs, "--");
  const stats = git("diff", "--numstat", "--no-renames", "-z", ...refs, "--");
  const paths = git("diff", "--name-only", "--no-renames", "--diff-filter=AM", "-z", ...refs, "--");
  for (const path of paths.split("\0")) {
    if (localPath.test(path)) fail(`${label}: arquivo local ou gerado no diff: ${JSON.stringify(path)}`);
  }
  let files = 0;
  let lines = 0;
  for (const entry of stats.split("\0").filter(Boolean)) {
    const [, added, removed, path] = /^(\d+|-)\t(\d+|-)\t([\s\S]+)$/.exec(entry)!;
    files++;
    if (!lockfiles.has(path)) lines += Number(added === "-" ? 0 : added) + Number(removed === "-" ? 0 : removed);
  }
  console.log(`${label}: ${files}/${MAX_FILES} arquivos, ${lines}/${MAX_LINES} linhas.`);
  if (files > MAX_FILES || lines > MAX_LINES) fail("Divida a mudança em entregas que possam ser revisadas e validadas separadamente.");
}

const [mode, first, second, ...extra] = process.argv.slice(2);
if (mode === "staged" && !first) {
  checkDiff("Commit em preparo", "--cached");
} else if (mode === "message" && first && !second) {
  const message = readFileSync(first, "utf8").split(/\r?\n/).find((line) => line.trim() && !line.startsWith("#"));
  checkSubject(message ?? "");
} else if (mode === "range" && first && second && !extra.length) {
  const base = git("rev-parse", "--verify", "--end-of-options", `${first}^{commit}`).trim();
  const head = git("rev-parse", "--verify", "--end-of-options", `${second}^{commit}`).trim();
  const fork = git("merge-base", base, head).trim();
  const commits = git("rev-list", `${fork}..${head}`).trim().split("\n").filter(Boolean);
  if (commits.length > MAX_COMMITS) fail(`PR com ${commits.length} commits. Limite: ${MAX_COMMITS}.`);
  for (const commit of commits) {
    checkSubject(git("show", "-s", "--format=%s", commit).trimEnd());
    checkDiff(commit.slice(0, 8), `${commit}^1`, commit);
  }
  checkDiff("PR", fork, head);
} else {
  fail("Uso: scope.ts staged | message <arquivo> | range <base> <head>");
}
