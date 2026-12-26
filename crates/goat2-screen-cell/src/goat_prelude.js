// Guest `goat.*` API for Universal Code Mode (D-2026-12-01-R).
// Runs in the trusted prelude realm alongside prelude.js and installs a frozen
// `globalThis.goat` object that is exposed into the guest realm before KEEP_DECLARATIONS.

const KV_MAX_KEY_BYTES = 128;
const KV_MAX_VALUE_BYTES = 16 * 1024;
const __GOAT_MAX_PARALLEL = 32;

const __goatForbiddenPaths = new Set([
  'surface.call',
  'goat_call',
  'code.run',
  'goat_run',
  'screen.run',
  'goat_screen_run',
]);

const __goatTaskPaths = new Set([
  'task.create',
  'goat_task_create',
  'thread.start',
  'goat_thread_start',
]);

class GoatError extends __guestError {
  constructor(code, message, effectStarted, extra) {
    super(message);
    Object.defineProperty(this, 'name', { value: 'GoatError', writable: true, configurable: true });
    Object.defineProperty(this, 'code', { value: code, enumerable: true, writable: true, configurable: true });
    const safety = extra && extra.safety;
    const safe = safety === undefined || (safety !== null && typeof safety === 'object' && !Array.isArray(safety)
      && (safety.possibleCommit === undefined || safety.possibleCommit === false));
    const nothingSent = effectStarted === false && safe;
    Object.defineProperty(this, 'nothingSent', { value: nothingSent, enumerable: true, writable: true, configurable: true });
    if (typeof effectStarted === 'boolean') {
      Object.defineProperty(this, 'effectStarted', { value: effectStarted, enumerable: true, writable: true, configurable: true });
    }
    const reason = extra && extra.reason !== undefined ? __guestValue(extra.reason) : undefined;
    Object.defineProperty(this, 'reason', { value: reason, enumerable: true, writable: true, configurable: true });
    const retryable = extra && typeof extra.retryable === 'boolean' ? extra.retryable : false;
    Object.defineProperty(this, 'retryable', { value: retryable, enumerable: true, writable: true, configurable: true });
    if (extra) {
      for (const key of ['callId', 'nextStep', 'safety', 'refused', 'detail', 'evidence', 'receipts', 'limit']) {
        if (extra[key] !== undefined) {
          Object.defineProperty(this, key, { value: __guestValue(extra[key]), enumerable: true, writable: true, configurable: true });
        }
      }
    }
  }
}
Object.freeze(GoatError.prototype);
Object.freeze(GoatError);

class BudgetExceeded extends GoatError {
  constructor(resource, limit, used, effectStarted) {
    const message =
      'Budget exceeded for ' + resource + ' (used ' + used + ', limit ' + limit + ').';
    super('budget_exceeded', message, effectStarted === true, {
      reason: 'budget_exceeded',
      retryable: false,
      limit,
    });
    Object.defineProperty(this, 'name', {
      value: 'BudgetExceeded',
      writable: true,
      configurable: true,
    });
    Object.defineProperty(this, 'resource', {
      value: resource,
      enumerable: true,
      writable: true,
      configurable: true,
    });
    Object.defineProperty(this, 'limit', {
      value: limit,
      enumerable: true,
      writable: true,
      configurable: true,
    });
    Object.defineProperty(this, 'used', {
      value: used,
      enumerable: true,
      writable: true,
      configurable: true,
    });
  }
}
Object.freeze(BudgetExceeded.prototype);
Object.freeze(BudgetExceeded);

const __goatSyncScopes = [];
const __goatLiveScopes = new Set();
let __goatSameTurnSiblingOf = null;
let __goatSameTurnClearQueued = false;

const __goatArmSameTurnClear = () => {
  if (__goatSameTurnClearQueued) return;
  __goatSameTurnClearQueued = true;
  Promise.resolve().then(() => {
    __goatSameTurnClearQueued = false;
    __goatSameTurnSiblingOf = null;
  });
};

const __resetGoatBudgets = () => {
  __goatSyncScopes.length = 0;
  __goatLiveScopes.clear();
  __goatSameTurnSiblingOf = null;
  __goatSameTurnClearQueued = false;
};

