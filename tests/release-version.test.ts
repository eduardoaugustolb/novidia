import { describe, expect, test } from 'bun:test';
import {
  assertZeroMajor,
  computeNextVersion,
  findLatestReleaseTag,
  parseNumstat,
} from '../scripts/next-version';

describe('release version calculation', () => {
  test('returns 0.1.0 when no v0.x.y tags exist', () => {
    const res = computeNextVersion({
      tags: [],
      commitMessages: ['feat: initial setup'],
      numstatOutput: '10\t0\tsrc/index.ts',
    });

    expect(res.version).toBe('0.1.0');
    expect(res.tag).toBe('v0.1.0');
    expect(res.bump).toBe('minor');
  });

  test('ignores legacy tags like desktop-v0.1.0-12-abc1234', () => {
    const latest = findLatestReleaseTag([
      'desktop-v0.1.0-12-abc1234',
      'desktop-v1.0.0-1-deadbeef',
      'v1.0.0',
    ]);
    expect(latest).toBeNull();

    const res = computeNextVersion({
      tags: ['desktop-v0.1.0-12-abc1234', 'v1.2.3'],
      commitMessages: ['fix: something'],
      numstatOutput: '2\t1\tsrc/app.ts',
    });
    expect(res.version).toBe('0.1.0');
  });

  test('bumps minor and resets patch on feat commit', () => {
    const res = computeNextVersion({
      tags: ['v0.1.3'],
      commitMessages: ['fix: typo', 'feat(cli): add new flag'],
      numstatOutput: '20\t5\tcli/src/index.ts',
    });

    expect(res.version).toBe('0.2.0');
    expect(res.tag).toBe('v0.2.0');
    expect(res.bump).toBe('minor');
  });

  test('bumps patch on fix commit with small diff', () => {
    const res = computeNextVersion({
      tags: ['v0.2.4'],
      commitMessages: ['fix: handle empty response'],
      numstatOutput: '12\t4\tsrc/proxy.ts',
    });

    expect(res.version).toBe('0.2.5');
    expect(res.tag).toBe('v0.2.5');
    expect(res.bump).toBe('patch');
  });

  test('bumps minor on big diff (>= 400 lines or >= 15 files)', () => {
    const bigLines = computeNextVersion({
      tags: ['v0.2.5'],
      commitMessages: ['refactor: split modules'],
      numstatOutput: '300\t120\tsrc/server.ts',
    });
    expect(bigLines.version).toBe('0.3.0');
    expect(bigLines.bump).toBe('minor');

    const manyFilesNumstat = Array.from({ length: 15 }, (_, i) => `2\t1\tsrc/file-${i}.ts`).join('\n');
    const manyFiles = computeNextVersion({
      tags: ['v0.2.5'],
      commitMessages: ['chore: cleanup'],
      numstatOutput: manyFilesNumstat,
    });
    expect(manyFiles.version).toBe('0.3.0');
    expect(manyFiles.bump).toBe('minor');
  });

  test('caps breaking changes at minor (never bumps major)', () => {
    const bangRes = computeNextVersion({
      tags: ['v0.4.2'],
      commitMessages: ['refactor!: change config format'],
      numstatOutput: '10\t10\tsrc/config.ts',
    });
    expect(bangRes.version).toBe('0.5.0');
    expect(bangRes.bump).toBe('minor');

    const bodyRes = computeNextVersion({
      tags: ['v0.4.2'],
      commitMessages: ['chore: update api\n\nBREAKING CHANGE: removed legacy endpoint'],
      numstatOutput: '5\t5\tsrc/api.ts',
    });
    expect(bodyRes.version).toBe('0.5.0');
    expect(bodyRes.bump).toBe('minor');
  });

  test('weights *.md docs at 25% and ignores lockfiles', () => {
    const parsed = parseNumstat([
      '500\t100\tREADME.md', // 600 * 0.25 = 150
      '2000\t500\tbun.lock', // ignored
      '1500\t200\tdesktop/Cargo.lock', // ignored
    ].join('\n'));

    expect(parsed.files).toBe(1);
    expect(parsed.lines).toBe(150);

    const res = computeNextVersion({
      tags: ['v0.3.1'],
      commitMessages: ['docs: rewrite guide'],
      numstatOutput: '500\t100\tREADME.md\n2000\t0\tbun.lock',
    });
    expect(res.version).toBe('0.3.2');
    expect(res.bump).toBe('patch');
  });

  test('throws if computed major is >= 1', () => {
    expect(() => assertZeroMajor('1.0.0')).toThrow();
    expect(() => assertZeroMajor('2.1.0')).toThrow();
    expect(() => assertZeroMajor('0.99.1')).not.toThrow();
  });
});
