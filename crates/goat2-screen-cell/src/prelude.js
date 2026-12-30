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
// imageRefs the cell passed to screen.emitImage; the runtime reads them when the cell completes.
var __screenEmitted = [];
// Pending setTimeout ids of this cell; a cleared or fired id leaves the map.
const __timeouts = new Map();
const __resetCellTimers = () => {
  __screenEmitted.length = 0;
  for (const id of __timeouts.keys()) pending.delete(id);
  __timeouts.clear();
};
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
      for (const key of ['callId', 'effectStarted', 'nextStep', 'safety', 'refused', 'detail', 'rawCode', 'recoveryAction', 'retryAfterMs', 'retryable', 'candidates', 'candidateWindows', 'evidence', 'receipts', 'limit', 'batchSummary'])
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
    // The steps of one app.batch form a group of their own, never split and never joined by other calls.
    const batch = queued[start].batch;
    const most = batch === undefined ? 16 : __APP_BATCH_MAX;
    while (end < queued.length && end - start < most && queued[end].bindingKey === queued[start].bindingKey && queued[end].batch === batch) end++;
    const group = queued.slice(start, end);
    start = end;
    let jsons;
    try {
      const marker = (index) => ({
        index,
        size: group.length,
        ...(batch === undefined ? {} : { steps: true, ...(batch.settle && index === group.length - 1 ? { settle: true } : {}) }),
      });
      jsons = group.map((entry, index) =>
        __safeStringify([group.length > 1 || batch !== undefined ? { ...entry.arg, batch: marker(index) } : entry.arg]));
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
const __enqueue = (method, arg, batch) => new Promise((resolve, reject) => {
  __refuseHandles(arg);
  if (__queued.length === 0) Promise.resolve().then(() => { if (__queued.length > 0) __flush(); });
  __queued.push({ method, arg, batch, resolve, reject, bindingKey: __referenceKeys.get(arg.targetRef) });
});
const __LIST_TAB_SUMMARY_KEYS = ['title', 'owner', 'loading', 'canGoBack', 'canGoForward', 'controller', 'navPhase', 'surfaceGeneration', 'kept', 'keptReason', 'isPopup', 'openerTabId', 'adopted', 'hidden'];
// What an entry of screen.listTabs() also says about its tab: which browser holds it, and who opened it. A query cannot
// choose by these, so they are taken only beside the entry's tabId.
const __LIST_TAB_PLACE_KEYS = ['engine', 'backend', 'profile', 'origin', 'openedBy', 'externalTabId', 'isActive', 'pinned', 'windowMinimized', 'agentOwned'];
const __tabQuery = (query) => {
  if (typeof query === 'string') return /^[a-z][a-z0-9+.-]*:/i.test(query) ? { url: query } : { tabId: query };
  const listed = query !== null && typeof query === 'object' && typeof query.tabId === 'string' && query.tabId.length > 0 &&
    __LIST_TAB_PLACE_KEYS.some((key) => query[key] !== undefined);
  if (listed) {
    __only('tab query', query, ['tabId', 'url', ...__LIST_TAB_SUMMARY_KEYS, ...__LIST_TAB_PLACE_KEYS]);
    return { tabId: query.tabId };
  }
  const checked = __only('tab query', query, ['tabId', 'url', 'mentionId', 'identity', ...__LIST_TAB_SUMMARY_KEYS]);
  const hasSummaryKey = __LIST_TAB_SUMMARY_KEYS.some((key) => checked[key] !== undefined);
  if (hasSummaryKey) {
    if (typeof checked.tabId === 'string' && checked.tabId.length > 0) return { tabId: checked.tabId };
    if (typeof checked.url === 'string' && checked.url.length > 0) return { url: checked.url };
    throw new ScreenError('invalid_argument', 'Pass a tab entry with tabId or url from screen.listTabs(); nothing was sent.', true);
  }
  return checked;
};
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
// An app input's waitForSettle as the host takes it: true, or the times to use. The host keeps them
// in bounds; a time that is not a whole number of milliseconds is refused unsent.
const __settleWait = (given) => {
  if (given === undefined || given === false) return {};
  if (given === true) return { waitForSettle: true };
  const times = __only('waitForSettle', given, ['quietMs', 'noisyCeilingMs', 'timeoutMs']);
  if (given === null || Object.values(times).some((ms) => !Number.isSafeInteger(ms) || ms < 1))
    throw new ScreenError('invalid_argument', 'waitForSettle is true or { quietMs, noisyCeilingMs, timeoutMs } in whole milliseconds; nothing was sent.', true);
  return { waitForSettle: { ...times } };
};
// How such a wait ended, as the agent reads it.
const __settleShown = (wait) => ({
  settled: wait.settled === true,
  outcome: wait.outcome,
  reason: wait.reason,
  quietMs: wait.observed_quiet_ms,
  // Without event listeners only the window list was compared, which misses its content.
  watched: wait.settleMode === 'bounded_poll' ? 'window_list' : 'events',
  ...(wait.pageLoading === true ? { pageLoading: true } : {}),
  ...(typeof wait.nativeReason === 'string' ? { nativeReason: wait.nativeReason } : {}),
});
const __winPt = (arg) =>
  arg !== null && typeof arg === 'object' && !Array.isArray(arg) &&
  Array.isArray(arg.window) && arg.window.length === 2;
const __handles = new WeakMap();
const __currentObservations = new Map();
const __sharedObservations = new Map();
const __lowInputResolvers = new WeakMap();
const __lowTargetInputs = new Set(['click', 'right_click', 'hover', 'drag', 'scroll', 'select_text', 'select_option',
  'set_value', 'press_key', 'type_text', 'select', 'tab_upload', 'tab_fill_secret']);
const __legacy = (arg) =>
  arg !== null && typeof arg === 'object' && !Array.isArray(arg) && !__winPt(arg) &&
  ('ref' in arg || 'elementRef' in arg || 'point' in arg || 'x' in arg || 'selector' in arg || 'targetRef' in arg ||
    'sourceRef' in arg || 'deltaY' in arg || 'deltaX' in arg || 'mode' in arg || 'baseObservationId' in arg || 'urlIncludes' in arg || 'loadState' in arg);
const __pointerMethods = new Set(['click', 'right_click', 'drag', 'scroll', 'move_cursor']);
const __inputs = new Set(['click', 'right_click', 'hover', 'drag', 'scroll', 'select_text', 'set_value', 'press_key',
  'type_text', 'select', 'tab_upload', 'tab_fill_secret', 'tab_fill_login', 'tab_fill_card', 'tab_fill_one_time_code', 'tab_dialog', 'tab_evaluate', 'navigate_tab', 'reload_tab', 'back_tab', 'forward_tab', 'bring_to_front', 'launch_app', 'invoke_menu', 'select_option']);

// Site note origins: omitted (the bound tab's origin) or an http(s) origin; anything else is refused before sending.
const __siteNoteOrigin = (origin) => {
  if (origin === undefined) return {};
  if (typeof origin !== 'string' || !/^https?:\/\/[^\s/?#]/i.test(origin))
    throw new ScreenError('invalid_argument', 'origin must be an http(s) origin such as https://example.com, or omitted for this tab; nothing was sent.', true);
  return { origin };
};

// tab.route specs: 'abort' | 'continue' | { abort: true | errorReason } | { fulfill: { status?, headers?, body?, json?,
// contentType? } } | { continue: { headers?, removeHeaders? } } | { delay: ms }. Header objects become name/value lists.
const __routeHeaders = (what, headers) => {
  if (headers === undefined) return undefined;
  if (headers === null || typeof headers !== 'object' || Array.isArray(headers))
    throw new ScreenError('invalid_argument', what + ' is an object of header names to string values; nothing was sent.', true);
  return Object.entries(headers).map(([name, value]) => {
    if (typeof value !== 'string')
      throw new ScreenError('invalid_argument', what + ' values are strings; nothing was sent.', true);
    return { name, value };
  });
};
const __routeAction = (spec) => {
  if (spec === 'abort') return { action: { kind: 'abort' } };
  if (spec === 'continue') return { action: { kind: 'continue' } };
  const kinds = spec !== null && typeof spec === 'object' && !Array.isArray(spec) ? Object.keys(spec) : [];
  if (kinds.length !== 1 || !['abort', 'fulfill', 'continue', 'delay'].includes(kinds[0]))
    throw new ScreenError('invalid_argument', "route takes one of 'abort', 'continue', { abort }, { fulfill: {...} }, { continue: {...} } or { delay: ms }; nothing was sent.", true);
  const kind = kinds[0];
  const given = spec[kind];
  if (kind === 'abort') {
    if (given === true) return { action: { kind } };
    if (typeof given === 'string') return { action: { kind, errorReason: given } };
    throw new ScreenError('invalid_argument', 'abort takes true or an error reason such as "connection_refused"; nothing was sent.', true);
  }
  if (kind === 'delay') return { action: { kind, ms: given } };
  if (kind === 'continue') {
    const opts = __only('continue options', given, ['headers', 'removeHeaders']);
    const setHeaders = __routeHeaders('continue headers', opts.headers);
    return { action: { kind, ...(setHeaders ? { setHeaders } : {}), ...(opts.removeHeaders === undefined ? {} : { removeHeaders: opts.removeHeaders }) } };
  }
  const opts = __only('fulfill options', given, ['status', 'headers', 'body', 'json', 'contentType']);
  if (opts.body !== undefined && opts.json !== undefined)
    throw new ScreenError('invalid_argument', 'fulfill takes body or json, not both; nothing was sent.', true);
  if (opts.body !== undefined && typeof opts.body !== 'string')
    throw new ScreenError('invalid_argument', 'fulfill body is a string (use json for objects); nothing was sent.', true);
  const headers = __routeHeaders('fulfill headers', opts.headers);
  const body = opts.json !== undefined ? __safeStringify(opts.json) : opts.body;
  const contentType = opts.contentType ?? (opts.json !== undefined ? 'application/json' : undefined);
  return { action: { kind, status: opts.status ?? 200, ...(headers ? { headers } : {}), ...(body === undefined ? {} : { body }), ...(contentType === undefined ? {} : { contentType }) } };
};
// An app secret fill types into an observed element the host resolves for the bound window;
// points are refused because the host types secrets only into an element it can check.
// Whether a target names text beside it to tell controls with the same label apart.
const __isAnchored = (target) =>
  target !== null && typeof target === 'object' && !__handles.has(target) && (target.rowAnchor !== undefined || target.nearLabel !== undefined);
const __refuseAnchor = (what, target) => {
  if (__isAnchored(target))
    throw new ScreenError('invalid_argument', what + ' takes no rowAnchor or nearLabel; name the element by number, id or obs.ref(n). Nothing was sent.', true);
};
const __appFillTarget = (aim, target) => {
  __refuseAnchor('A secret fill', target);
  if (Array.isArray(target) || __winPt(target))
    throw new ScreenError('invalid_argument', 'An app secret fill needs an observed element (number, name, role/id or obs.ref(n)), not a point; nothing was sent.', true);
  const aimed = aim(target);
  if (!aimed || aimed.elementRef === undefined)
    throw new ScreenError('invalid_argument', 'An app secret fill needs an observed element (number, name, role/id or obs.ref(n)); nothing was sent.', true);
  return { elementRef: aimed.elementRef };
};
// The observed element a fill just clicked: the host needs it when the field is in a frame of another origin.
const __clicked = (aimed) => (aimed.ref === undefined ? {} : { clickedRef: aimed.ref });
const __tabExtras = (tab, call, aim, act, seen, preflight) => ({
  fillLogin: async (secretRef, target, passwordTarget) => {
    if (!tab) {
      __secretRef(secretRef);
      return call('app_fill_login', {
        secretRef,
        ...(target === undefined ? {} : { usernameTarget: __appFillTarget(aim, target) }),
        ...(passwordTarget === undefined ? {} : { passwordTarget: __appFillTarget(aim, passwordTarget) }),
      });
    }
    if (passwordTarget !== undefined)
      throw new ScreenError('invalid_argument', 'tab.fillLogin(secretRef, target?) fills the whole login from the username field; it takes no password target. Nothing was sent.', true);
    __secretRef(secretRef);
    if (target !== undefined) {
      preflight({ secretRef });
      const named = typeof target === 'string' && seen.observation && seen.observation.elements.some((item) => item.name === target);
      const aimed = named ? aim({ name: target }) : aim(target);
      return __afterInput(() => act('click', 'click', aimed), () => call('tab_fill_login', { secretRef, ...__clicked(aimed) }));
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
      return __afterInput(() => act('click', 'click', aimed), () => call('tab_fill_one_time_code', { secretRef, ...__clicked(aimed) }));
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
      return __afterInput(() => act('click', 'click', aimed), () => call('tab_fill_card', { secretRef, ...__clicked(aimed) }));
    }
    return call('tab_fill_card', { secretRef });
  },
  fillSecret: async (target, secretRef) => {
    if (!tab) {
      __secretRef(secretRef);
      if (target === undefined || target === null)
        throw new ScreenError('invalid_argument', 'app.fillSecret(target, secretRef) needs the observed field to fill; nothing was sent.', true);
      return call('app_fill_secret', { secretRef, target: __appFillTarget(aim, target) });
    }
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
    return __afterInput(() => act('click', 'click', aimed), () => call('tab_fill_secret', { secretRef, ...__clicked(aimed) }));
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
    // The raw value, or, when the browser cut it (string, node or depth caps), an explicit partial envelope so a cut
    // JSON or HTML string is never taken for the whole.
    return call('tab_evaluate', { expression }).then((answer) => answer && answer.truncated === true
      ? {
          truncated: true,
          value: answer.result,
          ...(Number.isSafeInteger(answer.totalChars) ? { totalChars: answer.totalChars } : {}),
          ...(Number.isSafeInteger(answer.returnedChars) ? { returnedChars: answer.returnedChars } : {}),
          ...(Number.isSafeInteger(answer.cutStrings) ? { cutStrings: answer.cutStrings } : {}),
          ...(Number.isSafeInteger(answer.omittedValues) ? { omittedValues: answer.omittedValues } : {}),
          nextStep: 'value is partial. Return less per call: slice long strings (e.g. evaluate("JSON.stringify(x).slice(4000, 8000)")), page arrays, or pick the fields you need.',
        }
      : answer.result);
  },
  logs: (options = {}) => {
    if (!tab) throw new ScreenError('unsupported', 'Logs are only available on tabs.', true);
    return call('tab_logs', __only('logs options', options, ['since']));
  },
  emulate: (options) => {
    if (!tab) throw new ScreenError('unsupported', 'Emulation is only available on tabs.', true);
    return call('tab_emulate', __only('emulate options', options, ['viewport', 'colorScheme', 'reducedMotion', 'offline', 'latencyMs', 'javaScriptEnabled', 'reset']));
  },
  setViewport: (width, height, options = {}) => {
    if (!tab) throw new ScreenError('unsupported', 'Viewport emulation is only available on tabs.', true);
    return call('tab_emulate', { viewport: { width, height, ...__only('setViewport options', options, ['deviceScaleFactor', 'isMobile', 'hasTouch']) } });
  },
  clearStorage: (options = {}) => {
    if (!tab) throw new ScreenError('unsupported', 'Clearing site storage is only available on tabs.', true);
    return call('tab_clear_storage', __only('clearStorage options', options, ['storages']));
  },
  network: (options = {}) => {
    if (!tab) throw new ScreenError('unsupported', 'Network inspection is only available on tabs.', true);
    return call('tab_network', __only('network options', options, ['url', 'method', 'status', 'resourceType', 'failedOnly', 'limit']));
  },
  wsFrames: (options = {}) => {
    if (!tab) throw new ScreenError('unsupported', 'WebSocket inspection is only available on tabs.', true);
    return call('tab_ws_frames', __only('wsFrames options', options, ['url', 'direction', 'limit']));
  },
  analyze: () => {
    if (!tab) throw new ScreenError('unsupported', 'Site analysis is only available on tabs.', true);
    return call('tab_analyze', {});
  },
  // Polls a read-only expression (the browser refuses side effects) until it is truthy; cookies are refused.
  waitForFunction: (expression, options = {}) => {
    if (!tab) throw new ScreenError('unsupported', 'waitForFunction is only available on tabs.', true);
    if (typeof expression !== 'string' || expression.trim().length === 0)
      throw new ScreenError('invalid_argument', 'waitForFunction takes an expression string (not a function); nothing was sent.', true);
    const opts = typeof options === 'number' ? { timeoutMs: options } : __only('waitForFunction options', options, ['timeoutMs', 'pollingMs']);
    return call('tab_wait_for_function', { expression, ...opts });
  },
  pdf: (options = {}) => {
    if (!tab) throw new ScreenError('unsupported', 'PDF printing is only available on tabs.', true);
    return call('tab_pdf', __only('pdf options', options, ['landscape', 'printBackground', 'scale', 'paper', 'pageRanges']));
  },
  exportHar: (options = {}) => {
    if (!tab) throw new ScreenError('unsupported', 'HAR export is only available on tabs.', true);
    return call('tab_export_har', __only('exportHar options', options, ['url', 'limit']));
  },
  route: (pattern, spec, options = {}) => {
    if (!tab) throw new ScreenError('unsupported', 'Routes are only available on tabs.', true);
    if (typeof pattern !== 'string' || pattern.length === 0)
      throw new ScreenError('invalid_argument', 'route takes a url glob string such as "*/api/*"; nothing was sent.', true);
    return call('tab_route', { pattern, ...__routeAction(spec), ...__only('route options', options, ['times']) });
  },
  unroute: (pattern) => {
    if (!tab) throw new ScreenError('unsupported', 'Routes are only available on tabs.', true);
    if (pattern !== undefined && (typeof pattern !== 'string' || pattern.length === 0))
      throw new ScreenError('invalid_argument', 'unroute takes the pattern of a route, or nothing to remove every route; nothing was sent.', true);
    return call('tab_unroute', pattern === undefined ? {} : { pattern });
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

const __REGEX_ALLOWED_METHODS = new Set(['getByRole', 'getByText', 'getByLabel', 'getByPlaceholder', 'filter', 'waitFor', 'verify']);
const __regExpSourceGet = Object.getOwnPropertyDescriptor(RegExp.prototype, 'source').get;
const __regExpFlagGetters = [
  ['g', Object.getOwnPropertyDescriptor(RegExp.prototype, 'global')?.get],
  ['i', Object.getOwnPropertyDescriptor(RegExp.prototype, 'ignoreCase')?.get],
  ['m', Object.getOwnPropertyDescriptor(RegExp.prototype, 'multiline')?.get],
  ['s', Object.getOwnPropertyDescriptor(RegExp.prototype, 'dotAll')?.get],
  ['u', Object.getOwnPropertyDescriptor(RegExp.prototype, 'unicode')?.get],
  ['y', Object.getOwnPropertyDescriptor(RegExp.prototype, 'sticky')?.get],
  ['d', Object.getOwnPropertyDescriptor(RegExp.prototype, 'hasIndices')?.get],
  ['v', Object.getOwnPropertyDescriptor(RegExp.prototype, 'unicodeSets')?.get],
];
const __readRegExpFlags = (re) => {
  let flags = '';
  for (let idx = 0; idx < __regExpFlagGetters.length; idx += 1) {
    const entry = __regExpFlagGetters[idx];
    if (entry[1] && entry[1].call(re) === true) flags += entry[0];
  }
  return flags;
};
const __compileLinearRegex = (pat, flags) => {
  if (typeof pat !== 'string' || pat.length === 0 || pat.length > 256 || !/^[imsu]*$/.test(flags)) return null;
  try { new RegExp(pat, flags); } catch { return null; }
  const ignoreCase = flags.includes('i');
  const multiline = flags.includes('m');
  const dotAll = flags.includes('s');
  const unicode = flags.includes('u');
  let pos = 0;
  const chAt = (idx) => (idx >= 0 && idx < pat.length ? pat.charAt(idx) : '');
  const parseEsc = () => {
    const start = pos;
    pos += 1;
    const ch = chAt(pos);
    if (!ch || (ch >= '1' && ch <= '9') || ch === 'k') return null;
    pos += 1;
    if (ch === 'x') { if (pos + 2 > pat.length) return null; pos += 2; }
    else if (ch === 'u') {
      if (chAt(pos) === '{') { const cl = pat.indexOf('}', pos + 1); if (cl === -1) return null; pos = cl + 1; }
      else { if (pos + 4 > pat.length) return null; pos += 4; }
    } else if (ch === 'p' || ch === 'P') {
      if (chAt(pos) !== '{') return null;
      const cl = pat.indexOf('}', pos + 1);
      if (cl === -1) return null;
      pos = cl + 1;
    } else if (ch === 'c') { if (pos >= pat.length) return null; pos += 1; }
    return pat.slice(start, pos);
  };
  const parseCls = () => {
    const start = pos;
    pos += 1;
    while (pos < pat.length) {
      const ch = chAt(pos);
      if (ch === '\\') { if (pos + 1 >= pat.length) return null; pos += 2; continue; }
      if (ch === ']') { pos += 1; return pat.slice(start, pos); }
      pos += 1;
    }
    return null;
  };
  const parseAtom = () => {
    const ch = chAt(pos);
    if (!ch || ch === '|' || ch === ')' || ch === '*' || ch === '+' || ch === '?') return null;
    if (ch === '^' || ch === '$') { pos += 1; return { k: 'a', op: ch }; }
    if (ch === '(') {
      pos += 1;
      if (chAt(pos) === '?') {
        const n = chAt(pos + 1);
        if (n === ':') pos += 2;
        else if (n === '<' && chAt(pos + 2) !== '=' && chAt(pos + 2) !== '!') {
          const ca = pat.indexOf('>', pos + 2);
          if (ca === -1 || ca === pos + 2 || !/^[A-Za-z_$][A-Za-z0-9_$]*$/.test(pat.slice(pos + 2, ca))) return null;
          pos = ca + 1;
        } else return null;
      }
      const inner = parseAlt();
      if (!inner || chAt(pos) !== ')') return null;
      pos += 1;
      return inner;
    }
    if (ch === '[') { const cls = parseCls(); return cls ? { k: 'c', src: cls } : null; }
    if (ch === '\\') {
      const n = chAt(pos + 1);
      if (n === 'b' || n === 'B') { pos += 2; return { k: 'a', op: n }; }
      const esc = parseEsc();
      return esc ? { k: 'c', src: esc } : null;
    }
    const code = pat.charCodeAt(pos);
    if (unicode && code >= 0xd800 && code <= 0xdbff && pos + 1 < pat.length) {
      const low = pat.charCodeAt(pos + 1);
      if (low >= 0xdc00 && low <= 0xdfff) {
        const pair = pat.slice(pos, pos + 2);
        pos += 2;
        return { k: 'c', src: pair };
      }
    }
    pos += 1;
    return { k: 'c', src: ch };
  };
  const parseFactor = () => {
    const atom = parseAtom();
    if (!atom) return null;
    const ch = chAt(pos);
    let min = -1;
    let max = -1;
    if (ch === '*') { min = 0; max = Infinity; pos += 1; }
    else if (ch === '+') { min = 1; max = Infinity; pos += 1; }
    else if (ch === '?') { min = 0; max = 1; pos += 1; }
    else if (ch === '{') {
      const cl = pat.indexOf('}', pos + 1);
      if (cl > pos + 1) {
        const m = /^(\d+)(?:,(\d*))?$/.exec(pat.slice(pos + 1, cl));
        if (m) {
          const [, g1, g2] = m;
          min = Number(g1);
          max = g2 === undefined ? min : g2 === '' ? Infinity : Number(g2);
          if (min > 64 || (Number.isFinite(max) && max > 64) || max < min) return null;
          pos = cl + 1;
        }
      }
    }
    if (min === -1) return atom;
    if (atom.k === 'a') return null;
    if (chAt(pos) === '?') pos += 1;
    const after = chAt(pos);
    if (after === '*' || after === '+' || after === '?') return null;
    return { k: 'r', child: atom, min, max };
  };
  const parseSeq = () => {
    const items = [];
    while (pos < pat.length && chAt(pos) !== '|' && chAt(pos) !== ')') {
      const f = parseFactor();
      if (!f) return null;
      items.push(f);
    }
    return items.length === 0 ? { k: 'e' } : items.length === 1 ? items.at(0) : { k: 's', items };
  };
  const parseAlt = () => {
    const branches = [];
    const first = parseSeq();
    if (!first) return null;
    branches.push(first);
    while (chAt(pos) === '|') {
      pos += 1;
      const nxt = parseSeq();
      if (!nxt) return null;
      branches.push(nxt);
    }
    return branches.length === 1 ? branches.at(0) : { k: 'l', branches };
  };
  const ast = parseAlt();
  if (!ast || pos !== pat.length) return null;
  const charFlags = (ignoreCase ? 'i' : '') + (dotAll ? 's' : '') + (unicode ? 'u' : '');
  const states = [];
  let overflow = false;
  let emitSteps = 0;
  const pushSt = (st) => { if (states.length >= 1024) { overflow = true; return -1; } states.push(st); return states.length - 1; };
  const charTest = (src) => {
    if (src === '.') return dotAll ? () => true : (ch) => ch !== '\n' && ch !== '\r' && ch !== '\u2028' && ch !== '\u2029';
    if (src.length === 1 && !ignoreCase) return (ch) => ch === src;
    const r = new RegExp('^(?:' + src + ')$', charFlags);
    return (ch) => r.test(ch);
  };
  const emit = (astN, outNext) => {
    emitSteps += 1;
    if (overflow || emitSteps > 4096) { overflow = true; return -1; }
    if (astN.k === 'e') return outNext;
    if (astN.k === 'c') return pushSt({ k: 'c', test: charTest(astN.src), o1: outNext });
    if (astN.k === 'a') return pushSt({ k: 'a', op: astN.op, o1: outNext });
    if (astN.k === 's') {
      let acc = outNext;
      for (let i = astN.items.length - 1; i >= 0; i -= 1) { acc = emit(astN.items.at(i), acc); if (overflow) return -1; }
      return acc;
    }
    if (astN.k === 'l') {
      let acc = emit(astN.branches.at(-1), outNext);
      for (let i = astN.branches.length - 2; i >= 0; i -= 1) {
        const left = emit(astN.branches.at(i), outNext);
        acc = pushSt({ k: 'p', o1: left, o2: acc });
        if (overflow) return -1;
      }
      return acc;
    }
    if (astN.max === 0 || astN.child.k === 'e') return outNext;
    let acc = outNext;
    if (astN.max === Infinity) {
      const sp = pushSt({ k: 'p', o1: -1, o2: acc });
      if (overflow) return -1;
      const body = emit(astN.child, sp);
      if (overflow) return -1;
      states.at(sp).o1 = body;
      acc = sp;
    } else {
      for (let i = 0; i < astN.max - astN.min; i += 1) {
        const br = emit(astN.child, acc);
        acc = pushSt({ k: 'p', o1: br, o2: acc });
        if (overflow) return -1;
      }
    }
    for (let i = 0; i < astN.min; i += 1) { acc = emit(astN.child, acc); if (overflow) return -1; }
    return acc;
  };
  const matchId = pushSt({ k: 'm' });
  const startId = emit(ast, matchId);
  if (overflow || startId < 0) return null;
  const isWord = (ch) => ch !== undefined && /^[A-Za-z0-9_]$/.test(ch);
  const visited = new Map();
  let gen = 0;
  return (rawText) => {
    const full = String(rawText ?? '');
    const truncated = full.length > 1024;
    const clipped = truncated ? full.slice(0, 1024) : full;
    const chars = unicode ? Array.from(clipped) : clipped.split('');
    const len = chars.length;
    const anchorOk = (op, p) => {
      if (op === '^') return p === 0 || (multiline && (chars.at(p - 1) === '\n' || chars.at(p - 1) === '\r'));
      if (op === '$') return (p === len && !truncated) || (multiline && (chars.at(p) === '\n' || chars.at(p) === '\r'));
      const b = isWord(p > 0 ? chars.at(p - 1) : undefined);
      const a = isWord(p < len ? chars.at(p) : undefined);
      return op === 'b' ? b !== a : b === a;
    };
    let actSet = [];
    let nxtSet = [];
    const addCl = (id, list, p, stamp) => {
      const wl = [id];
      while (wl.length > 0) {
        const sid = wl.pop();
        if (sid < 0 || visited.get(sid) === stamp) continue;
        visited.set(sid, stamp);
        const nodeSt = states.at(sid);
        if (!nodeSt) continue;
        if (nodeSt.k === 'm') return true;
        if (nodeSt.k === 'p') wl.push(nodeSt.o2, nodeSt.o1);
        else if (nodeSt.k === 'a') { if (anchorOk(nodeSt.op, p)) wl.push(nodeSt.o1); }
        else list.push(sid);
      }
      return false;
    };
    gen += 1;
    if (addCl(startId, actSet, 0, gen)) return true;
    for (let p = 0; p < len; p += 1) {
      const ch = chars.at(p);
      nxtSet.length = 0;
      gen += 1;
      for (let i = 0; i < actSet.length; i += 1) {
        const nodeSt = states.at(actSet.at(i));
        if (nodeSt && nodeSt.k === 'c' && nodeSt.test(ch)) {
          if (addCl(nodeSt.o1, nxtSet, p + 1, gen)) return true;
        }
      }
      if (addCl(startId, nxtSet, p + 1, gen)) return true;
      const tmp = actSet; actSet = nxtSet; nxtSet = tmp;
    }
    return false;
  };
};
const __isRegExpObject = (value) => {
  if (value === null || typeof value !== 'object') return false;
  if (value === RegExp.prototype || value === __guestRegExpPrototype) return false;
  const proto = Object.getPrototypeOf(value);
  if (proto !== RegExp.prototype && proto !== __guestRegExpPrototype) return false;
  const keys = Reflect.ownKeys(value);
  if (keys.some((k) => k !== 'lastIndex')) return false;
  try {
    return typeof __regExpSourceGet.call(value) === 'string' && typeof __readRegExpFlags(value) === 'string';
  } catch {
    return false;
  }
};
const __serializeRegExp = (re) => {
  const source = __regExpSourceGet.call(re);
  const rawFlags = __readRegExpFlags(re);
  if (typeof source !== 'string' || source.length === 0 || source.length > 256)
    throw new ScreenError('invalid_argument', 'RegExp pattern must be 1 to 256 characters; nothing was sent.', true);
  if (!/^[gimsu]*$/.test(rawFlags))
    throw new ScreenError('invalid_argument', 'RegExp flags may only use i, m, s, u (and g); nothing was sent.', true);
  const flags = Array.from(new Set(rawFlags.replace(/g/g, '').split(''))).sort().join('');
  if (!__compileLinearRegex(source, flags))
    throw new ScreenError('invalid_argument', 'RegExp pattern is not supported in linear-time mode (lookarounds, backreferences, and excessive repetition bounds are not allowed); nothing was sent.', true);
  const out = Object.create(null);
  Object.defineProperty(out, '__goatRegex', { value: true, enumerable: true, writable: true, configurable: true });
  Object.defineProperty(out, 'source', { value: source, enumerable: true, writable: true, configurable: true });
  Object.defineProperty(out, 'flags', { value: flags, enumerable: true, writable: true, configurable: true });
  return out;
};
const __normalizeRegexValue = (value, depth = 0) => {
  if (depth > 8) throw new ScreenError('invalid_argument', 'Arguments are nested too deeply; nothing was sent.', true);
  if (value === null || typeof value !== 'object') return value;
  if (__handles.has(value)) return value;
  if (__isRegExpObject(value)) return __serializeRegExp(value);
  if (Array.isArray(value)) {
    const proto = Object.getPrototypeOf(value);
    if (proto !== Array.prototype && proto !== __guestArrayPrototype && proto !== null) return value;
    const lenDesc = Object.getOwnPropertyDescriptor(value, 'length');
    const len = lenDesc && 'value' in lenDesc ? lenDesc.value : -1;
    if (!Number.isInteger(len) || len < 0 || len > 1024) return value;
    const keys = Reflect.ownKeys(value);
    if (keys.length !== len + 1) return value;
    const out = [];
    for (let i = 0; i < len; i += 1) {
      const desc = Object.getOwnPropertyDescriptor(value, String(i));
      if (!desc || !('value' in desc) || !desc.enumerable) return value;
      Object.defineProperty(out, i, { value: __normalizeRegexValue(desc.value, depth + 1), enumerable: true, writable: true, configurable: true });
    }
    return out;
  }
  const proto = Object.getPrototypeOf(value);
  if (proto !== Object.prototype && proto !== __guestObjectPrototype && proto !== null) return value;
  const out = Object.create(null);
  for (const k of Reflect.ownKeys(value)) {
    if (typeof k === 'symbol') return value;
    if (k === '__goatRegex')
      throw new ScreenError('invalid_argument', 'Pass a RegExp literal or string, not an internal marker; nothing was sent.', true);
    const desc = Object.getOwnPropertyDescriptor(value, k);
    if (!desc || !('value' in desc) || !desc.enumerable) return value;
    Object.defineProperty(out, k, { value: __normalizeRegexValue(desc.value, depth + 1), enumerable: true, writable: true, configurable: true });
  }
  return out;
};
const __isRegexSpec = (v) => v !== null && typeof v === 'object' && v.__goatRegex === true && typeof v.source === 'string' && typeof v.flags === 'string';
const __normNfc = (s) => String(s ?? '').normalize('NFC').replace(/\s+/g, ' ').trim();
const __matchesTextOrRegex = (candidate, wanted, exact) => {
  const got = __normNfc(candidate);
  if (__isRegexSpec(wanted)) {
    const matcher = __compileLinearRegex(wanted.source, wanted.flags);
    return matcher ? matcher(got) : false;
  }
  const needle = __normNfc(wanted);
  if (exact) return got === needle;
  return got.toLowerCase().includes(needle.toLowerCase());
};

// Read-only DOM chain evaluator for semantic locators (CSS filter/nth/count/text, RegExp, state filters, shadow/iframe).
// The chain starts from [document], and the evaluate guard treats a list holding document as document
// itself (so a[0].cookie stays refused). Never index into nodes: use slice and destructuring.
const __buildLocatorEvalExpr = (steps, mode) => {
  const payload = __safeStringify({ steps, mode });
  return `(() => {
    const spec = ${payload};
    const norm = (s) => {
      const raw = String(s ?? '');
      const nfc = typeof raw.normalize === 'function' ? raw.normalize('NFC') : raw;
      return nfc.replace(/\\s+/g, ' ').trim();
    };
    const textOf = (el) => norm(el.innerText ?? el.textContent ?? '');
    const isRegex = (v) => v !== null && typeof v === 'object' && v.__goatRegex === true && typeof v.source === 'string';
    const regexCache = new Map();
    const compileLin = (${__compileLinearRegex.toString()});
    const matchVal = (candidate, wanted, exact) => {
      const got = norm(candidate);
      if (isRegex(wanted)) {
        const key = wanted.source + '\\u0000' + (wanted.flags || '');
        let fn = regexCache.get(key);
        if (fn === undefined) { fn = compileLin(wanted.source, wanted.flags || '') || false; regexCache.set(key, fn); }
        return typeof fn === 'function' ? fn(got) : false;
      }
      const needle = norm(wanted);
      if (exact) return got === needle;
      return got.toLowerCase().includes(needle.toLowerCase());
    };
    const isVisibleEl = (el) => {
      if (!el || !el.isConnected) return false;
      if (el.hasAttribute && el.hasAttribute('hidden')) return false;
      try {
        const st = getComputedStyle(el);
        if (st.display === 'none' || st.visibility === 'hidden' || st.visibility === 'collapse') return false;
      } catch (_) {}
      return true;
    };
    const collectAll = (root) => {
      const out = [];
      const seen = new Set();
      const stack = [root];
      while (stack.length > 0 && out.length < 25000) {
        const cur = stack.pop();
        if (!cur || seen.has(cur)) continue;
        seen.add(cur);
        if (cur.nodeType === 1) out.push(cur);
        if (cur.nodeType === 1 && cur.shadowRoot) stack.push(cur.shadowRoot);
        if (cur.nodeType === 1 && cur.tagName === 'IFRAME') {
          try {
            if (cur.contentDocument) stack.push(cur.contentDocument);
          } catch (_) {}
        }
        const kids = cur.children;
        if (kids && kids.length) {
          for (const child of Array.from(kids).reverse()) stack.push(child);
        }
      }
      return out;
    };
    const implicitRole = (el) => {
      const explicit = el.getAttribute && el.getAttribute('role');
      if (explicit && explicit.trim()) return explicit.trim().split(/\\s+/)[0].toLowerCase();
      const tag = (el.tagName || '').toLowerCase();
      if (tag === 'button') return 'button';
      if (tag === 'a' && el.hasAttribute && el.hasAttribute('href')) return 'link';
      if (tag === 'textarea') return 'textbox';
      if (tag === 'select') return el.multiple ? 'listbox' : 'combobox';
      if (tag === 'li') return 'listitem';
      if (tag === 'tr') return 'row';
      if (tag === 'td') return 'cell';
      if (tag === 'th') return 'columnheader';
      if (tag === 'main') return 'main';
      if (tag === 'nav') return 'navigation';
      if (tag === 'dialog') return 'dialog';
      if (tag === 'img') return 'img';
      if (tag === 'table') return 'table';
      if (tag === 'fieldset') return 'group';
      if (tag === 'figure') return 'figure';
      if (/^h[1-6]$/.test(tag)) return 'heading';
      if (tag === 'input') {
        const t = (el.getAttribute('type') || 'text').toLowerCase();
        if (t === 'button' || t === 'submit' || t === 'reset' || t === 'image') return 'button';
        if (t === 'checkbox') return 'checkbox';
        if (t === 'radio') return 'radio';
        if (t === 'search') return 'searchbox';
        if (t === 'number') return 'spinbutton';
        if (t === 'range') return 'slider';
        if (t !== 'hidden') return 'textbox';
      }
      const ce = el.getAttribute && el.getAttribute('contenteditable');
      if (ce === '' || ce === 'true') return 'textbox';
      return '';
    };
    const lookupById = (el, id) => {
      const root = el.getRootNode ? el.getRootNode() : document;
      if (root && typeof root.getElementById === 'function') {
        const found = root.getElementById(id);
        if (found) return found;
      }
      return el.ownerDocument ? el.ownerDocument.getElementById(id) : document.getElementById(id);
    };
    const accessibleName = (el) => {
      const ariaLabel = el.getAttribute && el.getAttribute('aria-label');
      if (ariaLabel && ariaLabel.trim()) return norm(ariaLabel);
      const labelledBy = el.getAttribute && el.getAttribute('aria-labelledby');
      if (labelledBy && labelledBy.trim()) {
        const parts = labelledBy.trim().split(/\\s+/).map((id) => {
          const ref = lookupById(el, id);
          return ref ? textOf(ref) : '';
        }).filter(Boolean);
        if (parts.length) return norm(parts.join(' '));
      }
      if (el.labels && el.labels.length) {
        const parts = Array.from(el.labels).map(textOf).filter(Boolean);
        if (parts.length) return norm(parts.join(' '));
      }
      const tag = (el.tagName || '').toLowerCase();
      if (tag === 'fieldset') {
        const legend = el.querySelector(':scope > legend');
        if (legend) { const t = textOf(legend); if (t) return t; }
      }
      if (tag === 'table') {
        const cap = el.querySelector(':scope > caption');
        if (cap) { const t = textOf(cap); if (t) return t; }
      }
      if (tag === 'figure') {
        const figcap = el.querySelector(':scope > figcaption');
        if (figcap) { const t = textOf(figcap); if (t) return t; }
      }
      if (tag === 'svg') {
        const svgTitle = el.querySelector(':scope > title');
        if (svgTitle) { const t = textOf(svgTitle); if (t) return t; }
      }
      if (tag === 'input') {
        const t = (el.getAttribute('type') || 'text').toLowerCase();
        if (t === 'image') {
          const imgAlt = el.getAttribute('alt');
          if (imgAlt) return norm(imgAlt);
        }
        if ((t === 'button' || t === 'submit' || t === 'reset') && el.value) return norm(el.value);
        const ph = el.getAttribute('placeholder');
        if (ph) return norm(ph);
      }
      if (tag === 'textarea') {
        const ph = el.getAttribute('placeholder');
        if (ph) return norm(ph);
      }
      const alt = el.getAttribute && el.getAttribute('alt');
      if (alt) return norm(alt);
      const title = el.getAttribute && el.getAttribute('title');
      const txt = textOf(el);
      if (txt) return txt;
      if (title) return norm(title);
      const describedBy = el.getAttribute && el.getAttribute('aria-describedby');
      if (describedBy && describedBy.trim()) {
        const parts = describedBy.trim().split(/\\s+/).map((id) => {
          const ref = lookupById(el, id);
          return ref ? textOf(ref) : '';
        }).filter(Boolean);
        if (parts.length) return norm(parts.join(' '));
      }
      return '';
    };
    const headingLevel = (el) => {
      const aria = el.getAttribute && el.getAttribute('aria-level');
      if (aria) {
        const parsed = Number.parseInt(aria, 10);
        if (Number.isInteger(parsed) && parsed >= 1 && parsed <= 6) return parsed;
      }
      const m = /^h([1-6])$/i.exec(el.tagName || '');
      return m ? Number(m[1]) : null;
    };
    const matchesRoleStates = (el, step) => {
      if (!step.includeHidden && !isVisibleEl(el)) return false;
      if (step.disabled !== undefined) {
        const isDis = el.disabled === true || el.getAttribute('aria-disabled') === 'true';
        if (isDis !== step.disabled) return false;
      }
      if (step.checked !== undefined) {
        const aria = el.getAttribute('aria-checked');
        const st = el.indeterminate === true || aria === 'mixed' ? 'mixed' : (el.checked === true || aria === 'true');
        if (st !== step.checked) return false;
      }
      if (step.pressed !== undefined) {
        const aria = el.getAttribute('aria-pressed');
        const st = aria === 'mixed' ? 'mixed' : aria === 'true';
        if (st !== step.pressed) return false;
      }
      if (step.selected !== undefined) {
        const isSel = el.selected === true || el.getAttribute('aria-selected') === 'true';
        if (isSel !== step.selected) return false;
      }
      if (step.expanded !== undefined) {
        const aria = el.getAttribute('aria-expanded');
        if (step.expanded === true && aria !== 'true' && !(el.tagName === 'DETAILS' && el.open === true)) return false;
        if (step.expanded === false && aria !== 'false') return false;
      }
      if (step.level !== undefined && headingLevel(el) !== step.level) return false;
      return true;
    };
    const uniqueSelector = (el) => {
      if (!el || el.nodeType !== 1) return null;
      if (el.ownerDocument !== document) return null;
      if (el === document.documentElement) return 'html';
      const parts = [];
      let cur = el;
      while (cur && cur.nodeType === 1 && cur !== document.documentElement) {
        const parent = cur.parentElement;
        if (!parent) return null;
        let idx = 1;
        let sib = cur.previousElementSibling;
        while (sib) { idx++; sib = sib.previousElementSibling; }
        parts.unshift(':nth-child(' + idx + ')');
        cur = parent;
      }
      if (cur !== document.documentElement) return null;
      const sel = 'html > ' + parts.join(' > ');
      return document.querySelector(sel) === el ? sel : null;
    };
    let nodes = [document];
    for (const step of spec.steps) {
      if (step.kind === 'css') {
        const next = [];
        const seen = new Set();
        for (const root of nodes) {
          let found;
          try { found = root.querySelectorAll(step.selector); }
          catch (_) { return { status: 'invalid_selector' }; }
          for (const el of found) {
            if (!seen.has(el)) { seen.add(el); next.push(el); }
          }
        }
        nodes = next;
      } else if (step.kind === 'role') {
        const wantedRole = String(step.role).toLowerCase();
        const next = [];
        const seen = new Set();
        for (const root of nodes) {
          const all = collectAll(root);
          for (const el of all) {
            if (seen.has(el)) continue;
            if (implicitRole(el) !== wantedRole) continue;
            if (!matchesRoleStates(el, step)) continue;
            if (step.name !== undefined) {
              const label = accessibleName(el);
              const txt = textOf(el);
              if (!matchVal(label, step.name, step.exact) && !matchVal(txt, step.name, step.exact)) continue;
            }
            seen.add(el);
            next.push(el);
          }
        }
        nodes = next;
      } else if (step.kind === 'text' || step.kind === 'label' || step.kind === 'placeholder' || step.kind === 'testid') {
        const matches = (value) => {
          const got = norm(value);
          if (got.length === 0) return false;
          return matchVal(got, step.text, step.exact);
        };
        const skipped = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'HEAD', 'TITLE', 'META', 'LINK']);
        const labelsOf = (el) => {
          const out = [];
          const aria = el.getAttribute && el.getAttribute('aria-label');
          if (aria) out.push(aria);
          const labelledBy = el.getAttribute && el.getAttribute('aria-labelledby');
          if (labelledBy) {
            const joined = labelledBy.trim().split(/\\s+/).map((id) => lookupById(el, id)).filter(Boolean).map(textOf).join(' ');
            if (joined) out.push(joined);
          }
          if (el.labels) for (const label of Array.from(el.labels)) out.push(textOf(label));
          return out;
        };
        const next = [];
        const seen = new Set();
        for (const root of nodes) {
          for (const el of collectAll(root)) {
            if (seen.has(el) || skipped.has(el.tagName)) continue;
            let ok;
            if (step.kind === 'testid') ok = el.getAttribute('data-testid') === step.id;
            else if (step.kind === 'placeholder') ok = el.hasAttribute('placeholder') && matches(el.getAttribute('placeholder'));
            else if (step.kind === 'label') ok = labelsOf(el).some(matches);
            else ok = matches(textOf(el)) && !Array.from(el.children).some((child) => !skipped.has(child.tagName) && matches(textOf(child)));
            if (ok) { seen.add(el); next.push(el); }
          }
        }
        nodes = next;
      } else if (step.kind === 'filter') {
        if (step.hasText !== undefined) {
          nodes = nodes.filter((el) => el !== document && matchVal(textOf(el), step.hasText, false));
        }
      } else if (step.kind === 'nth') {
        const idx = step.index < 0 ? nodes.length + step.index : step.index;
        nodes = idx >= 0 && idx < nodes.length ? nodes.slice(idx, idx + 1) : [];
      }
    }
    nodes = nodes.filter((el) => el && el.nodeType === 1);
    if (spec.mode === 'count') return { status: 'ok', count: nodes.length };
    if (nodes.length === 0) return { status: 'missing' };
    if (nodes.length > 1) return { status: 'ambiguous', count: nodes.length };
    const [only] = nodes;
    if (spec.mode === 'text') return { status: 'ok', text: textOf(only) };
    const sel = uniqueSelector(only);
    return sel ? { status: 'ok', selector: sel } : { status: 'missing' };
  })()`;
};

const __dragPoint = (pt, what) => {
  const checked = __only(what, pt, ['x', 'y']);
  if (!Number.isFinite(checked.x) || !Number.isFinite(checked.y))
    throw new ScreenError('invalid_argument', what + ' requires finite numeric x and y; nothing was sent.', true);
  return { x: checked.x, y: checked.y };
};
// tab.observe({ query }): a string is the text to find; an object names text, role and/or name.
// Every given field must match an element (case-insensitive substring), filtered inside the page.
const __tabObserveQuery = (query) => {
  const given = typeof query === 'string' ? { text: query } : __only('observe query', query, ['text', 'role', 'name']);
  const fields = ['text', 'role', 'name'].filter((key) => given[key] !== undefined);
  if (fields.length === 0 || !fields.every((key) => typeof given[key] === 'string' && given[key].trim().length > 0 && given[key].length <= 256))
    throw new ScreenError('invalid_argument', 'observe query is a nonempty string or { text, role, name } of nonempty strings up to 256 characters; nothing was sent.', true);
  return Object.fromEntries(fields.map((key) => [key, given[key]]));
};
const __dragSteps = (steps) => {
  if (steps === undefined) return undefined;
  if (!Number.isInteger(steps) || steps < 1 || steps > 64)
    throw new ScreenError('invalid_argument', 'drag steps must be an integer from 1 to 64; nothing was sent.', true);
  return steps;
};
const __dragPath = (path) => {
  if (path === undefined) return undefined;
  if (!Array.isArray(path) || path.length < 2 || path.length > 64)
    throw new ScreenError('invalid_argument', 'drag path must be an array of 2 to 64 {x, y} points; nothing was sent.', true);
  return path.map((pt) => __dragPoint(pt, 'drag path point'));
};

// What a screenshot may ask for, checked before anything is sent. region is the older name of crop.
const __shotKeys = ['crop', 'region', 'scale', 'detail', 'format', 'quality', 'dedupe'];
const __shotOptions = (given, name = 'screenshot options', keys = __shotKeys) => {
  const opts = __only(name, given, keys);
  for (const key of ['crop', 'region'])
    if (opts[key] !== undefined) __only('screenshot ' + key, opts[key], ['x', 'y', 'width', 'height']);
  return opts;
};
// observe({ screenshot: true }) or observe({ screenshot: { scale, crop, ... } }).
// skipUnchanged is for apps (and phones); a tab has dedupe.
const __observeShot = (given, app) => {
  if (given === undefined || given === false) return undefined;
  if (given === true) return {};
  return __shotOptions(given, 'observe screenshot options', app ? [...__shotKeys, 'skipUnchanged'] : __shotKeys);
};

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
  let observationDirty = false;
  let observationScope;
  const preflight = (arg) => {
    if (!__inputFits(__safeStringify([{ ...arg, targetRef: ref }])))
      throw new ScreenError('invalid_argument', 'Input exceeds the remaining call or argument limit; nothing was sent.', true);
  };
  // A tab's plain { x, y } object (nothing else) names a CSS viewport point.
  const cssPt = (target) => tab && target !== null && typeof target === 'object' && !Array.isArray(target) &&
    !__handles.has(target) && Reflect.ownKeys(target).length === 2 && 'x' in target && 'y' in target;
  // Tab clicks keep their screenshot; any other tab input may scroll or change the page, so it retires it.
  const retire = () => { if (seen.image) seen.retired = true; seen.image = undefined; liveShots.clear(); };
  // Pictures whose pixels still show the page: every one taken since the last input that could move it.
  const liveShots = new Set();
  const holdShot = (image) => {
    seen.image = image; seen.replaced = false; seen.retired = false;
    if (image && typeof image.regionId === 'string') liveShots.add(image.regionId);
  };
  // Every point in screenshot pixels needs a current picture, whatever call carries it, and names
  // the picture it was read from: the host maps it back through that picture's size and crop.
  const pinShots = (value, depth = 0) => {
    if (!tab || value === null || typeof value !== 'object' || depth > 6 || __handles.has(value)) return value;
    let out = value;
    if (!Array.isArray(value) && 'x' in value && 'y' in value && (value.coordinateSpace === 'screenshot' || 'regionId' in value)) {
      const image = shot();
      if (value.regionId === undefined) out = { ...value, observationId: image.observationId, regionId: image.regionId };
      else if (!liveShots.has(value.regionId))
        throw new ScreenError('stale_reference', 'The page may have moved since that screenshot; take tab.screenshot() again.', true);
    }
    for (const key of Object.keys(value)) {
      if (key === 'targetRef') continue;
      const pinned = pinShots(value[key], depth + 1);
      if (pinned === value[key]) continue;
      if (out === value) out = Array.isArray(value) ? [...value] : { ...value };
      out[key] = pinned;
    }
    return out;
  };
  // Older call forms reach the host directly.
  const call = (method, given = {}) => {
    const arg = pinShots(given);
    if (!tab && __pointerMethods.has(method) && arg && typeof arg === 'object' && ('x' in arg || 'from_x' in arg) &&
        !('regionId' in arg) && !('coordinate_space' in arg) && seen.image) shot();
    if (tab && __inputs.has(method)) {
      observationDirty = true;
      if (method !== 'click' && method !== 'right_click') retire();
    }
    // Network options leave the page where it is; every other one may lay it out again.
    if (method === 'tab_emulate' && Object.keys(arg).some((key) => !['offline', 'latencyMs', 'targetRef'].includes(key))) retire();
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
    if (method === 'tab_fill_secret' || method === 'tab_fill_login' || method === 'tab_fill_card' || method === 'tab_fill_one_time_code' ||
        method === 'app_fill_secret' || method === 'app_fill_login')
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
  // While app.batch builds its steps, inputs are gathered here instead of being sent.
  let gathered;
  const act = async (name, method, given, verify = false, throwOnRefusal = false) => {
    const arg = pinShots(given);
    if (gathered !== undefined) { gathered.push({ method, arg }); return undefined; }
    if (tab) {
      observationDirty = true;
      if (method !== 'click' && method !== 'right_click') retire();
    }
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
        const candidateWindows = Array.isArray(r.candidateWindows) && r.candidateWindows.length > 0 ? r.candidateWindows : undefined;
        // Which rule of the refusal fired (save_panel_restricted names one), when the host says.
        const detail = typeof r.detail === 'string' ? r.detail : undefined;
        if (throwOnRefusal === true || arg.throwOnRefusal === true) {
          throw new ScreenError(code, reason, nothingSent, {
            effectStarted,
            nextStep,
            detail: detail ?? refusalCode,
            rawCode: refusalCode,
            recoveryAction,
            ...(Number.isSafeInteger(r.retryAfterMs) ? { retryAfterMs: r.retryAfterMs } : {}),
            ...(candidateWindows ? { candidateWindows } : {}),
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
          ...(detail !== undefined ? { detail } : {}),
          recoveryAction,
          reason,
          nextStep,
          ...(typeof r.nextCall === 'string' ? { nextCall: r.nextCall } : {}),
          ...(typeof r.playbook === 'string' ? { playbook: r.playbook } : {}),
          ...(Number.isSafeInteger(r.retryAfterMs) ? { retryAfterMs: r.retryAfterMs } : {}),
          ...(candidateWindows ? { candidateWindows } : {}),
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
    // An app hover says whether the app saw it (true or 'unknown') and how (engine/hover.rs).
    const hover = !tab && isObj && (value.hovered === true || value.hovered === 'unknown')
      ? {
          hovered: value.hovered,
          ...(typeof value.hoverRoute === 'string' ? { hoverRoute: value.hoverRoute } : {}),
          ...(typeof value.helpText === 'string' && value.helpText.length > 0 ? { helpText: value.helpText } : {}),
        }
      : {};
    // Only an input that asked to wait says how the wait ended.
    const settle = !tab && isObj && arg.waitForSettle !== undefined && value.settle !== null && typeof value.settle === 'object'
      ? { settle: __settleShown(value.settle) } : {};
    return { ok: true, verdict, ...hover, ...settle, ...(note ? { note } : {}), ...(reply.w?.length ? { warnings: reply.w } : {}), ...(debug ? { result: { debug: { value, evidence: reply.e ?? [] } } } : {}) };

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
  const fitting = (observation, target) => {
    if (typeof target === 'object' && target.id !== undefined) return observation.elements.filter((item) => item.id === String(target.id));
    const name = typeof target === 'string' ? target : target.name;
    const role = typeof target === 'string' ? undefined : target.role;
    const fits = (item) => role === undefined || item.role.toLowerCase().includes(String(role).toLowerCase());
    let found = observation.elements.filter((item) => fits(item) && (name === undefined || item.name === name));
    if (found.length === 0 && name !== undefined)
      found = observation.elements.filter((item) => fits(item) && item.name.toLowerCase().includes(String(name).toLowerCase()));
    // An element with no name of its own, such as a cell or a generic box, is found by its text.
    if (found.length === 0 && name !== undefined)
      found = observation.elements.filter((item) => fits(item) && String(item.text ?? '').toLowerCase().includes(String(name).toLowerCase()));
    return found;
  };
  // An app target tied to a label: the host picks among the elements that fit by where they sit. The
  // reference has no id of its own, so a host that does not know anchors refuses it as stale.
  const anchored = (target) => {
    const observation = seen.observation;
    if (!observation) throw new ScreenError('stale_reference', 'Observe before naming an element.', true);
    const found = fitting(observation, target);
    if (found.length === 0) throw new ScreenError('target_missing', 'Nothing matches ' + JSON.stringify(target) + '; use a number from observe.', true);
    if (found.length > 64) throw new ScreenError('ambiguous_target', found.length + ' elements match ' + JSON.stringify(target) + '; name the control more closely.', true);
    return {
      ...found[0].ref,
      id: '',
      anchor: {
        candidateIds: found.map((item) => item.ref.id),
        ...(target.rowAnchor !== undefined ? { rowAnchor: target.rowAnchor } : {}),
        ...(target.nearLabel !== undefined ? { nearLabel: target.nearLabel } : {}),
      },
    };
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
      const byId = fitting(observation, target);
      if (byId.length !== 1)
        throw new ScreenError(byId.length ? 'target_ambiguous' : 'target_missing',
          (byId.length ? byId.length + ' elements have ' : 'Nothing has ') + 'id ' + JSON.stringify(target.id) + '; use a number from observe.', true);
      return byId[0];
    }
    const found = fitting(observation, target);
    if (found.length !== 1)
      throw new ScreenError(found.length ? 'target_ambiguous' : 'target_missing',
        (found.length ? found.length + ' elements match ' : 'Nothing matches ') + JSON.stringify(target) + '; use a number from observe' +
        (found.length && !tab ? ', or add rowAnchor or nearLabel with text beside the one you mean.' : '.'), true);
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
    if (seen.image.clickable === false)
      throw new ScreenError('stale_reference', 'The latest picture is a cached zoom, whose pixels cannot be clicked; take app.screenshot({ crop }) for a close-up you can click.', true);
    return seen.image;
  };
  const point = (target) => {
    if (__winPt(target)) {
      if (tab) throw new ScreenError('invalid_argument', 'Tabs take [x, y] pixels of their latest screenshot; { window: [x, y] } is for apps.', true);
      return { x: target.window[0], y: target.window[1], coordinate_space: 'window_points' };
    }
    const image = shot();
    if (!tab) return { x: target[0], y: target[1], regionId: image.regionId };
    return {
      point: {
        observationId: image.observationId,
        regionId: image.regionId,
        x: target[0],
        y: target[1],
        coordinateSpace: 'screenshot',
      },
    };
  };
  // A misnamed key beside role and name or a window point (clickCount) would otherwise be dropped
  // unseen, so it is refused before any read or input.
  const checkTarget = (target) => {
    checkEmptyTarget(target);
    if (target !== null && typeof target === 'object' && __handles.has(target)) return;
    if (cssPt(target)) { __dragPoint(target, 'A viewport point'); return; }
    if (typeof target === 'string' && target.length > 0) return;
    if (typeof target === 'number' && Number.isInteger(target) && target >= 0) return;
    if (Array.isArray(target) && target.length === 2 && target.every(Number.isFinite)) return;
    if (target === null || typeof target !== 'object' || Array.isArray(target))
      throw new ScreenError('invalid_argument', 'Use an element, selector, observed number or point; nothing was sent.', true);
    __only('A target', target, __winPt(target) ? ['window'] : tab ? ['role', 'name', 'id'] : ['role', 'name', 'id', 'rowAnchor', 'nearLabel']);
    if (['rowAnchor', 'nearLabel'].some((key) => target[key] !== undefined && (typeof target[key] !== 'string' || target[key].trim().length === 0 || target[key].length > 256)))
      throw new ScreenError('invalid_argument', 'rowAnchor and nearLabel are text of 1 to 256 characters shown beside the control; nothing was sent.', true);
    if (__winPt(target) && target.window.every(Number.isFinite)) return;
    if (!__winPt(target) && ['role', 'name', 'id'].some((key) => typeof target[key] === 'string' && target[key].length > 0) &&
        ['role', 'name', 'id'].every((key) => target[key] === undefined || (typeof target[key] === 'string' && target[key].length > 0))) return;
    throw new ScreenError('invalid_argument', 'A target needs a name, role or id, or a valid point; nothing was sent.', true);
  };
  const aim = (target) => {
    checkTarget(target);
    if (Array.isArray(target) || __winPt(target)) return point(target);
    // A tab's { x, y } is a CSS viewport point: it needs no screenshot.
    if (cssPt(target)) return { point: { ...__dragPoint(target, 'A viewport point'), coordinateSpace: 'css' } };
    if (tab && typeof target === 'string') return { selector: target };
    if (__isAnchored(target)) return { elementRef: anchored(target) };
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
      // A point that names a picture was read from it; any other bare point is a CSS viewport point.
      const space = arg.regionId === undefined ? 'css' : 'screenshot';
      resolved = { x: arg.x, y: arg.y, ...(tab && !('coordinateSpace' in arg) ? { coordinateSpace: space } : {}) };
    } else throw new ScreenError('invalid_argument', 'Legacy input needs a selector or coordinates; nothing was sent.', true);
    const { selector: _selector, ...rest } = arg;
    return dispatch(method, { ...rest, ...resolved });
  };
  const legacyKeyboard = (method, arg, dispatch = call) => {
    if (arg === null || typeof arg !== 'object' || Array.isArray(arg))
      throw new ScreenError('invalid_argument', 'Keyboard options must be an object; nothing was sent.', true);
    if (method === 'press_key' && arg.destructive !== undefined && typeof arg.destructive !== 'boolean')
      throw new ScreenError('invalid_argument', 'destructive must be a boolean; nothing was sent.', true);
    if (tab && method === 'press_key' && 'destructive' in arg) {
      const { destructive: _destructive, ...rest } = arg;
      arg = rest;
    }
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
    if (!implicitRead) {
      implicitRead = runObserve({}, false)
        .then((obs) => {
          if (obs && obs.windowReplaced) {
            throw new ScreenError(
              'target_missing',
              'That window was replaced before the action; call observe() to inspect the new window before mutating.',
              true,
              { detail: 'window_gone' },
            );
          }
        })
        .finally(() => { implicitRead = undefined; });
    }
    return implicitRead;
  };
  const observationHistory = new Map();
  if (reusedObs && Array.isArray(reusedObs.elements) && typeof reusedObs.observationId === 'string') {
    observationHistory.set(reusedObs.observationId, reusedObs.elements);
  }
  const cacheObservationElements = (obsId, elements) => {
    if (typeof obsId !== 'string' || !Array.isArray(elements)) return;
    observationHistory.set(obsId, elements);
    if (observationHistory.size > 4) {
      const oldest = observationHistory.keys().next().value;
      if (oldest !== undefined) observationHistory.delete(oldest);
    }
  };
  const lookupCachedElements = (obsId) => {
    if (typeof obsId !== 'string' || obsId.length === 0) return undefined;
    const fromHistory = observationHistory.get(obsId);
    if (Array.isArray(fromHistory)) return fromHistory;
    if (seen.observation && seen.observation.observationId === obsId && Array.isArray(seen.observation.elements)) {
      return seen.observation.elements;
    }
    const shared = __sharedObservations.get(observationKey);
    if (shared && shared.observationId === obsId && Array.isArray(shared.elements)) {
      return shared.elements;
    }
    return undefined;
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
      if (seen.image) { seen.image = undefined; seen.replaced = true; liveShots.clear(); }
      const sheetMatch = typeof observation.scope === 'string' ? /^sheet \d+ of window (\d+)/.exec(observation.scope) : null;
      if (sheetMatch) {
        currentWindowId = Number(sheetMatch[1]);
        currentNote = (note ? note + '; ' : '') + 'sheet of window ' + sheetMatch[1];
      } else if (observation.windowReplaced && Number.isSafeInteger(observation.windowReplaced.toWindowId) && observation.windowReplaced.toWindowId > 0) {
        currentWindowId = observation.windowReplaced.toWindowId;
      }
    }
    let resolved = observation;
    if (observation && Array.isArray(observation.elements)) {
      if (observation.mode === 'diff' && observation.deltaOnly === true && typeof observation.baseObservationId === 'string') {
        const baseElements = lookupCachedElements(observation.baseObservationId);
        if (!baseElements) {
          seen.observation = undefined;
          __sharedObservations.delete(observationKey);
          return observation;
        }
        const removed = new Set(Array.isArray(observation.removedIndices) ? observation.removedIndices : []);
        const deltaByIndex = new Map();
        for (const item of observation.elements) deltaByIndex.set(item.index, item);
        const mergedByIndex = new Map();
        const fallbackOrder = [];
        for (const item of baseElements) {
          if (removed.has(item.index)) continue;
          const updated = deltaByIndex.get(item.index);
          if (updated) {
            mergedByIndex.set(item.index, updated);
            deltaByIndex.delete(item.index);
          } else {
            mergedByIndex.set(item.index, {
              ...item,
              ref: item.ref ? { ...item.ref, observationId: observation.observationId } : item.ref,
            });
          }
          fallbackOrder.push(item.index);
        }
        for (const added of deltaByIndex.values()) {
          mergedByIndex.set(added.index, added);
          fallbackOrder.push(added.index);
        }
        const merged = [];
        if (Array.isArray(observation.elementOrder) && observation.elementOrder.length > 0) {
          const emitted = new Set();
          for (const idx of observation.elementOrder) {
            const entry = mergedByIndex.get(idx);
            if (entry && !emitted.has(idx)) {
              emitted.add(idx);
              merged.push(entry);
            }
          }
          for (const idx of fallbackOrder) {
            const entry = mergedByIndex.get(idx);
            if (entry && !emitted.has(idx)) {
              emitted.add(idx);
              merged.push(entry);
            }
          }
        } else {
          for (const idx of fallbackOrder) {
            const entry = mergedByIndex.get(idx);
            if (entry) merged.push(entry);
          }
        }
        resolved = { ...observation, elements: merged };
      }
      seen.observation = resolved;
      observationDirty = false;
      cacheObservationElements(resolved.observationId, resolved.elements);
      __currentObservations.set(observationKey, resolved.observationId);
      __sharedObservations.set(observationKey, resolved);
    }
    if (resolved && resolved.image) holdShot(resolved.image);
    return resolved;
  };
  const defineRef = (shown, observation) => Object.defineProperty(shown, 'ref', { value: (index) => {
    const found = observation.elements.find((item) => item.index === index);
    if (!found) throw new ScreenError('stale_reference', 'No [' + index + '] in this observation.', true);
    const handle = Object.freeze({ elementHandle: observation.observationId + ':' + index });
    __handles.set(handle, Object.freeze({ ...found.ref }));
    return handle;
  }});
  // app.observe({ mode: 'diff', deltaOnly: true }): only what changed since the latest observation.
  const observeDelta = async (arg, allowWindowReplace) => {
    __only('observe({ deltaOnly }) options', arg, ['mode', 'deltaOnly']);
    if (arg.deltaOnly !== true || (arg.mode !== undefined && arg.mode !== 'diff'))
      throw new ScreenError('invalid_argument', "Pass observe({ mode: 'diff', deltaOnly: true }); nothing was sent.", true);
    const base = seen.observation;
    let value;
    let callId;
    let observation;
    try {
      const reply = await __reply('get_accessibility_tree', [{ mode: 'diff', deltaOnly: true, ...(base ? { baseObservationId: base.observationId } : {}), ...(allowWindowReplace ? {} : { noWindowReplace: true }), ...(__debug ? { debug: true } : {}), targetRef: ref }]);
      callId = __replyCallIds.get(reply);
      value = reply.v;
      // Nothing was read: the latest observation, its numbers and its handles still stand.
      observation = value.basis === 'notifications' && base && value.observationId === base.observationId ? base : remember(value);
    }
    catch (raw) { seen.observation = undefined; __sharedObservations.delete(observationKey); throw __error(raw); }
    // A host without delta reads answers with an ordinary observation.
    const known = typeof value.unchanged === 'boolean';
    const lists = known ? value.nodeDelta : undefined;
    const { added = [], changed = [], removed = [] } = lists ?? {};
    const text = value.basis === 'notifications' ? 'No accessibility change reported since the tree read ' + value.treeAgeMs + ' ms ago.'
      : value.unchanged === true ? 'No change since the last read.'
      : lists ? added.length + ' added, ' + changed.length + ' changed, ' + removed.length + ' removed' + (value.otherChanges ? '\n' + value.otherChanges : '')
      : value.indexedText;
    const resetReason = value.resetReason ?? (known ? undefined : 'this host has no delta reads');
    const shown = {
      mode: lists ? 'diff' : value.mode, observationId: value.observationId,
      ...(value.axRevision !== undefined ? { axRevision: value.axRevision } : {}),
      unchanged: value.unchanged === true,
      ...(value.basis !== undefined ? { basis: value.basis } : {}),
      ...(value.treeAgeMs !== undefined ? { treeAgeMs: value.treeAgeMs } : {}),
      added, changed, removed,
      ...(value.renumbered ? { renumbered: true } : {}),
      ...(!lists && resetReason !== undefined ? { resetReason } : {}),
      ...(value.scope !== undefined ? { scope: value.scope } : {}),
      ...(value.truncated ? { truncated: true, ...(value.omitted !== undefined ? { omitted: value.omitted } : {}) } : {}),
      text,
    };
    for (const key of ['warnings', 'otherWindows', 'windowReplaced'])
      if (value[key] !== undefined) shown[key] = value[key];
    __doneCallIds.set(shown, callId);
    defineRef(shown, observation);
    __remember({ call: 'observe', mode: shown.mode, text: String(text).slice(0, 4000) });
    return shown;
  };
  const runObserve = async (arg = {}, allowWindowReplace = true) => {
    if (!tab && arg !== null && typeof arg === 'object' && !Array.isArray(arg) && 'deltaOnly' in arg)
      return observeDelta(arg, allowWindowReplace);
    const isTabModernObserve = tab && arg !== null && typeof arg === 'object' && !Array.isArray(arg) &&
      ('baseObservationId' in arg || 'selector' in arg) && !('mode' in arg) && !('ref' in arg) && !('elementRef' in arg) &&
      !('point' in arg) && !('x' in arg) && !('targetRef' in arg) &&
      !('sourceRef' in arg) && !('deltaY' in arg) && !('deltaX' in arg) && !('urlIncludes' in arg) && !('loadState' in arg);
    if (__legacy(arg) && !isTabModernObserve) {
      try { const { elements: _elements, ...value } = remember(await call(tab ? 'observe' : 'get_accessibility_tree', arg)); return value; }
      catch (raw) { if (!tab && arg.after === undefined) seen.observation = undefined; throw __error(raw); }
    }
    if (!tab && arg !== null && typeof arg === 'object' && !Array.isArray(arg)) {
      const queryShortcut = ['text', 'name', 'role', 'id'].find((k) => k in arg);
      if (queryShortcut !== undefined)
        throw new ScreenError(
          'invalid_argument',
          'observe options does not take ' + queryShortcut + '; did you mean observe({ query: { ' + queryShortcut + ' } })? It takes diff, screenshot, interactiveOnly, after, query, depth, within; nothing was sent.',
          true,
        );
    }
    __only('observe options', arg, tab ? ['diff', 'screenshot', 'interactiveOnly', 'compact', 'fullPage', 'scope', 'selector', 'baseObservationId', 'annotate', 'query'] : ['diff', 'screenshot', 'interactiveOnly', 'after', 'query', 'depth', 'within']);
    const tabQuery = tab && arg.query !== undefined ? __tabObserveQuery(arg.query) : undefined;
    if (tabQuery && (arg.diff === true || arg.baseObservationId !== undefined))
      throw new ScreenError('invalid_argument', 'A query observation is always fresh; drop diff or baseObservationId; nothing was sent.', true);
    if (tab && arg.diff !== undefined && typeof arg.diff !== 'boolean')
      throw new ScreenError('invalid_argument', 'diff must be a boolean; nothing was sent.', true);
    for (const key of ['interactiveOnly', 'compact', 'fullPage']) if (tab && arg[key] !== undefined && typeof arg[key] !== 'boolean')
      throw new ScreenError('invalid_argument', key + ' must be a boolean; nothing was sent.', true);
    if (tab && arg.scope !== undefined && (typeof arg.scope !== 'string' || arg.scope.length === 0))
      throw new ScreenError('invalid_argument', 'scope must be a nonempty string; nothing was sent.', true);
    if (tab && arg.selector !== undefined && (typeof arg.selector !== 'string' || arg.selector.length === 0))
      throw new ScreenError('invalid_argument', 'selector must be a nonempty string; nothing was sent.', true);
    if (tab && arg.scope !== undefined && arg.selector !== undefined && arg.scope !== arg.selector)
      throw new ScreenError('invalid_argument', 'Pass either scope or selector, not conflicting values; nothing was sent.', true);
    const tabScope = tab ? (arg.scope ?? arg.selector) : undefined;
    if (!tab && [arg.after, arg.query, arg.depth, arg.within].filter((each) => each !== undefined).length > 1)
      throw new ScreenError('invalid_argument', 'Pass one of after, query, depth or within; nothing was sent.', true);
    if (!tab && arg.within !== undefined && !seen.observation)
      throw new ScreenError('stale_reference', 'within reads part of the latest observe(); call observe() or observe({depth}) first.', true);
    // A read changes nothing on the page, so a tab's screenshot points stay valid across it.
    if (!tab && arg.query !== undefined) __only('observe query', arg.query, ['role', 'name', 'text', 'id']);
    const explicitBase = tab && typeof arg.baseObservationId === 'string' && arg.baseObservationId.length > 0 ? arg.baseObservationId : undefined;
    if (tab && arg.baseObservationId !== undefined && explicitBase === undefined)
      throw new ScreenError('invalid_argument', 'baseObservationId must be a nonempty string; nothing was sent.', true);
    const hasBase = tabQuery === undefined && (explicitBase !== undefined || seen.observation !== undefined);
    const diff = arg.diff !== false && hasBase;
    const page = !tab && (arg.after !== undefined || arg.within !== undefined);
    const baseId = diff ? (explicitBase ?? seen.observation.observationId) : undefined;
    const canMergeDelta = tab && baseId !== undefined && lookupCachedElements(baseId) !== undefined;
    const base = diff
      ? { mode: 'diff', baseObservationId: baseId, ...(canMergeDelta ? { deltaCapable: true } : {}), ...(tab && arg.diff === true ? { diff: true } : {}) }
      : (tab && arg.diff === true ? { diff: true } : {});
    const wantedShot = __observeShot(arg.screenshot, !tab);
    const options = tab
      ? { ...base, ...(wantedShot ? { screenshot: true, ...(Object.keys(wantedShot).length > 0 ? { shot: wantedShot } : {}) } : {}), ...(arg.annotate ? { annotate: true } : {}), interactiveOnly: arg.interactiveOnly, compact: arg.compact, fullPage: arg.fullPage, ...(tabScope !== undefined ? { scope: tabScope } : {}), ...(tabQuery !== undefined ? { query: tabQuery } : {}) }
      : arg.within !== undefined ? { within: arg.within, withinBase: seen.observation.observationId }
      : page ? { after: arg.after, ...(seen.observation ? { baseObservationId: seen.observation.observationId } : {}) }
      : arg.query ? { mode: 'query', query: arg.query }
      : arg.depth !== undefined ? { depth: arg.depth }
      : { ...base, ...(arg.interactiveOnly ? { interactiveOnly: true } : {}) };
    const previous = seen.observation;
    let observation;
    let observationCallId;
    try {
      const reply = await __reply(tab ? 'observe' : 'get_accessibility_tree', [{ ...options, ...(!tab && !allowWindowReplace ? { noWindowReplace: true } : {}), ...(!tab && __debug ? { debug: true } : {}), targetRef: ref }]);
      observationCallId = __replyCallIds.get(reply);
      const value = reply.v;
      if (tab && value && typeof value.siteNote === 'string') currentNote = value.siteNote;
      const samePage = page && seen.observation && value && value.observationId === seen.observation.observationId;
      observation = samePage ? value : remember(value);
      if (tab) observationScope = tabScope;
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
          const image = (await __reply('screenshot', [{ ...wantedShot, ...(__debug ? { debug: true } : {}), targetRef: ref }])).v;
          if (seen.observation && image && image.observationId !== seen.observation.observationId) seen.observation = undefined;
          seen.image = image;
          seen.replaced = false;
        });
      }
      catch (raw) { seen.observation = undefined; throw __error(raw); }
    }
    const { indexedText, elements: _elements, deltaOnly: _deltaOnly, removedIndices: _removedIndices, elementOrder: _elementOrder, ...rest } = observation;
    if (Array.isArray(rest.omitted) && previous && previous.targetRef?.id === observation.targetRef?.id && previous.targetGeneration === observation.targetGeneration && Array.isArray(previous.omitted))
      rest.omitted = rest.omitted.map((item) => item.kind === 'frames' && item.detail && previous.omitted.some((old) => old.kind === 'frames' && old.detail === item.detail) ? { kind: 'frames' } : item);
    const shown = { text: indexedText, ...rest, ...(seen.image && arg.screenshot ? { image: __shownShot(seen.image) } : {}) };
    __doneCallIds.set(shown, observationCallId);
    if (!__debug) for (const key of ['targetRef', 'targetGeneration', 'surfaceGeneration', 'phases'])
      if (key in shown) Object.defineProperty(shown, key, { value: shown[key], enumerable: false });
    // Cells written before text read indexedText; it is not enumerable, so results do not carry it twice.
    Object.defineProperty(shown, 'indexedText', { value: indexedText, enumerable: false });
    defineRef(shown, observation);
    __remember({ call: 'observe', mode: shown.mode, text: String(indexedText).slice(0, 4000) });
    return shown;
  };
  const observe = (arg = {}) => runObserve(arg, true);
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
        : {
            selector:
              'role=' +
              String(wanted.role) +
              (wanted.name === undefined
                ? ''
                : __isRegexSpec(wanted.name)
                  ? '[name=/' + wanted.name.source + '/' + wanted.name.flags + ']'
                  : '[name=' + JSON.stringify(String(wanted.name)) + ' s]'),
          }),
    };
  };
  const wait = async (wanted, timeoutMs) => {
    const reply = await __checked('wait_for', { ...pinShots(condition(wanted, timeoutMs)), targetRef: ref });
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
      ? ['observe', 'input', 'points', 'screenshot', 'selectors', 'read', 'fetch', 'navigate', 'claim', 'batch']
      : ['observe', 'input', 'points', 'menu', 'launch', 'screenshot', 'batch'],
    targetRef: ref,
    ...(note === undefined ? {} : { note }),
    observe,
    click: (target, options = {}) => {
      if (__legacy(target) && !cssPt(target)) {
        if (options !== null && (typeof options !== 'object' || Object.keys(options).length > 0))
          throw new ScreenError('invalid_argument', 'click({selector, ...}) takes its options inside that object; nothing was sent.', true);
        return legacyInput('click', target);
      }
      // timeoutMs is a tab's wait for its target; action names an app's accessibility action.
      if (!tab && options !== null && typeof options === 'object' && !Array.isArray(options) && 'foreground' in options)
        throw new ScreenError(
          'invalid_argument',
          'click options does not take foreground; call await app.bringToFront() first (after computer_use.request({ foreground: true })). It takes button, count, send, verify, modifiers, throwOnRefusal, action, waitForSettle; nothing was sent.',
          true,
        );
      options = __only('click options', options, ['button', 'count', 'send', 'verify', 'modifiers', 'throwOnRefusal', ...(tab ? ['timeoutMs', 'checked'] : ['action', 'waitForSettle'])]);
      if (['send', 'verify', 'checked', 'throwOnRefusal'].some((field) => options[field] !== undefined && typeof options[field] !== 'boolean'))
        throw new ScreenError('invalid_argument', 'send, verify and checked must be booleans; nothing was sent.', true);
      if (options.button !== undefined && options.button !== 'left' && options.button !== 'right')
        throw new ScreenError('invalid_argument', 'button is "left" or "right"; nothing was sent.', true);
      if (tab && options.count !== undefined && !(Number.isInteger(options.count) && options.count >= 1 && options.count <= 3))
        throw new ScreenError('invalid_argument', 'A tab click count is 1, 2 or 3.', true);
      if (options.modifiers !== undefined && (!Array.isArray(options.modifiers) || !options.modifiers.every((m) => ['cmd', 'shift', 'alt', 'ctrl'].includes(m))))
        throw new ScreenError('invalid_argument', 'modifiers must contain only cmd, shift, alt or ctrl; nothing was sent.', true);
      const settle = __settleWait(options.waitForSettle);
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
          ...settle,
        }, options.verify === true, options.throwOnRefusal === true);
      if (needsImplicitObserve(target)) {
        preflight(options);
        return ensureObserved().then(run);
      }
      return run();
    },
    // Tabs move the pointer over the target, which shows hover-only controls. Apps hover without
    // moving the person's pointer: the result says hovered (and the route) only when the app saw it,
    // and an overlay-only move is refused as hover_not_delivered (engine/hover.rs).
    hover: (target, options = {}) => {
      options = __only('hover options', options, tab ? ['timeoutMs'] : ['throwOnRefusal']);
      if (tab)
        return act('hover', 'hover', {
          ...aim(target),
          ...(options.timeoutMs !== undefined ? { timeoutMs: options.timeoutMs } : {}),
        });
      if (options.throwOnRefusal !== undefined && typeof options.throwOnRefusal !== 'boolean')
        throw new ScreenError('invalid_argument', 'throwOnRefusal must be a boolean; nothing was sent.', true);
      const run = () => act('hover', 'hover', aim(target), false, options.throwOnRefusal === true);
      if (needsImplicitObserve(target)) {
        preflight(options);
        return ensureObserved().then(run);
      }
      return run();
    },
    type: (text, target, options = {}) => {
      options = __only('type options', options, tab ? ['send', 'verify', 'throwOnRefusal'] : ['send', 'replace', 'verify', 'throwOnRefusal', 'waitForSettle']);
      if (typeof text !== 'string' || ['send', 'replace', 'verify', 'throwOnRefusal'].some((field) => options[field] !== undefined && typeof options[field] !== 'boolean'))
        throw new ScreenError('invalid_argument', 'type needs text and boolean options; nothing was sent.', true);
      if (Array.isArray(target) || __winPt(target) || cssPt(target))
        throw new ScreenError('invalid_argument', 'Click the point first, then type without a target.', true);
      const settle = __settleWait(options.waitForSettle);
      const run = () =>
        act('type', 'type_text', {
          text,
          ...(target === undefined ? {} : aim(target)),
          ...(!tab && options && options.replace === true ? { replace: true } : {}),
          ...(!tab && options && options.send === true ? { send: true } : {}),
          ...(!tab && options && options.verify === true ? { verify: true } : {}),
          ...settle,
        }, options.verify === true, options.throwOnRefusal === true);
      if (target !== undefined && needsImplicitObserve(target)) {
        preflight({ text, ...options });
        return ensureObserved().then(run);
      }
      return run();
    },
    press: async (key, target, options = {}) => {
      const allowed = ['send', 'destructive', 'verify', 'holdMs', 'delivery_mode', 'deliveryMode', 'throwOnRefusal', ...(tab ? [] : ['waitForSettle'])];
      // An object naming no element is the options, so a misspelt key is refused rather than aimed at.
      const targetIsSendOpts =
        target !== null && typeof target === 'object' && !Array.isArray(target) && !__winPt(target) &&
        Object.keys(target).length > 0 && Object.keys(target).every((key) => allowed.includes(key));
      const actualTarget = targetIsSendOpts ? undefined : target;
      const actualOpts = __only('press options', targetIsSendOpts ? target : options, allowed);
      const settle = __settleWait(actualOpts.waitForSettle);
      const deliveryMode = actualOpts.delivery_mode ?? actualOpts.deliveryMode;
      if (actualOpts.delivery_mode !== undefined && actualOpts.deliveryMode !== undefined && actualOpts.delivery_mode !== actualOpts.deliveryMode)
        throw new ScreenError('invalid_argument', 'Pass either delivery_mode or deliveryMode, not conflicting values; nothing was sent.', true);
      if (['send', 'destructive', 'verify', 'throwOnRefusal'].some((field) => actualOpts[field] !== undefined && typeof actualOpts[field] !== 'boolean'))
        throw new ScreenError('invalid_argument', 'send, destructive, verify and throwOnRefusal must be booleans; nothing was sent.', true);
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
        // Like send, destructive applies only to apps and only when the person asked.
        ...(!tab && actualOpts.destructive === true ? { destructive: true } : {}),
        ...(!tab && actualOpts && actualOpts.verify === true ? { verify: true } : {}),
        ...(!tab && actualOpts.holdMs !== undefined ? { holdMs: actualOpts.holdMs } : {}),
        ...(!tab && deliveryMode === 'foreground' ? { delivery_mode: 'foreground' } : {}),
        ...settle,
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
      if (typeof direction !== 'string') {
        if (tab && target !== null && typeof target === 'object' && !Array.isArray(target) && !('point' in target)) {
          if (['ref', 'elementRef', 'targetRef', 'sourceRef', 'destinationRef', 'sourcePoint', 'toPoint', 'fromEnd', 'toEnd'].some((key) => key in target))
            throw new ScreenError('invalid_argument', 'Use an observed handle for element references; nothing was sent.', true);
          const opts = __only('scroll options', target, ['x', 'y', 'deltaX', 'deltaY', 'scrollX', 'scrollY', 'selector', 'target', 'verify', 'throwOnRefusal']);
          if (['verify', 'throwOnRefusal'].some((field) => opts[field] !== undefined && typeof opts[field] !== 'boolean'))
            throw new ScreenError('invalid_argument', 'verify and throwOnRefusal must be booleans; nothing was sent.', true);
          const hasXY = 'x' in opts || 'y' in opts;
          const hasSel = 'selector' in opts;
          const hasTarget = 'target' in opts;
          if (Number(hasXY) + Number(hasSel) + Number(hasTarget) > 1)
            throw new ScreenError('invalid_argument', 'Use one target; nothing was sent.', true);
          if (hasXY && (!Number.isFinite(opts.x) || !Number.isFinite(opts.y)))
            throw new ScreenError('invalid_argument', 'Coordinates need numeric x and y; nothing was sent.', true);
          if (hasSel && (typeof opts.selector !== 'string' || opts.selector.length === 0))
            throw new ScreenError('invalid_argument', 'selector must be a nonempty string; nothing was sent.', true);
          const aimedTarget = hasTarget ? aim(opts.target) : {};
          if (opts.deltaX !== undefined && opts.scrollX !== undefined && opts.deltaX !== opts.scrollX)
            throw new ScreenError('invalid_argument', 'Pass either deltaX or scrollX, not conflicting values; nothing was sent.', true);
          if (opts.deltaY !== undefined && opts.scrollY !== undefined && opts.deltaY !== opts.scrollY)
            throw new ScreenError('invalid_argument', 'Pass either deltaY or scrollY, not conflicting values; nothing was sent.', true);
          const deltaX = opts.deltaX ?? opts.scrollX;
          const deltaY = opts.deltaY ?? opts.scrollY;
          if ((deltaX !== undefined && !Number.isFinite(deltaX)) || (deltaY !== undefined && !Number.isFinite(deltaY)))
            throw new ScreenError('invalid_argument', 'Scroll deltas must be finite numbers; nothing was sent.', true);
          if (deltaX === undefined && deltaY === undefined)
            throw new ScreenError('invalid_argument', 'scroll requires deltaY or deltaX; nothing was sent.', true);
          return act('scroll', 'scroll', {
            ...(hasXY ? { x: opts.x, y: opts.y } : {}),
            ...(hasSel ? { selector: opts.selector } : {}),
            ...aimedTarget,
            ...(deltaX !== undefined ? { deltaX } : {}),
            ...(deltaY !== undefined ? { deltaY } : {}),
          }, opts.verify === true, opts.throwOnRefusal === true);
        }
        return legacyInput('scroll', target);
      }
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
      const opts = __only('setValue options', options, ['throwOnRefusal', ...(tab ? [] : ['waitForSettle'])]);
      const settle = __settleWait(opts.waitForSettle);
      if (opts.throwOnRefusal !== undefined && typeof opts.throwOnRefusal !== 'boolean')
        throw new ScreenError('invalid_argument', 'throwOnRefusal must be a boolean; nothing was sent.', true);
      const run = () =>
        act('setValue', 'set_value', tab ? { ...aim(target), text: value } : { ...aim(target), value, ...settle }, false, opts.throwOnRefusal === true);
      if (needsImplicitObserve(target)) {
        preflight({ value });
        return ensureObserved().then(run);
      }
      return run();
    },
    drag: (...args) => {
      let [from, to, options = {}] = args;
      if (args.length < 2) {
        if (tab && from !== null && typeof from === 'object' && !Array.isArray(from) &&
            ('from' in from || 'to' in from || 'path' in from || 'steps' in from)) {
          const opts = __only('drag options', from, ['from', 'to', 'path', 'steps', 'verify', 'throwOnRefusal']);
          if (['verify', 'throwOnRefusal'].some((field) => opts[field] !== undefined && typeof opts[field] !== 'boolean'))
            throw new ScreenError('invalid_argument', 'verify and throwOnRefusal must be booleans; nothing was sent.', true);
          const steps = __dragSteps(opts.steps);
          const path = __dragPath(opts.path)?.map((pt) => ({ ...pt, coordinateSpace: 'css' }));
          const hasFrom = opts.from !== undefined;
          const hasTo = opts.to !== undefined;
          if (!hasFrom && !hasTo && !path)
            throw new ScreenError('invalid_argument', 'drag requires { from, to } or { path: [{x, y}, ...] }; nothing was sent.', true);
          if (hasFrom !== hasTo && !path)
            throw new ScreenError('invalid_argument', 'drag requires both from and to when path is omitted; nothing was sent.', true);
          const resolveEnd = (end, label) => {
            if (end !== null && typeof end === 'object' && !Array.isArray(end) && !__handles.has(end) && ('x' in end || 'y' in end))
              return { cssPoint: { ...__dragPoint(end, label), coordinateSpace: 'css' } };
            checkTarget(end);
            return aim(end);
          };
          const source = hasFrom ? resolveEnd(opts.from, 'drag from point') : { cssPoint: path[0] };
          const target = hasTo ? resolveEnd(opts.to, 'drag to point') : { cssPoint: path[path.length - 1] };
          const payload = {
            ...(source.point ? { point: source.point } : source.cssPoint ? { sourcePoint: source.cssPoint } : source.ref ? { sourceRef: source.ref } : { sourceSelector: source.selector }),
            ...(target.point ? { toPoint: target.point } : target.cssPoint ? { toPoint: target.cssPoint } : target.ref ? { destinationRef: target.ref } : { destinationSelector: target.selector }),
            ...(path !== undefined ? { path } : {}),
            ...(steps !== undefined ? { steps } : {}),
          };
          return act('drag', 'drag', payload, opts.verify === true, opts.throwOnRefusal === true);
        }
        return legacyInput('drag', from);
      }
      options = __only('drag options', options, tab ? ['send', 'verify', 'throwOnRefusal', 'steps'] : ['send', 'verify', 'throwOnRefusal', 'waitForSettle']);
      if (['send', 'verify', 'throwOnRefusal'].some((field) => options[field] !== undefined && typeof options[field] !== 'boolean'))
        throw new ScreenError('invalid_argument', 'send and verify must be booleans; nothing was sent.', true);
      const steps = tab ? __dragSteps(options.steps) : undefined;
      if (tab) {
        const resolveEnd = (end, label) => {
          if (end !== null && typeof end === 'object' && !Array.isArray(end) && !__handles.has(end) && ('x' in end || 'y' in end))
            return { cssPoint: { ...__dragPoint(end, label), coordinateSpace: 'css' } };
          checkTarget(end);
          return aim(end);
        };
        const source = resolveEnd(from, 'drag from point');
        const target = resolveEnd(to, 'drag to point');
        return act('drag', 'drag', {
          ...(source.point ? { point: source.point } : source.cssPoint ? { sourcePoint: source.cssPoint } : source.ref ? { sourceRef: source.ref } : { sourceSelector: source.selector }),
          ...(target.point ? { toPoint: target.point } : target.cssPoint ? { toPoint: target.cssPoint } : target.ref ? { destinationRef: target.ref } : { destinationSelector: target.selector }),
          ...(steps !== undefined ? { steps } : {}),
        }, options.verify === true, options.throwOnRefusal === true);
      }
      checkTarget(from);
      checkTarget(to);
      __refuseAnchor('drag', from);
      __refuseAnchor('drag', to);
      const settle = __settleWait(options.waitForSettle);
      const run = () =>
        act('drag', 'drag', {
          fromEnd: aim(from),
          toEnd: aim(to),
          ...(options && options.send === true ? { send: true } : {}),
          ...(options && options.verify === true ? { verify: true } : {}),
          ...settle,
        }, options.verify === true, options.throwOnRefusal === true);
      return needsImplicitObserve(from) || needsImplicitObserve(to)
        ? ensureObserved().then(run)
        : run();
    },
    // The timeout comes as a number, waitFor(c, 5000), or as options, waitFor(c, {timeoutMs: 5000}) or {timeout: 5000}.
    waitFor: (wanted = {}, options = {}) => {
      const opts = typeof options === 'number' ? { timeoutMs: options } : __only('waitFor options', options, ['timeoutMs', 'timeout']);
      if (opts.timeout !== undefined && opts.timeoutMs !== undefined && opts.timeout !== opts.timeoutMs)
        throw new ScreenError('invalid_argument', 'waitFor takes timeoutMs or its alias timeout, not two different values; nothing was sent.', true);
      return wait(wanted, opts.timeoutMs ?? opts.timeout);
    },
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
  const parseRoleStep = (role, options = {}) => {
    if (typeof role !== 'string' || role.trim().length === 0)
      throw new ScreenError('invalid_argument', 'getByRole requires a nonempty role string; nothing was sent.', true);
    const opts = __only('getByRole options', options, ['name', 'exact', 'checked', 'disabled', 'expanded', 'selected', 'pressed', 'level', 'includeHidden']);
    if (opts.name !== undefined && typeof opts.name !== 'string' && !__isRegexSpec(opts.name))
      throw new ScreenError('invalid_argument', 'getByRole name must be a string or RegExp; nothing was sent.', true);
    if (opts.exact !== undefined && typeof opts.exact !== 'boolean')
      throw new ScreenError('invalid_argument', 'getByRole exact must be a boolean; nothing was sent.', true);
    if (opts.checked !== undefined && typeof opts.checked !== 'boolean' && opts.checked !== 'mixed')
      throw new ScreenError('invalid_argument', 'getByRole checked must be a boolean or "mixed"; nothing was sent.', true);
    if (opts.pressed !== undefined && typeof opts.pressed !== 'boolean' && opts.pressed !== 'mixed')
      throw new ScreenError('invalid_argument', 'getByRole pressed must be a boolean or "mixed"; nothing was sent.', true);
    for (const flag of ['disabled', 'expanded', 'selected', 'includeHidden']) {
      if (opts[flag] !== undefined && typeof opts[flag] !== 'boolean')
        throw new ScreenError('invalid_argument', 'getByRole ' + flag + ' must be a boolean; nothing was sent.', true);
    }
    if (opts.level !== undefined && (!Number.isInteger(opts.level) || opts.level < 1 || opts.level > 6))
      throw new ScreenError('invalid_argument', 'getByRole level must be an integer 1..6; nothing was sent.', true);
    return {
      kind: 'role',
      role: role.trim(),
      ...(opts.name !== undefined ? { name: opts.name } : {}),
      exact: opts.exact === true,
      ...(opts.checked !== undefined ? { checked: opts.checked } : {}),
      ...(opts.disabled !== undefined ? { disabled: opts.disabled } : {}),
      ...(opts.expanded !== undefined ? { expanded: opts.expanded } : {}),
      ...(opts.selected !== undefined ? { selected: opts.selected } : {}),
      ...(opts.pressed !== undefined ? { pressed: opts.pressed } : {}),
      ...(opts.level !== undefined ? { level: opts.level } : {}),
      ...(opts.includeHidden === true ? { includeHidden: true } : {}),
    };
  };
  const parseTextStep = (kind, what, text, options = {}) => {
    if (!__isRegexSpec(text) && (typeof text !== 'string' || text.trim().length === 0))
      throw new ScreenError('invalid_argument', what + ' requires a nonempty string or RegExp; nothing was sent.', true);
    const opts = __only(what + ' options', options, ['exact']);
    if (opts.exact !== undefined && typeof opts.exact !== 'boolean')
      throw new ScreenError('invalid_argument', what + ' exact must be a boolean; nothing was sent.', true);
    return { kind, text, exact: opts.exact === true };
  };
  const parseTestIdStep = (id) => {
    if (typeof id !== 'string' || id.length === 0 || id.length > 256)
      throw new ScreenError('invalid_argument', 'getByTestId requires a test id string of 1 to 256 characters; nothing was sent.', true);
    return { kind: 'testid', id };
  };
  const parseCssStep = (selector) => {
    if (typeof selector !== 'string' || selector.trim().length === 0)
      throw new ScreenError('invalid_argument', 'locator requires a nonempty CSS selector string; nothing was sent.', true);
    return { kind: 'css', selector: selector.trim() };
  };
  const makeTabLocator = (steps) => {
    const describeSteps = () => __safeStringify(steps);
    const combineCss = (cssSteps) =>
      cssSteps.length === 1
        ? cssSteps[0].selector
        : cssSteps.map((s) => (s.selector.includes(',') ? ':is(' + s.selector + ')' : s.selector)).join(' ');
    const isPlainCssChain = () => steps.length > 0 && steps.every((s) => s.kind === 'css');
    // Match optional leading CSS scope steps + one role step + trailing filter/nth steps.
    const splitObserveRolePlan = () => {
      let idx = 0;
      const cssPrefix = [];
      while (idx < steps.length && steps[idx].kind === 'css') {
        cssPrefix.push(steps[idx]);
        idx++;
      }
      if (idx >= steps.length || steps[idx].kind !== 'role') return null;
      const roleStep = steps[idx++];
      const tail = [];
      while (idx < steps.length) {
        if (steps[idx].kind !== 'filter' && steps[idx].kind !== 'nth') return null;
        tail.push(steps[idx++]);
      }
      return { scope: cssPrefix.length ? combineCss(cssPrefix) : undefined, roleStep, tail };
    };
    const isCapTruncated = (observation) =>
      Boolean(observation && (observation.truncated === true ||
        (Array.isArray(observation.omitted) && observation.omitted.some((entry) => entry && entry.kind === 'cap'))));
    const matchObserved = (observation, roleStep, tail) => {
      const wantedRole = roleStep.role.toLowerCase();
      let list = (observation && Array.isArray(observation.elements) ? observation.elements : []).filter((item) => {
        if (String(item.role ?? '').toLowerCase() !== wantedRole) return false;
        const states = Array.isArray(item.states) ? item.states : [];
        if (roleStep.disabled !== undefined && states.includes('disabled') !== roleStep.disabled) return false;
        if (roleStep.checked !== undefined) {
          const isMixed = states.includes('mixed');
          const isChecked = states.includes('checked') || item.field?.checked === true;
          const got = isMixed ? 'mixed' : isChecked;
          if (got !== roleStep.checked) return false;
        }
        if (roleStep.pressed !== undefined) {
          const isMixed = states.includes('mixed');
          const isPressed = states.includes('pressed');
          const got = isMixed ? 'mixed' : isPressed;
          if (got !== roleStep.pressed) return false;
        }
        if (roleStep.selected !== undefined && states.includes('selected') !== roleStep.selected) return false;
        if (roleStep.expanded !== undefined) {
          if (roleStep.expanded === true && !states.includes('expanded')) return false;
          if (roleStep.expanded === false && !states.includes('collapsed')) return false;
        }
        if (roleStep.level !== undefined && item.level !== roleStep.level) return false;
        if (roleStep.name !== undefined) {
          const nameStr = typeof item.name === 'string' ? item.name : '';
          const textStr = typeof item.text === 'string' ? item.text : '';
          if (!__matchesTextOrRegex(nameStr, roleStep.name, roleStep.exact) && !__matchesTextOrRegex(textStr, roleStep.name, roleStep.exact)) return false;
        }
        return true;
      });
      for (const step of tail) {
        if (step.kind === 'filter' && step.hasText !== undefined) {
          list = list.filter((item) =>
            __matchesTextOrRegex(String(item.name ?? ''), step.hasText, false) ||
            __matchesTextOrRegex(String(item.text ?? ''), step.hasText, false));
        } else if (step.kind === 'nth') {
          const pos = step.index < 0 ? list.length + step.index : step.index;
          list = pos >= 0 && pos < list.length ? [list[pos]] : [];
        }
      }
      return list;
    };
    const evalDomChain = async (mode) => {
      const answer = await call('tab_evaluate', { expression: __buildLocatorEvalExpr(steps, mode) });
      const res = answer ? answer.result : undefined;
      if (!res || typeof res !== 'object')
        throw new ScreenError('unknown_outcome', 'Locator evaluation returned an unexpected result.', false);
      if (res.status === 'invalid_selector')
        throw new ScreenError('invalid_argument', 'Invalid CSS selector in locator; nothing was sent.', true);
      if (res.status === 'missing')
        throw new ScreenError('target_missing', 'Nothing matches locator ' + describeSteps() + '.', true);
      if (res.status === 'ambiguous')
        throw new ScreenError('target_ambiguous', res.count + ' elements match locator ' + describeSteps() + '; narrow with .first(), .nth(i), or .filter({ hasText }).', true);
      return res;
    };
    const resolveTarget = async () => {
      if (isPlainCssChain()) return combineCss(steps);
      const rolePlan = splitObserveRolePlan();
      if (rolePlan && rolePlan.roleStep.includeHidden !== true) {
        const needFresh = !seen.observation || observationDirty || observationScope !== rolePlan.scope;
        if (needFresh) await observe({ diff: false, ...(rolePlan.scope !== undefined ? { scope: rolePlan.scope } : {}) });
        let matches = matchObserved(seen.observation, rolePlan.roleStep, rolePlan.tail);
        if (matches.length === 0 && !needFresh) {
          await observe({ diff: false, ...(rolePlan.scope !== undefined ? { scope: rolePlan.scope } : {}) });
          matches = matchObserved(seen.observation, rolePlan.roleStep, rolePlan.tail);
        }
        if (matches.length === 0 && isCapTruncated(seen.observation)) {
          const resolved = await evalDomChain('selector');
          return resolved.selector;
        }
        if (matches.length === 0)
          throw new ScreenError('target_missing', 'Nothing matches locator ' + describeSteps() + '.', true);
        if (matches.length > 1)
          throw new ScreenError('target_ambiguous', matches.length + ' elements match locator ' + describeSteps() + '; narrow with .first(), .nth(i), or .filter({ hasText }).', true);
        const match = matches[0];
        const handle = Object.freeze({ elementHandle: seen.observation.observationId + ':' + match.index });
        __handles.set(handle, Object.freeze({ ...match.ref }));
        return handle;
      }
      const resolved = await evalDomChain('selector');
      return resolved.selector;
    };
    const resolveCount = async () => {
      const rolePlan = splitObserveRolePlan();
      if (rolePlan && rolePlan.roleStep.includeHidden !== true) {
        const needFresh = !seen.observation || observationDirty || observationScope !== rolePlan.scope;
        if (needFresh) await observe({ diff: false, ...(rolePlan.scope !== undefined ? { scope: rolePlan.scope } : {}) });
        if (isCapTruncated(seen.observation)) {
          const resolved = await evalDomChain('count');
          return resolved.count;
        }
        return matchObserved(seen.observation, rolePlan.roleStep, rolePlan.tail).length;
      }
      const resolved = await evalDomChain('count');
      return resolved.count;
    };
    const resolveText = async () => {
      const rolePlan = splitObserveRolePlan();
      if (rolePlan && rolePlan.roleStep.includeHidden !== true) {
        const needFresh = !seen.observation || observationDirty || observationScope !== rolePlan.scope;
        if (needFresh) await observe({ diff: false, ...(rolePlan.scope !== undefined ? { scope: rolePlan.scope } : {}) });
        let matches = matchObserved(seen.observation, rolePlan.roleStep, rolePlan.tail);
        if (matches.length === 0 && !needFresh) {
          await observe({ diff: false, ...(rolePlan.scope !== undefined ? { scope: rolePlan.scope } : {}) });
          matches = matchObserved(seen.observation, rolePlan.roleStep, rolePlan.tail);
        }
        if (matches.length === 0 && isCapTruncated(seen.observation)) {
          const resolved = await evalDomChain('text');
          return resolved.text;
        }
        if (matches.length === 0)
          throw new ScreenError('target_missing', 'Nothing matches locator ' + describeSteps() + '.', true);
        if (matches.length > 1)
          throw new ScreenError('target_ambiguous', matches.length + ' elements match locator ' + describeSteps() + '; narrow with .first(), .nth(i), or .filter({ hasText }).', true);
        return String(matches[0].text ?? matches[0].name ?? '');
      }
      const resolved = await evalDomChain('text');
      return resolved.text;
    };
    const wrapMethod = (fn, allowRegex = false) => (...args) => {
      const normalized = allowRegex ? args.map((arg) => __normalizeRegexValue(arg)) : args;
      __checkArgs(normalized, []);
      const plain = normalized.map((arg) => {
        if (arg === null || typeof arg !== 'object') return arg;
        let copy;
        try { copy = __jsonParse(__safeStringify(arg)); }
        catch { throw new ScreenError('invalid_argument', 'Arguments are plain data that JSON can carry; nothing was sent.', true); }
        if (__handles.has(arg) || 'elementHandle' in arg || (copy !== null && typeof copy === 'object' && __argProblem(copy, false) === 'handle')) throw __handleRefusal();
        return copy;
      });
      __checkArgs(plain, []);
      return __publicResult(fn(...plain));
    };
    const loc = Object.create(__guestObjectPrototype);
    loc.nth = wrapMethod((index) => {
      if (!Number.isInteger(index))
        throw new ScreenError('invalid_argument', 'nth(index) requires an integer index; nothing was sent.', true);
      return makeTabLocator([...steps, { kind: 'nth', index }]);
    });
    loc.first = wrapMethod((...extra) => {
      if (extra.length > 0 && extra[0] !== undefined)
        throw new ScreenError('invalid_argument', 'first() takes no arguments; nothing was sent.', true);
      return makeTabLocator([...steps, { kind: 'nth', index: 0 }]);
    });
    loc.last = wrapMethod((...extra) => {
      if (extra.length > 0 && extra[0] !== undefined)
        throw new ScreenError('invalid_argument', 'last() takes no arguments; nothing was sent.', true);
      return makeTabLocator([...steps, { kind: 'nth', index: -1 }]);
    });
    loc.filter = wrapMethod((options = {}) => {
      const opts = __only('locator filter options', options, ['hasText']);
      if (opts.hasText !== undefined && typeof opts.hasText !== 'string' && !__isRegexSpec(opts.hasText))
        throw new ScreenError('invalid_argument', 'filter({ hasText }) requires a string or RegExp; nothing was sent.', true);
      return makeTabLocator([...steps, { kind: 'filter', ...(opts.hasText !== undefined ? { hasText: opts.hasText } : {}) }]);
    }, true);
    loc.locator = wrapMethod((selector) => makeTabLocator([...steps, parseCssStep(selector)]));
    loc.getByRole = wrapMethod((role, options = {}) => makeTabLocator([...steps, parseRoleStep(role, options)]), true);
    loc.getByText = wrapMethod((text, options = {}) => makeTabLocator([...steps, parseTextStep('text', 'getByText', text, options)]), true);
    loc.getByLabel = wrapMethod((text, options = {}) => makeTabLocator([...steps, parseTextStep('label', 'getByLabel', text, options)]), true);
    loc.getByPlaceholder = wrapMethod((text, options = {}) => makeTabLocator([...steps, parseTextStep('placeholder', 'getByPlaceholder', text, options)]), true);
    loc.getByTestId = wrapMethod((id) => makeTabLocator([...steps, parseTestIdStep(id)]));
    loc.click = wrapMethod(async (options = {}) => {
      __only('click options', options, ['button', 'count', 'send', 'verify', 'modifiers', 'throwOnRefusal', 'timeoutMs', 'checked']);
      const target = await resolveTarget();
      return common.click(target, options);
    });
    loc.type = wrapMethod(async (text, options = {}) => {
      __only('type options', options, ['send', 'verify', 'throwOnRefusal']);
      if (typeof text !== 'string')
        throw new ScreenError('invalid_argument', 'type(text, opts?) requires a text string; nothing was sent.', true);
      const target = await resolveTarget();
      return common.type(text, target, options);
    });
    loc.fill = wrapMethod(async (text, options = {}) => {
      __only('setValue options', options, ['throwOnRefusal']);
      if (typeof text !== 'string')
        throw new ScreenError('invalid_argument', 'fill(text, opts?) requires a text string; nothing was sent.', true);
      const target = await resolveTarget();
      return common.setValue(target, text, options);
    });
    loc.press = wrapMethod(async (key, options = {}) => {
      __keys(key, true);
      __only('press options', options, ['send', 'destructive', 'verify', 'holdMs', 'delivery_mode', 'deliveryMode', 'throwOnRefusal']);
      const target = await resolveTarget();
      return common.press(key, target, options);
    });
    loc.hover = wrapMethod(async (options = {}) => {
      __only('hover options', options, ['timeoutMs']);
      const target = await resolveTarget();
      return common.hover(target, options);
    });
    loc.select = wrapMethod(async (valueOrOptions) => {
      const target = await resolveTarget();
      return surface.select(target, valueOrOptions);
    });
    loc.text = wrapMethod((...extra) => {
      if (extra.length > 0 && extra[0] !== undefined)
        throw new ScreenError('invalid_argument', 'text() takes no arguments; nothing was sent.', true);
      return resolveText();
    });
    loc.count = wrapMethod((...extra) => {
      if (extra.length > 0 && extra[0] !== undefined)
        throw new ScreenError('invalid_argument', 'count() takes no arguments; nothing was sent.', true);
      return resolveCount();
    });
    __surfaces.add(loc);
    return Object.freeze(loc);
  };
  const surface = tab ? {
    ...common,
    ...__tabExtras(tab, call, aim, act, seen, preflight),
    getByRole: (role, options = {}) => makeTabLocator([parseRoleStep(role, options)]),
    locator: (selector) => makeTabLocator([parseCssStep(selector)]),
    // Text, label, placeholder and data-testid locators resolve through the same read-only DOM chain.
    getByText: (text, options = {}) => makeTabLocator([parseTextStep('text', 'getByText', text, options)]),
    getByLabel: (text, options = {}) => makeTabLocator([parseTextStep('label', 'getByLabel', text, options)]),
    getByPlaceholder: (text, options = {}) => makeTabLocator([parseTextStep('placeholder', 'getByPlaceholder', text, options)]),
    getByTestId: (id) => makeTabLocator([parseTestIdStep(id)]),
    // A fresh viewport observation whose screenshot carries numbered boxes: mark n is element [n],
    // so tab.click(n) acts on it. Drawn by GOAT on the redacted capture; the page is not touched.
    annotatedScreenshot: async (...extra) => {
      if (extra.length > 0 && extra[0] !== undefined)
        throw new ScreenError('invalid_argument', 'annotatedScreenshot() takes no arguments; nothing was sent.', true);
      const shown = await observe({ diff: false, screenshot: true, annotate: true });
      return { ...(shown.image ?? {}), marks: Array.isArray(shown.marks) ? shown.marks : [], observationId: shown.observationId, text: shown.text };
    },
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
    // One screenshot call, whatever its options (no observation snapshot is taken for it);
    // element numbers retire so they wait for the next observe().
    screenshot: async (arg = {}) => {
      const opts = __shotOptions(arg, 'screenshot options', [...__shotKeys, 'fullPage', 'path', 'includeImage']);
      const image = await call('screenshot', opts);
      seen.observation = undefined;
      observationScope = undefined;
      if (opts.fullPage || opts.includeImage === false) {
        retire();
      } else if (image && typeof image === 'object') {
        holdShot(image);
      }
      return __shownShot(image);
    },
    batch: async (steps, opts = {}) => {
      if (!Array.isArray(steps) || steps.length < 1 || steps.length > 25)
        throw new ScreenError('invalid_argument', 'tab.batch(steps, opts?) requires an array of 1 to 25 steps; nothing was sent.', true);
      const checkedOpts = __only('tab batch options', opts, ['stopOnFailure']);
      if (checkedOpts.stopOnFailure !== undefined && checkedOpts.stopOnFailure !== true)
        throw new ScreenError('invalid_argument', 'tab.batch always stops on the first refusal; stopOnFailure: false is forbidden; nothing was sent.', true);
      const wireMap = Object.assign(Object.create(null), {
        click: 'click',
        rightClick: 'right_click',
        right_click: 'right_click',
        hover: 'hover',
        type: 'type_text',
        typeText: 'type_text',
        type_text: 'type_text',
        press: 'press_key',
        pressKey: 'press_key',
        press_key: 'press_key',
        scroll: 'scroll',
        setValue: 'set_value',
        set_value: 'set_value',
        drag: 'drag',
        selectText: 'select_text',
        select_text: 'select_text',
        select: 'select',
        goto: 'navigate_tab',
        navigate: 'navigate_tab',
        navigate_tab: 'navigate_tab',
        back: 'back_tab',
        back_tab: 'back_tab',
        forward: 'forward_tab',
        forward_tab: 'forward_tab',
        reload: 'reload_tab',
        reload_tab: 'reload_tab',
        waitFor: 'wait_for',
        wait_for: 'wait_for',
        domSettle: 'dom_settle',
        dom_settle: 'dom_settle',
        verify: 'verify_state',
        verifyState: 'verify_state',
        verify_state: 'verify_state',
        observe: 'observe',
      });
      const normalized = steps.map((step) => {
        if (!step || typeof step !== 'object' || Array.isArray(step))
          throw new ScreenError('invalid_argument', 'Every tab.batch step must be an object { method, args? }; nothing was sent.', true);
        if (Object.keys(step).some((k) => k !== 'method' && k !== 'args'))
          throw new ScreenError('invalid_argument', 'tab.batch step contains an unexpected field; nothing was sent.', true);
        const wireMethod = typeof step.method === 'string' && Object.hasOwn(wireMap, step.method) ? wireMap[step.method] : undefined;
        if (!wireMethod)
          throw new ScreenError('invalid_argument', 'tab.batch step method is not allowed; nothing was sent.', true);
        const rawArgs = step.args !== undefined ? step.args : {};
        if (!rawArgs || typeof rawArgs !== 'object' || Array.isArray(rawArgs))
          throw new ScreenError('invalid_argument', 'tab.batch step args must be an object; nothing was sent.', true);
        if ('targetRef' in rawArgs)
          throw new ScreenError('invalid_argument', 'tab.batch steps must not specify targetRef; nothing was sent.', true);
        let stepArgs = rawArgs;
        if (wireMethod === 'press_key' && typeof rawArgs.key === 'string' && rawArgs.modifiers === undefined) {
          const parsedKey = __keys(rawArgs.key, true);
          stepArgs = { ...rawArgs, ...parsedKey };
        }
        if (wireMethod === 'scroll' && ('direction' in rawArgs || 'amount' in rawArgs)) {
          const direction = rawArgs.direction;
          const amount = rawArgs.amount === undefined ? 3 : rawArgs.amount;
          if (!['up', 'down', 'left', 'right'].includes(direction))
            throw new ScreenError('invalid_argument', 'scroll direction must be up, down, left or right; nothing was sent.', true);
          if (!Number.isInteger(amount) || amount < 1 || amount > 50)
            throw new ScreenError('invalid_argument', 'scroll amount must be an integer from 1 to 50; nothing was sent.', true);
          const sign = direction === 'up' || direction === 'left' ? -1 : 1;
          const delta = sign * amount * 100;
          const { direction: _dir, amount: _amt, ...restScroll } = rawArgs;
          stepArgs = {
            ...restScroll,
            ...(direction === 'left' || direction === 'right' ? { deltaX: delta } : { deltaY: delta }),
          };
        }
        return { method: wireMethod, args: pinShots(stepArgs) };
      });
      try {
        const res = await __call('tab_batch', {
          steps: pinShots(normalized),
          ...(checkedOpts.stopOnFailure === true ? { stopOnFailure: true } : {}),
          targetRef: ref,
        });
        if (res && typeof res === 'object') {
          if (res.effectStarted === true) {
            observationDirty = true;
            retire();
          }
          if (Array.isArray(res.steps)) {
            for (const entry of res.steps) {
              if (entry && entry.value && typeof entry.value.siteNote === 'string') {
                currentNote = entry.value.siteNote;
              }
            }
            const last = res.steps[res.steps.length - 1];
            if (last && last.method === 'observe' && last.verdict !== 'refused' && last.verdict !== 'unverifiable' &&
                last.value && typeof last.value === 'object' && typeof last.value.observationId === 'string' && !last.value.compacted) {
              remember(last.value);
              observationDirty = false;
            }
          }
          __remember({ call: 'batch', verdict: res.finalVerdict ?? 'confirmed', completedSteps: res.completedSteps ?? 0, halted: res.halted === true });
        }
        return res;
      } catch (raw) {
        const err = __error(raw);
        if (err.nothingSent !== true) {
          observationDirty = true;
          retire();
        }
        throw err;
      }
    },
  } : {
    ...common,
    ...__tabExtras(tab, call, aim, act, seen, preflight),
    ...extraProps,
    // On macOS the item normally runs while the menus stay closed. A disabled item comes back as a RefusedResult with
    // refusalCode 'menu_item_disabled': its nextStep keeps the app in the background, so nothing here retries.
    menu: (path, options = {}) => {
      const opts = __only('menu options', options, ['send', 'verify', 'throwOnRefusal', 'waitForSettle']);
      if (['send', 'verify', 'throwOnRefusal'].some((field) => opts[field] !== undefined && typeof opts[field] !== 'boolean'))
        throw new ScreenError('invalid_argument', 'send, verify and throwOnRefusal must be booleans; nothing was sent.', true);
      return act('menu', 'invoke_menu', {
        path,
        ...(opts.send === true ? { send: true } : {}),
        ...(opts.verify === true ? { verify: true } : {}),
        ...__settleWait(opts.waitForSettle),
      }, opts.verify === true, opts.throwOnRefusal === true);
    },
    // Decided steps checked together and sent as one group: see app_batch.js.
    batch: (steps, options = {}) => __appBatch(steps, options, {
      ...common,
      menu: (path, given) => act('menu', 'invoke_menu', { path, ...(given.send === true ? { send: true } : {}) }),
      needsObserve: needsImplicitObserve,
      ensureObserved,
      done,
      // Builds every step before any is sent. The builders run without a break, so no other call of the
      // cell can fall in between, and one that throws leaves nothing behind.
      collect: async (builders) => {
        const steps = [];
        const built = [];
        gathered = steps;
        try { for (const build of builders) built.push(build()); }
        finally {
          gathered = undefined;
          Promise.allSettled(built);
        }
        await Promise.all(built);
        if (steps.length !== builders.length) throw __batchRefusal('A step of app.batch could not be prepared');
        return steps;
      },
      send: (steps, settle) => {
        const batch = { settle };
        return Promise.allSettled(steps.map(({ method, arg }) => __enqueue(method, { ...arg, targetRef: ref }, batch)));
      },
      observe: () => observe(),
    }),
    // Chooses an option of a macOS drop-down without clicking its menu open.
    selectOption: (target, title, options = {}) => {
      if (Array.isArray(target) || __winPt(target))
        throw new ScreenError('invalid_argument', 'Name the control by number, id, or role and name, not by a point.', true);
      const chosen = __only('selectOption options', options, ['match', 'throwOnRefusal']);
      if (typeof title !== 'string' || title.trim().length === 0 ||
          (chosen.match !== undefined && chosen.match !== 'exact' && chosen.match !== 'prefix') ||
          (chosen.throwOnRefusal !== undefined && typeof chosen.throwOnRefusal !== 'boolean'))
        throw new ScreenError('invalid_argument', 'selectOption takes an option title and match "exact" or "prefix"; nothing was sent.', true);
      const wire = { title, ...(chosen.match !== undefined ? { match: chosen.match } : {}) };
      const run = () => act('selectOption', 'select_option', { ...aim(target), ...wire }, false, chosen.throwOnRefusal === true);
      if (needsImplicitObserve(target)) {
        preflight(wire);
        return ensureObserved().then(run);
      }
      return run();
    },
    // Where a text is in the window's pixels, read on that machine: no picture is taken for the model.
    findText: async (query, options = {}) => {
      if (typeof query !== 'string' || query.trim().length === 0 || query.length > 256)
        throw new ScreenError('invalid_argument', 'findText takes a text of 1 to 256 characters; nothing was sent.', true);
      const opts = __only('findText options', options, ['accuracy', 'languages', 'caseSensitive', 'timeoutMs']);
      if (opts.accuracy !== undefined && opts.accuracy !== 'fast' && opts.accuracy !== 'accurate')
        throw new ScreenError('invalid_argument', 'accuracy is "fast" or "accurate"; nothing was sent.', true);
      if (opts.languages !== undefined && !(Array.isArray(opts.languages) && opts.languages.length >= 1 && opts.languages.length <= 8 &&
          opts.languages.every((tag) => typeof tag === 'string' && /^[A-Za-z0-9-]{2,16}$/.test(tag))))
        throw new ScreenError('invalid_argument', 'languages is a list of 1 to 8 tags such as "ko-KR"; nothing was sent.', true);
      if (opts.caseSensitive !== undefined && typeof opts.caseSensitive !== 'boolean')
        throw new ScreenError('invalid_argument', 'caseSensitive is a boolean; nothing was sent.', true);
      if (opts.timeoutMs !== undefined && !(Number.isInteger(opts.timeoutMs) && opts.timeoutMs >= 200 && opts.timeoutMs <= 3000))
        throw new ScreenError('invalid_argument', 'timeoutMs is a whole number from 200 to 3000; nothing was sent.', true);
      const wire = { query, ...opts };
      preflight(wire);
      // The host masks password fields from the window's latest read, so there has to be one.
      await ensureObserved();
      const reply = await __checked('find_text', { ...wire, targetRef: ref });
      if (reply.c === 'refused') return done(reply, wire);
      __remember({ call: 'findText', total: reply.v.total, unique: reply.v.unique });
      return { ok: true, ...reply.v };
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
        return __shownShot(image);
      } catch (raw) {
        seen.observation = undefined;
        throw __error(raw);
      }
    },
    bringToFront: () => call('bring_to_front'),
    endForeground: () => call('end_foreground'),
  };
  // Pre-resolve obs.ref(n) handles nested inside tab.batch steps BEFORE __checkArgs rejects handles.
  // Strict plain-array / plain-object / allowed-key checks ensure no guest getters, Symbol.species,
  // stray handles, functions, or unknown step keys can bypass __checkArgs or be silently dropped.
  const resolveTabBatchSteps = (steps) => {
    if (!Array.isArray(steps)) return steps;
    const arrProto = Object.getPrototypeOf(steps);
    if (arrProto !== Array.prototype && arrProto !== __guestArrayPrototype) return steps;
    const len = steps.length;
    const arrKeys = Reflect.ownKeys(steps);
    if (arrKeys.length !== len + 1) return steps;
    for (const k of arrKeys) {
      if (typeof k === 'symbol') return steps;
      if (k === 'length') continue;
      const idx = Number(k);
      if (!Number.isInteger(idx) || idx < 0 || idx >= len || String(idx) !== k) return steps;
      const d = Object.getOwnPropertyDescriptor(steps, k);
      if (!d || !('value' in d) || !d.enumerable) return steps;
    }
    const isPlainStepObj = (val) => {
      if (!val || typeof val !== 'object' || Array.isArray(val)) return false;
      const proto = Object.getPrototypeOf(val);
      if (proto !== Object.prototype && proto !== __guestObjectPrototype && proto !== null) return false;
      for (const k of Reflect.ownKeys(val)) {
        if (typeof k === 'symbol') return false;
        const d = Object.getOwnPropertyDescriptor(val, k);
        if (!d || !('value' in d) || !d.enumerable) return false;
      }
      return true;
    };
    const allowedStepKeys = new Set([
      'method', 'args', 'target', 'from', 'to', 'text', 'key', 'url',
      'value', 'values', 'label', 'direction', 'amount', 'deltaX', 'deltaY', 'timeoutMs', 'condition',
    ]);
    const shorthands = ['target', 'from', 'to', 'text', 'key', 'url', 'value', 'values', 'label', 'direction', 'amount', 'deltaX', 'deltaY', 'timeoutMs', 'condition'];
    const stripTargetId = (aimed) => {
      if (aimed && typeof aimed === 'object' && aimed.ref && typeof aimed.ref === 'object') {
        const { targetId: _tid, ...cleanRef } = aimed.ref;
        return { ...aimed, ref: cleanRef };
      }
      return aimed;
    };
    const resolveTargetField = (value) => {
      checkTarget(value);
      return stripTargetId(aim(value));
    };
    const aimStepObj = (src) => {
      const next = { ...src };
      if ('target' in next && next.target !== undefined) {
        const aimed = resolveTargetField(next.target);
        delete next.target;
        Object.assign(next, aimed);
      }
      if ('from' in next && next.from !== undefined) {
        const aimed = resolveTargetField(next.from);
        delete next.from;
        if (aimed.ref) next.sourceRef = aimed.ref;
        else if (aimed.selector) next.sourceSelector = aimed.selector;
        else if (aimed.point) next.sourcePoint = aimed.point;
      }
      if ('to' in next && next.to !== undefined) {
        const aimed = resolveTargetField(next.to);
        delete next.to;
        if (aimed.ref) next.destinationRef = aimed.ref;
        else if (aimed.selector) next.destinationSelector = aimed.selector;
        else if (aimed.point) next.destinationPoint = aimed.point;
      }
      if (isPlainStepObj(next.condition) && 'target' in next.condition && next.condition.target !== undefined) {
        const cond = { ...next.condition };
        const aimed = resolveTargetField(cond.target);
        delete cond.target;
        Object.assign(cond, aimed);
        next.condition = cond;
      }
      return next;
    };
    const out = [];
    for (let i = 0; i < len; i++) {
      const step = steps[i];
      if (!isPlainStepObj(step)) {
        out.push(step);
        continue;
      }
      // If any unknown step-level key exists (e.g. stray handle, function, or option), leave step
      // untouched so __checkArgs catches handles/functions and tab.batch rejects unknown fields.
      if (Object.keys(step).some((k) => !allowedStepKeys.has(k))) {
        out.push(step);
        continue;
      }
      const baseArgs = isPlainStepObj(step.args) ? step.args : (step.args === undefined ? {} : null);
      if (baseArgs === null) {
        out.push(step);
        continue;
      }
      const merged = { ...baseArgs };
      let hasConflictingShorthand = false;
      for (const shorthand of shorthands) {
        if (shorthand in step) {
          if (merged[shorthand] !== undefined) {
            hasConflictingShorthand = true;
            break;
          }
          merged[shorthand] = step[shorthand];
        }
      }
      if (hasConflictingShorthand) {
        out.push(step);
        continue;
      }
      out.push({ method: step.method, args: aimStepObj(merged) });
    }
    return out;
  };
  // Each method's arguments are checked before normalizing could drop anything; a handle only fills a target slot.
  const targetSlots = { click: [0], hover: [0], type: [1], press: [1], scroll: [0], setValue: [0], drag: [0, 1], selectText: [0], selectOption: [0], select: [0], fillSecret: [0], fillLogin: [1, 2], fillCard: [1], fillOneTimeCode: [1], upload: [0] };
  for (const key of Object.keys(surface)) {
    const method = surface[key];
    if (typeof method !== 'function') continue;
    surface[key] = (...args) => {
      // Methods see a JSON snapshot of every other argument, so nothing can change or hide between check and send.
      const slots = targetSlots[key] ?? [];
      let scrollTargetHandle;
      let checkedArgs = tab && key === 'batch' && args.length > 0
        ? [resolveTabBatchSteps(args[0]), ...args.slice(1)]
        : args;
      let stepTargets;
      if (!tab && key === 'batch' && args.length > 0) {
        const lifted = __liftStepTargets(args[0]);
        stepTargets = lifted.held;
        checkedArgs = [lifted.steps, ...args.slice(1)];
      }
      if (tab && key === 'scroll' && args.length === 1 && args[0] !== null && typeof args[0] === 'object' && !Array.isArray(args[0]) && !__handles.has(args[0])) {
        const proto = Object.getPrototypeOf(args[0]);
        const plainProto = proto === Object.prototype || proto === __guestObjectPrototype || proto === null;
        const desc = plainProto ? Object.getOwnPropertyDescriptor(args[0], 'target') : undefined;
        if (desc && desc.enumerable && 'value' in desc && desc.value !== null && typeof desc.value === 'object' && __handles.has(desc.value)) {
          const rest = {};
          for (const k of Reflect.ownKeys(args[0])) {
            if (k === 'target') continue;
            if (typeof k === 'symbol') throw new ScreenError('invalid_argument', 'Arguments are plain data: objects, arrays, strings, numbers and booleans, without getters, functions or class instances; nothing was sent.', true);
            const field = Object.getOwnPropertyDescriptor(args[0], k);
            if (!field || !('value' in field) || !field.enumerable) throw new ScreenError('invalid_argument', 'Arguments are plain data: objects, arrays, strings, numbers and booleans, without getters, functions or class instances; nothing was sent.', true);
            rest[k] = field.value;
          }
          scrollTargetHandle = desc.value;
          checkedArgs = [rest];
        }
      }
      if (tab && __REGEX_ALLOWED_METHODS.has(key)) {
        checkedArgs = checkedArgs.map((arg, index) => (slots.includes(index) && __handles.has(arg) ? arg : __normalizeRegexValue(arg)));
      }
      __checkArgs(checkedArgs, slots);
      const plain = checkedArgs.map((arg, index) => {
        if (arg === null || typeof arg !== 'object') return arg;
        if (__handles.has(arg) && slots.includes(index)) return arg;
        let copy;
        try { copy = __jsonParse(__safeStringify(arg)); }
        catch { throw new ScreenError('invalid_argument', 'Arguments are plain data that JSON can carry; nothing was sent.', true); }
        if (__handles.has(arg) || 'elementHandle' in arg || (copy !== null && typeof copy === 'object' && __argProblem(copy, false) === 'handle')) throw __handleRefusal();
        return copy;
      });
      __checkArgs(plain, slots);
      if (scrollTargetHandle !== undefined) plain[0].target = scrollTargetHandle;
      if (stepTargets !== undefined) for (const [index, target] of stepTargets) plain[0][index].target = target;
      return __publicResult(method(...plain));
    };
  }
  Object.defineProperties(surface, {
    generation: { get: () => ref.generation, enumerable: true },
    targetRef: { get: () => guestRef, enumerable: true },
    note: { get: () => currentNote, enumerable: true },
    ...(!tab ? {
      windowId: { get: () => currentWindowId, enumerable: true },
      hasWindow: { get: () => currentWindowId !== undefined && currentWindowId > 0, enumerable: true },
    } : {}),
  });
  const lowSend = (name, given) => {
    const value = pinShots(given);
    if (tab && __inputs.has(name)) {
      observationDirty = true;
      if (name !== 'click' && name !== 'right_click') retire();
    }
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
const __phoneQuery = (raw) => {
  if (raw === undefined || raw === null) return { deviceId: 'auto' };
  if (typeof raw === 'string') {
    const trimmed = raw.trim();
    return { deviceId: trimmed.length > 0 ? trimmed : 'auto' };
  }
  if (typeof raw !== 'object' || Array.isArray(raw))
    throw new ScreenError('invalid_argument', 'Pass a phone deviceId string, { deviceId?, target?, host? }, or omit for auto; nothing was sent.', true);
  const checked = __only('phone query', raw, ['deviceId', 'device_id', 'target', 'host']);
  // host: another machine of this fleet (name or id) whose simulator or emulator to drive over Pen 2.
  if (checked.host !== undefined && (typeof checked.host !== 'string' || checked.host.trim().length === 0 || checked.host.trim().length > 256))
    throw new ScreenError('invalid_argument', 'Phone host must be a machine name or id of 1 to 256 characters; nothing was sent.', true);
  const host = checked.host !== undefined ? { host: checked.host.trim() } : {};
  const vals = [checked.deviceId, checked.device_id, checked.target].filter((v) => v !== undefined);
  for (const v of vals) {
    if (typeof v !== 'string')
      throw new ScreenError('invalid_argument', 'Phone deviceId/target must be a string; nothing was sent.', true);
  }
  const trimmed = vals.map((v) => v.trim());
  if (trimmed.length > 1 && trimmed.some((v) => v !== trimmed[0]))
    throw new ScreenError('invalid_argument', 'Pass either deviceId or target, not conflicting values; nothing was sent.', true);
  const chosen = trimmed[0];
  return { deviceId: chosen && chosen.length > 0 ? chosen : 'auto', ...host };
};
const __phoneEpochClearers = new Set();
const __phoneWaitText = (name, text, opts) => {
  if (typeof text !== 'string' || text.trim().length === 0 || text.trim().length > 256)
    throw new ScreenError('invalid_argument', name + '(text, options?) requires nonempty text of at most 256 characters; nothing was sent.', true);
  const checked = __only(name + ' options', opts, ['timeoutMs']);
  if (checked.timeoutMs !== undefined && (!Number.isInteger(checked.timeoutMs) || checked.timeoutMs < 1 || checked.timeoutMs > 60000))
    throw new ScreenError('invalid_argument', name + ' timeoutMs must be an integer from 1 to 60000; nothing was sent.', true);
  return { text: text.trim(), ...(checked.timeoutMs !== undefined ? { timeoutMs: checked.timeoutMs } : {}) };
};
// Refuses an option that is present but unusable: a wrong number never becomes a silent default.
const __phoneOption = (name, options, key, valid, wants) => {
  if (options[key] !== undefined && !valid(options[key]))
    throw new ScreenError('invalid_argument', name + ' ' + key + ' must be ' + wants + '; nothing was sent.', true);
};
const __phoneWhole = (min, max) => (value) => Number.isInteger(value) && value >= min && value <= max;
const __phoneRatio = (value) => Number.isFinite(value) && value > 0 && value <= 1;
const __phonePositive = (value) => Number.isFinite(value) && value > 0;
const __phoneText = (value) => typeof value === 'string' && value.trim().length > 0;
const __phoneOneOf = (...names) => (value) => names.includes(value);
const __phoneFlag = (value) => typeof value === 'boolean';
const __phoneGesture = (name, options) => {
  __phoneOption(name, options, 'durationMs', __phoneWhole(1, 30000), 'an integer from 1 to 30000');
  __phoneOption(name, options, 'coordSpace', __phoneOneOf('logical', 'screenshot'), '"logical" or "screenshot"');
};
// Batch steps under the names of the phone methods; the wire keeps one spelling.
const __phoneStepNames = Object.freeze({
  __proto__: null, pressKey: 'press_key', openApp: 'open_app', waitFor: 'wait_for', waitGone: 'wait_gone', waitStable: 'wait_stable',
});
// Names other surfaces use, and the phone call that does the job.
const __phoneHints = [
  ['status', 'phone.describe()', 'reads lock and control state, orientation and geometry'],
  ['screenshot', 'phone.observe({ screenshot: true })', 'returns the screenshot with the elements'],
  ['click', 'phone.tap(target)', 'taps an @eN ref, obs.ref(n) or { x, y }'],
  ['scroll', 'phone.scrollUntilVisible({ targetText })', 'scrolls to an element; phone.swipe(from, to) moves by a distance'],
  ['close', 'phone.releaseControl()', 'gives control back; device.close drops the phone from the open devices'],
];
const __phone = (bound) => {
  const bindingKey = __bindingKeys.get(bound);
  if (bindingKey === undefined)
    throw new ScreenError('unknown_outcome', 'Phone binding was not retained; observe before retrying.', false);
  let ref = __freeze({ ...(bound.targetRef ?? bound) });
  __referenceKeys.set(ref, bindingKey);
  let guestRef = __freeze(__guestValue(ref));
  const deviceId = typeof bound.deviceId === 'string'
    ? bound.deviceId
    : (typeof ref.deviceId === 'string' ? ref.deviceId : undefined);
  let currentSnapshotId;
  let currentControlEpoch = Number.isSafeInteger(bound.controlEpoch) ? bound.controlEpoch : undefined;
  __phoneEpochClearers.add({ deviceId, clear: () => { currentControlEpoch = undefined; } });
  const clearPhoneEpochs = (all, targetDeviceId) => {
    for (const entry of __phoneEpochClearers) {
      if (all || (targetDeviceId !== undefined && entry.deviceId === targetDeviceId)) entry.clear();
    }
  };
  const phoneCall = async (method, arg = {}) => {
    const reply = await __checked(method, { ...arg, targetRef: ref });
    const value = __plain(reply.v);
    if (value !== null && typeof value === 'object') {
      if (value.targetRef && typeof value.targetRef === 'object' &&
          value.targetRef.id === ref.id &&
          ['kind', 'environmentId', 'runId', 'turnId'].every((field) => value.targetRef[field] === ref[field]) &&
          Number.isSafeInteger(value.targetRef.generation) && value.targetRef.generation > ref.generation) {
        ref = __freeze({ ...value.targetRef });
        __referenceKeys.set(ref, bindingKey);
        guestRef = __freeze(__guestValue(ref));
      }
      const obsSnap = (typeof value.snapshotId === 'string' && value.snapshotId.length > 0)
        ? value.snapshotId
        : (typeof value.snapshot_id === 'string' && value.snapshot_id.length > 0 ? value.snapshot_id : undefined);
      if (obsSnap) currentSnapshotId = obsSnap;
      if (method === 'phone_release_control' || value.released === true) {
        currentControlEpoch = undefined;
        clearPhoneEpochs(false, typeof value.deviceId === 'string' ? value.deviceId : deviceId);
      } else if (method === 'phone_emergency_stop') {
        const stopAll = arg.all === true || value.scope !== 'device';
        currentControlEpoch = undefined;
        clearPhoneEpochs(stopAll, typeof value.deviceId === 'string' ? value.deviceId : deviceId);
      } else if (Number.isSafeInteger(value.controlEpoch)) {
        currentControlEpoch = value.controlEpoch;
      }
    }
    __remember({ call: method, ...(reply.c ? { verdict: __verdict(reply) } : {}) });
    return value;
  };
  const resolvePhoneTarget = (target, allowPoint) => {
    if (target !== null && typeof target === 'object') {
      const held = __handles.get(target);
      if (held) {
        if (held.targetId !== ref.id)
          throw new ScreenError('stale_reference', 'This phone element belongs to another target; nothing was sent.', true);
        if (!currentSnapshotId || held.snapshotId !== currentSnapshotId)
          throw new ScreenError('stale_reference', 'This phone observation has been retired; call phone.observe() again.', true);
        return { ref: held.refId, snapshotId: held.snapshotId };
      }
      if ('elementHandle' in target)
        throw new ScreenError('stale_reference', 'This phone element handle is a copy; take obs.ref(n) from a current phone.observe() in this cell.', true);
      if ('x' in target || 'y' in target) {
        if (!allowPoint)
          throw new ScreenError('invalid_argument', 'This phone method requires an @eN element ref, not { x, y } coordinates; nothing was sent.', true);
        const pt = __only('phone tap point', target, ['x', 'y']);
        if (!Number.isFinite(pt.x) || !Number.isFinite(pt.y))
          throw new ScreenError('invalid_argument', 'phone.tap({ x, y }) requires finite numeric x and y; nothing was sent.', true);
        return { x: pt.x, y: pt.y };
      }
      const spec = __only('phone target', target, ['ref', 'refId', 'snapshotId']);
      if (spec.ref !== undefined && spec.refId !== undefined && spec.ref !== spec.refId)
        throw new ScreenError('invalid_argument', 'Pass either ref or refId, not conflicting values; nothing was sent.', true);
      const refVal = spec.ref ?? spec.refId;
      if (typeof refVal !== 'string' || !/^@e\d+$/.test(refVal))
        throw new ScreenError('invalid_argument', 'Phone element target ref/refId must match @e<digits>; nothing was sent.', true);
      if (spec.snapshotId !== undefined && (typeof spec.snapshotId !== 'string' || spec.snapshotId.trim().length === 0))
        throw new ScreenError('invalid_argument', 'snapshotId must be a nonempty string; nothing was sent.', true);
      return {
        ref: refVal,
        ...(spec.snapshotId !== undefined ? { snapshotId: spec.snapshotId } : currentSnapshotId ? { snapshotId: currentSnapshotId } : {}),
      };
    }
    if (typeof target === 'string') {
      if (!/^@e\d+$/.test(target))
        throw new ScreenError('invalid_argument', 'Phone element target must match @e<digits>; nothing was sent.', true);
      return { ref: target, ...(currentSnapshotId ? { snapshotId: currentSnapshotId } : {}) };
    }
    throw new ScreenError('invalid_argument', 'Phone target must be an @eN ref, { ref } / { refId } (el.elementRef), obs.ref(...) handle' + (allowPoint ? ', or { x, y }' : '') + '; nothing was sent.', true);
  };
  // An observation as the cell sees it: the plain reply plus ref(n).
  const shownObservation = (value) => {
    if (value === null || typeof value !== 'object') return value;
    const snapId = typeof value.snapshotId === 'string' ? value.snapshotId : currentSnapshotId;
    const elements = Array.isArray(value.elements) ? value.elements : [];
    const shown = { ...value };
    if (!__debug && 'targetRef' in shown)
      Object.defineProperty(shown, 'targetRef', { value: shown.targetRef, enumerable: false });
    Object.defineProperty(shown, 'ref', {
      value: (idOrIndex) => {
        const wantedRef = Number.isInteger(idOrIndex) && idOrIndex >= 1
          ? '@e' + idOrIndex
          : (typeof idOrIndex === 'string' ? idOrIndex : undefined);
        if (!wantedRef || !/^@e\d+$/.test(wantedRef))
          throw new ScreenError('invalid_argument', 'obs.ref(id) requires a positive integer or @e<digits> ref; nothing was sent.', true);
        const found = elements.find((item) =>
          item && ((item.elementRef && item.elementRef.refId === wantedRef) || item.refId === wantedRef || item.ref === wantedRef));
        if (!found && value.unchanged === true && !Array.isArray(value.elements))
          throw new ScreenError('stale_reference', 'The screen is unchanged, so this reply lists no elements; use ref() of the observation you compared with.', true);
        if (!found || !snapId)
          throw new ScreenError('stale_reference', 'No ' + wantedRef + ' in this phone observation.', true);
        const handle = Object.freeze({ elementHandle: snapId + ':' + wantedRef });
        __handles.set(handle, Object.freeze({ targetId: ref.id, snapshotId: snapId, refId: wantedRef }));
        return handle;
      },
    });
    return shown;
  };
  const surface = {
    kind: 'phone',
    identity: ref.id,
    ...(deviceId !== undefined ? { deviceId } : {}),
    environment: ref.environmentId,
    capabilities: __guestValue(['describe', 'observe', 'tap', 'type', 'swipe', 'press', 'pressKey', 'listApps', 'openApp', 'openUrl', 'clipboard', 'fillSecret', 'waitFor', 'waitGone', 'waitStable', 'waitAuth', 'claimControl', 'releaseControl', 'releaseHid', 'emergencyStop', 'assert', 'batch', 'scrollUntilVisible', 'pinch', 'rotate', 'syslog', 'record', 'dnd', 'voiceover', 'files']),
    describe: (...extra) => {
      if (extra.length > 0 && extra[0] !== undefined)
        throw new ScreenError('invalid_argument', 'phone.describe() takes no arguments; nothing was sent.', true);
      return phoneCall('phone_describe', {});
    },
    observe: async (opts = {}) => {
      const checked = __only('phone observe options', opts, ['includeMedia', 'screenshot', 'annotate', 'ifChangedSince', 'maxElements', 'skipUnchanged']);
      if (checked.includeMedia !== undefined && typeof checked.includeMedia !== 'boolean')
        throw new ScreenError('invalid_argument', 'includeMedia must be a boolean; nothing was sent.', true);
      if (checked.screenshot !== undefined && typeof checked.screenshot !== 'boolean')
        throw new ScreenError('invalid_argument', 'screenshot must be a boolean; nothing was sent.', true);
      __phoneOption('phone.observe', checked, 'annotate', (value) => typeof value === 'boolean', 'a boolean');
      __phoneOption('phone.observe', checked, 'ifChangedSince', (value) => __phoneText(value) && value.length <= 128, 'the snapshotId of an earlier observation');
      if (checked.skipUnchanged !== undefined && typeof checked.skipUnchanged !== 'boolean')
        throw new ScreenError('invalid_argument', 'skipUnchanged must be a boolean; nothing was sent.', true);
      if (checked.skipUnchanged === true && checked.screenshot !== true && checked.includeMedia !== true)
        throw new ScreenError('invalid_argument', 'skipUnchanged needs screenshot: true; nothing was sent.', true);
      if (checked.maxElements !== undefined && (!Number.isInteger(checked.maxElements) || checked.maxElements < 1 || checked.maxElements > 512))
        throw new ScreenError('invalid_argument', 'maxElements must be an integer from 1 to 512; nothing was sent.', true);
      const value = await phoneCall('phone_observe', checked);
      return shownObservation(value);
    },
    tap: (target, opts) => {
      const base = resolvePhoneTarget(target, true);
      if (opts === undefined) return phoneCall('phone_tap', base);
      const checked = __only('phone tap options', opts, ['coordSpace', 'holdMs']);
      if (checked.coordSpace !== undefined && checked.coordSpace !== 'logical' && checked.coordSpace !== 'screenshot')
        throw new ScreenError('invalid_argument', 'phone.tap coordSpace must be "logical" or "screenshot"; nothing was sent.', true);
      if (checked.holdMs !== undefined && (!Number.isFinite(checked.holdMs) || checked.holdMs < 1 || checked.holdMs > 10000))
        throw new ScreenError('invalid_argument', 'phone.tap holdMs must be a finite number from 1 to 10000; nothing was sent.', true);
      if (checked.holdMs !== undefined && base.ref !== undefined)
        throw new ScreenError('invalid_argument', 'phone.tap holdMs works on a point only; pass { x, y } inside the element bounds to press and hold. Nothing was sent.', true);
      return phoneCall('phone_tap', {
        ...base,
        ...(checked.coordSpace !== undefined ? { coordSpace: checked.coordSpace } : {}),
        ...(checked.holdMs !== undefined ? { holdMs: Math.round(checked.holdMs) } : {}),
      });
    },
    type: (target, text) => {
      if (typeof text !== 'string')
        throw new ScreenError('invalid_argument', 'phone.type(target, text) requires a text string; nothing was sent.', true);
      return phoneCall('phone_type', { ...resolvePhoneTarget(target, false), text });
    },
    swipe: (from, to, opts = {}) => {
      const start = __dragPoint(from, 'phone swipe from');
      const end = __dragPoint(to, 'phone swipe to');
      const checked = __only('phone swipe options', opts, ['durationMs', 'motion', 'edge', 'coordSpace']);
      if (checked.durationMs !== undefined && (!Number.isFinite(checked.durationMs) || checked.durationMs < 1 || checked.durationMs > 30000))
        throw new ScreenError('invalid_argument', 'swipe durationMs must be a finite number from 1 to 30000; nothing was sent.', true);
      if (checked.motion !== undefined && checked.motion !== 'flick' && checked.motion !== 'place')
        throw new ScreenError('invalid_argument', 'swipe motion must be "flick" or "place"; nothing was sent.', true);
      if (checked.edge !== undefined && !['none', 'top', 'bottom', 'left', 'right'].includes(checked.edge))
        throw new ScreenError('invalid_argument', 'swipe edge must be "none", "top", "bottom", "left", or "right"; nothing was sent.', true);
      if (checked.coordSpace !== undefined && checked.coordSpace !== 'logical' && checked.coordSpace !== 'screenshot')
        throw new ScreenError('invalid_argument', 'swipe coordSpace must be "logical" or "screenshot"; nothing was sent.', true);
      return phoneCall('phone_swipe', {
        startX: start.x,
        startY: start.y,
        endX: end.x,
        endY: end.y,
        ...(checked.durationMs !== undefined ? { durationMs: Math.round(checked.durationMs) } : {}),
        ...(checked.motion !== undefined ? { motion: checked.motion } : {}),
        ...(checked.edge !== undefined ? { edge: checked.edge } : {}),
        ...(checked.coordSpace !== undefined ? { coordSpace: checked.coordSpace } : {}),
      });
    },
    scrollUntilVisible: (opts = {}) => {
      const checked = __only('phone scrollUntilVisible options', opts, [
        'targetText', 'targetRole', 'targetRefId', 'direction', 'maxSwipes', 'stepRatio',
        'movement', 'centerTarget', 'spinnerGraceMs', 'minVisibleRatio', 'expectedForegroundBundle',
      ]);
      const name = 'phone.scrollUntilVisible';
      if (checked.targetText === undefined && checked.targetRefId === undefined)
        throw new ScreenError('invalid_argument', name + ' needs targetText (or targetRefId); nothing was sent.', true);
      for (const key of ['targetText', 'targetRole', 'targetRefId', 'expectedForegroundBundle'])
        __phoneOption(name, checked, key, __phoneText, 'a nonempty string');
      __phoneOption(name, checked, 'direction', __phoneOneOf('down', 'up', 'left', 'right'), '"down", "up", "left" or "right"');
      __phoneOption(name, checked, 'movement', __phoneOneOf('exact', 'flick'), '"exact" or "flick"');
      __phoneOption(name, checked, 'centerTarget', (value) => typeof value === 'boolean', 'a boolean');
      __phoneOption(name, checked, 'maxSwipes', __phoneWhole(1, 50), 'an integer from 1 to 50');
      __phoneOption(name, checked, 'spinnerGraceMs', __phoneWhole(0, 60000), 'an integer from 0 to 60000');
      for (const key of ['stepRatio', 'minVisibleRatio'])
        __phoneOption(name, checked, key, __phoneRatio, 'a number above 0 and at most 1');
      return phoneCall('phone_scroll_until_visible', checked);
    },
    pinch: (center, scale, opts = {}) => {
      const pt = __dragPoint(center, 'phone pinch center');
      if (typeof scale !== 'number' || !Number.isFinite(scale) || scale <= 0)
        throw new ScreenError('invalid_argument', 'phone.pinch scale must be a finite positive number; nothing was sent.', true);
      const checked = __only('phone pinch options', opts, ['spanPt', 'durationMs', 'coordSpace']);
      __phoneOption('phone.pinch', checked, 'spanPt', __phonePositive, 'a positive number');
      __phoneGesture('phone.pinch', checked);
      return phoneCall('phone_pinch', {
        centerX: pt.x,
        centerY: pt.y,
        scale,
        ...checked,
      });
    },
    rotate: (center, angleRadians, opts = {}) => {
      const pt = __dragPoint(center, 'phone rotate center');
      if (typeof angleRadians !== 'number' || !Number.isFinite(angleRadians))
        throw new ScreenError('invalid_argument', 'phone.rotate angleRadians must be a finite number; nothing was sent.', true);
      const checked = __only('phone rotate options', opts, ['radiusPt', 'durationMs', 'coordSpace']);
      __phoneOption('phone.rotate', checked, 'radiusPt', __phonePositive, 'a positive number');
      __phoneGesture('phone.rotate', checked);
      return phoneCall('phone_rotate', {
        centerX: pt.x,
        centerY: pt.y,
        angleRadians,
        ...checked,
      });
    },
    press: (button) => {
      if (typeof button !== 'string' || button.trim().length === 0 || button.trim().length > 64)
        throw new ScreenError('invalid_argument', 'phone.press(button) requires a nonempty button name; nothing was sent.', true);
      return phoneCall('phone_press', { button: button.trim() });
    },
    listApps: (opts = {}) => {
      const checked = __only('phone listApps options', opts, ['query', 'filter']);
      __phoneOption('phone.listApps', checked, 'query', (value) => __phoneText(value) && value.length <= 256, 'a nonempty string of at most 256 characters');
      __phoneOption('phone.listApps', checked, 'filter', __phoneOneOf('user', 'system', 'all'), '"user", "system" or "all"');
      return phoneCall('phone_list_apps', checked);
    },
    // The host resolves a display name; an ID goes through as it is.
    openApp: (app) => {
      if (typeof app !== 'string' || app.trim().length === 0 || app.trim().length > 256)
        throw new ScreenError('invalid_argument', 'phone.openApp(app) requires a bundle or package ID, or the display name of an installed app; nothing was sent.', true);
      return phoneCall('phone_open_app', { bundleId: app.trim() });
    },
    assert: (conditions) => {
      const checked = __only('phone assert conditions', conditions, ['text', 'gone', 'label', 'role', 'value', 'enabled', 'foregroundBundle']);
      if (Object.keys(checked).length === 0)
        throw new ScreenError('invalid_argument', 'phone.assert(conditions) needs at least one condition; nothing was sent.', true);
      return phoneCall('phone_assert', checked);
    },
    syslog: (opts) => {
      const checked = __only('phone syslog options', opts, ['bundleId', 'lines', 'sinceMs']);
      if (!__phoneText(checked.bundleId))
        throw new ScreenError('invalid_argument', 'phone.syslog({ bundleId, lines?, sinceMs? }) requires the bundleId of one app; nothing was sent.', true);
      return phoneCall('phone_syslog', checked);
    },
    record: (opts) => {
      const checked = __only('phone record options', opts, ['action', 'maxMs']);
      if (checked.action !== 'start' && checked.action !== 'stop')
        throw new ScreenError('invalid_argument', 'phone.record({ action, maxMs? }) requires action "start" or "stop"; nothing was sent.', true);
      return phoneCall('phone_record', checked);
    },
    dnd: (opts = {}) => {
      const checked = __only('phone dnd options', opts, ['enabled']);
      __phoneOption('phone.dnd', checked, 'enabled', __phoneFlag, 'true or false');
      return phoneCall('phone_dnd', checked);
    },
    voiceover: (opts = {}) => {
      const checked = __only('phone voiceover options', opts, ['enabled']);
      __phoneOption('phone.voiceover', checked, 'enabled', __phoneFlag, 'true or false');
      return phoneCall('phone_voiceover', checked);
    },
    files: (opts) => {
      const checked = __only('phone files options', opts, ['action', 'id', 'path']);
      const needed = { list: undefined, pull: 'id', remove: 'id', push: 'path' };
      if (typeof checked.action !== 'string' || !Object.hasOwn(needed, checked.action))
        throw new ScreenError('invalid_argument', 'phone.files({ action, id?, path? }) requires action "list", "pull", "push" or "remove"; nothing was sent.', true);
      for (const key of ['id', 'path'])
        if ((checked[key] !== undefined) !== (needed[checked.action] === key) || (checked[key] !== undefined && !__phoneText(checked[key])))
          throw new ScreenError('invalid_argument', 'phone.files: pull and remove take the id of a listed file, push takes an absolute path; nothing was sent.', true);
      return phoneCall('phone_files', checked);
    },
    openUrl: (url, opts = {}) => {
      if (typeof url !== 'string' || url.length === 0 || url.length > 2048)
        throw new ScreenError('invalid_argument', 'phone.openUrl(url, opts?) requires a nonempty URL string; nothing was sent.', true);
      const checked = __only('phone openUrl options', opts, ['targetBundleId', 'waitPackage', 'timeoutMs']);
      if (checked.targetBundleId !== undefined && (typeof checked.targetBundleId !== 'string' || checked.targetBundleId.trim().length === 0 || checked.targetBundleId.trim().length > 256))
        throw new ScreenError('invalid_argument', 'phone.openUrl targetBundleId must be a nonempty string; nothing was sent.', true);
      __phoneOption('phone.openUrl', checked, 'waitPackage', (value) => __phoneText(value) && value.length <= 256, 'a bundle or package ID');
      if (checked.timeoutMs !== undefined && (checked.waitPackage === undefined || !Number.isInteger(checked.timeoutMs) || checked.timeoutMs < 1 || checked.timeoutMs > 60000))
        throw new ScreenError('invalid_argument', 'phone.openUrl timeoutMs must be an integer from 1 to 60000 and needs waitPackage; nothing was sent.', true);
      return phoneCall('phone_open_url', {
        url,
        ...(checked.targetBundleId !== undefined ? { targetBundleId: checked.targetBundleId.trim() } : {}),
        ...(checked.waitPackage !== undefined ? { waitPackage: checked.waitPackage.trim() } : {}),
        ...(checked.timeoutMs !== undefined ? { timeoutMs: checked.timeoutMs } : {}),
      });
    },
    clipboard: (opts = {}) => {
      const checked = __only('phone clipboard options', opts, ['action', 'text', 'scope']);
      if (checked.action !== 'read' && checked.action !== 'write')
        throw new ScreenError('invalid_argument', 'phone.clipboard({ action, text?, scope? }) requires action "read" or "write"; nothing was sent.', true);
      if (checked.action === 'read' && checked.text !== undefined)
        throw new ScreenError('invalid_argument', 'phone.clipboard read does not accept text; nothing was sent.', true);
      if (checked.action === 'write' && typeof checked.text !== 'string')
        throw new ScreenError('invalid_argument', 'phone.clipboard write requires a text string; nothing was sent.', true);
      if (checked.scope !== undefined && checked.scope !== 'none' && checked.scope !== 'read_only' && checked.scope !== 'write_only' && checked.scope !== 'read_write')
        throw new ScreenError('invalid_argument', 'phone.clipboard scope must be "none", "read_only", "write_only", or "read_write"; nothing was sent.', true);
      return phoneCall('phone_clipboard', checked);
    },
    pressKey: (key, ...extra) => {
      if (extra.length > 0 || typeof key !== 'string' || key.trim().length === 0 || key.trim().length > 64)
        throw new ScreenError('invalid_argument', 'phone.pressKey(key) takes one nonempty key name (for example "enter" or "delete"); nothing was sent.', true);
      return phoneCall('phone_press_key', { key: key.trim() });
    },
    waitFor: (text, opts = {}) => phoneCall('phone_wait_for', __phoneWaitText('phone.waitFor', text, opts)),
    waitGone: (text, opts = {}) => phoneCall('phone_wait_gone', __phoneWaitText('phone.waitGone', text, opts)),
    waitStable: (opts = {}) => {
      const checked = __only('phone waitStable options', opts, ['stableMs', 'timeoutMs']);
      if (checked.stableMs !== undefined && (!Number.isInteger(checked.stableMs) || checked.stableMs < 50 || checked.stableMs > 10000))
        throw new ScreenError('invalid_argument', 'phone.waitStable stableMs must be an integer from 50 to 10000; nothing was sent.', true);
      if (checked.timeoutMs !== undefined && (!Number.isInteger(checked.timeoutMs) || checked.timeoutMs < 1 || checked.timeoutMs > 60000))
        throw new ScreenError('invalid_argument', 'phone.waitStable timeoutMs must be an integer from 1 to 60000; nothing was sent.', true);
      return phoneCall('phone_wait_stable', checked);
    },
    // Human handoff: the host releases input, refuses agent input and waits until it sees the person
    // unlock or authenticate on the phone. The one-time resume token never reaches the cell.
    waitAuth: (reason, opts = {}) => {
      if (typeof reason !== 'string' || reason.trim().length === 0 || reason.trim().length > 200 || /[\u0000-\u001f\u007f]/.test(reason.trim()))
        throw new ScreenError('invalid_argument', 'phone.waitAuth(reason) needs a one-line reason of 1 to 200 characters; nothing was sent.', true);
      const checked = __only('phone waitAuth options', opts, ['timeoutMs']);
      if (checked.timeoutMs !== undefined && (!Number.isInteger(checked.timeoutMs) || checked.timeoutMs < 1000 || checked.timeoutMs > 120000))
        throw new ScreenError('invalid_argument', 'phone.waitAuth timeoutMs must be an integer from 1000 to 120000; nothing was sent.', true);
      return phoneCall('phone_wait_auth', { reason: reason.trim(), ...checked });
    },
    // The optional target names the secure field (or keypad) to fill: a text fill on an unlocked
    // screen is refused without one (secure_target_required). Without a mode the host picks it: text
    // for a target or an Android phone, else the keypad.
    fillSecret: (handle, mode, target, ...extra) => {
      __secretRef(handle);
      if (mode !== undefined && mode !== 'keypad' && mode !== 'ax_press' && mode !== 'text')
        throw new ScreenError('invalid_argument', 'phone.fillSecret(handle, mode?, target?) mode must be "keypad", "ax_press", or "text"; nothing was sent.', true);
      if (extra.length > 0)
        throw new ScreenError('invalid_argument', 'phone.fillSecret(handle, mode?, target?) takes at most three arguments; nothing was sent.', true);
      if (target === undefined)
        return phoneCall('phone_fill_secret', {
          handle,
          ...(mode !== undefined ? { mode } : {}),
          ...(currentSnapshotId ? { snapshotId: currentSnapshotId } : {}),
        });
      const aimed = resolvePhoneTarget(target, false);
      return phoneCall('phone_fill_secret', {
        handle,
        ...(mode !== undefined ? { mode } : {}),
        refId: aimed.ref,
        ...(aimed.snapshotId !== undefined ? { snapshotId: aimed.snapshotId } : {}),
      });
    },
    claimControl: (...extra) => {
      if (extra.length > 1 || (extra.length === 1 && extra[0] !== undefined))
        throw new ScreenError('invalid_argument', 'phone.claimControl() takes no arguments; nothing was sent.', true);
      return phoneCall('phone_claim_control', {});
    },
    releaseControl: (...extra) => {
      if (extra.length > 0 && extra[0] !== undefined)
        throw new ScreenError('invalid_argument', 'phone.releaseControl() takes no arguments; nothing was sent.', true);
      return phoneCall('phone_release_control', {});
    },
    releaseHid: (...extra) => {
      if (extra.length > 0 && extra[0] !== undefined)
        throw new ScreenError('invalid_argument', 'phone.releaseHid() takes no arguments; nothing was sent.', true);
      return phoneCall('phone_release_hid', {});
    },
    emergencyStop: (...extra) => {
      if (extra.length > 1)
        throw new ScreenError('invalid_argument', 'phone.emergencyStop(options?) takes at most one options object { all?: boolean }; nothing was sent.', true);
      if (extra.length === 0 || extra[0] === undefined)
        return phoneCall('phone_emergency_stop', {});
      const checked = __only('phone emergencyStop options', extra[0], ['all']);
      if (checked.all !== undefined && typeof checked.all !== 'boolean')
        throw new ScreenError('invalid_argument', 'phone.emergencyStop({ all }) requires a boolean all flag; nothing was sent.', true);
      return phoneCall('phone_emergency_stop', checked.all === true ? { all: true } : {});
    },
    batch: (steps, opts = {}) => {
      if (!Array.isArray(steps) || steps.length < 1 || steps.length > 16)
        throw new ScreenError('invalid_argument', 'phone.batch(steps, opts?) requires an array of 1 to 16 steps; nothing was sent.', true);
      const checkedOpts = __only('phone batch options', opts, ['expectedForegroundBundle', 'finalObserve']);
      if (checkedOpts.expectedForegroundBundle !== undefined && (typeof checkedOpts.expectedForegroundBundle !== 'string' || checkedOpts.expectedForegroundBundle.trim().length === 0 || checkedOpts.expectedForegroundBundle.trim().length > 256))
        throw new ScreenError('invalid_argument', 'phone.batch expectedForegroundBundle must be a nonempty string; nothing was sent.', true);
      if (checkedOpts.finalObserve !== undefined && typeof checkedOpts.finalObserve !== 'boolean')
        __only('phone batch finalObserve', checkedOpts.finalObserve, ['includeMedia', 'screenshot', 'annotate', 'ifChangedSince', 'maxElements']);
      const allowedMethods = new Set(['tap', 'type', 'swipe', 'press', 'press_key', 'open_app', 'wait_for', 'wait_gone', 'wait_stable', 'observe', 'assert', 'sleep']);
      const normalized = steps.map((step) => {
        if (!step || typeof step !== 'object' || Array.isArray(step))
          throw new ScreenError('invalid_argument', 'Every phone.batch step must be an object { method, args? }; nothing was sent.', true);
        const method = __phoneStepNames[step.method] ?? step.method;
        if (typeof method !== 'string' || !allowedMethods.has(method))
          throw new ScreenError('invalid_argument', 'phone.batch step method is not allowed; nothing was sent.', true);
        const rawArgs = step.args !== undefined ? step.args : {};
        if (!rawArgs || typeof rawArgs !== 'object' || Array.isArray(rawArgs))
          throw new ScreenError('invalid_argument', 'phone.batch step args must be an object; nothing was sent.', true);
        return { method, args: rawArgs };
      });
      return phoneCall('phone_batch', {
        steps: normalized,
        ...(checkedOpts.expectedForegroundBundle !== undefined ? { expectedForegroundBundle: checkedOpts.expectedForegroundBundle.trim() } : {}),
        ...(checkedOpts.finalObserve !== undefined ? { finalObserve: checkedOpts.finalObserve } : {}),
      }).then((run) => {
        const last = run !== null && typeof run === 'object' ? run.finalObservation : undefined;
        if (last === null || typeof last !== 'object') return run;
        if (typeof last.snapshotId === 'string' && last.snapshotId.length > 0) currentSnapshotId = last.snapshotId;
        return { ...run, finalObservation: shownObservation(last) };
      });
    },
  };
  const phoneTargetSlots = { tap: [0], type: [0], fillSecret: [2] };
  const resolveBatchStepArgs = (steps) => {
    if (!Array.isArray(steps)) return steps;
    return steps.map((step) => {
      if (!step || typeof step !== 'object' || Array.isArray(step)) return step;
      const allowPoint = step.method === 'tap';
      if ('target' in step && (step.method === 'tap' || step.method === 'type')) {
        const resolved = resolvePhoneTarget(step.target, allowPoint);
        const baseArgs = step.args && typeof step.args === 'object' && !Array.isArray(step.args) ? step.args : {};
        const nextArgs = { ...baseArgs, ...resolved };
        if (step.method === 'type' && typeof step.text === 'string' && nextArgs.text === undefined)
          nextArgs.text = step.text;
        return { method: step.method, args: nextArgs };
      }
      if (step.args && typeof step.args === 'object' && !Array.isArray(step.args) && 'target' in step.args && (step.method === 'tap' || step.method === 'type')) {
        const resolved = resolvePhoneTarget(step.args.target, allowPoint);
        const nextArgs = { ...step.args, ...resolved };
        delete nextArgs.target;
        return { method: step.method, args: nextArgs };
      }
      return step;
    });
  };
  for (const key of Object.keys(surface)) {
    const method = surface[key];
    if (typeof method !== 'function') continue;
    surface[key] = (...args) => {
      const preArgs = key === 'batch' && args.length > 0 ? [resolveBatchStepArgs(args[0]), ...args.slice(1)] : args;
      const slots = phoneTargetSlots[key] ?? [];
      __checkArgs(preArgs, slots);
      const plain = preArgs.map((arg, index) => {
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
    controlEpoch: { get: () => currentControlEpoch, enumerable: true },
  });
  // Not enumerable and not in capabilities: these only say which call to use.
  for (const [name, call, does] of __phoneHints)
    Object.defineProperty(surface, name, { value: () => {
      throw new ScreenError('unsupported', 'phone.' + name + '() does not exist; nothing was sent. Use ' + call + '.', true, { nextStep: call + ' ' + does + '.' });
    } });
  Object.setPrototypeOf(surface, __guestObjectPrototype);
  __surfaces.add(surface);
  return Object.freeze(surface);
};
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
    throw new ScreenError('invalid_argument', 'Pass an app name or {bundleId, name, path, windowId}.', true);
  const query = typeof rawQuery === 'string' ? { name: rawQuery.trim() } : __only('app query', rawQuery, ['bundle_id', 'bundleId', 'name', 'path', 'window_id', 'windowId', 'mentionId', 'mention_id', 'host']);
  if (query.window_id !== undefined && query.windowId !== undefined && query.window_id !== query.windowId)
    throw new ScreenError('invalid_argument', 'Pass either window_id or windowId, not conflicting values; nothing was sent.', true);
  if (query.bundle_id !== undefined && query.bundleId !== undefined && query.bundle_id !== query.bundleId)
    throw new ScreenError('invalid_argument', 'Pass either bundle_id or bundleId, not conflicting values; nothing was sent.', true);
  if (query.mention_id !== undefined && query.mentionId !== undefined && query.mention_id !== query.mentionId)
    throw new ScreenError('invalid_argument', 'Pass either mention_id or mentionId, not conflicting values; nothing was sent.', true);
  if (query.host !== undefined && (typeof query.host !== 'string' || query.host.trim().length === 0))
    throw new ScreenError('invalid_argument', 'host must name another machine (its name or device id); nothing was sent.', true);
  // Another machine's desktop: every call of this lookup goes there, and the bound app stays there.
  const at = query.host === undefined ? {} : { host: query.host.trim() };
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
    return __appTarget(await __call('bind_app', { ...normalizedBind, ...at }), bundle ?? name ?? mentionId, false, windowId);
  }
  const listed = await __call('list_apps', at);
  // A reply cut at the channel's cap lists nothing: that is not "not running", so nothing launches.
  if (!listed || !Array.isArray(listed.apps))
    throw new ScreenError('target_missing', 'The app list came back incomplete, so whether ' + (bundle ?? name ?? path) + ' runs is unknown and nothing was launched. Pass windowId from screen.discover().', true);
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
      throw new ScreenError('target_ambiguous', name + ' is ' + ids[0] + ' and also a process listed without an id (pid ' + unnamed.map((item) => item.pid).join(', ') + '); pass bundleId, or windowId from screen.discover() with name.', true);
    id = ids[0];
  }
  if (windowId !== undefined)
    return __appTarget(await __call('bind_app', { ...at, ...(id !== undefined ? { bundle_id: id } : { name: copyName }), window_id: windowId }), id ?? path, false, windowId);
  const label = id ?? name ?? path;
  const mine = rows.filter((item) => (id !== undefined ? item.bundle_id === id : item.name === name));
  const live = (item) => item.pid > 0 && item.running !== false;
  const running = mine.filter(live);
  // No app row carries the name: on Linux it can be a window's WM_CLASS, which screen.discover()
  // lists as app_name while the row is its interpreter (python3). One window on screen binds.
  if (mine.length === 0 && id === undefined && path === undefined) {
    const listedWindows = await __call('list_windows', at);
    // A list cut at the channel cap cannot show the window is not open, so nothing launches.
    if (!listedWindows || !Array.isArray(listedWindows.windows) || listedWindows.enumeration_complete === false)
      throw new ScreenError('target_missing', 'The window list came back incomplete, so whether ' + name + ' has a window is unknown and nothing was launched. Pass windowId from screen.discover().', true);
    const all = listedWindows.windows.filter((item) =>
      item.app_name === name && item.pid > 0 && (item.layer === undefined || item.layer === 0) &&
      !(item.bounds && (item.bounds.width <= 1 || item.bounds.height <= 1)));
    const shown = all.filter((item) => item.is_on_screen !== false);
    if (shown.length > 1)
      throw new ScreenError('target_ambiguous', name + ' has ' + shown.length + ' windows (' + __windowNames(shown) + '); pass windowId.', true);
    if (shown.length === 1)
      return __appTarget(await __call('bind_app', { ...at, name, window_id: shown[0].window_id, explicit_window_id: false }), name, false, shown[0].window_id);
    if (all.length > 0)
      throw new ScreenError('target_missing', name + ' has no window on screen; ' + __windowNames(all) + ' may be minimized or on another workspace. Pass windowId to bind one, or ask the person to show it.', true);
  }
  // Linux and Windows can list a running process without the id its installed row carries. A
  // shared display name does not prove it is this app, so it is named, never bound or relaunched.
  if (running.length === 0 && id !== undefined) {
    const names = new Set(mine.map((item) => item.name).filter((each) => typeof each === 'string'));
    const unproven = rows.filter((item) => live(item) && (item.bundle_id === undefined || item.bundle_id === null) && names.has(item.name));
    if (unproven.length > 0)
      throw new ScreenError('target_ambiguous', label + ' may be running as ' + unproven.map((item) => item.name + ' (pid ' + item.pid + ')').join(', ') + ', listed without its id; nothing was launched. If it is, pick its window in screen.discover() and call screen.app({name: ' + JSON.stringify(String(unproven[0].name)) + ', windowId}).', true);
  }
  const pids = [...new Set(running.map((item) => item.pid))];
  if (pids.length > 1) {
    // Several processes already run, so nothing launches; each is named with all of its windows.
    const each = [];
    for (const pid of pids) {
      let listedWindows;
      try { listedWindows = await __call('list_windows', { pid, ...at }); } catch (_) { listedWindows = undefined; }
      const ids = __own(listedWindows, pid).map((item) => item.window_id + (item.is_on_screen === false ? ' (off screen)' : ''));
      each.push('pid ' + pid + (ids.length ? ' windowId ' + ids.join(', ') : listedWindows ? ' no window' : ' windows unknown'));
    }
    throw new ScreenError('target_ambiguous', label + ' runs as ' + pids.length + ' processes (' + each.join('; ') + '); nothing was launched. Pass one windowId to screen.app.', true);
  }
  const by = (row) => (row.bundle_id ? { bundle_id: row.bundle_id } : { name: row.name });
  let wanted;
  if (pids.length === 1) {
    const listedWindows = await __call('list_windows', { pid: pids[0], ...at });
    if (!listedWindows || !Array.isArray(listedWindows.windows) || listedWindows.enumeration_complete === false)
      throw new ScreenError('target_missing', 'The window list of ' + label + ' came back incomplete; nothing was launched. Pass windowId from screen.discover().', true);
    const all = __own(listedWindows, pids[0]);
    const own = all.filter((item) => item.is_on_screen !== false);
    const named = __windowNames;
    if (own.length > 1)
      throw new ScreenError('target_ambiguous', label + ' has ' + own.length + ' windows (' + named(own) + '); pass windowId.', true);
    if (own.length === 1)
      return __appTarget(await __call('bind_app', { ...at, ...by(running[0]), window_id: own[0].window_id, explicit_window_id: false }), label, false, own[0].window_id);
    if (all.length > 0)
      throw new ScreenError('target_missing', label + ' is running with no window on screen; ' + named(all) + ' may be minimized, hidden, on another Space or closed. Pass windowId to bind one, or ask the person to show it.', true);
    // C2: a running macOS app with zero open windows binds a windowless handle (`windowId: 0`,
    // `hasWindow: false`) so `app.menu(['File', 'New'])` can open a window directly.
    return __appTarget(await __call('bind_app', { ...at, ...by(running[0]), window_id: 0, explicit_window_id: false }), label, false, 0);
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
  const reply = await __checked('launch_app', { ...wanted, ...at, bind: true });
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
// Attaches a screenshot to the cell's result even when the returned value does not carry it.
// Takes a screenshot or observation result, or its imageRef; the host attaches only images this
// cell captured, and only when the cell completes.
const __extractImageRef = (shot) => {
  if (typeof shot === 'string') return shot;
  if (shot === null || typeof shot !== 'object') return undefined;
  const pick = (obj) => {
    if (obj === null || typeof obj !== 'object') return undefined;
    if (typeof obj.imageRef === 'string') return obj.imageRef;
    if (typeof obj.image_ref === 'string') return obj.image_ref;
    // skipUnchanged: the picture this one is the same as.
    if (obj.unchanged === true && typeof obj.unchangedFromImageRef === 'string') return obj.unchangedFromImageRef;
    return undefined;
  };
  return pick(shot)
    ?? pick(shot.image)
    ?? pick(shot.screenshot)
    ?? pick(shot.media)
    ?? pick(shot.value);
};
const __withheldImageDiagnostic = (shot) => {
  if (shot === null || typeof shot !== 'object') return undefined;
  const obs = shot.imageIncluded === false
    ? shot
    : (shot.value !== null && typeof shot.value === 'object' && shot.value.imageIncluded === false ? shot.value : undefined);
  if (!obs) return undefined;
  const reasons = [];
  if (obs.privacyCurtainActive === true) reasons.push('privacyCurtainActive');
  if (obs.locked === true) reasons.push('locked');
  if (obs.secureScreenDetected === true) reasons.push('secureScreenDetected');
  if (obs.flagSecureWindow === true || obs.flagSecureAllowedByHost === true) reasons.push('flagSecureWindow');
  if (obs.securityMetadataUnavailable === true) reasons.push('securityMetadataUnavailable');
  if (obs.contextMismatch === true) {
    reasons.push(typeof obs.contextMismatchReason === 'string' && obs.contextMismatchReason.length > 0
      ? 'contextMismatch (' + obs.contextMismatchReason + ')'
      : 'contextMismatch');
  }
  return 'Observation withheld its screenshot (imageIncluded: false; '
    + (reasons.length > 0 ? reasons.join(', ') : 'check privacyCurtainActive, flagSecureWindow, locked, or contextMismatch')
    + '); nothing was attached.';
};
const __emitImage = (shot) => {
  if (shot !== null && typeof shot === 'object' && typeof (shot.image ?? shot).unchanged === 'string') return undefined;
  const imageRef = __extractImageRef(shot);
  if (imageRef === undefined) {
    const withheld = __withheldImageDiagnostic(shot);
    if (withheld !== undefined)
      throw new ScreenError('invalid_argument', withheld, true);
  }
  if (imageRef === undefined || imageRef.length === 0 || imageRef.length > 128)
    throw new ScreenError('invalid_argument', 'emitImage takes a screenshot, an observation with a screenshot, or its imageRef; nothing was attached.', true);
  if (__screenEmitted.includes(imageRef)) return undefined;
  if (__screenEmitted.length >= 16)
    throw new ScreenError('call_limit', 'A cell emits at most 16 images; nothing more was attached.', true);
  __screenEmitted.push(imageRef);
  return undefined;
};
// Bounded timers on the cell's own sleep clock: a function callback only (a string is never
// evaluated), at most as many pending as sleep allows, never past the cell deadline. A timer still
// pending when the cell's value settles is dropped; a callback that throws fails the cell.
const __setTimeout = (fn, ms = 0) => {
  if (typeof fn !== 'function')
    throw new ScreenError('invalid_argument', 'setTimeout(fn, ms) takes a function; strings are never evaluated; nothing was scheduled.', true);
  const delay = ms === undefined ? 0 : ms;
  if (typeof delay !== 'number' || !Number.isFinite(delay) || delay < 0)
    throw new ScreenError('invalid_argument', 'setTimeout delay must be a finite non-negative number of milliseconds; nothing was scheduled.', true);
  let id;
  try { id = __nativeSleep(delay); } catch (raw) { throw __error(raw); }
  __timeouts.set(id, true);
  pending.set(id, [() => { if (__timeouts.delete(id)) fn(); }, () => { __timeouts.delete(id); }]);
  return id;
};
const __clearTimeout = (id) => {
  if (!__timeouts.delete(id)) return undefined;
  pending.delete(id);
  __nativeClearSleep(id);
  return undefined;
};
// Several screenshots of this cell on one labeled sheet. Takes [shot, ...], [{ shot, label }, ...]
// or { label: shot, ... }.
const __contactSheet = (captures, opts = {}) => {
  const checked = __only('contactSheet options', opts, ['columns', 'cellWidth', 'maxWidth']);
  const list = Array.isArray(captures) ? captures.map((item) =>
      item !== null && typeof item === 'object' && 'shot' in item ? [item.label, item.shot] : [undefined, item])
    : captures !== null && typeof captures === 'object' ? Object.keys(captures).map((key) => [key, captures[key]]) : [];
  if (list.length < 1 || list.length > 16)
    throw new ScreenError('invalid_argument', 'contactSheet takes 1 to 16 screenshots: [shot, ...], [{ shot, label }, ...] or { label: shot }.', true);
  return __call('contact_sheet', { ...checked, captures: list.map(([label, shot]) => {
    const imageRef = __extractImageRef(shot);
    if (imageRef === undefined)
      throw new ScreenError('invalid_argument', 'contactSheet takes screenshots of this cell; one of these has no picture (dedupe leaves out one you already have).', true);
    return { imageRef, ...(label === undefined ? {} : { label: String(label) }) };
  }) });
};
// A screenshot left out by dedupe or skipUnchanged reads as a short note; what its points need stays
// usable. skipUnchanged also names the picture it is the same as, which attaches it when it is this cell's.
const __shownShot = (image) => {
  if (image === null || typeof image !== 'object' || (typeof image.unchanged !== 'string' && image.unchanged !== true)) return image;
  const note = { unchanged: image.unchanged };
  for (const key of ['unchangedFromImageRef', 'hint'])
    if (image.unchanged === true && key in image) note[key] = image[key];
  for (const key of Object.keys(image))
    if (!(key in note)) Object.defineProperty(note, key, { value: image[key], enumerable: false });
  return note;
};
const __screen = { values: __values, state: __guestState, cursor: __cursor,
  sleep: (ms) => __sleep(ms),
  emitImage: (shot) => __emitImage(shot),
  contactSheet: (captures, opts) => __contactSheet(captures, opts),
  get debug() { return __debug; }, set debug(value) { __debug = value === true; },
  discover: async () => {
    const unwrap = (raw, key) =>
      Array.isArray(raw) ? raw
      : raw && typeof raw === 'object' && Array.isArray(raw[key]) ? raw[key]
      : raw && typeof raw === 'object' && Array.isArray(raw.items) ? raw.items
      : [];
    const result = { apps: [], windows: [], tabs: [], unavailable: {} };
    try {
      result.apps = unwrap(await __call('list_apps', {}), 'apps');
      result.windows = unwrap(await __call('list_windows', {}), 'windows');
    } catch (error) { result.unavailable.desktop = String(error); }
    try { result.tabs = unwrap(await __call('list_tabs', {}), 'tabs'); }
    catch (error) { result.unavailable.browser = String(error); }
    return result;
  },
  app: async (query = {}) => __app(query),
  phone: async (query) => __phone(await __call('phone_bind', __phoneQuery(query))),
  launch: __launch,
  menuBarExtras: (options = {}) => __call('list_menu_bar_extras', {
    ...(options && Number.isSafeInteger(options.pid) ? { pid: options.pid } : {}),
    ...(options && Number.isSafeInteger(options.owner_pid) ? { owner_pid: options.owner_pid } : {}),
  }),
  tab: async (query = {}) =>
    __tab(await __call('select_tab', __tabQuery(query))),
  openTab: async (arg = {}) => __tab(await __call('open_tab', __only('openTab', arg, ['url', 'profileId', 'incognito', 'engine', 'profile']))),
  listTabs: (arg = {}) => __call('list_tabs', __only('listTabs', arg, ['engine', 'profile'])),
  claimTab: async (arg = {}) => __tab(await __call('claim_external_tab', __only('claimTab', arg, ['engine', 'tabId', 'profile', 'expectedOrigin', 'expectedUrl']))),
  ...Object.fromEntries([
    'list_apps', 'list_windows', 'list_menu_bar_extras', 'bind_app', 'get_window_state',
    'get_accessibility_tree', 'verify_state', 'screenshot', 'click', 'right_click', 'hover',
    'drag', 'scroll', 'type_text', 'press_key', 'set_value', 'bring_to_front', 'launch_app',
    'end_foreground', 'list_tabs', 'select_tab', 'open_tab', 'claim_tab', 'claim_external_tab', 'keep_tab',
    'navigate_tab', 'reload_tab', 'back_tab', 'forward_tab', 'close_tab', 'observe',
    'tab_status', 'read_page', 'select', 'select_text', 'wait_for', 'invoke_menu', 'select_option', 'find_text', 'fetch_tab',
    'tab_logs', 'tab_evaluate', 'tab_dialog', 'tab_upload', 'tab_fill_secret', 'tab_fill_login',
    'tab_fill_card', 'tab_fill_one_time_code', 'tab_emulate', 'tab_network', 'tab_ws_frames',
    'tab_analyze', 'tab_wait_for_function', 'tab_pdf', 'tab_export_har', 'tab_route', 'tab_unroute',
    'tab_clear_storage', 'tab_batch', 'read_site_note', 'write_site_note', 'app_fill_secret', 'app_fill_login',
    'phone_bind', 'phone_describe', 'phone_observe', 'phone_tap', 'phone_type', 'phone_swipe',
    'phone_press', 'phone_open_app', 'phone_fill_secret', 'phone_claim_control',
    'phone_release_control', 'phone_emergency_stop', 'phone_press_key', 'phone_wait_for',
    'phone_wait_gone', 'phone_wait_stable', 'phone_release_hid', 'phone_wait_auth', 'phone_batch',
    'phone_scroll_until_visible', 'phone_pinch', 'phone_rotate', 'phone_open_url', 'phone_clipboard',
    'phone_list_apps', 'phone_assert', 'phone_syslog', 'phone_record', 'phone_dnd', 'phone_voiceover', 'phone_files',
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
    // Raw element references never reach an app secret fill: only app.fillSecret / app.fillLogin
    // resolve observed elements; the low-level form fills the focused field.
    if (method === 'app_fill_secret' || method === 'app_fill_login') {
      __checkArgs(args);
      if (args.length !== 1 || !args[0] || typeof args[0] !== 'object' || Array.isArray(args[0]) ||
          __referenceKeys.get(args[0].targetRef) === undefined)
        throw new ScreenError('invalid_argument', 'App secret fill needs one object with a bound app targetRef; nothing was sent.', true);
      if (['target', 'usernameTarget', 'username_target', 'passwordTarget', 'password_target', 'elementRef', 'x', 'y'].some((key) => key in args[0]))
        throw new ScreenError('invalid_argument', 'Name the field with app.fillSecret(target, secretRef) or app.fillLogin(secretRef, usernameTarget?, passwordTarget?); nothing was sent.', true);
    }
    if (method.startsWith('phone_') && method !== 'phone_bind') {
      __checkArgs(args);
      if (args.length > 0 && args[0] && typeof args[0] === 'object' && 'targetRef' in args[0] &&
          __referenceKeys.get(args[0].targetRef) === undefined)
        throw new ScreenError('stale_reference', 'Use targetRef from a bound phone in this cell; nothing was sent.', true);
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
globalThis.sleep = Object.freeze((ms) => __publicResult(__sleep(ms)));
globalThis.setTimeout = Object.freeze((fn, ms) => __setTimeout(fn, ms));
globalThis.clearTimeout = Object.freeze((id) => __clearTimeout(id));
globalThis.console = Object.freeze({ log: (...args) => __log(args.map(String).join(' ')) });
