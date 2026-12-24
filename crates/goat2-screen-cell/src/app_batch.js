// app.batch(steps, options?): up to 25 decided steps in one app window, sent as one group. The host
// checks every step before the first one goes out and stops at the first that fails; a step that may
// have reached the app is never sent again.
const __APP_BATCH_MAX = 25;
const __APP_STEP_NAMES = Object.assign(Object.create(null), {
  click: 'click',
  rightClick: 'rightClick',
  right_click: 'rightClick',
  type: 'type',
  typeText: 'type',
  type_text: 'type',
  setValue: 'setValue',
  set_value: 'setValue',
  press: 'press',
  pressKey: 'press',
  press_key: 'press',
  scroll: 'scroll',
  menu: 'menu',
  invoke_menu: 'menu',
  selectText: 'selectText',
  select_text: 'selectText',
});
const __APP_STEP_FIELDS = {
  click: ['target', 'button', 'count', 'modifiers', 'action', 'send'],
  rightClick: ['target', 'count', 'modifiers', 'action', 'send'],
  type: ['text', 'target', 'replace', 'send'],
  setValue: ['target', 'value'],
  press: ['key', 'target', 'send'],
  scroll: ['target', 'direction', 'amount'],
  menu: ['path', 'send'],
  selectText: ['target', 'text', 'occurrence', 'prefix', 'suffix', 'selection'],
};
const __batchRefusal = (message) => new ScreenError('invalid_argument', message + '; nothing was sent.', true);
// obs.ref(n) handles are only accepted as whole arguments, so the ones in steps[i].target are taken out
// before the arguments are checked and copied, and put back after. Anything that is not plain data is
// left as it is for that check to refuse.
const __liftStepTargets = (steps) => {
  const held = new Map();
  if (!Array.isArray(steps) || Reflect.ownKeys(steps).length !== steps.length + 1) return { steps, held };
  const lifted = [];
  for (let index = 0; index < steps.length; index++) {
    const slot = Object.getOwnPropertyDescriptor(steps, index);
    if (!slot || !('value' in slot)) return { steps, held: new Map() };
    const step = slot.value;
    const field = step !== null && typeof step === 'object' && !Array.isArray(step) ? Object.getOwnPropertyDescriptor(step, 'target') : undefined;
    const target = field && 'value' in field ? field.value : undefined;
    if (target === null || typeof target !== 'object' || !__handles.has(target)) { lifted.push(step); continue; }
    const proto = Object.getPrototypeOf(step);
    if (proto !== Object.prototype && proto !== __guestObjectPrototype && proto !== null) return { steps, held: new Map() };
    const rest = {};
    for (const key of Reflect.ownKeys(step)) {
      const own = Object.getOwnPropertyDescriptor(step, key);
      if (typeof key === 'symbol' || !('value' in own) || !own.enumerable) return { steps, held: new Map() };
      if (key !== 'target') rest[key] = own.value;
    }
    held.set(index, target);
    lifted.push(rest);
  }
  return { steps: lifted, held };
};
const __appBatchSteps = (steps) => {
  if (!Array.isArray(steps) || steps.length < 1 || steps.length > __APP_BATCH_MAX)
    throw __batchRefusal('app.batch(steps, options?) takes an array of 1 to ' + __APP_BATCH_MAX + ' steps');
  return steps.map((step, index) => {
    const at = 'app.batch step ' + index;
    if (step === null || typeof step !== 'object' || Array.isArray(step)) throw __batchRefusal(at + ' must be an object { method, ... }');
    const { method, ...given } = step;
    const kind = typeof method === 'string' ? __APP_STEP_NAMES[method] : undefined;
    if (kind === undefined)
      throw __batchRefusal(at + ' cannot run ' + JSON.stringify(method) + ' in a batch. It takes ' + Object.keys(__APP_STEP_FIELDS).join(', '));
    __only(at + ' (' + kind + ')', given, __APP_STEP_FIELDS[kind]);
    if (Array.isArray(given.target) || __winPt(given.target))
      throw __batchRefusal(at + ' needs an element, not a point: an earlier step can move what a point showed');
    if (kind === 'menu' && (!Array.isArray(given.path) || given.path.length < 1 || !given.path.every((part) => typeof part === 'string' && part.trim().length > 0)))
      throw __batchRefusal(at + " needs a menu path, such as ['File', 'New']");
    if (kind === 'press' && typeof given.key !== 'string') throw __batchRefusal(at + ' needs a key');
    if ((kind === 'type' || kind === 'selectText') && typeof given.text !== 'string') throw __batchRefusal(at + ' needs text');
    if (kind === 'setValue' && typeof given.value !== 'string') throw __batchRefusal(at + ' needs a text value');
    if (kind === 'scroll' && typeof given.direction !== 'string') throw __batchRefusal(at + ' needs a direction');
    return { kind, given };
  });
};
// The same public methods a single call uses build each step, so both take the same targets and options.
const __buildAppStep = (app, { kind, given }) => {
  const { target, text, value, key, path, direction, amount, ...options } = given;
  switch (kind) {
    case 'click': return app.click(target, options);
    case 'rightClick': return app.click(target, { ...options, button: 'right' });
    case 'type': return app.type(text, target, options);
    case 'setValue': return app.setValue(target, value);
    case 'press': return app.press(key, target, options);
    case 'scroll': return app.scroll(target, direction, amount);
    case 'menu': return app.menu(path, options);
    default: return app.selectText(target, text, options);
  }
};
const __batchStep = (kind, index, outcome, done) => {
  if (outcome.status === 'fulfilled') return { index, method: kind, ...done(outcome.value) };
  const error = __error(outcome.reason);
  return {
    index,
    method: kind,
    ok: false,
    verdict: error.code === 'not_run' ? 'not_run' : error.nothingSent ? 'refused' : 'unknown_outcome',
    code: error.code,
    reason: error.message,
    nothingSent: error.nothingSent === true,
    ...(error.nextStep !== undefined ? { nextStep: error.nextStep } : {}),
  };
};
const __appBatch = async (steps, options, app) => {
  const chosen = __only('app.batch options', options, ['settle', 'observeDiff']);
  if (['settle', 'observeDiff'].some((field) => chosen[field] !== undefined && typeof chosen[field] !== 'boolean'))
    throw __batchRefusal('settle and observeDiff must be booleans');
  const plan = __appBatchSteps(steps);
  if (plan.some((step) => step.given.target !== undefined && app.needsObserve(step.given.target))) await app.ensureObserved();
  const built = await app.collect(plan.map((step) => () => __buildAppStep(app, step)));
  const outcomes = await app.send(built, chosen.settle === true);
  const results = outcomes.map((outcome, index) => __batchStep(plan[index].kind, index, outcome, (reply) => app.done(reply, built[index].arg)));
  const failed = results.findIndex((step) => step.ok !== true);
  const sent = results.some((step) => step.ok === true || step.nothingSent === false);
  const halted = failed !== -1;
  // A step that seemed to do nothing also ends the batch, and the step behind it says only not_run.
  const stopped = halted ? results[failed > 0 && results[failed].verdict === 'not_run' ? failed - 1 : failed] : undefined;
  const verdict = halted ? stopped.verdict : results.every((step) => step.verdict === 'confirmed') ? 'confirmed'
    : results.some((step) => step.verdict === 'suspected_noop') ? 'suspected_noop' : 'unverifiable';
  __remember({ call: 'batch', verdict, completedSteps: halted ? failed : results.length, halted });
  // Nothing went out and the host refused the batch as a whole: that is an error like any refused call.
  if (!sent) {
    const reason = outcomes.find((outcome) => outcome.status === 'rejected' && __error(outcome.reason).code !== 'not_run');
    if (reason !== undefined) throw __error(reason.reason);
  }
  const last = outcomes[outcomes.length - 1];
  const wait = last.status === 'fulfilled' ? last.value.v?.settle : undefined;
  const settle = wait !== null && typeof wait === 'object' ? __settleShown(wait) : undefined;
  const result = { ok: !halted, verdict, completedSteps: halted ? failed : results.length, halted, nothingSent: !sent, steps: results, ...(settle !== undefined ? { settle } : {}) };
  if (chosen.observeDiff === true && sent) {
    // The steps already ran, so a failed read is reported beside them and never thrown.
    try { result.observation = await app.observe(); }
    catch (raw) {
      const error = __error(raw);
      result.observationError = { code: error.code, message: error.message };
    }
  }
  return result;
};
