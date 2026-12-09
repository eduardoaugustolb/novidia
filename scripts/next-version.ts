#!/usr/bin/env bun
import { execSync } from 'node:child_process';

export type BumpKind = 'minor' | 'patch';

export interface NextVersionResult {
  version: string;
  tag: string;
  bump: BumpKind;
  reason: string;
  lines: number;
  files: number;
  commits: number;
}

export interface ComputeNextVersionInput {
  tags: string[];
  commitMessages: string[];
  numstatOutput: string;
}

const RELEASE_TAG_RE = /^v0\.(\d+)\.(\d+)$/;
const FEAT_OR_BREAKING_RE = /^feat(?:\([^)]+\))?(?:!)?:/i;
const BANG_TYPE_RE = /^[a-z]+(?:\([^)]+\))?!:/i;
const BREAKING_BODY_RE = /BREAKING[ -]CHANGE/i;

const IGNORED_FILES = new Set(['bun.lock', 'desktop/Cargo.lock']);

/**
 * Picks the highest semver `v0.MINOR.PATCH` tag, ignoring legacy tags.
 */
export function findLatestReleaseTag(tags: string[]): { tag: string; minor: number; patch: number } | null {
  let best: { tag: string; minor: number; patch: number } | null = null;

  for (const raw of tags) {
    const tag = raw.trim();
    const match = RELEASE_TAG_RE.exec(tag);
    if (!match) continue;

    const minor = Number(match[1]);
    const patch = Number(match[2]);

    if (
      !best ||
      minor > best.minor ||
      (minor === best.minor && patch > best.patch)
    ) {
      best = { tag, minor, patch };
    }
  }

  return best;
}

/**
 * Parses `git diff --numstat --no-renames` output, ignoring lockfiles and
 * weighting `*.md` files at 25%.
 */
export function parseNumstat(numstatOutput: string): { lines: number; files: number } {
  let lines = 0;
  let files = 0;

  for (const rawLine of numstatOutput.split('\n')) {
    const line = rawLine.trim();
    if (!line) continue;

    const parts = line.split('\t');
    if (parts.length < 3) continue;

    const addedRaw = parts[0] ?? '0';
    const deletedRaw = parts[1] ?? '0';
    const filePath = parts.slice(2).join('\t').trim();

    if (IGNORED_FILES.has(filePath)) continue;

    files += 1;
    const added = addedRaw === '-' ? 0 : Number(addedRaw) || 0;
    const deleted = deletedRaw === '-' ? 0 : Number(deletedRaw) || 0;
    const rawTotal = added + deleted;

    if (filePath.endsWith('.md')) {
      lines += Math.round(rawTotal * 0.25);
    } else {
      lines += rawTotal;
    }
  }

  return { lines, files };
}

/**
 * Asserts that a `0.MINOR.PATCH` version string has major === 0.
 */
export function assertZeroMajor(version: string): void {
  const parts = version.split('.');
  const major = Number(parts[0]);
  if (parts.length !== 3 || !Number.isInteger(major) || major !== 0) {
    throw new Error(`Invalid version "${version}": major version must always be 0.`);
  }
}

/**
 * Pure version computation from injected git outputs.
 */
export function computeNextVersion(input: ComputeNextVersionInput): NextVersionResult {
  const latest = findLatestReleaseTag(input.tags);

  if (!latest) {
    const version = '0.1.0';
    assertZeroMajor(version);
    return {
      version,
      tag: `v${version}`,
      bump: 'minor',
      reason: 'initial release (no previous v0.x.y tag)',
      lines: 0,
      files: 0,
      commits: input.commitMessages.filter((m) => m.trim().length > 0).length,
    };
  }

  const commits = input.commitMessages.filter((m) => m.trim().length > 0);
  const { lines, files } = parseNumstat(input.numstatOutput);

  const hasFeatOrBreaking = commits.some((msg) => {
    const firstLine = msg.split('\n')[0]?.trim() ?? '';
    return (
      FEAT_OR_BREAKING_RE.test(firstLine) ||
      BANG_TYPE_RE.test(firstLine) ||
      BREAKING_BODY_RE.test(msg)
    );
  });

  let bump: BumpKind = 'patch';
  let reason = 'patch changes';

  if (hasFeatOrBreaking) {
    bump = 'minor';
    reason = 'feat or breaking change commit (capped at minor)';
  } else if (lines >= 400) {
    bump = 'minor';
    reason = `diff size >= 400 weighted lines (${lines})`;
  } else if (files >= 15) {
    bump = 'minor';
    reason = `changed files >= 15 (${files})`;
  }

  const nextMinor = bump === 'minor' ? latest.minor + 1 : latest.minor;
  const nextPatch = bump === 'minor' ? 0 : latest.patch + 1;
  const version = `0.${nextMinor}.${nextPatch}`;

  assertZeroMajor(version);

  return {
    version,
    tag: `v${version}`,
    bump,
    reason,
    lines,
    files,
    commits: commits.length,
  };
}

function runGit(args: string): string {
  return execSync(`git ${args}`, { encoding: 'utf8' }).trim();
}

export function getNextVersionFromGit(): NextVersionResult {
  const tagsRaw = runGit('tag --list');
  const tags = tagsRaw ? tagsRaw.split('\n') : [];
  const latest = findLatestReleaseTag(tags);

  if (!latest) {
    return computeNextVersion({
      tags,
      commitMessages: [],
      numstatOutput: '',
    });
  }

  const range = `${latest.tag}..HEAD`;
  const logRaw = runGit(`log ${range} --format=%B%x1e`);
  const commitMessages = logRaw
    ? logRaw.split('\x1e').map((s) => s.trim()).filter(Boolean)
    : [];
  const numstatOutput = runGit(`diff --numstat --no-renames ${range}`);

  return computeNextVersion({
    tags,
    commitMessages,
    numstatOutput,
  });
}

if (import.meta.main) {
  const asJson = process.argv.includes('--json');
  const result = getNextVersionFromGit();
  if (asJson) {
    console.log(JSON.stringify(result, null, 2));
  } else {
    console.log(result.version);
  }
}
