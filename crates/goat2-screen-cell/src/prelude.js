// Ported from GOAT v1 ScreenTargetPrelude.ts and ScreenTabExtrasPrelude.ts @ 916b5ccc1b2.

const __freeze = Object.freeze;
const __objectValues = Object.values;
const __defineProperty = Reflect.defineProperty;
const __jsonStringify = JSON.stringify;
const __jsonParse = JSON.parse;
// Copy own data into null-prototype containers before JSON serialization. In
// particular, inherited guest toJSON methods never run while building a call.
const __safeStringify = (value) => {
  const active = new WeakSet();
  const copy = (item) => {
    if (item === null || typeof item !== 'object') {
      if (typeof item === 'function' || typeof item === 'symbol' || typeof item === 'bigint')
        throw new TypeError('Arguments must be JSON data.');
      return item;
    }
    if (active.has(item)) throw new TypeError('Arguments must not contain cycles.');
    active.add(item);
    const array = Array.isArray(item);
    const proto = Object.getPrototypeOf(item);
    if (proto !== null && proto !== Object.prototype && proto !== Array.prototype &&
        proto !== __guestObjectPrototype && proto !== __guestArrayPrototype)
      throw new TypeError('Arguments must be plain data.');
    const result = array ? [] : Object.create(null);
    if (array) Object.setPrototypeOf(result, null);
    const keys = Reflect.ownKeys(item);
    for (let i = 0; i < keys.length; i++) {
      const key = keys[i];
      if (typeof key !== 'string') throw new TypeError('Arguments must be plain data.');
      if (array && key === 'length') continue;
      const descriptor = Object.getOwnPropertyDescriptor(item, key);
      if (!descriptor || !('value' in descriptor) || !descriptor.enumerable)
        throw new TypeError('Arguments must be plain data.');
      Object.defineProperty(result, key, {value: copy(descriptor.value), enumerable: true, writable: true, configurable: true});
    }
    if (array) result.length = Object.getOwnPropertyDescriptor(item, 'length').value;
    active.delete(item);
    return result;
  };
  return __jsonStringify(copy(value));
};
const __valueSnapshot = (value) => {
  const json = __safeStringify(value);
  if (json === undefined || __bytes(json) > 65536)
    throw new TypeError('screen.values accepts bounded JSON only');
  const copy = __jsonParse(json);
  const freeze = (item) => {
    if (item !== null && typeof item === 'object') {
      const children = __objectValues(item);
      for (let index = 0; index < children.length; index++) freeze(children[index]);
      __freeze(item);
    }
  };
  freeze(copy);
  return copy;
};
var __screenValues = Object.create(null);
var __screenResults = [];
const __bindingKeys = new WeakMap();
const __referenceKeys = new WeakMap();
const __replyCallIds = new WeakMap();
const __errorCallIds = new WeakMap();
const __doneCallIds = new WeakMap();
let __debug = false;
const __values = new Proxy(__screenValues, {
  set(target, key, value) {
    if (typeof key !== 'string')
      throw new TypeError('screen.values accepts bounded JSON only');
    target[key] = __valueSnapshot(value);
    return true;
  },
  defineProperty(target, key, descriptor) {
    if (typeof key !== 'string' || !('value' in descriptor) || 'get' in descriptor || 'set' in descriptor)
      throw new TypeError('screen.values accepts bounded JSON only');
    return __defineProperty(target, key, { ...descriptor, value: __valueSnapshot(descriptor.value) });
  }
});
class ScreenError extends __guestError {
  constructor(code, message, nothingSent, host) {
    super(message);
    Object.defineProperty(this, 'name', { value: 'ScreenError', writable: true, configurable: true });
    Object.defineProperty(this, 'code', { value: code, enumerable: true, writable: true, configurable: true });
    Object.defineProperty(this, 'nothingSent', { value: nothingSent, enumerable: true, writable: true, configurable: true });
    if (host)
      for (const key of ['callId', 'effectStarted', 'nextStep', 'safety', 'refused', 'detail', 'rawCode', 'recoveryAction', 'retryAfterMs', 'evidence', 'receipts', 'limit'])
        if (host[key] !== undefined)
          Object.defineProperty(this, key, { value: __guestValue(host[key]), enumerable: true, writable: true, configurable: true });
  }
}
Object.freeze(ScreenError.prototype);
Object.freeze(ScreenError);
const __error = (raw) => {
  if (raw instanceof ScreenError) return raw;
  let host;
  try { host = typeof raw === 'string' ? __jsonParse(raw) : undefined; } catch (_) { host = undefined; }
  if (!host || typeof host.code !== 'string') return new ScreenError('unknown_outcome', String(raw), false);
  const safety = host.safety;
  const safe = safety === undefined || (safety !== null && typeof safety === 'object' && !Array.isArray(safety)
    && (safety.possibleCommit === undefined || safety.possibleCommit === false));
  const nothingSent = host.effectStarted === false && safe;
  const error = new ScreenError(host.code, host.message ?? host.nextStep ?? host.code, nothingSent, host);
  // An uncaught host failure reports this receipt verbatim, as the host gave it.
  __rememberReceipt(error, String(raw));
  return error;
};
const __remember = (entry) => {
  __screenResults.push(entry);
  if (__screenResults.length > 64) __screenResults.shift();
};
// The bytes that leave are the bytes checked: a handle in them would reach no element.
const __jsonCarriesHandle = (json) => {
  let found = false;
  __jsonParse(json, (key, value) => {
    if (key === 'elementHandle') found = true;
    return value;
  });
  return found;
};
const __handleRefusal = () =>
  new ScreenError('stale_reference', 'Pass an element handle from obs.ref(n) itself as the target argument; a copy, or a handle anywhere else, is refused and nothing was sent.', true);
const __sendJson = async (method, json, bindingKey) => {
  if (json !== undefined && __jsonCarriesHandle(json)) throw __handleRefusal();
  let out;
  try { out = await __host(method, json, bindingKey); }
  catch (raw) {
    const error = __error(raw && typeof raw === 'object' && 'payload' in raw ? raw.payload : raw);
    if (raw && typeof raw === 'object' && Number.isSafeInteger(raw.callId)) __errorCallIds.set(error, raw.callId);
    throw error;
  }
  const reply = __jsonParse(out.payload);
  if (reply !== null && typeof reply === 'object') __replyCallIds.set(reply, out.callId);
  if (out.bindingKey !== null && out.bindingKey !== undefined && reply.v !== null && typeof reply.v === 'object') {
    __bindingKeys.set(reply.v, out.bindingKey);
    const ref = reply.v.targetRef ?? reply.v;
    if (ref !== null && typeof ref === 'object') __referenceKeys.set(ref, out.bindingKey);
  }
  return reply;
};
const __send = async (method, args, bindingKey) => __sendJson(method, __safeStringify(args), bindingKey);
// Element input started without awaiting each call waits until the cell's code yields, then goes
// out as one batch group per run on a target (ScreenBatchGroups); any other call first sends what
// waits, so the cell's calls keep their order. Each call still gets its own reply. The runtime
// admits a group whole (__hostGroup) or refuses all of it before any goes out.
const __batchable = new Set(['click', 'right_click', 'type_text', 'set_value', 'press_key', 'scroll', 'drag', 'invoke_menu', 'select_text']);
const __batchWithoutTarget = new Set(['press_key', 'scroll', 'drag', 'invoke_menu', 'select_text']);
let __queued = [];
const __flush = () => {
  const queued = __queued;
  __queued = [];
  for (let start = 0; start < queued.length;) {
    let end = start + 1;
    while (end < queued.length && end - start < 16 && queued[end].bindingKey === queued[start].bindingKey) end++;
    const group = queued.slice(start, end);
    start = end;
    let jsons;
    try {
      jsons = group.map((entry, index) =>
        __safeStringify([group.length > 1 ? { ...entry.arg, batch: { index, size: group.length } } : entry.arg]));
    } catch (raw) { for (const entry of group) entry.reject(__error(raw)); continue; }
    if (jsons.some((json) => json !== undefined && __jsonCarriesHandle(json))) {
      for (const entry of group) entry.reject(__handleRefusal());
      continue;
    }
    if (group.length > 1) {
      const admitted = __hostGroup(__safeStringify(group.map((entry, index) => [entry.method, jsons[index]])), group[0].bindingKey);
      if (admitted !== true) {
        for (const entry of group) entry.reject(typeof admitted === 'string' ? __error(admitted) : new ScreenError('refused', 'screen call refused', true));
        continue;
      }
    }
    group.forEach((entry, index) => __sendJson(entry.method, jsons[index], entry.bindingKey).then(entry.resolve, entry.reject));
  }
};
// Arguments are plain data, so what is checked is what gets sent: no accessors, hidden or symbol
// keys, functions or class instances. A handle is accepted only where handleOk says, as a whole value.
const __argProblem = (root, handleOk) => {
  const seen = new Set();
  const pending = [[root, handleOk]];
  while (pending.length > 0) {
    const [value, allowed] = pending.pop();
    if (typeof value === 'function' || typeof value === 'symbol') return 'shape';
    if (value === null || typeof value !== 'object' || seen.has(value)) continue;
    if (__handles.has(value)) {
      if (allowed) continue;
      return 'handle';
    }
    if ('elementHandle' in value) return 'handle';
    if (seen.size >= 10000) return 'shape';
    seen.add(value);
    const proto = Object.getPrototypeOf(value);
    if (proto !== Object.prototype && proto !== Array.prototype && proto !== __guestObjectPrototype && proto !== __guestArrayPrototype && proto !== null) return 'shape';
    for (const key of Reflect.ownKeys(value)) {
      if (typeof key === 'symbol') return 'shape';
      if (key === 'elementHandle') return 'handle';
      const field = Object.getOwnPropertyDescriptor(value, key);
      if (!('value' in field)) return 'shape';
      if (!field.enumerable && !(Array.isArray(value) && key === 'length')) return 'shape';
      pending.push([field.value, false]);
    }
  }
  return undefined;
};
const __checkArgs = (args, targetSlots = []) => {
  for (let index = 0; index < args.length; index++) {
    const problem = __argProblem(args[index], targetSlots.includes(index));
    if (problem === 'handle')
      throw new ScreenError('stale_reference', 'Pass an element handle from obs.ref(n) itself as the target argument; a copy, or a handle anywhere else, is refused and nothing was sent.', true);
    if (problem === 'shape')
      throw new ScreenError('invalid_argument', 'Arguments are plain data: objects, arrays, strings, numbers and booleans, without getters, functions or class instances; nothing was sent.', true);
  }
};
const __refuseHandles = (value) => __checkArgs([value]);
const __reply = (method, args) => {
  __refuseHandles(args);
  if (__queued.length > 0) __flush();
  return __send(method, args, __referenceKeys.get(args[0]?.targetRef));
};
const __enqueue = (method, arg) => new Promise((resolve, reject) => {
  __refuseHandles(arg);
  if (__queued.length === 0) Promise.resolve().then(() => { if (__queued.length > 0) __flush(); });
  __queued.push({ method, arg, resolve, reject, bindingKey: __referenceKeys.get(arg.targetRef) });
});
const __tabQuery = (query) =>
  typeof query === 'string' ? (/^[a-z][a-z0-9+.-]*:/i.test(query) ? { url: query } : { tabId: query }) : query;
