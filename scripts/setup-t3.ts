import { randomUUID } from "node:crypto";
import { lstat, mkdir, readFile, realpath, rename, rm, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";

function record(value: unknown, label: string): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new Error(`${label} must be a JSON object`);
  }
  return value as Record<string, unknown>;
}

const binary = await realpath(join(import.meta.dir, "../desktop/target/debug", process.platform === "win32" ? "ivvo.exe" : "ivvo"));
const directory = resolve(process.env.T3CODE_HOME || join(homedir(), ".t3"), "userdata");
await mkdir(directory, { recursive: true });
const settingsPath = join(directory, "settings.json");
const settingsStat = await lstat(settingsPath).catch((error) => {
  if (error.code !== "ENOENT") throw error;
  return undefined;
});
const target = settingsStat ? await realpath(settingsPath) : settingsPath;
const original = settingsStat ? await readFile(target, "utf8") : undefined;
const settings = original === undefined ? {} : record(JSON.parse(original), settingsPath);
const providers = settings.providerInstances === undefined
  ? {}
  : record(settings.providerInstances, "providerInstances");

function matchesBinary(provider: unknown): boolean {
  if (!provider || typeof provider !== "object" || !("driver" in provider) || provider.driver !== "acpRegistry") return false;
  const config = "config" in provider ? provider.config : undefined;
  if (!config || typeof config !== "object") return false;
  const options = config as Record<string, unknown>;
  return options.source === "local" && options.commandPath === binary
    && Array.isArray(options.commandArgs) && options.commandArgs[0] === "acp";
}

if (Object.values(providers).some(matchesBinary)) {
  console.log(`Ivvo already configured in ${settingsPath}`);
} else {
  const existing = providers.ivvo === undefined ? undefined : record(providers.ivvo, "providerInstances.ivvo");
  const config = existing?.config === undefined
    ? {}
    : record(existing.config, "providerInstances.ivvo.config");
  if (existing && (existing.driver !== "acpRegistry" || config.source !== "local"
    || !Array.isArray(config.commandArgs) || config.commandArgs[0] !== "acp")) {
    throw new Error(`Provider ID "ivvo" is already in use in ${settingsPath}`);
  }

  providers.ivvo = {
    driver: "acpRegistry",
    displayName: "Ivvo",
    enabled: true,
    ...existing,
    config: { source: "local", commandArgs: ["acp"], ...config, commandPath: binary },
  };
  settings.providerInstances = providers;

  const temporary = join(dirname(target), `.settings-${randomUUID()}.tmp`);
  try {
    await writeFile(temporary, JSON.stringify(settings, null, 2) + "\n", { mode: 0o600, flag: "wx" });
    const current = await readFile(target, "utf8").catch((error) => {
      if (error.code !== "ENOENT") throw error;
      return undefined;
    });
    if (current !== original) throw new Error(`Settings changed during setup. Run setup again for ${settingsPath}`);
    await rename(temporary, target);
  } finally {
    await rm(temporary, { force: true });
  }
  console.log(`Ivvo registered in ${settingsPath}`);
}
