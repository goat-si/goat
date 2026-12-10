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
