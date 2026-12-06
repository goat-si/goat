// Small reliability rules adapted from T3 Code's test lint rules.
const testFile = /\.(?:test|spec)\.[cm]?[jt]sx?$/u;
const pathOf = (n) => n?.type === 'Identifier' ? n.name : n?.type === 'MemberExpression' && (!n.computed || n.property.type === 'Literal') ? `${pathOf(n.object)}.${n.property.name ?? n.property.value}` : '';
const reason = (context, node) => {
  let statement = node;
  while (statement.parent && !/(Statement|Declaration)$/u.test(statement.type)) statement = statement.parent;
  return context.sourceCode.getCommentsBefore(statement).some(c => /goat2-lint-reason:\s*\S.{5,}/u.test(c.value));
};
const rule = (check, message) => ({
  meta: { type: 'problem', schema: [] },
  create(context) {
    if (!testFile.test(context.filename)) return {};
    return { CallExpression(node) { if (check(node, context) && !reason(context, node)) context.report({node, message}); } };
  },
});
const wait = rule((n) => {
  const name = pathOf(n.callee);
  if (name === 'page.waitForTimeout' || name === 'Effect.sleep') return true;
  if (name !== 'setTimeout' && name !== 'timers.setTimeout') return false;
  for (let p = n.parent; p; p = p.parent) if (p.type === 'NewExpression' && pathOf(p.callee) === 'Promise') return true;
  return n.parent?.type === 'AwaitExpression';
}, 'Wait for a milestone instead of sleeping; if necessary add // goat2-lint-reason: <why>.');
const clock = rule(n => ['Date.now','performance.now','process.hrtime','process.hrtime.bigint'].includes(pathOf(n.callee)), 'Use a controlled clock or document the real deadline with // goat2-lint-reason: <why>.');
const frame = rule((n, c) => /(?:browser|e2e|playwright)/iu.test(c.filename) && pathOf(n.callee) === 'requestAnimationFrame', 'Wait for a visible milestone rather than a frame.');
const skip = rule(n => /^(?:test|it|describe|suite)\.skip$/u.test(pathOf(n.callee)), 'Explain the skipped test with // goat2-lint-reason: <why>.');
export default { rules: { 'no-real-time-wait': wait, 'no-wall-clock': clock, 'no-frame-wait': frame, 'reasoned-skip': skip } };