// Older call forms return the host's value as it was before Done carried timing.
const __plain = (value) => {
  if (value === null || typeof value !== 'object' || Array.isArray(value) || !('_timing' in value || '_noResult' in value)) return value;
  const { _timing: _t, _noResult: none, ...rest } = value;
  return none === true ? undefined : rest;
};
const __call = async (method, arg) => {
  const reply = await __reply(method, [arg]);
  const value = __plain(reply.v);
  const bindingKey = reply.v !== null && typeof reply.v === 'object' ? __bindingKeys.get(reply.v) : undefined;
  if (bindingKey !== undefined && value !== null && typeof value === 'object') __bindingKeys.set(value, bindingKey);
  return value;
};
// Convert only at the public boundary: internal validation keeps private prototypes.
const __surfaces = new WeakSet();
const __guestThen = __guestPromise.prototype.then;
const __guestValue = (value) => {
  if (value === null || typeof value !== 'object' || __surfaces.has(value) || __handles.has(value)) return value;
  const array = Array.isArray(value);
  const prototype = Object.getPrototypeOf(value);
  if (prototype !== null && prototype !== Object.prototype && prototype !== Array.prototype &&
      prototype !== __guestObjectPrototype && prototype !== __guestArrayPrototype) return value;
  const copy = array ? [] : Object.create(__guestObjectPrototype);
  if (array) Object.setPrototypeOf(copy, __guestArrayPrototype);
  for (const key of Reflect.ownKeys(value)) {
    const descriptor = Object.getOwnPropertyDescriptor(value, key);
    if ('value' in descriptor) descriptor.value = __guestValue(descriptor.value);
    Object.defineProperty(copy, key, descriptor);
  }
  const binding = __referenceKeys.get(value);
  if (binding !== undefined) __referenceKeys.set(copy, binding);
  return copy;
};
const __publicResult = (value) => {
  if (!(value instanceof Promise)) return __guestValue(value);
  const result = new __guestPromise((resolve, reject) => {
    Promise.prototype.then.call(value, result => {
      try { resolve(__guestValue(result)); } catch (error) { reject(error); }
    }, reject);
  });
  Object.defineProperty(result, 'then', { value: __guestThen, configurable: true, writable: true });
  return result;
};
const __checked = async (method, arg, queued = false) => {
  try { return await (queued ? __enqueue(method, arg) : __reply(method, [arg])); }
  catch (raw) {
    const error = __error(raw);
    __remember({ call: method, error: error.code, nothingSent: error.nothingSent });
    throw error;
  }
};
const __verdict = (reply) => reply.c === 'confirmed' ? 'confirmed' : reply.c === 'suspected_noop' ? 'suspected_noop' : reply.c === 'refused' ? 'refused' : 'unverifiable';
const __keys = (key, tab) => {
  if (typeof key !== 'string' || key.length === 0)
    throw new ScreenError('invalid_argument', 'A key must be a nonempty string; nothing was sent.', true);
  const parts = key === '+' ? ['+'] : key.split('+').filter((part) => part.length > 0);
  const last = parts.pop() ?? key;
  const names = tab
    ? { cmd: 'Meta', command: 'Meta', meta: 'Meta', ctrl: 'Control', control: 'Control', alt: 'Alt', option: 'Alt', shift: 'Shift' }
    : { cmd: 'command', command: 'command', meta: 'command', ctrl: 'control', control: 'control', alt: 'option', option: 'option', shift: 'shift' };
  const modifiers = parts.map((part) => {
    const name = names[part.toLowerCase()];
    if (!name) throw new ScreenError('invalid_argument', 'Unknown modifier ' + part + ' in ' + key, true);
    return name;
  });
  return { key: last, ...(modifiers.length ? { modifiers } : {}) };
};
const __secretRef = (secretRef) => {
  if (typeof secretRef !== 'string' || secretRef.length === 0)
    throw new ScreenError('invalid_argument', 'A secret reference must be a nonempty string; nothing was sent.', true);
};
const __afterInput = async (first, next) => {
  const done = await first();
  const firstId = __doneCallIds.get(done);
  try { return await next(); }
  catch (raw) {
    const error = __error(raw);
    const ids = [firstId, __errorCallIds.get(error)].filter((id) => Number.isSafeInteger(id));
    const message = 'Earlier screen calls were dispatched (call IDs ' + ids.join(', ') + '); the operation may have landed. ' + error.message;
    const detail = { dispatchedCallIds: ids, cause: { code: error.code, message: error.message } };
    const nextStep = 'Observe the target before retrying.';
    const partial = new ScreenError('unknown_outcome', message, false, { detail, nextStep });
    __rememberPartial(partial, __safeStringify({ code: 'unknown_outcome', message, nothingSent: false, detail, nextStep }));
    throw partial;
  }
};
// A documented method's options, query or tab condition with a key it does not take is refused
// unsent: a misnamed key (clickCount for count) would otherwise be dropped while the call succeeds.
const __aliases = { clickCount: 'count', clicks: 'count', timeout: 'timeoutMs', submit: 'send' };
const __only = (what, given, allowed) => {
  if (given === undefined || given === null) return {};
  if (typeof given !== 'object' || Array.isArray(given))
    throw new ScreenError('invalid_argument', what + ' is an object with ' + allowed.join(', ') + '; nothing was sent.', true);
  for (const key of Object.keys(given)) {
    if (allowed.includes(key)) continue;
    const hint = allowed.includes(__aliases[key]) ? __aliases[key] : allowed.find((each) => each.toLowerCase() === key.toLowerCase());
    throw new ScreenError('invalid_argument', what + ' does not take ' + key + (hint ? '; did you mean ' + hint + '?' : '.') +
      ' It takes ' + allowed.join(', ') + '; nothing was sent.', true);
  }
  return given;
};
const __winPt = (arg) =>
  arg !== null && typeof arg === 'object' && !Array.isArray(arg) &&
  Array.isArray(arg.window) && arg.window.length === 2;
const __handles = new WeakMap();
const __currentObservations = new Map();
const __sharedObservations = new Map();
const __lowInputResolvers = new WeakMap();
const __lowTargetInputs = new Set(['click', 'right_click', 'hover', 'drag', 'scroll', 'select_text',
  'set_value', 'press_key', 'type_text', 'select', 'tab_upload', 'tab_fill_secret']);
const __legacy = (arg) =>
  arg !== null && typeof arg === 'object' && !Array.isArray(arg) && !__winPt(arg) &&
  ('ref' in arg || 'elementRef' in arg || 'point' in arg || 'x' in arg || 'selector' in arg || 'targetRef' in arg ||
    'sourceRef' in arg || 'deltaY' in arg || 'deltaX' in arg || 'mode' in arg || 'baseObservationId' in arg || 'urlIncludes' in arg || 'loadState' in arg);
const __pointerMethods = new Set(['click', 'right_click', 'drag', 'scroll', 'move_cursor']);
const __inputs = new Set(['click', 'right_click', 'hover', 'drag', 'scroll', 'select_text', 'set_value', 'press_key',
  'type_text', 'select', 'tab_upload', 'tab_fill_secret', 'tab_fill_login', 'tab_fill_card', 'tab_fill_one_time_code', 'tab_dialog', 'tab_evaluate', 'navigate_tab', 'reload_tab', 'back_tab', 'forward_tab', 'bring_to_front', 'launch_app', 'invoke_menu']);

