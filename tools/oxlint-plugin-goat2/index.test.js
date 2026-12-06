import { test } from 'node:test';
import { strict as assert } from 'node:assert';
import plugin from './index.js';

function run(rule, filename, callee, { reason = '', promise = false } = {}) {
  const reports = [];
  const statement = { type: 'ExpressionStatement', parent: null };
  const parent = promise ? { type: 'NewExpression', callee: { type: 'Identifier', name: 'Promise' }, parent: statement } : statement;
  const parts = callee.split('.');
  const expression = parts.slice(1).reduce((object, name) => ({ type: 'MemberExpression', object, property: { type: 'Identifier', name }, computed: false }), { type: 'Identifier', name: parts[0] });
  const context = { filename, sourceCode: { getCommentsBefore: () => reason ? [{ value: reason }] : [] }, report: x => reports.push(x) };
  const visitor = plugin.rules[rule].create(context);
  visitor.CallExpression?.({ type: 'CallExpression', callee: expression, parent });
  return reports.length;
}
test('real waits require a meaningful reason', () => {
  assert.equal(run('no-real-time-wait', 'x.test.ts', 'setTimeout', { promise: true }), 1);
  assert.equal(run('no-real-time-wait', 'x.test.ts', 'setTimeout', { promise: true, reason: 'goat2-lint-reason: bounded child readiness' }), 0);
  assert.equal(run('no-real-time-wait', 'x.ts', 'setTimeout', { promise: true }), 0);
});
test('clock, frame, and skip rules enforce test reliability', () => {
  assert.equal(run('no-wall-clock', 'x.test.ts', 'Date.now'), 1);
  assert.equal(run('no-frame-wait', 'e2e/x.spec.ts', 'requestAnimationFrame'), 1);
  assert.equal(run('no-frame-wait', 'src/x.spec.ts', 'requestAnimationFrame'), 0);
  assert.equal(run('reasoned-skip', 'x.test.ts', 'test.skip'), 1);
  assert.equal(run('reasoned-skip', 'x.test.ts', 'test.skip', { reason: 'goat2-lint-reason: tracked platform failure' }), 0);
});