const __goatResolveAmbientScope = () => {
  if (__goatSyncScopes.length > 0) {
    return __goatSyncScopes[__goatSyncScopes.length - 1];
  }
  if (__goatLiveScopes.size === 0) {
    return null;
  }
  let leaf = null;
  let leafCount = 0;
  for (const scope of __goatLiveScopes) {
    if (scope.liveChildren === 0) {
      leaf = scope;
      leafCount++;
    }
  }
  if (leafCount === 1) {
    return leaf;
  }
  throw new GoatError(
    'invalid_argument',
    'Concurrent goat.withBudget scopes are active; call methods on the scoped handle passed to fn(scoped).',
    false,
    { reason: 'ambiguous_concurrent_budget_scope', retryable: false },
  );
};

const __goatResolveBoundOrAmbient = (boundScope) => {
  if (boundScope === undefined) {
    return __goatResolveAmbientScope();
  }
  if (boundScope !== null && boundScope.closed) {
    throw __goatInvalid(
      'Cannot use a goat.withBudget scoped handle after its budget scope has exited.',
      'budget_scope_closed',
    );
  }
  return boundScope;
};

const __goatScopeChain = (scope) => {
  const chain = [];
  for (let cur = scope; cur !== null; cur = cur.parent) {
    if (cur.closed) {
      throw __goatInvalid(
        'Cannot use a goat.withBudget scoped handle after an enclosing budget scope has exited.',
        'budget_scope_closed',
      );
    }
    chain.push(cur);
  }
  return chain;
};

const __goatCheckWallChain = (chain, effectStarted) => {
  if (chain.length === 0) return undefined;
  const nowMs = __goatBudgetState()[3];
  let minRemaining;
  for (let i = 0; i < chain.length; i++) {
    const s = chain[i];
    if (!s.enforceWallMs) continue;
    const elapsed = nowMs >= s.startMs ? nowMs - s.startMs : 0;
    if (elapsed >= s.maxWallMs) {
      throw new BudgetExceeded('wall_ms', s.maxWallMs, elapsed, effectStarted);
    }
    const rem = s.maxWallMs - elapsed;
    if (minRemaining === undefined || rem < minRemaining) {
      minRemaining = rem;
    }
  }
  return minRemaining;
};

const __goatCheckBeforeDispatch = (scope, callCount) => {
  if (scope === null) return undefined;
  const chain = __goatScopeChain(scope);
  const minRemaining = __goatCheckWallChain(chain, false);
  for (let i = 0; i < chain.length; i++) {
    const s = chain[i];
    if (s.enforceBytes && s.usedBytes > s.maxBytes) {
      throw new BudgetExceeded('bytes', s.maxBytes, s.usedBytes, false);
    }
  }
  if (callCount > 0) {
    for (let i = 0; i < chain.length; i++) {
      const s = chain[i];
      if (s.enforceCalls && s.usedCalls + callCount > s.maxCalls) {
        throw new BudgetExceeded('calls', s.maxCalls, s.usedCalls + callCount, false);
      }
    }
  }
  return minRemaining;
};

const __goatCommitDispatch = (scope, callCount) => {
  if (scope === null || callCount <= 0) return;
  for (let cur = scope; cur !== null; cur = cur.parent) {
    cur.usedCalls += callCount;
    cur.anyDispatched = true;
  }
};

const __goatAfterReply = (scope, payloadStr, isErrorReply) => {
  if (scope === null) return;
  const replyBytes = typeof payloadStr === 'string' ? __bytes(payloadStr) : 0;
  const chain = [];
  for (let cur = scope; cur !== null; cur = cur.parent) {
    cur.usedBytes += replyBytes;
    chain.push(cur);
  }
  if (isErrorReply) return;
  for (let i = 0; i < chain.length; i++) {
    const s = chain[i];
    if (s.enforceBytes && s.usedBytes > s.maxBytes) {
      throw new BudgetExceeded('bytes', s.maxBytes, s.usedBytes, true);
    }
  }
  __goatCheckWallChain(chain, true);
};

const __goatInvalid = (message, reason = 'invalid_argument') =>
  new GoatError('invalid_argument', message, false, { reason, retryable: false });

