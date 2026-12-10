// Record the helper's no-credential statuses with absent and deterministic CLI binaries.
// Run with Node from the repository root after pnpm install --frozen-lockfile.
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { createV1Driver } from '../../../../../../apps/forge-helper/src/drivers/registry.ts';

const root = join(homedir(), '.cache', 'goat2', 'scratch', 'forge-status-corpus');
await mkdir(root, { recursive: true });
const directory = await mkdtemp(join(root, 'record-'));
const originalPath = process.env.PATH;
try {
  const record = async () => {
    const driver = createV1Driver({ sourceControlHosts: {}, trustedHosts: {} });
    try { return await driver.getProviderStatus({}, new AbortController().signal); }
    finally { await driver.dispose(); }
  };
  process.env.PATH = directory;
  const missing = await record();
  for (const [name, version] of [['gh', 'gh version 2.42.1'], ['glab', 'glab version 1.42.0'], ['origin', 'origin 1.2.3']]) {
    await writeFile(join(directory, name), `#!/bin/sh\nprintf '%s\\n' '${version}'\n`, { mode: 0o755 });
  }
  const installed = await record();
  await writeFile(new URL('./provider-statuses.json', import.meta.url), `${JSON.stringify({ missing, installed }, null, 2)}\n`);
  console.log(`Recorded ${missing.length} missing and ${installed.length} installed statuses`);
} finally {
  if (originalPath === undefined) delete process.env.PATH; else process.env.PATH = originalPath;
  await rm(directory, { recursive: true, force: true });
}
