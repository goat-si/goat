import { test } from 'node:test';
import { strict as assert } from 'node:assert';
import { compareBaselines, evaluateGuard } from './oxlint-baseline-guard.mjs';

test('rejects increases and new entries, but accepts reductions and deletions', () => {
  assert.deepEqual(compareBaselines({ a: 3, b: 2 }, { a: 2, c: 1 }), ['c: new entry (1)']);
  assert.deepEqual(compareBaselines({ a: 3 }, { a: 4 }), ['a: 3 -> 4']);
  assert.deepEqual(compareBaselines({ a: 3 }, { a: 3 }), []);
});
test('label permits growth but never malformed baseline data', () => {
  assert.equal(evaluateGuard({ a: 1 }, { a: 2 }, true).ok, true);
  assert.equal(evaluateGuard({ a: 1 }, { a: 2 }, false).ok, false);
  assert.throws(() => evaluateGuard({ a: 1 }, { a: -1 }, true));
  assert.throws(() => evaluateGuard({}, { a: '2' }, false));
});
