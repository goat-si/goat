// Regression test for scripts/check-workflow-pins.py: the checker must keep rejecting floating Actions refs.
// Run: node --test scripts/check-workflow-pins.test.mjs (Node 20+, python3 on PATH, no packages).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const repo = join(dirname(fileURLToPath(import.meta.url)), '..');
const checker = join(repo, 'scripts', 'check-workflow-pins.py');
const sha = 'df2a88e9e8d1cd4f8d6d4ae94fdfa3ac2cf9e5d1';
const digest = 'a'.repeat(64);

const run = (root) => spawnSync('python3', [checker, ...(root ? ['--root', root] : [])], { encoding: 'utf8' });

// Writes files (path -> text) into a scratch repo, runs the checker there and removes the repo again.
const check = (files) => {
  const root = mkdtempSync(join(tmpdir(), 'workflow-pins-'));
  try {
    for (const [path, text] of Object.entries(files)) {
      mkdirSync(dirname(join(root, path)), { recursive: true });
      writeFileSync(join(root, path), text);
    }
    return run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};
const workflow = (uses) => ({ '.github/workflows/w.yml': `jobs:\n  a:\n    steps:\n      - ${uses}\n` });

test('the repository itself has every uses: ref pinned', () => {
  const r = run();
  assert.equal(r.status, 0, r.stdout + r.stderr);
});

const rejected = {
  'floating major tag': 'uses: actions/checkout@v4',
  'floating tag with a version comment': 'uses: actions/checkout@v4 # v4',
  'floating branch': 'uses: dtolnay/rust-toolchain@master',
  'floating branch with a comment': 'uses: dtolnay/rust-toolchain@master # master',
  'short SHA': `uses: actions/checkout@${sha.slice(0, 7)} # v4.4.0`,
  'uppercase SHA': `uses: actions/checkout@${sha.toUpperCase()} # v4.4.0`,
  'SHA without a version comment': `uses: actions/checkout@${sha}`,
  'SHA with an empty comment': `uses: actions/checkout@${sha} #`,
  'quoted SHA without a comment': `uses: "actions/checkout@${sha}"`,
  'quoted uses key with a tag': "'uses': actions/checkout@v4",
  'docker image without a digest': 'uses: docker://alpine:3.20',
  'expression the checker cannot read': 'uses: ${{ matrix.action }}',
  'no ref at all': 'uses: actions/checkout',
};
for (const [name, uses] of Object.entries(rejected)) test(`rejects ${name}`, () => {
  const r = check(workflow(uses));
  assert.equal(r.status, 1, r.stdout + r.stderr);
  assert.match(r.stdout, /\.github\/workflows\/w\.yml:4:/);
});

const accepted = {
  'SHA with a version comment': `uses: actions/checkout@${sha} # v4.4.0`,
  'quoted SHA with a branch comment': `uses: "dtolnay/rust-toolchain@${sha}" # master 2026-12-09`,
  'SHA pin of an action in a subfolder': `uses: github/codeql-action/init@${sha} # v3.29.0`,
  'local action': 'uses: ./.github/actions/setup-cargo-xwin',
  'docker image by digest': `uses: docker://alpine@sha256:${digest}`,
};
for (const [name, uses] of Object.entries(accepted)) test(`accepts ${name}`, () => {
  const r = check(workflow(uses));
  assert.equal(r.status, 0, r.stdout + r.stderr);
});

test('checks .yaml workflows and composite actions at any depth', () => {
  const r = check({
    '.github/workflows/ok.yml': `steps:\n  - uses: actions/checkout@${sha} # v4.4.0\n`,
    '.github/workflows/w.yaml': 'steps:\n  - uses: actions/cache@v4\n',
    '.github/actions/a/b/action.yml': 'runs:\n  steps:\n    - uses: actions/setup-node@v4\n',
    '.github/actions/c/action.yaml': 'runs:\n  steps:\n    - uses: pnpm/action-setup@v4\n',
  });
  assert.equal(r.status, 1, r.stdout + r.stderr);
  for (const where of ['.github/workflows/w.yaml:2:', '.github/actions/a/b/action.yml:3:', '.github/actions/c/action.yaml:3:']) {
    assert.ok(r.stdout.includes(where), `missing ${where} in:\n${r.stdout}`);
  }
  assert.ok(!r.stdout.includes('ok.yml'), r.stdout);
});