const __goatError = (raw) => {
  if (raw instanceof GoatError) return raw;
  let host;
  try { host = typeof raw === 'string' ? __jsonParse(raw) : undefined; } catch (_) { host = undefined; }
  if (!host || typeof host.code !== 'string') {
    return new GoatError('unknown_outcome', String(raw), undefined, { reason: 'unknown_outcome', retryable: false });
  }
  const effectStarted = typeof host.effectStarted === 'boolean' ? host.effectStarted : undefined;
  const message = host.message ?? host.reason ?? host.nextStep ?? host.code;
  const error = new GoatError(host.code, String(message), effectStarted, host);
  __rememberReceipt(error, String(raw));
  return error;
};

const __goatCaptureLine = () => {
  const stack = new Error().stack;
  if (typeof stack !== 'string') return undefined;
  const lines = stack.split('\n');
  const frames = [];
  for (let i = 0; i < lines.length; i++) {
    if (/^\s*at\s/.test(lines[i])) frames.push(lines[i]);
  }
  // frames[0] is __goatCaptureLine, frames[1] is the public goat.<method> wrapper.
  for (let i = 2; i < frames.length; i++) {
    const frame = frames[i];
    if (frame.includes('(native)')) continue;
    const match = /:(\d+)(?::\d+)?\)\s*$/.exec(frame);
    if (match) {
      const rawLine = Number(match[1]);
      // cell_scope.js plainCell and keptCell both prepend exactly 1 wrapper line before `\n${source}\n`.
      const adjusted = rawLine - 1;
      return adjusted >= 1 ? adjusted : undefined;
    }
  }
  return undefined;
};

const __goatValidatePath = (path) => {
  if (typeof path !== 'string' || path.length === 0 || path.length > 256 || path.trim() !== path) {
    throw __goatInvalid('path must be a non-empty string up to 256 characters.');
  }
  const lower = path.toLowerCase();
  if (lower === 'wait' || lower.endsWith('.wait') || lower.endsWith('_wait')) {
    throw __goatInvalid(
      "Wait calls ('" + path + "') are forbidden in code cells; return and let GOAT wake you.",
      'wait_forbidden',
    );
  }
  if (__goatForbiddenPaths.has(lower)) {
    throw __goatInvalid(
      "Recursive or meta call '" + path + "' is forbidden inside code cells.",
      'recursive_call_forbidden',
    );
  }
  return path;
};

const __goatCheckTaskWaitMode = (path, argsJson) => {
  if (!__goatTaskPaths.has(path.toLowerCase())) return;
  const parsed = __jsonParse(argsJson);
  const obj = parsed && parsed[0];
  if (
    obj &&
    Object.prototype.hasOwnProperty.call(obj, 'mode') &&
    typeof obj.mode === 'string' &&
    obj.mode.trim().toLowerCase() === 'wait'
  ) {
    throw __goatInvalid(
      "Wait mode ('mode: \"wait\"') is forbidden for '" + path + "' in code cells; use async mode and let GOAT wake you.",
      'wait_forbidden',
    );
  }
};

const __goatIsPlainObject = (value) => {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return false;
  const proto = Object.getPrototypeOf(value);
  return proto === null || proto === Object.prototype || proto === __guestObjectPrototype;
};

const __goatSerializeArgs = (args, label) => {
  if (args === undefined) return '[{}]';
  if (!__goatIsPlainObject(args)) {
    throw __goatInvalid(label + ' must be a plain object.');
  }
  try {
    return __safeStringify([args]);
  } catch (error) {
    throw __goatInvalid(label + ' must be plain JSON data: ' + (error && error.message ? error.message : String(error)));
  }
};

const __goatSend = async (
  method,
  path,
  argsJson,
  parallel,
  callLine,
  boundScope,
  preChargedCalls,
  preRemainingWallMs,
) => {
  const scope = __goatResolveBoundOrAmbient(boundScope);
  let remainingWallMs = preRemainingWallMs;
  if (!preChargedCalls) {
    remainingWallMs = __goatCheckBeforeDispatch(scope, 1);
  }
  let hostPromise;
  try {
    hostPromise = __goatHost(method, path, argsJson, parallel === true, callLine, remainingWallMs);
  } catch (raw) {
    throw __goatError(raw && typeof raw === 'object' && 'payload' in raw ? raw.payload : raw);
  }
  if (!preChargedCalls) {
    __goatCommitDispatch(scope, 1);
  }
  let out;
  try {
    out = await hostPromise;
  } catch (raw) {
    const errPayload = raw && typeof raw === 'object' && 'payload' in raw ? raw.payload : raw;
    __goatAfterReply(scope, typeof errPayload === 'string' ? errPayload : undefined, true);
    throw __goatError(errPayload);
  }
  __goatAfterReply(scope, out.payload, false);
  const reply = __jsonParse(out.payload);
  return reply.v;
};

