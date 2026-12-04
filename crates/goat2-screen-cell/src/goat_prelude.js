// Guest `goat.*` API for Universal Code Mode (D-2026-12-01-R).
// Runs in the trusted prelude realm alongside prelude.js and installs a frozen
// `globalThis.goat` object that is exposed into the guest realm before KEEP_DECLARATIONS.

<<<<<<< HEAD
const __GOAT_MAX_PARALLEL = 32;
||||||| parent of e3b36fee5ea (goat2_cm_2325_w2j: Code Mode KV store/load/delete, mid-cell notify, macOS Seatbelt default-deny, Windows ChannelOutput, and host-side task.create wait guard)
=======
const KV_MAX_KEY_BYTES = 128;
const KV_MAX_VALUE_BYTES = 16 * 1024;
const MAX_NOTIFY_PER_CELL = 32;
const MAX_NOTIFY_MESSAGE_BYTES = 1024;
const MAX_NOTIFY_TOTAL_BYTES = 16 * 1024;
>>>>>>> e3b36fee5ea (goat2_cm_2325_w2j: Code Mode KV store/load/delete, mid-cell notify, macOS Seatbelt default-deny, Windows ChannelOutput, and host-side task.create wait guard)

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

const __goatSend = async (method, path, argsJson, parallel, callLine) => {
  let out;
  try {
    out = await __goatHost(method, path, argsJson, parallel === true, callLine);
  } catch (raw) {
    throw __goatError(raw && typeof raw === 'object' && 'payload' in raw ? raw.payload : raw);
  }
  const reply = __jsonParse(out.payload);
  return reply.v;
};

const __goatCallImpl = async (path, args, callLine) => {
  const validPath = __goatValidatePath(path);
  const argsJson = __goatSerializeArgs(args, 'goat.call arguments');
  __goatCheckTaskWaitMode(validPath, argsJson);
  return __goatSend('goat.call', validPath, argsJson, false, callLine);
};

const __goatDescribeImpl = async (queryOrArgs, callLine) => {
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
  return __goatSend('goat.describe', 'surface.describe', argsJson, false, callLine);
};

const __goatParallelImpl = async (calls, callLine) => {
  if (!Array.isArray(calls)) {
    throw __goatInvalid('goat.parallel expects an array of call specifications.');
  }
  const len = calls.length;
  if (len === 0) return [];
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
  try {
    __goatCanBatch(paths, argLens);
  } catch (raw) {
    throw __goatError(raw);
  }
  const promises = [];
  for (let i = 0; i < prepared.length; i++) {
    promises.push(__goatSend('goat.call', prepared[i][0], prepared[i][1], true, callLine));
  }
  return Promise.all(promises);
};

const __goatTaskImpl = async (args, callLine) => {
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
  return __goatSend('goat.task', 'task.create', argsJson, false, callLine);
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

const __goatStoreImpl = async (key, value, callLine) => {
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
  await __goatSend('goat.store', 'goat.store', argsJson, false, callLine);
  return undefined;
};

const __goatLoadImpl = async (key, callLine) => {
  __goatValidateKvKey(key);
  const reply = await __goatSend('goat.load', 'goat.load', __jsonStringify([{ key }]), false, callLine);
  return reply && reply.found === true ? reply.value : undefined;
};

const __goatDeleteImpl = async (key, callLine) => {
  __goatValidateKvKey(key);
  const reply = await __goatSend('goat.delete', 'goat.delete', __jsonStringify([{ key }]), false, callLine);
  return Boolean(reply && reply.deleted);
};

const __goatApi = Object.freeze({
  call: Object.freeze(function call(path, args) {
    const callLine = __goatCaptureLine();
    return __publicResult(__goatCallImpl(path, args, callLine));
  }),
  describe: Object.freeze(function describe(queryOrArgs) {
    const callLine = __goatCaptureLine();
    return __publicResult(__goatDescribeImpl(queryOrArgs, callLine));
  }),
  parallel: Object.freeze(function parallel(calls) {
    const callLine = __goatCaptureLine();
    return __publicResult(__goatParallelImpl(calls, callLine));
  }),
  task: Object.freeze(function task(args) {
    const callLine = __goatCaptureLine();
    return __publicResult(__goatTaskImpl(args, callLine));
  }),
  store: Object.freeze(function store(key, value) {
    const callLine = __goatCaptureLine();
    return __publicResult(__goatStoreImpl(key, value, callLine));
  }),
  load: Object.freeze(function load(key) {
    const callLine = __goatCaptureLine();
    return __publicResult(__goatLoadImpl(key, callLine));
  }),
  delete: Object.freeze(function del(key) {
    const callLine = __goatCaptureLine();
    return __publicResult(__goatDeleteImpl(key, callLine));
  }),
  notify: Object.freeze(function notify(message) {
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
});

globalThis.goat = __goatApi;