// Site note origins: omitted (the bound tab's origin) or an http(s) origin; anything else is refused before sending.
const __siteNoteOrigin = (origin) => {
  if (origin === undefined) return {};
  if (typeof origin !== 'string' || !/^https?:\/\/[^\s/?#]/i.test(origin))
    throw new ScreenError('invalid_argument', 'origin must be an http(s) origin such as https://example.com, or omitted for this tab; nothing was sent.', true);
  return { origin };
};

const __tabExtras = (tab, call, aim, act, seen, preflight) => ({
  fillLogin: async (secretRef, target) => {
    if (!tab) throw new ScreenError('unsupported', 'Login fill is only available on tabs.', true);
    __secretRef(secretRef);
    if (target !== undefined) {
      preflight({ secretRef });
      const named = typeof target === 'string' && seen.observation && seen.observation.elements.some((item) => item.name === target);
      const aimed = named ? aim({ name: target }) : aim(target);
      return __afterInput(() => act('click', 'click', aimed), () => call('tab_fill_login', { secretRef }));
    }
    return call('tab_fill_login', { secretRef });
  },
  fillOneTimeCode: async (secretRef, target) => {
    if (!tab) throw new ScreenError('unsupported', 'Code fill is only available on tabs.', true);
    __secretRef(secretRef);
    if (target !== undefined) {
      preflight({ secretRef });
      const named = typeof target === 'string' && seen.observation && seen.observation.elements.some((item) => item.name === target);
      const aimed = named ? aim({ name: target }) : aim(target);
      return __afterInput(() => act('click', 'click', aimed), () => call('tab_fill_one_time_code', { secretRef }));
    }
    return call('tab_fill_one_time_code', { secretRef });
  },
  fillCard: async (secretRef, target) => {
    if (!tab) throw new ScreenError('unsupported', 'Card fill is only available on tabs.', true);
    __secretRef(secretRef);
    if (target !== undefined) {
      preflight({ secretRef });
      const named = typeof target === 'string' && seen.observation && seen.observation.elements.some((item) => item.name === target);
      const aimed = named ? aim({ name: target }) : aim(target);
      return __afterInput(() => act('click', 'click', aimed), () => call('tab_fill_card', { secretRef }));
    }
    return call('tab_fill_card', { secretRef });
  },
  fillSecret: async (target, secretRef) => {
    if (!tab) throw new ScreenError('unsupported', 'Secret fill is only available on tabs.', true);
    __secretRef(secretRef);
    if (target && typeof target.selector === 'string') {
      __only('A target', target, ['selector']);
      return call('tab_fill_secret', { ...aim(target.selector), secretRef });
    }
    const named = typeof target === 'string' && seen.observation && seen.observation.elements.some((item) => item.name === target);
    if (typeof target === 'string' && !named) return call('tab_fill_secret', { ...aim(target), secretRef });
    const aimed = named ? aim({ name: target }) : aim(target);
    if (!aimed.ref) throw new ScreenError('unsupported', 'Name an observed element or a CSS selector.', true);
    preflight({ secretRef });
    return __afterInput(() => act('click', 'click', aimed), () => call('tab_fill_secret', { secretRef }));
  },
  upload: (target, files) => {
    if (!tab) throw new ScreenError('unsupported', 'Uploads are only available on tabs.', true);
    return call('tab_upload', { ...aim(target), files });
  },
  dialog: (action, promptText) => {
    if (!tab) throw new ScreenError('unsupported', 'Dialogs are only available on tabs.', true);
    return call('tab_dialog', { action, ...(promptText === undefined ? {} : { promptText }) });
  },
  evaluate: (expression) => {
    if (!tab) throw new ScreenError('unsupported', 'Evaluation is only available on tabs.', true);
    return call('tab_evaluate', { expression }).then((answer) => answer.result);
  },
  logs: (options = {}) => {
    if (!tab) throw new ScreenError('unsupported', 'Logs are only available on tabs.', true);
    return call('tab_logs', __only('logs options', options, ['since']));
  },
  readSiteNote: (origin) => {
    if (!tab) throw new ScreenError('unsupported', 'Site notes are only available on tabs.', true);
    return call('read_site_note', __siteNoteOrigin(origin));
  },
  writeSiteNote: (text, origin) => {
    if (!tab) throw new ScreenError('unsupported', 'Site notes are only available on tabs.', true);
    if (typeof text !== 'string')
      throw new ScreenError('invalid_argument', 'Site note text must be a string; nothing was sent.', true);
    return call('write_site_note', { text, ...__siteNoteOrigin(origin) });
  },
});

const __target = (binding, note, owner, extraProps = {}) => {
  const bindingKey = __bindingKeys.get(binding);
  if (bindingKey === undefined) throw new ScreenError('unknown_outcome', 'Target binding was not retained; observe before retrying.', false);
  let ref = __freeze({ ...(binding.targetRef ?? binding) });
  __referenceKeys.set(ref, bindingKey);
  let guestRef = __freeze(__guestValue(ref));
  let currentWindowId = extraProps.windowId;
  let currentNote = note;
  const tab = ref.kind === 'tab';
  const observationKey = __jsonStringify([ref.kind, ref.environmentId, ref.runId, ref.turnId, ref.id]);
  const priorSharedObs = __sharedObservations.get(observationKey);
  const reusedObs = priorSharedObs && priorSharedObs.targetRef && priorSharedObs.targetRef.generation === ref.generation ? priorSharedObs : undefined;
  const seen = { observation: reusedObs, image: undefined, replaced: false, retired: false };
  const preflight = (arg) => {
    if (!__inputFits(__safeStringify([{ ...arg, targetRef: ref }])))
      throw new ScreenError('invalid_argument', 'Input exceeds the remaining call or argument limit; nothing was sent.', true);
  };
  // Tab clicks keep their screenshot; any other tab input may scroll or change the page, so it retires it.
  const retire = () => { if (seen.image) seen.retired = true; seen.image = undefined; };
  // Older call forms reach the host directly.
  const call = (method, arg = {}) => {
    if (tab && __inputs.has(method) && method !== 'click' && method !== 'right_click') retire();
    const withRegion =
      !tab &&
      __pointerMethods.has(method) &&
      seen.image &&
      arg &&
      typeof arg === 'object' &&
      ('x' in arg || 'from_x' in arg) &&
      !('regionId' in arg) &&
      !('coordinate_space' in arg)
        ? { ...arg, regionId: seen.image.regionId }
        : arg;
    const args = { ...withRegion, ...(!tab && __debug && ['get_window_state', 'get_accessibility_tree', 'screenshot'].includes(method) ? { debug: true } : {}), targetRef: ref };
    if (method === 'tab_evaluate') return __call(method, args);
    if (method === 'read_site_note') return __call(method, args);
    if (method === 'write_site_note') return __call(method, args).then((value) => {
      if (tab && value && typeof value.siteNote === 'string') {
        currentNote = value.siteNote;
        const { siteNote: _siteNote, ...rest } = value;
        return rest;
      }
      return value;
    });
    if (method === 'tab_fill_secret' || method === 'tab_fill_login' || method === 'tab_fill_card' || method === 'tab_fill_one_time_code')
      return __checked(method, args).then((reply) => {
        __remember({ call: method, filled: reply.v?.filled === true });
        return reply.v;
      });
    if (__inputs.has(method)) return __reply(method, [args]).then((reply) => done(reply, args));
    return __call(method, args).then((value) => {
      if (tab && value && typeof value.siteNote === 'string') currentNote = value.siteNote;
      return value;
    });
  };
  const act = async (name, method, arg, verify = false, throwOnRefusal = false) => {
    if (tab && method !== 'click' && method !== 'right_click') retire();
    const reply = await __checked(method, { ...arg, targetRef: ref }, !tab && __batchable.has(method) && (__batchWithoutTarget.has(method) || arg.elementRef !== undefined || 'x' in arg));
    const result = done(reply, arg, verify, throwOnRefusal);
    if (result && result.verdict === 'refused') {
      __remember({ call: name, verdict: 'refused', refusalCode: result.refusalCode, nothingSent: result.nothingSent });
    } else {
      __remember({ call: name, verdict: __verdict(reply) });
    }
    __doneCallIds.set(result, __replyCallIds.get(reply));
    return result;
  };
  const done = (reply, arg, verify = false, throwOnRefusal = false) => {
    const verdict = __verdict(reply);
    const value = reply.v;
    const debug = __debug || arg.verify === true || verify;
    if (reply.c === 'refused') {
      const r = reply.r && typeof reply.r === 'object' ? reply.r : {};
      if (r.recoverable !== false) {
        const effectStarted = r.effectStarted === true;
        const nothingSent = r.nothingSent !== false && !effectStarted;
        const code = typeof r.code === 'string' ? r.code : 'driver_refused';
        const refusalCode = typeof r.refusalCode === 'string' ? r.refusalCode : 'driver_refused_unknown';
        const recoveryAction = r.recoveryAction === 'retry' ? 'retry' : 'use_different_tool';
        const reason = typeof r.reason === 'string' ? r.reason : 'The driver refused this step before input was sent.';
        const nextStep = typeof r.nextStep === 'string' ? r.nextStep : 'Re-observe and continue with an alternative route.';
        if (throwOnRefusal === true || arg.throwOnRefusal === true) {
          throw new ScreenError(code, reason, nothingSent, {
            effectStarted,
            nextStep,
            detail: refusalCode,
            rawCode: refusalCode,
            recoveryAction,
            ...(Number.isSafeInteger(r.retryAfterMs) ? { retryAfterMs: r.retryAfterMs } : {}),
            ...(reply.e?.length ? { evidence: reply.e } : {}),
          });
        }
        return {
          ok: false,
          verdict: 'refused',
          recoverable: true,
          effectStarted,
          nothingSent,
          code,
          refusalCode,
          recoveryAction,
          reason,
          nextStep,
          ...(typeof r.nextCall === 'string' ? { nextCall: r.nextCall } : {}),
          ...(typeof r.playbook === 'string' ? { playbook: r.playbook } : {}),
          ...(Number.isSafeInteger(r.retryAfterMs) ? { retryAfterMs: r.retryAfterMs } : {}),
          ...(reply.w?.length ? { warnings: reply.w } : {}),
          ...(debug ? { result: { debug: { value, evidence: reply.e ?? [] } } } : {}),
        };
      }
    }
    const isObj = value !== null && typeof value === 'object' && !Array.isArray(value);
    const observed = [...(isObj && Array.isArray(value._observed) ? value._observed : []), ...(reply.e ?? [])];
    const opened = [...new Set(observed.filter((line) => /^observed:window_opened:\d{1,16}$/.test(line)).map((line) => line.split(':')[2]))];
    const closed = observed.includes('observed:window_closed') && currentWindowId !== undefined ? [String(currentWindowId)] : [];
    const unchanged = isObj && value.pressed === false ? 'already in that state; nothing was sent' : '';
    const note = [unchanged, opened.length ? 'windows opened [' + opened.slice(0, 4).join(', ') + ']' : '', closed.length ? 'closed [' + closed.join(', ') + ']' : ''].filter(Boolean).join(' / ');
    return { ok: true, verdict, ...(note ? { note } : {}), ...(reply.w?.length ? { warnings: reply.w } : {}), ...(debug ? { result: { debug: { value, evidence: reply.e ?? [] } } } : {}) };

  };
  const checkEmptyTarget = (target) => {
    if (target !== null && typeof target === 'object' && __handles.has(target)) return;
    // A copied handle (JSON, spread, screen.values) loses its binding; refusing it keeps it from passing as options.
    if (target !== null && typeof target === 'object' && 'elementHandle' in target)
      throw new ScreenError('stale_reference', 'This element handle is a copy; take obs.ref(n) from a current observation in this cell.', true);
    if (target === undefined || target === null ||
        (typeof target === 'number' && !Number.isFinite(target)) ||
        (typeof target === 'object' && !Array.isArray(target) &&
          (Object.getPrototypeOf(target) === Object.prototype || Object.getPrototypeOf(target) === __guestObjectPrototype || Object.getPrototypeOf(target) === null) &&
          Reflect.ownKeys(target).length === 0))
      throw new ScreenError('invalid_argument', 'target is undefined: observe({diff:false}) for numbers', true);
  };
  const element = (target) => {
    checkTarget(target);
    const held = typeof target === 'object' && target !== null ? __handles.get(target) : undefined;
    if (held) {
      if (held.targetId !== ref.id) throw new ScreenError('stale_reference', 'This element belongs to another target.', true);
      if (!seen.observation || held.observationId !== seen.observation.observationId ||
          held.observationId !== __currentObservations.get(observationKey))
        throw new ScreenError('stale_reference', 'This observation has been retired; take a new handle.', true);
      return { ref: held };
    }
    const observation = seen.observation;
    if (!observation)
      throw new ScreenError(
        'stale_reference',
        typeof target === 'number' ? 'Numbers come from observe(); call it first.' : 'Observe before naming an element.',
        true,
      );
    if (typeof target === 'number') {
      const found = observation.elements.find((item) => item.index === target);
      if (!found) throw new ScreenError('stale_reference', 'No [' + target + '] in the latest observe; observe() then use the new numbers.', true);
      return found;
    }
    // An accessibility id is exact and the same in every language.
    if (typeof target === 'object' && target !== null && target.id !== undefined) {
      const byId = observation.elements.filter((item) => item.id === String(target.id));
      if (byId.length !== 1)
        throw new ScreenError(byId.length ? 'target_ambiguous' : 'target_missing',
          (byId.length ? byId.length + ' elements have ' : 'Nothing has ') + 'id ' + JSON.stringify(target.id) + '; use a number from observe.', true);
      return byId[0];
    }
    const name = typeof target === 'string' ? target : target.name;
    const role = typeof target === 'string' ? undefined : target.role;
    const fits = (item) => role === undefined || item.role.toLowerCase().includes(String(role).toLowerCase());
    let found = observation.elements.filter((item) => fits(item) && (name === undefined || item.name === name));
    if (found.length === 0 && name !== undefined)
      found = observation.elements.filter((item) => fits(item) && item.name.toLowerCase().includes(String(name).toLowerCase()));
    // An element with no name of its own, such as a cell or a generic box, is found by its text.
    if (found.length === 0 && name !== undefined)
      found = observation.elements.filter((item) => fits(item) && String(item.text ?? '').toLowerCase().includes(String(name).toLowerCase()));
    if (found.length !== 1)
      throw new ScreenError(found.length ? 'target_ambiguous' : 'target_missing',
        (found.length ? found.length + ' elements match ' : 'Nothing matches ') + JSON.stringify(target) + '; use a number from observe.', true);
    return found[0];
  };
  const shot = () => {
    if (!seen.image && seen.replaced)
      throw new ScreenError('stale_reference', 'The window this screenshot showed was replaced; take a new screenshot.', true);
    if (!seen.image && seen.retired)
      throw new ScreenError('stale_reference', 'An input or read since that screenshot ended its points. Take tab.screenshot() again.', true);
    if (!seen.image)
      throw new ScreenError(
        'invalid_argument',
        tab
          ? 'Points need a current screenshot: tab.screenshot() first.'
          : '[x, y] are screenshot pixels and this cell has no screenshot; use { window: [x, y] } window points, or take a screenshot.',
        true,
      );
    return seen.image;
  };
  const point = (target) => {
    if (__winPt(target)) {
      if (tab) throw new ScreenError('invalid_argument', 'Tabs take [x, y] pixels of their latest screenshot; { window: [x, y] } is for apps.', true);
      return { x: target.window[0], y: target.window[1], coordinate_space: 'window_points' };
    }
    const image = shot();
    if (!tab) return { x: target[0], y: target[1], regionId: image.regionId };
    return { point: { observationId: image.observationId, regionId: image.regionId, x: target[0], y: target[1] } };
  };
  // A misnamed key beside role and name or a window point (clickCount) would otherwise be dropped
  // unseen, so it is refused before any read or input.
  const checkTarget = (target) => {
    checkEmptyTarget(target);
    if (target !== null && typeof target === 'object' && __handles.has(target)) return;
    if (typeof target === 'string' && target.length > 0) return;
    if (typeof target === 'number' && Number.isInteger(target) && target >= 0) return;
    if (Array.isArray(target) && target.length === 2 && target.every(Number.isFinite)) return;
    if (target === null || typeof target !== 'object' || Array.isArray(target))
      throw new ScreenError('invalid_argument', 'Use an element, selector, observed number or point; nothing was sent.', true);
    __only('A target', target, __winPt(target) ? ['window'] : ['role', 'name', 'id']);
    if (__winPt(target) && target.window.every(Number.isFinite)) return;
    if (!__winPt(target) && ['role', 'name', 'id'].some((key) => typeof target[key] === 'string' && target[key].length > 0) &&
        ['role', 'name', 'id'].every((key) => target[key] === undefined || (typeof target[key] === 'string' && target[key].length > 0))) return;
    throw new ScreenError('invalid_argument', 'A target needs a name, role or id, or a valid point; nothing was sent.', true);
  };
  const aim = (target) => {
    checkTarget(target);
    if (Array.isArray(target) || __winPt(target)) return point(target);
    if (tab && typeof target === 'string') return { selector: target };
    const found = element(target);
    return tab ? { ref: found.ref } : { elementRef: found.ref };
  };
  // Legacy wire-shaped calls must identify their target just like the public forms.
  // Never forward raw references: only obs.ref() carries the identity binding.
  const legacyInput = (method, arg, dispatch = call) => {
    if (!arg || typeof arg !== 'object' || Array.isArray(arg)) {
      checkTarget(arg);
      throw new ScreenError('invalid_argument', 'Legacy input needs a selector or coordinates; nothing was sent.', true);
    }
    if (tab && (method === 'click' || method === 'right_click') && arg.count !== undefined &&
        !(Number.isInteger(arg.count) && arg.count >= 1 && arg.count <= 3))
      throw new ScreenError('invalid_argument', 'A tab click count is 1, 2 or 3.', true);
    if (tab && 'point' in arg && ['click', 'right_click', 'hover', 'scroll'].includes(method)) {
      if (['selector', 'x', 'y', 'ref', 'elementRef', 'targetRef', 'sourceRef', 'destinationRef', 'sourcePoint', 'toPoint', 'fromEnd', 'toEnd'].some((key) => key in arg))
        throw new ScreenError('invalid_argument', 'Use one target; nothing was sent.', true);
      const point = __only('A screenshot point', arg.point, ['observationId', 'regionId', 'x', 'y']);
      const image = shot();
      if (typeof image.observationId !== 'string' || typeof image.regionId !== 'string' ||
          point.observationId !== image.observationId || point.regionId !== image.regionId ||
          !Number.isFinite(point.x) || !Number.isFinite(point.y))
        throw new ScreenError('stale_reference', 'Use a point from the current screenshot; nothing was sent.', true);
      return dispatch(method, arg);
    }
    if (['ref', 'elementRef', 'point', 'targetRef', 'sourceRef', 'destinationRef', 'sourcePoint', 'toPoint', 'fromEnd', 'toEnd'].some((key) => key in arg))
      throw new ScreenError('invalid_argument', 'Use an observed handle for element references; nothing was sent.', true);
    if (method === 'scroll' && !['selector', 'x', 'y', 'name', 'role', 'id', 'mode', 'window'].some((key) => key in arg) &&
        (Number.isFinite(arg.deltaX) || Number.isFinite(arg.deltaY)) &&
        (arg.deltaX === undefined || Number.isFinite(arg.deltaX)) && (arg.deltaY === undefined || Number.isFinite(arg.deltaY)))
      return dispatch(method, arg);
    if (method === 'drag') {
      if (typeof arg.sourceSelector !== 'string' || typeof arg.destinationSelector !== 'string')
        throw new ScreenError('invalid_argument', 'Drag needs two named targets; nothing was sent.', true);
      const source = aim(arg.sourceSelector), destination = aim(arg.destinationSelector);
      return dispatch(method, { ...arg, sourceSelector: source.selector, destinationSelector: destination.selector,
        ...(source.ref ? { sourceRef: source.ref } : {}), ...(destination.ref ? { destinationRef: destination.ref } : {}) });
    }
    let resolved;
    if ('selector' in arg) {
      if ('x' in arg || 'y' in arg) throw new ScreenError('invalid_argument', 'Use one target; nothing was sent.', true);
      resolved = aim(arg.selector);
    }
    else if ('x' in arg || 'y' in arg) {
      if (!Number.isFinite(arg.x) || !Number.isFinite(arg.y))
        throw new ScreenError('invalid_argument', 'Coordinates need numeric x and y; nothing was sent.', true);
      resolved = { x: arg.x, y: arg.y };
    } else throw new ScreenError('invalid_argument', 'Legacy input needs a selector or coordinates; nothing was sent.', true);
    const { selector: _selector, ...rest } = arg;
    return dispatch(method, { ...rest, ...resolved });
  };
  const legacyKeyboard = (method, arg, dispatch = call) => {
    if (arg === null || typeof arg !== 'object' || Array.isArray(arg))
      throw new ScreenError('invalid_argument', 'Keyboard options must be an object; nothing was sent.', true);
    if (['selector', 'ref', 'elementRef', 'point', 'x', 'y', 'targetRef', 'mode', 'name', 'role', 'id'].some((key) => key in arg))
      return legacyInput(method, arg, dispatch);
    const required = method === 'press_key' ? 'key' : 'text';
    if (typeof arg[required] !== 'string' || !arg[required].length)
      throw new ScreenError('invalid_argument', 'Keyboard input needs ' + required + '; nothing was sent.', true);
    return dispatch(method, arg);
  };
  const needsImplicitObserve = (target) =>
    (checkTarget(target), true) &&
    !tab &&
    !seen.observation &&
    target !== null &&
    target !== undefined &&
    typeof target !== 'number' &&
    !Array.isArray(target) &&
    !__winPt(target) &&
    !__legacy(target) &&
    (typeof target === 'string' || (typeof target === 'object' && ('name' in target || 'role' in target || 'id' in target)));
  let implicitRead;
  const ensureObserved = () => {
    if (seen.observation) return Promise.resolve();
    if (!implicitRead) implicitRead = observe().finally(() => { implicitRead = undefined; });
    return implicitRead;
  };
  const remember = (observation) => {
    if (observation && observation.targetRef && observation.targetRef.id === ref.id &&
        ['kind', 'environmentId', 'runId', 'turnId'].every((field) => observation.targetRef[field] === ref[field]) &&
        observation.targetRef.generation > ref.generation) {
      ref = __freeze({ ...observation.targetRef });
      __referenceKeys.set(ref, bindingKey);
      guestRef = __freeze(__guestValue(ref));
      __lowInputResolvers.set(ref, lowInput);
      __lowInputResolvers.set(guestRef, lowInput);
      if (seen.image) { seen.image = undefined; seen.replaced = true; }
      const sheetMatch = typeof observation.scope === 'string' ? /^sheet \d+ of window (\d+)/.exec(observation.scope) : null;
      if (sheetMatch) {
        currentWindowId = Number(sheetMatch[1]);
        currentNote = (note ? note + '; ' : '') + 'sheet of window ' + sheetMatch[1];
      }
    }
    if (observation && Array.isArray(observation.elements)) {
      seen.observation = observation;
      __currentObservations.set(observationKey, observation.observationId);
      __sharedObservations.set(observationKey, observation);
    }
    if (observation && observation.image) { seen.image = observation.image; seen.replaced = false; seen.retired = false; }
    return observation;
  };
  const observe = async (arg = {}) => {
    const isTabBaseOnly = tab && arg !== null && typeof arg === 'object' && !Array.isArray(arg) &&
      'baseObservationId' in arg && !('mode' in arg) && !('ref' in arg) && !('elementRef' in arg) &&
      !('point' in arg) && !('x' in arg) && !('selector' in arg) && !('targetRef' in arg) &&
      !('sourceRef' in arg) && !('deltaY' in arg) && !('deltaX' in arg) && !('urlIncludes' in arg) && !('loadState' in arg);
    if (__legacy(arg) && !isTabBaseOnly) {
      try { const { elements: _elements, ...value } = remember(await call(tab ? 'observe' : 'get_accessibility_tree', arg)); return value; }
      catch (raw) { if (!tab && arg.after === undefined) seen.observation = undefined; throw __error(raw); }
    }
    __only('observe options', arg, tab ? ['diff', 'screenshot', 'interactiveOnly', 'fullPage', 'scope', 'baseObservationId'] : ['diff', 'screenshot', 'interactiveOnly', 'after', 'query', 'depth', 'within']);
    if (!tab && [arg.after, arg.query, arg.depth, arg.within].filter((each) => each !== undefined).length > 1)
      throw new ScreenError('invalid_argument', 'Pass one of after, query, depth or within; nothing was sent.', true);
    if (!tab && arg.within !== undefined && !seen.observation)
      throw new ScreenError('stale_reference', 'within reads part of the latest observe(); call observe() or observe({depth}) first.', true);
    // The host drops a tab's screenshot points on every read.
    if (tab) retire();
    if (!tab && arg.query !== undefined) __only('observe query', arg.query, ['role', 'name', 'text', 'id']);
    const explicitBase = tab && typeof arg.baseObservationId === 'string' && arg.baseObservationId.length > 0 ? arg.baseObservationId : undefined;
    if (tab && arg.baseObservationId !== undefined && explicitBase === undefined)
      throw new ScreenError('invalid_argument', 'baseObservationId must be a nonempty string; nothing was sent.', true);
    const diff = arg.diff !== false && (explicitBase !== undefined || seen.observation !== undefined);
    const page = !tab && (arg.after !== undefined || arg.within !== undefined);
    const base = diff ? { mode: 'diff', baseObservationId: explicitBase ?? seen.observation.observationId } : {};
    const options = tab
      ? { ...base, ...(arg.screenshot ? { screenshot: true } : {}), ...(arg.interactiveOnly ? { interactiveOnly: true } : {}), ...(arg.fullPage ? { fullPage: true } : {}), ...(arg.scope ? { scope: arg.scope } : {}) }
      : arg.within !== undefined ? { within: arg.within, withinBase: seen.observation.observationId }
      : page ? { after: arg.after, ...(seen.observation ? { baseObservationId: seen.observation.observationId } : {}) }
      : arg.query ? { mode: 'query', query: arg.query }
      : arg.depth !== undefined ? { depth: arg.depth }
      : { ...base, ...(arg.interactiveOnly ? { interactiveOnly: true } : {}) };
    const previous = seen.observation;
    let observation;
    let observationCallId;
    try {
      const reply = await __reply(tab ? 'observe' : 'get_accessibility_tree', [{ ...options, ...(!tab && __debug ? { debug: true } : {}), targetRef: ref }]);
      observationCallId = __replyCallIds.get(reply);
      const value = reply.v;
      if (tab && value && typeof value.siteNote === 'string') currentNote = value.siteNote;
      const samePage = page && seen.observation && value && value.observationId === seen.observation.observationId;
      observation = samePage ? value : remember(value);
      // A page's elements join the read it continues, so numbers and names from every page resolve.
      if (samePage && Array.isArray(value.elements)) {
        seen.observation = { ...seen.observation, elements: [...seen.observation.elements, ...value.elements.filter((item) => !seen.observation.elements.some((known) => known.index === item.index))] };
        __sharedObservations.set(observationKey, seen.observation);
      }
    }
    catch (raw) { if (!page) { seen.observation = undefined; __sharedObservations.delete(observationKey); } throw __error(raw); }
    if (!tab && arg.screenshot) {
      try {
        const prior = {};
        __doneCallIds.set(prior, observationCallId);
        await __afterInput(() => Promise.resolve(prior), async () => {
          const image = (await __reply('screenshot', [{ ...(__debug ? { debug: true } : {}), targetRef: ref }])).v;
          if (seen.observation && image && image.observationId !== seen.observation.observationId) seen.observation = undefined;
          seen.image = image;
          seen.replaced = false;
        });
      }
      catch (raw) { seen.observation = undefined; throw __error(raw); }
    }
    const { indexedText, elements: _elements, ...rest } = observation;
    if (Array.isArray(rest.omitted) && previous && previous.targetRef?.id === observation.targetRef?.id && previous.targetGeneration === observation.targetGeneration && Array.isArray(previous.omitted))
      rest.omitted = rest.omitted.map((item) => item.kind === 'frames' && item.detail && previous.omitted.some((old) => old.kind === 'frames' && old.detail === item.detail) ? { kind: 'frames' } : item);
    const shown = { text: indexedText, ...rest, ...(seen.image && arg.screenshot ? { image: seen.image } : {}) };
    __doneCallIds.set(shown, observationCallId);
    if (!__debug) for (const key of ['targetRef', 'targetGeneration', 'surfaceGeneration', 'phases'])
      if (key in shown) Object.defineProperty(shown, key, { value: shown[key], enumerable: false });
    // Cells written before text read indexedText; it is not enumerable, so results do not carry it twice.
    Object.defineProperty(shown, 'indexedText', { value: indexedText, enumerable: false });
    Object.defineProperty(shown, 'ref', { value: (index) => {
      const found = observation.elements.find((item) => item.index === index);
      if (!found) throw new ScreenError('stale_reference', 'No [' + index + '] in this observation.', true);
      const handle = Object.freeze({ elementHandle: observation.observationId + ':' + index });
      __handles.set(handle, Object.freeze({ ...found.ref }));
      return handle;
    }});
    __remember({ call: 'observe', mode: shown.mode, text: String(indexedText).slice(0, 4000) });
    return shown;
  };
  const condition = (wanted, timeoutMs) => {
    const arg = timeoutMs === undefined ? {} : { timeoutMs };
    if (!tab) {
      if (__legacy(wanted)) return { ...wanted, ...arg };
      __only('An app condition', wanted, ['role', 'name', 'value', 'enabled', 'selected', 'window', 'gone']);
      return { ...wanted, ...arg };
    }
    if (__legacy(wanted)) return { ...wanted, ...arg };
    __only('A tab condition', wanted, ['text', 'url', 'load', 'download', 'target', 'role', 'name', 'enabled', 'value', 'checked', 'selected', 'state']);
    return {
      ...arg,
      ...(wanted.text === undefined ? {} : { text: wanted.text }),
      // A url without * stays the substring any host reads; with * it is a whole-URL glob.
      ...(wanted.url === undefined ? {} : typeof wanted.url === 'string' && wanted.url.includes('*') ? { urlGlob: wanted.url } : { urlIncludes: wanted.url }),
      ...(wanted.download === undefined ? {} : { download: wanted.download }),
      ...(wanted.load === undefined ? {} : { loadState: wanted.load }),
      ...(wanted.enabled === undefined ? {} : { enabled: wanted.enabled }),
      ...(wanted.value === undefined ? {} : { value: wanted.value }),
      ...(wanted.checked === undefined ? {} : { checked: wanted.checked }),
      ...(wanted.selected === undefined ? {} : { selected: wanted.selected }),
      ...(wanted.state === undefined ? {} : { state: wanted.state }),
      ...(wanted.target === undefined ? {} : aim(wanted.target)),
      // {role, name} waits for an element that may not exist yet, so it names it by role.
      ...(wanted.target !== undefined || wanted.role === undefined
        ? {}
        : { selector: 'role=' + String(wanted.role) + (wanted.name === undefined ? '' : '[name=' + JSON.stringify(String(wanted.name)) + ' s]') }),
    };
  };
  const wait = async (wanted, timeoutMs) => {
    const reply = await __checked('wait_for', { ...condition(wanted, timeoutMs), targetRef: ref });
    const met = tab ? reply.v && reply.v.status === 'met' : reply.v && reply.v.met === true;
    __remember({ call: 'waitFor', met });
    return { met, ...(reply.v && typeof reply.v === 'object' ? reply.v : {}) };
  };
  const common = {
    kind: ref.kind,
    identity: ref.id,
    ...(tab && binding.tab && binding.tab.tabId !== undefined ? { tabId: binding.tab.tabId } : {}),
    environment: ref.environmentId,
    generation: ref.generation,
    ...(owner === undefined ? {} : { owner }),
    capabilities: tab
      ? ['observe', 'input', 'points', 'screenshot', 'selectors', 'read', 'fetch', 'navigate', 'claim']
      : ['observe', 'input', 'points', 'menu', 'launch', 'screenshot'],
    targetRef: ref,
    ...(note === undefined ? {} : { note }),
    observe,
    click: (target, options = {}) => {
      if (__legacy(target)) {
        if (options !== null && (typeof options !== 'object' || Object.keys(options).length > 0))
          throw new ScreenError('invalid_argument', 'click({selector, ...}) takes its options inside that object; nothing was sent.', true);
        return legacyInput('click', target);
      }
      // timeoutMs is a tab's wait for its target; action names an app's accessibility action.
      options = __only('click options', options, ['button', 'count', 'send', 'verify', 'modifiers', 'throwOnRefusal', ...(tab ? ['timeoutMs', 'checked'] : ['action'])]);
      if (['send', 'verify', 'checked', 'throwOnRefusal'].some((field) => options[field] !== undefined && typeof options[field] !== 'boolean'))
        throw new ScreenError('invalid_argument', 'send, verify and checked must be booleans; nothing was sent.', true);
      if (options.button !== undefined && options.button !== 'left' && options.button !== 'right')
        throw new ScreenError('invalid_argument', 'button is "left" or "right"; nothing was sent.', true);
      if (tab && options.count !== undefined && !(Number.isInteger(options.count) && options.count >= 1 && options.count <= 3))
        throw new ScreenError('invalid_argument', 'A tab click count is 1, 2 or 3.', true);
      if (options.modifiers !== undefined && (!Array.isArray(options.modifiers) || !options.modifiers.every((m) => ['cmd', 'shift', 'alt', 'ctrl'].includes(m))))
        throw new ScreenError('invalid_argument', 'modifiers must contain only cmd, shift, alt or ctrl; nothing was sent.', true);
      const run = () =>
        act('click', options.button === 'right' ? 'right_click' : 'click', {
          ...aim(target),
          ...(options.count !== undefined ? { count: options.count } : {}),
          ...(tab && options.timeoutMs !== undefined ? { timeoutMs: options.timeoutMs } : {}),
          ...(tab && options.checked !== undefined ? { checked: options.checked } : {}),
          ...(!tab && options.send === true ? { send: true } : {}),
          ...(!tab && options.action !== undefined ? { action: options.action } : {}),
          ...(options.modifiers !== undefined ? { modifiers: options.modifiers } : {}),
          ...(!tab && options.verify === true ? { verify: true } : {}),
        }, options.verify === true, options.throwOnRefusal === true);
      if (needsImplicitObserve(target)) {
        preflight(options);
        return ensureObserved().then(run);
      }
      return run();
    },
    // Tabs move the pointer over the target, which shows hover-only controls; apps cannot yet.
    hover: (target, options = {}) => {
      if (!tab) throw new ScreenError('unsupported', 'Apps cannot hover yet; nothing was sent.', true);
      options = __only('hover options', options, ['timeoutMs']);
      return act('hover', 'hover', {
        ...aim(target),
        ...(options.timeoutMs !== undefined ? { timeoutMs: options.timeoutMs } : {}),
      });
    },
    type: (text, target, options = {}) => {
      options = __only('type options', options, tab ? ['send', 'verify', 'throwOnRefusal'] : ['send', 'replace', 'verify', 'throwOnRefusal']);
      if (typeof text !== 'string' || ['send', 'replace', 'verify', 'throwOnRefusal'].some((field) => options[field] !== undefined && typeof options[field] !== 'boolean'))
        throw new ScreenError('invalid_argument', 'type needs text and boolean options; nothing was sent.', true);
      if (Array.isArray(target) || __winPt(target))
        throw new ScreenError('invalid_argument', 'Click the point first, then type without a target.', true);
      const run = () =>
        act('type', 'type_text', {
          text,
          ...(target === undefined ? {} : aim(target)),
          ...(!tab && options && options.replace === true ? { replace: true } : {}),
          ...(!tab && options && options.send === true ? { send: true } : {}),
          ...(!tab && options && options.verify === true ? { verify: true } : {}),
        }, options.verify === true, options.throwOnRefusal === true);
      if (target !== undefined && needsImplicitObserve(target)) {
        preflight({ text, ...options });
        return ensureObserved().then(run);
      }
      return run();
    },
    press: async (key, target, options = {}) => {
      // An object naming no element is the options, so a misspelt key is refused rather than aimed at.
      const targetIsSendOpts =
        target !== null && typeof target === 'object' && !Array.isArray(target) && !__winPt(target) &&
        Object.keys(target).length > 0 && Object.keys(target).every((key) => ['send', 'verify', 'holdMs', 'delivery_mode', 'deliveryMode', 'throwOnRefusal'].includes(key));
      const actualTarget = targetIsSendOpts ? undefined : target;
      const actualOpts = __only('press options', targetIsSendOpts ? target : options, ['send', 'verify', 'holdMs', 'delivery_mode', 'deliveryMode', 'throwOnRefusal']);
      const deliveryMode = actualOpts.delivery_mode ?? actualOpts.deliveryMode;
      if (actualOpts.delivery_mode !== undefined && actualOpts.deliveryMode !== undefined && actualOpts.delivery_mode !== actualOpts.deliveryMode)
        throw new ScreenError('invalid_argument', 'Pass either delivery_mode or deliveryMode, not conflicting values; nothing was sent.', true);
      if (['send', 'verify', 'throwOnRefusal'].some((field) => actualOpts[field] !== undefined && typeof actualOpts[field] !== 'boolean'))
        throw new ScreenError('invalid_argument', 'send and verify must be booleans; nothing was sent.', true);
      if (actualOpts.holdMs !== undefined && (!Number.isInteger(actualOpts.holdMs) || actualOpts.holdMs < 0 || actualOpts.holdMs > 30000))
        throw new ScreenError('invalid_argument', 'holdMs must be an integer from 0 to 30000; nothing was sent.', true);
      if (tab && actualOpts.holdMs !== undefined)
        throw new ScreenError('unsupported', 'Held keys are unavailable for tabs; nothing was sent.', true, { nextStep: 'Use an app target for held keys.' });
      if (deliveryMode !== undefined && deliveryMode !== 'background' && deliveryMode !== 'foreground')
        throw new ScreenError('invalid_argument', 'delivery_mode is "background" or "foreground"; nothing was sent.', true);
      if (deliveryMode === 'foreground' && actualOpts.send === true)
        throw new ScreenError('invalid_argument', 'delivery_mode "foreground" cannot be combined with send; nothing was sent.', true);
      if (tab && deliveryMode !== undefined)
        throw new ScreenError('unsupported', 'delivery_mode is for app targets; tabs take keys from the browser. Nothing was sent.', true, { nextStep: 'Leave delivery_mode out for tabs.' });
      if (!tab && (Array.isArray(actualTarget) || __winPt(actualTarget)))
        throw new ScreenError('invalid_argument', 'Click the point first, then press the key without a target.', true);
      const parsedKey = __keys(key, tab);
      if (tab && actualTarget !== undefined) preflight(parsedKey);
      const sendPress = () => act('press', 'press_key', {
        ...parsedKey,
        ...(!tab && actualTarget !== undefined ? aim(actualTarget) : {}),
        ...(!tab && actualOpts && actualOpts.send === true ? { send: true } : {}),
        ...(!tab && actualOpts && actualOpts.verify === true ? { verify: true } : {}),
        ...(!tab && actualOpts.holdMs !== undefined ? { holdMs: actualOpts.holdMs } : {}),
        ...(!tab && deliveryMode === 'foreground' ? { delivery_mode: 'foreground' } : {}),
      }, actualOpts.verify === true, actualOpts.throwOnRefusal === true);
      const run = () => tab && actualTarget !== undefined
        ? __afterInput(() => common.click(actualTarget), sendPress)
        : sendPress();
      if (actualTarget !== undefined && needsImplicitObserve(actualTarget)) {
        preflight({ ...parsedKey, ...actualOpts });
        return ensureObserved().then(run);
      }
      return run();
    },
    scroll: (target, direction, amount = 3) => {
      if (typeof direction !== 'string') return legacyInput('scroll', target);
      if (!['up', 'down', 'left', 'right'].includes(direction))
        throw new ScreenError('invalid_argument', 'scroll direction must be up, down, left or right; nothing was sent.', true);
      if (!Number.isInteger(amount) || amount < 1 || amount > 50)
        throw new ScreenError('invalid_argument', 'scroll amount must be an integer from 1 to 50; nothing was sent.', true);
      const sign = direction === 'up' || direction === 'left' ? -1 : 1;
      if (tab) {
        const delta = sign * amount * 100;
        return act('scroll', 'scroll', {
          ...(target === null || target === undefined ? {} : aim(target)),
          ...(direction === 'left' || direction === 'right' ? { deltaX: delta } : { deltaY: delta }),
        });
      }
      const run = () => {
        if (target === null || target === undefined)
          return act('scroll', 'scroll', { scrollCenter: true, direction, amount });
        return act('scroll', 'scroll', { ...aim(target), direction, amount });
      };
      return target !== null && target !== undefined && needsImplicitObserve(target) ? ensureObserved().then(run) : run();
    },
    setValue: (target, value, options = {}) => {
      if (value === undefined) return legacyInput('set_value', target);
      if (typeof value !== 'string') throw new ScreenError('invalid_argument', 'value must be text; nothing was sent.', true);
      if (Array.isArray(target) || __winPt(target))
        throw new ScreenError('invalid_argument', 'Name the field by number, selector or role and name; a point cannot hold a value.', true);
      const opts = __only('setValue options', options, ['throwOnRefusal']);
      if (opts.throwOnRefusal !== undefined && typeof opts.throwOnRefusal !== 'boolean')
        throw new ScreenError('invalid_argument', 'throwOnRefusal must be a boolean; nothing was sent.', true);
      const run = () =>
        act('setValue', 'set_value', tab ? { ...aim(target), text: value } : { ...aim(target), value }, false, opts.throwOnRefusal === true);
      if (needsImplicitObserve(target)) {
        preflight({ value });
        return ensureObserved().then(run);
      }
      return run();
    },
    drag: (...args) => {
      let [from, to, options = {}] = args;
      if (args.length < 2) return legacyInput('drag', from);
      options = __only('drag options', options, ['send', 'verify', 'throwOnRefusal']);
      if (['send', 'verify', 'throwOnRefusal'].some((field) => options[field] !== undefined && typeof options[field] !== 'boolean'))
        throw new ScreenError('invalid_argument', 'send and verify must be booleans; nothing was sent.', true);
      checkTarget(from);
      checkTarget(to);
      if (tab) {
        const source = aim(from);
        const target = aim(to);
        // A map or canvas drags between two screenshot points; an element and a point do not mix.
        if (source.point && target.point)
          return act('drag', 'drag', { point: source.point, toPoint: target.point }, options.verify === true, options.throwOnRefusal === true);
        if (source.point || target.point) throw new ScreenError('unsupported', 'Drag between two elements or two points [x, y].', true);
        return act('drag', 'drag', {
          ...(source.ref ? { sourceRef: source.ref } : { sourceSelector: source.selector }),
          ...(target.ref ? { destinationRef: target.ref } : { destinationSelector: target.selector }),
        }, options.verify === true, options.throwOnRefusal === true);
      }
      const run = () =>
        act('drag', 'drag', {
          fromEnd: aim(from),
          toEnd: aim(to),
          ...(options && options.send === true ? { send: true } : {}),
          ...(options && options.verify === true ? { verify: true } : {}),
        }, options.verify === true, options.throwOnRefusal === true);
      return needsImplicitObserve(from) || needsImplicitObserve(to)
        ? ensureObserved().then(run)
        : run();
    },
    // The timeout comes as a number, waitFor(c, 5000), or as options, waitFor(c, {timeoutMs: 5000}).
    waitFor: (wanted = {}, options = {}) =>
      wait(wanted, typeof options === 'number' ? options : __only('waitFor options', options, ['timeoutMs']).timeoutMs),
    // An app input no longer waits for its effect to settle, so verify gives the app 60 ms to show it.
    verify: (wanted = {}) => wait(wanted, tab ? 250 : 60),
    rightClick: (arg = {}) => legacyInput('right_click', arg),
    selectText: (target, text, options = {}) => {
      if (text === undefined) return legacyInput('select_text', target);
      if (Array.isArray(target) || __winPt(target))
        throw new ScreenError('invalid_argument', 'Name the field by number, id, or role and name; a point holds no text.', true);
      // A misspelled option must not fall back to selecting the whole match.
      const chosen = __only('selectText options', options, ['occurrence', 'prefix', 'suffix', 'selection', 'throwOnRefusal']);
      if (typeof text !== 'string' || (chosen.occurrence !== undefined && (!Number.isInteger(chosen.occurrence) || chosen.occurrence < 0)) ||
          ['prefix', 'suffix'].some((field) => chosen[field] !== undefined && typeof chosen[field] !== 'string') ||
          (chosen.selection !== undefined && !['text', 'cursor_before', 'cursor_after'].includes(chosen.selection)) ||
          (chosen.throwOnRefusal !== undefined && typeof chosen.throwOnRefusal !== 'boolean'))
        throw new ScreenError('invalid_argument', 'Invalid text or selection options; nothing was sent.', true);
      const { throwOnRefusal, ...wireChosen } = chosen;
      const run = () => act('selectText', 'select_text', { ...aim(target), text, ...wireChosen }, false, throwOnRefusal === true);
      if (needsImplicitObserve(target)) {
        preflight({ text, ...wireChosen });
        return ensureObserved().then(run);
      }
      return run();
    },
    pressKey: (arg = {}) => legacyKeyboard('press_key', arg),
    typeText: (arg = {}) => legacyKeyboard('type_text', arg),
  };
  const surface = tab ? {
    ...common,
    ...__tabExtras(tab, call, aim, act, seen, preflight),
    status: () => call('tab_status'),
    read: (arg = {}) => call('read_page', __only('read options', arg, ['format', 'offset', 'revision', 'maxBytes', 'maxChars', 'settleMs', 'timeoutMs', 'scope'])),
    fetch: async (url, options = {}) =>
      (await __checked('fetch_tab', { ...__only('fetch options', options, ['format', 'maxChars']), url, targetRef: ref })).v,
    claim: () => call('claim_tab'),
    keep: (reason = 'deliverable') => call('keep_tab', { reason }),
    goto: (url) => act('goto', 'navigate_tab', { url }),
    navigate: (url) => call('navigate_tab', { url }),
    reload: () => act('reload', 'reload_tab', {}),
    back: () => act('back', 'back_tab', {}),
    forward: () => act('forward', 'forward_tab', {}),
    close: () => call('close_tab'),
    select: (target, valueOrOptions) => {
      if (valueOrOptions === undefined) return legacyInput('select', target);
      checkTarget(target);
      if (Array.isArray(target) || __winPt(target))
        throw new ScreenError('invalid_argument', 'Name the select control by number, handle, selector or role and name; nothing was sent.', true);
      let choice;
      if (typeof valueOrOptions === 'string') {
        choice = { value: valueOrOptions };
      } else if (Array.isArray(valueOrOptions)) {
        choice = { values: valueOrOptions };
      } else if (valueOrOptions !== null && typeof valueOrOptions === 'object') {
        choice = __only('select options', valueOrOptions, ['value', 'label', 'values']);
      } else {
        throw new ScreenError('invalid_argument', 'select takes a string value, string array, or { value?, label?, values? }; nothing was sent.', true);
      }
      return act('select', 'select', { ...aim(target), ...choice });
    },
    // Without options, keep the observe({screenshot:true}) path; with region/format/quality,
    // call screenshot directly and retire element numbers so they wait for the next observe().
    screenshot: async (arg) => {
      if (arg === undefined || (arg !== null && typeof arg === 'object' && !Array.isArray(arg) && Object.keys(arg).length === 0)) {
        const { image, ms, phases } = await observe({ screenshot: true });
        seen.observation = undefined;
        return { ...(ms === undefined ? {} : { ms, phases }), ...image };
      }
      const opts = __only('screenshot options', arg, ['region', 'format', 'quality']);
      if (opts.region !== undefined) __only('screenshot region', opts.region, ['x', 'y', 'width', 'height']);
      const image = await call('screenshot', opts);
      seen.observation = undefined;
      if (image && typeof image === 'object') {
        seen.image = image;
        seen.replaced = false;
        seen.retired = false;
      }
      return image;
    },
  } : {
    ...common,
    ...__tabExtras(tab, call, aim, act, seen, preflight),
    ...extraProps,
    menu: (path, options = {}) => {
      const opts = __only('menu options', options, ['send', 'verify', 'throwOnRefusal']);
      if (['send', 'verify', 'throwOnRefusal'].some((field) => opts[field] !== undefined && typeof opts[field] !== 'boolean'))
        throw new ScreenError('invalid_argument', 'send, verify and throwOnRefusal must be booleans; nothing was sent.', true);
      return act('menu', 'invoke_menu', {
        path,
        ...(opts.send === true ? { send: true } : {}),
        ...(opts.verify === true ? { verify: true } : {}),
      }, opts.verify === true, opts.throwOnRefusal === true);
    },
    launch: () => act('launch', 'launch_app', {}),
    getWindowState: async (arg = {}) => {
      try { return remember(await call('get_window_state', arg)); }
      catch (raw) { seen.observation = undefined; throw __error(raw); }
    },
    verifyState: (arg = {}) => call('verify_state', arg),
    screenshot: async (arg = {}) => {
      try {
        const image = await call('screenshot', arg);
        if (seen.observation && image && image.observationId !== seen.observation.observationId) seen.observation = undefined;
        seen.image = image;
        seen.replaced = false;
        return image;
      } catch (raw) {
        seen.observation = undefined;
        throw __error(raw);
      }
    },
    bringToFront: () => call('bring_to_front'),
    endForeground: () => call('end_foreground'),
  };
  // Each method's arguments are checked before normalizing could drop anything; a handle only fills a target slot.
  const targetSlots = { click: [0], hover: [0], type: [1], press: [1], scroll: [0], setValue: [0], drag: [0, 1], selectText: [0], select: [0], fillSecret: [0], fillLogin: [1], fillCard: [1], fillOneTimeCode: [1], upload: [0] };
  for (const key of Object.keys(surface)) {
    const method = surface[key];
    if (typeof method !== 'function') continue;
    surface[key] = (...args) => {
      // Methods see a JSON snapshot of every other argument, so nothing can change or hide between check and send.
      const slots = targetSlots[key] ?? [];
      __checkArgs(args, slots);
      const plain = args.map((arg, index) => {
        if (arg === null || typeof arg !== 'object') return arg;
        if (__handles.has(arg) && slots.includes(index)) return arg;
        let copy;
        try { copy = __jsonParse(__safeStringify(arg)); }
        catch { throw new ScreenError('invalid_argument', 'Arguments are plain data that JSON can carry; nothing was sent.', true); }
        if (__handles.has(arg) || 'elementHandle' in arg || (copy !== null && typeof copy === 'object' && __argProblem(copy, false) === 'handle')) throw __handleRefusal();
        return copy;
      });
      __checkArgs(plain, slots);
      return __publicResult(method(...plain));
    };
  }
  Object.defineProperties(surface, {
    generation: { get: () => ref.generation, enumerable: true },
    targetRef: { get: () => guestRef, enumerable: true },
    note: { get: () => currentNote, enumerable: true },
    ...(!tab ? { windowId: { get: () => currentWindowId, enumerable: true } } : {}),
  });
  const lowSend = (name, value) => {
    if (tab && name !== 'click' && name !== 'right_click') retire();
    return __reply(name, [{ ...value, targetRef: ref }]).then((reply) => __plain(reply.v));
  };
  const lowInput = (method, arg) => {
    __checkArgs([arg]);
    const { targetRef: _targetRef, ...rest } = arg;
    const run = () => method === 'press_key' || method === 'type_text'
      ? legacyKeyboard(method, rest, lowSend)
      : legacyInput(method, rest, lowSend);
    if (!tab && method !== 'drag' && typeof rest.selector === 'string' && !seen.observation) {
      checkTarget(rest.selector);
      if (['x', 'y', 'ref', 'elementRef', 'point', 'sourceRef', 'destinationRef', 'sourcePoint', 'toPoint', 'fromEnd', 'toEnd'].some((key) => key in rest))
        throw new ScreenError('invalid_argument', 'Use an observed handle for element references; nothing was sent.', true);
      return ensureObserved().then(run);
    }
    return run();
  };
  lowInput.targetless = (method, arg) => {
    const { targetRef: _targetRef, ...rest } = arg;
    return lowSend(method, rest);
  };
  __lowInputResolvers.set(guestRef, lowInput);
  __lowInputResolvers.set(ref, lowInput);
  surface.capabilities = __guestValue(surface.capabilities);
  Object.setPrototypeOf(surface, __guestObjectPrototype);
  __surfaces.add(surface);
  return Object.freeze(surface);
};
const __tab = (bound) => __target(bound, bound.siteNote ?? undefined, bound.tab ? bound.tab.owner : undefined);
const __appTarget = (bound, key, launched, windowId) =>
  __target(bound, __note('app', String(key ?? '')), undefined, { launched, windowId });
// list_windows with a pid answers every layer; menu bar items and slivers are not windows to bind.
// It also keeps windows an app closed but still holds, which look like minimized ones: off screen.
const __own = (listed, pid) => (listed && listed.windows ? listed.windows : []).filter((item) =>
  item.pid === pid && (item.layer === undefined || item.layer === 0) &&
  !(item.bounds && (item.bounds.width <= 1 || item.bounds.height <= 1)));
const __windowNames = (items) => items.map((item) => item.window_id + (item.title ? ' ' + JSON.stringify(String(item.title)) : '')).join(', ');
// Without window_id: an app running with one window on screen binds it and nothing launches;
// several windows or processes are ambiguous, and windows all off screen are named, not guessed.
// A running app is never launched again, even with no window yet; a closed one is launched and
// its first window bound in that one launch_app call.
const __app = async (rawQuery) => {
  if (typeof rawQuery === 'string' && rawQuery.trim().length === 0)
    throw new ScreenError('invalid_argument', 'Name the app to bind.', true);
  if (typeof rawQuery !== 'string' && (rawQuery === null || typeof rawQuery !== 'object' || Array.isArray(rawQuery)))
    throw new ScreenError('invalid_argument', 'Pass an app name or {bundle_id, name, path, window_id}.', true);
  const query = typeof rawQuery === 'string' ? { name: rawQuery.trim() } : __only('app query', rawQuery, ['bundle_id', 'bundleId', 'name', 'path', 'window_id', 'windowId', 'mentionId', 'mention_id']);
  if (query.window_id !== undefined && query.windowId !== undefined && query.window_id !== query.windowId)
    throw new ScreenError('invalid_argument', 'Pass either window_id or windowId, not conflicting values; nothing was sent.', true);
  if (query.bundle_id !== undefined && query.bundleId !== undefined && query.bundle_id !== query.bundleId)
    throw new ScreenError('invalid_argument', 'Pass either bundle_id or bundleId, not conflicting values; nothing was sent.', true);
  if (query.mention_id !== undefined && query.mentionId !== undefined && query.mention_id !== query.mentionId)
    throw new ScreenError('invalid_argument', 'Pass either mention_id or mentionId, not conflicting values; nothing was sent.', true);
  const windowId = query.window_id ?? query.windowId;
  const bundle = query.bundle_id ?? query.bundleId;
  const mentionId = query.mentionId ?? query.mention_id;
  const { name, path } = query;
  if (mentionId !== undefined || (windowId !== undefined && path === undefined) || (bundle === undefined && name === undefined && path === undefined)) {
    const normalizedBind = {
      ...(bundle !== undefined ? { bundle_id: bundle } : {}),
      ...(name !== undefined ? { name } : {}),
      ...(windowId !== undefined ? { window_id: windowId } : {}),
      ...(mentionId !== undefined ? { mentionId } : {}),
    };
    return __appTarget(await __call('bind_app', normalizedBind), bundle ?? name ?? mentionId, false, windowId);
  }
  const listed = await __call('list_apps', {});
  // A reply cut at the channel's cap lists nothing: that is not "not running", so nothing launches.
  if (!listed || !Array.isArray(listed.apps))
    throw new ScreenError('target_missing', 'The app list came back incomplete, so whether ' + (bundle ?? name ?? path) + ' runs is unknown and nothing was launched. Pass window_id from screen.discover().', true);
  const rows = listed.apps;
  let id = bundle;
  let copyName;
  // A string query names an app by its name or its bundle id; one no row is named reads as an id.
  if (id === undefined && name !== undefined && path === undefined &&
      !rows.some((item) => item.name === name) && rows.some((item) => item.bundle_id === name))
    id = name;
  if (path !== undefined) {
    const copy = rows.find((item) => item.launch_path === path);
    if (!copy)
      throw new ScreenError('invalid_argument', 'list_apps does not list ' + path + '; another copy of that app may be running. Pass bundle_id to use the running copy.', true);
    id = copy.bundle_id ?? id;
    copyName = copy.name;
  }
  if (id === undefined && name !== undefined) {
    // A name stands for one app only when the rows it matches share one bundle id.
    const ids = [...new Set(rows.filter((item) => item.name === name && item.bundle_id).map((item) => item.bundle_id))];
    if (ids.length > 1)
      throw new ScreenError('target_ambiguous', name + ' names ' + ids.length + ' apps (' + ids.join(', ') + '); pass bundle_id.', true);
    // A process listed under that name without an id may be another app: the name alone cannot choose.
    const unnamed = rows.filter((item) => item.pid > 0 && item.running !== false && !item.bundle_id && item.name === name);
    if (ids.length === 1 && unnamed.length > 0)
      throw new ScreenError('target_ambiguous', name + ' is ' + ids[0] + ' and also a process listed without an id (pid ' + unnamed.map((item) => item.pid).join(', ') + '); pass bundle_id, or window_id from screen.discover() with name.', true);
    id = ids[0];
  }
  if (windowId !== undefined)
    return __appTarget(await __call('bind_app', { ...(id !== undefined ? { bundle_id: id } : { name: copyName }), window_id: windowId }), id ?? path, false, windowId);
  const label = id ?? name ?? path;
  const mine = rows.filter((item) => (id !== undefined ? item.bundle_id === id : item.name === name));
  const live = (item) => item.pid > 0 && item.running !== false;
  const running = mine.filter(live);
  // No app row carries the name: on Linux it can be a window's WM_CLASS, which screen.discover()
  // lists as app_name while the row is its interpreter (python3). One window on screen binds.
  if (mine.length === 0 && id === undefined && path === undefined) {
    const listedWindows = await __call('list_windows', {});
    // A list cut at the channel cap cannot show the window is not open, so nothing launches.
    if (!listedWindows || !Array.isArray(listedWindows.windows) || listedWindows.enumeration_complete === false)
      throw new ScreenError('target_missing', 'The window list came back incomplete, so whether ' + name + ' has a window is unknown and nothing was launched. Pass window_id from screen.discover().', true);
    const all = listedWindows.windows.filter((item) =>
      item.app_name === name && item.pid > 0 && (item.layer === undefined || item.layer === 0) &&
      !(item.bounds && (item.bounds.width <= 1 || item.bounds.height <= 1)));
    const shown = all.filter((item) => item.is_on_screen !== false);
    if (shown.length > 1)
      throw new ScreenError('target_ambiguous', name + ' has ' + shown.length + ' windows (' + __windowNames(shown) + '); pass window_id.', true);
    if (shown.length === 1)
      return __appTarget(await __call('bind_app', { name, window_id: shown[0].window_id }), name, false, shown[0].window_id);
    if (all.length > 0)
      throw new ScreenError('target_missing', name + ' has no window on screen; ' + __windowNames(all) + ' may be minimized or on another workspace. Pass window_id to bind one, or ask the person to show it.', true);
  }
  // Linux and Windows can list a running process without the id its installed row carries. A
  // shared display name does not prove it is this app, so it is named, never bound or relaunched.
  if (running.length === 0 && id !== undefined) {
    const names = new Set(mine.map((item) => item.name).filter((each) => typeof each === 'string'));
    const unproven = rows.filter((item) => live(item) && (item.bundle_id === undefined || item.bundle_id === null) && names.has(item.name));
    if (unproven.length > 0)
      throw new ScreenError('target_ambiguous', label + ' may be running as ' + unproven.map((item) => item.name + ' (pid ' + item.pid + ')').join(', ') + ', listed without its id; nothing was launched. If it is, pick its window in screen.discover() and call screen.app({name: ' + JSON.stringify(String(unproven[0].name)) + ', window_id}).', true);
  }
  const pids = [...new Set(running.map((item) => item.pid))];
  if (pids.length > 1) {
    // Several processes already run, so nothing launches; each is named with all of its windows.
    const each = [];
    for (const pid of pids) {
      let listedWindows;
      try { listedWindows = await __call('list_windows', { pid }); } catch (_) { listedWindows = undefined; }
      const ids = __own(listedWindows, pid).map((item) => item.window_id + (item.is_on_screen === false ? ' (off screen)' : ''));
      each.push('pid ' + pid + (ids.length ? ' window_id ' + ids.join(', ') : listedWindows ? ' no window' : ' windows unknown'));
    }
    throw new ScreenError('target_ambiguous', label + ' runs as ' + pids.length + ' processes (' + each.join('; ') + '); nothing was launched. Pass one window_id to screen.app.', true);
  }
  const by = (row) => (row.bundle_id ? { bundle_id: row.bundle_id } : { name: row.name });
  let wanted;
  if (pids.length === 1) {
    const listedWindows = await __call('list_windows', { pid: pids[0] });
    if (!listedWindows || !Array.isArray(listedWindows.windows) || listedWindows.enumeration_complete === false)
      throw new ScreenError('target_missing', 'The window list of ' + label + ' came back incomplete; nothing was launched. Pass window_id from screen.discover().', true);
    const all = __own(listedWindows, pids[0]);
    const own = all.filter((item) => item.is_on_screen !== false);
    const named = __windowNames;
    if (own.length > 1)
      throw new ScreenError('target_ambiguous', label + ' has ' + own.length + ' windows (' + named(own) + '); pass window_id.', true);
    if (own.length === 1)
      return __appTarget(await __call('bind_app', { ...by(running[0]), window_id: own[0].window_id }), label, false, own[0].window_id);
    if (all.length > 0)
      throw new ScreenError('target_missing', label + ' is running with no window on screen; ' + named(all) + ' may be minimized, hidden, on another Space or closed. Pass window_id to bind one, or ask the person to show it.', true);
    throw new ScreenError('target_missing', label + ' is running (pid ' + pids[0] + ') with no window yet, so nothing was launched. Call screen.app again once it shows a window, or ask the person to open one.', true);
  } else if (path !== undefined) {
    wanted = { path };
  } else {
    // Several installed copies of one bundle id and none running: the /Applications copy.
    const copies = [...new Set(mine.map((item) => item.launch_path).filter((each) => typeof each === 'string'))];
    const preferred = id !== undefined && copies.length > 1 ? copies.find((each) => each.startsWith('/Applications/')) : undefined;
    const row = mine[0];
    wanted = {
      ...(id !== undefined ? { bundle_id: id } : row && row.bundle_id ? { bundle_id: row.bundle_id } : {}),
      ...(name !== undefined ? { name } : row && typeof row.name === 'string' ? { name: row.name } : {}),
      ...(row && typeof row.launch_path === 'string' ? { launch_path: row.launch_path } : {}),
      ...(preferred === undefined ? {} : { prefer_path: preferred }),
    };
  }
  const reply = await __checked('launch_app', { ...wanted, bind: true });
  __remember({ call: 'launch', verdict: __verdict(reply) });
  return __appTarget(reply.v, reply.v.bundle_id ?? label, true, reply.v.windowId);
};
const __launch = async (query = {}) => {
  query = __only('launch query', query, ['bundle_id', 'bundleId', 'name', 'path']);
  const bundle = query.bundle_id ?? query.bundleId;
  const reply = await __checked('launch_app', {
    ...(bundle === undefined ? {} : { bundle_id: bundle }),
    ...(query.name === undefined ? {} : { name: query.name }),
    ...(query.path === undefined ? {} : { path: query.path }),
  });
  __remember({ call: 'launch', verdict: __verdict(reply) });
  return reply.v;
};
const __frozenPublicResult = (promise) => {
  const result = new __guestPromise((resolve, reject) => {
    Promise.prototype.then.call(promise, (value) => {
      try {
        const guest = __guestValue(value);
        resolve(guest !== null && typeof guest === 'object' ? __freeze(guest) : guest);
      } catch (error) { reject(error); }
    }, reject);
  });
  Object.defineProperty(result, 'then', { value: __guestThen, configurable: true, writable: true });
  return result;
};
const __cursor = (() => {
  const obj = Object.create(__guestObjectPrototype);
  obj.state = (...args) => __frozenPublicResult((async () => {
    if (args.length > 1 || (args.length === 1 && args[0] !== undefined))
      throw new ScreenError('invalid_argument', 'screen.cursor.state() takes no arguments; nothing was sent.', true);
    return __call('cursor_state', {});
  })());
  obj.setEnabled = (...args) => __frozenPublicResult((async () => {
    if (args.length !== 1 || typeof args[0] !== 'boolean')
      throw new ScreenError('invalid_argument', 'screen.cursor.setEnabled(enabled) requires a boolean; nothing was sent.', true);
    return __call('cursor_set_enabled', { enabled: args[0] });
  })());
  __surfaces.add(obj);
  return Object.freeze(obj);
})();
const __screen = { values: __values, state: __guestState, cursor: __cursor,
  get debug() { return __debug; }, set debug(value) { __debug = value === true; },
  discover: async () => {
    const result = { apps: [], windows: [], tabs: [], unavailable: {} };
    try { result.apps = await __call('list_apps', {}); result.windows = await __call('list_windows', {}); }
    catch (error) { result.unavailable.desktop = String(error); }
    try { result.tabs = await __call('list_tabs', {}); }
    catch (error) { result.unavailable.browser = String(error); }
    return result;
  },
  app: async (query = {}) => __app(query),
  launch: __launch,
  menuBarExtras: (options = {}) => __call('list_menu_bar_extras', {
    ...(options && Number.isSafeInteger(options.pid) ? { pid: options.pid } : {}),
    ...(options && Number.isSafeInteger(options.owner_pid) ? { owner_pid: options.owner_pid } : {}),
  }),
  tab: async (query = {}) =>
    __tab(await __call('select_tab', __tabQuery(typeof query === 'string' ? query : __only('tab query', query, ['tabId', 'url', 'mentionId', 'identity'])))),
  openTab: async (arg = {}) => __tab(await __call('open_tab', __only('openTab', arg, ['url']))),
  listTabs: () => __call('list_tabs', {}),
  ...Object.fromEntries([
    'list_apps', 'list_windows', 'list_menu_bar_extras', 'bind_app', 'get_window_state',
    'get_accessibility_tree', 'verify_state', 'screenshot', 'click', 'right_click', 'hover',
    'drag', 'scroll', 'type_text', 'press_key', 'set_value', 'bring_to_front', 'launch_app',
    'end_foreground', 'list_tabs', 'select_tab', 'open_tab', 'claim_tab', 'keep_tab',
    'navigate_tab', 'reload_tab', 'back_tab', 'forward_tab', 'close_tab', 'observe',
    'tab_status', 'read_page', 'select', 'select_text', 'wait_for', 'invoke_menu', 'fetch_tab',
    'tab_logs', 'tab_evaluate', 'tab_dialog', 'tab_upload', 'tab_fill_secret', 'tab_fill_login',
    'tab_fill_card', 'tab_fill_one_time_code', 'read_site_note', 'write_site_note',
  ].map(method => [method, async (...args) => {
    if (__lowTargetInputs.has(method)) {
      if (args.length !== 1 || !args[0] || typeof args[0] !== 'object' || Array.isArray(args[0]))
        throw new ScreenError('invalid_argument', 'Input needs one object with a bound target; nothing was sent.', true);
      __checkArgs(args);
      let resolve = __lowInputResolvers.get(args[0].targetRef);
      if (!resolve) {
        const bindingKey = __referenceKeys.get(args[0].targetRef);
        if (bindingKey !== undefined) {
          const binding = { targetRef: args[0].targetRef };
          __bindingKeys.set(binding, bindingKey);
          const surface = __target(binding);
          resolve = __lowInputResolvers.get(surface.targetRef);
          __lowInputResolvers.set(args[0].targetRef, resolve);
        }
      }
      if (!resolve) throw new ScreenError('stale_reference', 'Use targetRef from a bound target in this cell; nothing was sent.', true);
      return resolve(method, args[0]);
    }
    if (__inputs.has(method)) {
      __checkArgs(args);
      if (args.some((arg) => arg && typeof arg === 'object' &&
          ['ref', 'elementRef', 'point', 'sourceRef', 'destinationRef', 'sourcePoint', 'toPoint', 'fromEnd', 'toEnd', 'selector', 'x', 'y'].some((key) => key in arg)))
        throw new ScreenError('invalid_argument', 'This input does not accept an element target; nothing was sent.', true);
      if (args.length === 1 && args[0] && typeof args[0] === 'object') {
        const resolve = __lowInputResolvers.get(args[0].targetRef);
        if (resolve) return resolve.targetless(method, args[0]);
      }
    }
    return __plain((await __reply(method, args)).v);
  }])),
};
for (const key of Object.keys(__screen)) {
  const descriptor = Object.getOwnPropertyDescriptor(__screen, key);
  if (typeof descriptor.value === 'function') {
    const fn = descriptor.value;
    __screen[key] = (...args) => __publicResult(fn(...args));
  }
}
globalThis.screen = Object.freeze(__screen);
globalThis.console = Object.freeze({ log: (...args) => __log(args.map(String).join(' ')) });