const __goatAssertCodeMode = (api) => {
  try {
    __goatRequireCodeMode(api);
  } catch (raw) {
    throw __goatError(raw);
  }
};

const __goatCallImpl = async (path, args, callLine, boundScope) => {
  __goatAssertCodeMode('goat.call');
  const validPath = __goatValidatePath(path);
  const argsJson = __goatSerializeArgs(args, 'goat.call arguments');
  __goatCheckTaskWaitMode(validPath, argsJson);
  return __goatSend('goat.call', validPath, argsJson, false, callLine, boundScope, false, undefined);
};

const __goatDescribeImpl = async (queryOrArgs, callLine, boundScope) => {
  __goatAssertCodeMode('goat.describe');
  let argsJson;
  if (queryOrArgs === undefined) {
    argsJson = '[{}]';
  } else if (typeof queryOrArgs === 'string') {
    argsJson = __jsonStringify([{ query: queryOrArgs }]);
  } else if (__goatIsPlainObject(queryOrArgs)) {
    argsJson = __goatSerializeArgs(queryOrArgs, 'goat.describe arguments');
  } else {
    throw __goatInvalid('goat.describe expects a query string, plain object, or no arguments.');
  }
  return __goatSend(
    'goat.describe',
    'surface.describe',
    argsJson,
    false,
    callLine,
    boundScope,
    false,
    undefined,
  );
};

const __goatParallelImpl = async (calls, callLine, boundScope) => {
  __goatAssertCodeMode('goat.parallel');
  if (!Array.isArray(calls)) {
    throw __goatInvalid('goat.parallel expects an array of call specifications.');
  }
  const len = calls.length;
  const scope = __goatResolveBoundOrAmbient(boundScope);
  if (len === 0) {
    __goatCheckBeforeDispatch(scope, 0);
    return [];
  }
  if (len > __GOAT_MAX_PARALLEL) {
    throw __goatInvalid('goat.parallel accepts at most 32 concurrent calls.');
  }
  // Validate and serialize ALL entries up-front before dispatching any frame.
  const prepared = [];
  const paths = [];
  const argLens = [];
  for (let i = 0; i < len; i++) {
    const desc = Object.getOwnPropertyDescriptor(calls, i);
    if (!desc || !('value' in desc)) {
      throw __goatInvalid('goat.parallel entries must be plain values.');
    }
    const spec = desc.value;
    let entryPath;
    let entryArgs;
    if (Array.isArray(spec)) {
      if (spec.length < 1 || spec.length > 2) {
        throw __goatInvalid('goat.parallel tuple entry must be [path] or [path, args].');
      }
      const d0 = Object.getOwnPropertyDescriptor(spec, 0);
      if (!d0 || !('value' in d0)) {
        throw __goatInvalid('goat.parallel tuple entry must contain a plain path value.');
      }
      entryPath = __goatValidatePath(d0.value);
      if (spec.length === 2) {
        const d1 = Object.getOwnPropertyDescriptor(spec, 1);
        if (!d1 || !('value' in d1)) {
          throw __goatInvalid('goat.parallel tuple entry must contain a plain args value.');
        }
        entryArgs = d1.value;
      }
    } else if (__goatIsPlainObject(spec)) {
      const keys = Reflect.ownKeys(spec);
      let hasPath = false;
      for (let k = 0; k < keys.length; k++) {
        const key = keys[k];
        if (typeof key !== 'string' || (key !== 'path' && key !== 'args')) {
          throw __goatInvalid('goat.parallel entry object only accepts path and args.');
        }
        const field = Object.getOwnPropertyDescriptor(spec, key);
        if (!field || !('value' in field) || !field.enumerable) {
          throw __goatInvalid('goat.parallel entry object must have plain enumerable properties.');
        }
        if (key === 'path') {
          hasPath = true;
          entryPath = __goatValidatePath(field.value);
        } else if (key === 'args') {
          entryArgs = field.value;
        }
      }
      if (!hasPath) {
        throw __goatInvalid('goat.parallel entry object requires a path property.');
      }
    } else {
      throw __goatInvalid('Each goat.parallel entry must be {path, args} or [path, args].');
    }
    const entryJson = __goatSerializeArgs(entryArgs, 'goat.parallel entry arguments');
    __goatCheckTaskWaitMode(entryPath, entryJson);
    prepared.push([entryPath, entryJson]);
    paths.push(entryPath);
    argLens.push(__bytes(entryJson));
  }
  const remainingWallMs = __goatCheckBeforeDispatch(scope, prepared.length);
  try {
    __goatCanBatch(paths, argLens);
  } catch (raw) {
    throw __goatError(raw);
  }
  __goatCommitDispatch(scope, prepared.length);
  const promises = [];
  for (let i = 0; i < prepared.length; i++) {
    promises.push(
      __goatSend('goat.call', prepared[i][0], prepared[i][1], true, callLine, scope, true, remainingWallMs),
    );
  }
  // Drain every dispatched host call before rethrowing so catching BudgetExceeded or a
  // host error never leaves unawaitedCallIds or poisons the cell.
  const settled = await Promise.allSettled(promises);
  const values = [];
  for (let i = 0; i < settled.length; i++) {
    if (settled[i].status === 'rejected') {
      throw settled[i].reason;
    }
    values.push(settled[i].value);
  }
  return values;
};

