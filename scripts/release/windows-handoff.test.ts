import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import { runCli } from './windows-handoff.ts';

describe('Windows handoff', () => {
  it('accepts a tag dispatch and rejects non-tag pushes', async () => {
    const lines: string[] = [];
    const io = (ref: string) => ({env: {EVENT_NAME:'push', REF_TYPE:ref, REF_NAME:'goat2-v1.2.3', TAG:'goat2-v1.2.3'}, write:(s:string)=>lines.push(s)});
    assert.equal(await runCli(['dispatch-ref'], io('tag')), 0);
    assert.equal(await runCli(['dispatch-ref'], io('branch')), 1);
  });
});

it('binds requests and rejects altered release parameters', async () => {
  const sha='a'.repeat(40);
  const env: Record<string,string> = { EVENT_NAME:'workflow_dispatch', INPUT_SHA:sha, INPUT_TAG:'goat2-v1.2.3', INPUT_VERSION:'1.2.3', INPUT_CHANNEL:'stable', INPUT_DRY_RUN:'false', INPUT_PARENT_RUN_ID:'42', INPUT_REQUEST_ID:'42-1', GITHUB_SHA:sha, GITHUB_REF:'refs/heads/goat2' };
  const call = (overrides:Record<string,string>) => runCli(['check-request'], {env:{...env,...overrides},write:()=>{}});
  assert.equal(await call({}), 0);
  for (const override of [{INPUT_SHA:'bad'}, {INPUT_TAG:'bad'}, {INPUT_VERSION:'01.2.3'}, {INPUT_DRY_RUN:'yes'}, {INPUT_REQUEST_ID:'42-0'}, {INPUT_PARENT_RUN_ID:'43'}, {GITHUB_REF:'refs/heads/main'}]) assert.equal(await call(override),1);
});

it('verifies handoff entries by name and rejects duplicate names', async () => {
  const { mkdtemp, mkdir, writeFile, readFile, rm } = await import('node:fs/promises');
  const { tmpdir } = await import('node:os');
  const { join } = await import('node:path');
  const dir = await mkdtemp(join(tmpdir(), 'handoff-test-'));
  try {
    const assets = join(dir, 'assets');
    const reports = join(dir, 'reports');
    const manifest = join(dir, 'handoff.json');
    await mkdir(assets);
    await mkdir(reports);
    const sha = 'a'.repeat(40);
    await writeFile(join(assets, `GOAT-2-stable-1.2.3-${sha.slice(0, 12)}-win-x64-setup.exe`), 'setup');
    await writeFile(join(assets, 'goat2-host-windows-x64.zip'), 'server');
    await writeFile(join(reports, 'report.txt'), 'report');
    const env = { SHA: sha, TAG: 'goat2-v1.2.3', VERSION: '1.2.3', CHANNEL: 'stable', DRY_RUN: 'false', PARENT_RUN_ID: '42', REQUEST_ID: '42-1', MATRIX_KEY: 'win-x64', GITHUB_RUN_ID: '50', GITHUB_RUN_ATTEMPT: '1', WINDOWS_RUN_ID: '50' };
    const errors: string[] = [];
    const io = { env, write: (text: string) => errors.push(text) };
    assert.equal(await runCli(['write', '--assets-dir', assets, '--reports-dir', reports, '--out', manifest], io), 0);
    const verify = () => runCli(['verify', '--handoff', manifest, '--assets-dir', assets, '--reports-dir', reports, '--key', 'win-x64'], io);
    assert.equal(await verify(), 0);
    const data = JSON.parse(await readFile(manifest, 'utf8'));
    data.files.reverse();
    await writeFile(manifest, JSON.stringify(data));
    assert.equal(await verify(), 0);
    data.files.push(data.files[0]);
    await writeFile(manifest, JSON.stringify(data));
    assert.equal(await verify(), 1);
    assert.match(errors.at(-1) ?? '', /duplicate files name/);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
