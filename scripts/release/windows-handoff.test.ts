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