const __goatTaskImpl = async (args, callLine, boundScope) => {
  __goatAssertCodeMode('goat.task');
  if (!__goatIsPlainObject(args)) {
    throw __goatInvalid('goat.task expects a plain object.');
  }
  let serialized;
  try {
    serialized = __safeStringify(args);
  } catch (error) {
    throw __goatInvalid('goat.task arguments must be plain JSON data: ' + (error && error.message ? error.message : String(error)));
  }
  const copy = __jsonParse(serialized);
  if (Object.prototype.hasOwnProperty.call(copy, 'mode') && copy.mode !== undefined && copy.mode !== 'async') {
    throw __goatInvalid("goat.task is fire-and-forget only; mode must be 'async'", 'wait_forbidden');
  }
  copy.mode = 'async';
  const argsJson = __jsonStringify([copy]);
  return __goatSend('goat.task', 'task.create', argsJson, false, callLine, boundScope, false, undefined);
};

const __goatValidateKvKey = (key) => {
  if (
    typeof key !== 'string' ||
    key.length === 0 ||
    __bytes(key) > KV_MAX_KEY_BYTES ||
    /[\x00-\x1f\x7f]/.test(key)
  ) {
    throw __goatInvalid(
      'KV key must be a non-empty string up to 128 UTF-8 bytes without control characters.',
    );
  }
  return key;
};

const __goatStoreImpl = async (key, value, callLine, boundScope) => {
  __goatAssertCodeMode('goat.store');
  __goatValidateKvKey(key);
  if (value === undefined) {
    throw __goatInvalid(
      'goat.store value must be JSON-serializable; use goat.delete(key) to remove.',
    );
  }
  let valJson;
  try {
    valJson = __safeStringify(value);
  } catch (error) {
    throw __goatInvalid(
      'goat.store value must be plain JSON data: ' +
        (error && error.message ? error.message : String(error)),
    );
  }
  if (typeof valJson !== 'string') {
    throw __goatInvalid(
      'goat.store value must be JSON-serializable; use goat.delete(key) to remove.',
    );
  }
  if (__bytes(valJson) > KV_MAX_VALUE_BYTES) {
    throw new GoatError('kv_limit', 'goat.store value exceeds 16 KiB limit.', false, {
      reason: 'kv_value_too_large',
      retryable: false,
    });
  }
  const argsJson = '[' + '{"key":' + __jsonStringify(key) + ',"value":' + valJson + '}]';
  await __goatSend('goat.store', 'goat.store', argsJson, false, callLine, boundScope, false, undefined);
  return undefined;
};

const __goatLoadImpl = async (key, callLine, boundScope) => {
  __goatAssertCodeMode('goat.load');
  __goatValidateKvKey(key);
  const reply = await __goatSend(
    'goat.load',
    'goat.load',
    __jsonStringify([{ key }]),
    false,
    callLine,
    boundScope,
    false,
    undefined,
  );
  return reply && reply.found === true ? reply.value : undefined;
};

