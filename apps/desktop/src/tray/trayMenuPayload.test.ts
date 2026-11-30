// Adapted from apps/desktop/src/tray/trayMenuPayload.test.ts @ 916b5ccc1b2.
import { it } from 'node:test';
import assert from 'node:assert/strict';
import { parseTrayMenuPayload } from './trayMenuPayload.ts';
it('accepts a valid payload and rejects malformed or oversized input', () => {
  const valid = { needsYou: 2, running: 1, recentThreads: [{threadId: 'a', title: 'A', project: null}] };
  assert.deepEqual(parseTrayMenuPayload(valid), valid);
  for (const input of [null, {}, {...valid, running: -1}, {...valid, needsYou: NaN}, {...valid, recentThreads: Array(21).fill(valid.recentThreads[0])}, {...valid, recentThreads: [{threadId: '', title:'a', project:null}]}, {...valid, recentThreads: [{threadId:'a', title:'a', project: 3}]}]) assert.equal(parseTrayMenuPayload(input), null);
});
