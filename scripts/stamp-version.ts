#!/usr/bin/env bun
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';

const ZERO_MAJOR_RE = /^0\.\d+\.\d+$/;
const CARGO_PACKAGE_VERSION_RE = /(\[package\][\s\S]*?^version\s*=\s*")([^"]+)(")/m;

export function validateVersion(version: string): void {
  if (!ZERO_MAJOR_RE.test(version)) {
    throw new Error(`Invalid version "${version}": expected 0.MINOR.PATCH with major === 0.`);
  }
}

export function stampCargoTomlContent(content: string, version: string): { updated: string; current: string } {
  const match = CARGO_PACKAGE_VERSION_RE.exec(content);
  if (!match) {
    throw new Error('Could not find [package] version = "..." in Cargo.toml');
  }
  const current = match[2] ?? '';
  const updated = content.replace(CARGO_PACKAGE_VERSION_RE, `$1${version}$3`);
  return { updated, current };
}

export function stampPackageJsonContent(content: string, version: string): { updated: string; current: string } {
  const parsed = JSON.parse(content) as Record<string, unknown>;
  const current = typeof parsed.version === 'string' ? parsed.version : '';
  parsed.version = version;
  const updated = `${JSON.stringify(parsed, null, 2)}\n`;
  return { updated, current };
}

export function runStamp(version: string, options: { check?: boolean; rootDir?: string } = {}): boolean {
  validateVersion(version);
  const rootDir = options.rootDir ?? process.cwd();
  const checkOnly = options.check ?? false;

  const packageJsonPath = resolve(rootDir, 'package.json');
  const appCargoPath = resolve(rootDir, 'desktop/app/Cargo.toml');
  const cliCargoPath = resolve(rootDir, 'desktop/crates/cli/Cargo.toml');
  const backendRustCargoPath = resolve(rootDir, 'backend-rust/Cargo.toml');
  const tuiRustCargoPath = resolve(rootDir, 'tui-rust/Cargo.toml');

  let allMatch = true;

  // 1. package.json
  const pkgRaw = readFileSync(packageJsonPath, 'utf8');
  const pkgResult = stampPackageJsonContent(pkgRaw, version);
  if (pkgResult.current !== version) {
    allMatch = false;
    if (!checkOnly) {
      writeFileSync(packageJsonPath, pkgResult.updated, 'utf8');
    }
  }

  // 2. Cargo.toml files
  for (const cargoPath of [appCargoPath, cliCargoPath, backendRustCargoPath, tuiRustCargoPath]) {
    if (!existsSync(cargoPath)) continue;
    const raw = readFileSync(cargoPath, 'utf8');
    const res = stampCargoTomlContent(raw, version);
    if (res.current !== version) {
      allMatch = false;
      if (!checkOnly) {
        writeFileSync(cargoPath, res.updated, 'utf8');
      }
    }
  }

  return allMatch;
}

if (import.meta.main) {
  const args = process.argv.slice(2);
  const check = args.includes('--check');
  const version = args.find((a) => !a.startsWith('-'));

  if (!version) {
    console.error('Usage: bun scripts/stamp-version.ts <0.MINOR.PATCH> [--check]');
    process.exit(2);
  }

  const matched = runStamp(version, { check });
  if (check && !matched) {
    console.error(`Version mismatch: expected ${version} in package.json and in the Cargo.toml files (desktop/app, desktop/crates/cli, backend-rust, tui-rust)`);
    process.exit(1);
  }
  console.log(check ? `Version ${version} verified.` : `Stamped version ${version}.`);
}