const __goatDeleteImpl = async (key, callLine, boundScope) => {
  __goatAssertCodeMode('goat.delete');
  __goatValidateKvKey(key);
  const reply = await __goatSend(
    'goat.delete',
    'goat.delete',
    __jsonStringify([{ key }]),
    false,
    callLine,
    boundScope,
    false,
    undefined,
  );
  return Boolean(reply && reply.deleted);
};

const __goatParseBudgetOptions = (options) => {
  if (!__goatIsPlainObject(options)) {
    throw __goatInvalid('goat.withBudget options must be a plain object.');
  }
  const parsed = { maxCalls: undefined, maxWallMs: undefined, maxBytes: undefined };
  const keys = Reflect.ownKeys(options);
  for (let i = 0; i < keys.length; i++) {
    const key = keys[i];
    if (typeof key !== 'string' || (key !== 'maxCalls' && key !== 'maxWallMs' && key !== 'maxBytes')) {
      throw __goatInvalid(
        'goat.withBudget only accepts maxCalls, maxWallMs, and maxBytes.',
      );
    }
    const desc = Object.getOwnPropertyDescriptor(options, key);
    if (!desc || !('value' in desc) || !desc.enumerable) {
      throw __goatInvalid('goat.withBudget options must be plain enumerable data properties.');
    }
    const val = desc.value;
    if (typeof val !== 'number' || !Number.isInteger(val) || val < 1 || !Number.isSafeInteger(val)) {
      throw __goatInvalid(
        'goat.withBudget ' + key + ' must be a positive safe integer.',
      );
    }
    parsed[key] = val;
  }
  return parsed;
};

const __goatWithBudgetImpl = async (options, fn, boundScope) => {
  const parsed = __goatParseBudgetOptions(options);
  if (typeof fn !== 'function') {
    throw __goatInvalid('goat.withBudget requires a callback function.');
  }
  let parent;
  if (boundScope !== undefined) {
    parent = __goatResolveBoundOrAmbient(boundScope);
  } else if (__goatSyncScopes.length > 0) {
    parent = __goatSyncScopes[__goatSyncScopes.length - 1];
  } else if (__goatLiveScopes.size === 0) {
    parent = null;
  } else if (__goatSameTurnSiblingOf !== null) {
    parent = __goatSameTurnSiblingOf.parent;
  } else {
    parent = __goatResolveAmbientScope();
  }
  const hostState = __goatBudgetState();
  const hostMaxCalls = hostState[0];
  const hostMaxWallMs = hostState[1];
  const hostMaxBytes = hostState[2];
  const nowMs = hostState[3];
  const parentMaxCalls = parent !== null ? parent.maxCalls : hostMaxCalls;
  const parentMaxWallMs = parent !== null ? parent.maxWallMs : hostMaxWallMs;
  const parentMaxBytes = parent !== null ? parent.maxBytes : hostMaxBytes;

  if (parsed.maxCalls !== undefined && parsed.maxCalls > parentMaxCalls) {
    throw new GoatError(
      'invalid_argument',
      'goat.withBudget maxCalls (' + parsed.maxCalls + ') cannot exceed parent ceiling (' + parentMaxCalls + ').',
      false,
      { reason: 'budget_exceeds_parent', retryable: false, limit: parentMaxCalls },
    );
  }
  if (parsed.maxWallMs !== undefined && parsed.maxWallMs > parentMaxWallMs) {
    throw new GoatError(
      'invalid_argument',
      'goat.withBudget maxWallMs (' + parsed.maxWallMs + ') cannot exceed parent ceiling (' + parentMaxWallMs + ').',
      false,
      { reason: 'budget_exceeds_parent', retryable: false, limit: parentMaxWallMs },
    );
  }
  if (parsed.maxBytes !== undefined && parsed.maxBytes > parentMaxBytes) {
    throw new GoatError(
      'invalid_argument',
      'goat.withBudget maxBytes (' + parsed.maxBytes + ') cannot exceed parent ceiling (' + parentMaxBytes + ').',
      false,
      { reason: 'budget_exceeds_parent', retryable: false, limit: parentMaxBytes },
    );
  }

  if (parent !== null) {
    __goatCheckWallChain(__goatScopeChain(parent), false);
  }

  const scope = {
    parent,
    maxCalls: parsed.maxCalls !== undefined ? parsed.maxCalls : parentMaxCalls,
    maxWallMs: parsed.maxWallMs !== undefined ? parsed.maxWallMs : parentMaxWallMs,
    maxBytes: parsed.maxBytes !== undefined ? parsed.maxBytes : parentMaxBytes,
    enforceCalls: parsed.maxCalls !== undefined,
    enforceWallMs: parsed.maxWallMs !== undefined,
    enforceBytes: parsed.maxBytes !== undefined,
    startMs: nowMs,
    usedCalls: 0,
    usedBytes: 0,
    anyDispatched: false,
    liveChildren: 0,
    closed: false,
  };

  if (parent !== null) {
    parent.liveChildren++;
  }
  __goatLiveScopes.add(scope);
  const scopedApi = __goatCreateApi(scope);

  let rawResult;
  const prevSibling = __goatSameTurnSiblingOf;
  // Arm the unconditional end-of-turn clear BEFORE invoking `fn` so it always runs in FIFO
  // microtask order strictly ahead of any `await Promise.resolve()` continuation inside `fn`.
  __goatArmSameTurnClear();
  __goatSyncScopes.push(scope);
  try {
    rawResult = fn(scopedApi);
  } catch (err) {
    __goatSyncScopes.pop();
    __goatSameTurnSiblingOf = prevSibling;
    scope.closed = true;
    __goatLiveScopes.delete(scope);
    if (parent !== null) parent.liveChildren--;
    throw err;
  }
  __goatSyncScopes.pop();
  __goatSameTurnSiblingOf = scope;

  try {
    const value = await rawResult;
    __goatCheckWallChain(__goatScopeChain(scope), scope.anyDispatched);
    return value;
  } finally {
    scope.closed = true;
    __goatLiveScopes.delete(scope);
    if (parent !== null) parent.liveChildren--;
    if (__goatSameTurnSiblingOf === scope) {
      __goatSameTurnSiblingOf = null;
    }
  }
};

