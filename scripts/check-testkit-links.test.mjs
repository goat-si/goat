import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { checkLinks } from './check-testkit-links.mjs';

test('checks every testkit-dependent crate and requires host coverage', () => {
  const root = mkdtempSync(join(tmpdir(), 'testkit-links-'));
  try {
    const crate = (name, manifest, files) => {
      const dir = join(root, name);
      mkdirSync(join(dir, 'tests'), { recursive: true });
      writeFileSync(join(dir, 'Cargo.toml'), manifest);
      for (const [file, source] of Object.entries(files)) writeFileSync(join(dir, 'tests', file), source);
    };
    crate('goat2-host', '  goat2-host-testkit = {}\n', { 'host.rs': 'use goat2_host_testkit as _;' });
    crate('other', 'goat2-host-testkit = {}\n', { 'bad.rs': 'fn main() {}', 'ignored.txt': '' });
    crate('unrelated', '[dependencies]\n', { 'ignored.rs': '' });
    assert.deepEqual(checkLinks(root), ['other/tests/bad.rs']);
    writeFileSync(join(root, 'other/tests/bad.rs'), 'use goat2_host_testkit as _;');
    assert.deepEqual(checkLinks(root), []);
    rmSync(join(root, 'goat2-host/tests/host.rs'));
    assert.throws(() => checkLinks(root), /must see goat2-host/);
  } finally { rmSync(root, { recursive: true, force: true }); }
});