const __goatCreateApi = (boundScope) =>
  Object.freeze({
    call: Object.freeze(function call(path, args) {
      const callLine = __goatCaptureLine();
      return __publicResult(__goatCallImpl(path, args, callLine, boundScope));
    }),
    describe: Object.freeze(function describe(queryOrArgs) {
      const callLine = __goatCaptureLine();
      return __publicResult(__goatDescribeImpl(queryOrArgs, callLine, boundScope));
    }),
    parallel: Object.freeze(function parallel(calls) {
      const callLine = __goatCaptureLine();
      return __publicResult(__goatParallelImpl(calls, callLine, boundScope));
    }),
    task: Object.freeze(function task(args) {
      const callLine = __goatCaptureLine();
      return __publicResult(__goatTaskImpl(args, callLine, boundScope));
    }),
    store: Object.freeze(function store(key, value) {
      const callLine = __goatCaptureLine();
      return __publicResult(__goatStoreImpl(key, value, callLine, boundScope));
    }),
    load: Object.freeze(function load(key) {
      const callLine = __goatCaptureLine();
      return __publicResult(__goatLoadImpl(key, callLine, boundScope));
    }),
    delete: Object.freeze(function del(key) {
      const callLine = __goatCaptureLine();
      return __publicResult(__goatDeleteImpl(key, callLine, boundScope));
    }),
    notify: Object.freeze(function notify(message) {
      if (boundScope !== undefined) {
        __goatScopeChain(__goatResolveBoundOrAmbient(boundScope));
      }
      if (typeof message !== 'string' || message.trim().length === 0) {
        throw __goatInvalid('goat.notify expects a non-empty string message.');
      }
      try {
        __goatNotify(message);
      } catch (err) {
        throw __goatError(err);
      }
      return undefined;
    }),
    withBudget: Object.freeze(function withBudget(options, fn) {
      return __publicResult(__goatWithBudgetImpl(options, fn, boundScope));
    }),
    BudgetExceeded,
  });

const __goatApi = __goatCreateApi(undefined);

globalThis.goat = __goatApi;
