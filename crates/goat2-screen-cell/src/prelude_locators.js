// Tab locators: steps that name an element, resolved against the page when an action needs it. An
// action waits a bounded time for its element, and one that fits several elements is refused.
const __LOCATOR_WAIT_MS = 3000;
const __LOCATOR_MAX_WAIT_MS = 30000;
const __LOCATOR_DELAYS_MS = [100, 200, 400, 800];
const __locatorNow = Date.now;
// Without comments and indentation: Desktop takes at most 16,384 characters, and the steps need room too.
const __sentScript = (source) => source.replace(/^ +(\/\/.*\n)?/gm, '');
const __LOCATOR_PAGE_FN = __sentScript(__LOCATOR_PAGE.slice(__LOCATOR_PAGE.indexOf('(function')));
const __locatorProblem = (message) => new ScreenError('invalid_argument', message + '; nothing was sent.', true);

const __parseRoleStep = (role, options = {}) => {
  if (typeof role !== 'string' || role.trim().length === 0) throw __locatorProblem('getByRole requires a nonempty role string');
  const opts = __only('getByRole options', options, ['name', 'exact', 'checked', 'disabled', 'expanded', 'selected', 'pressed', 'level', 'includeHidden']);
  if (opts.name !== undefined && typeof opts.name !== 'string' && !__isRegexSpec(opts.name))
    throw __locatorProblem('getByRole name must be a string or RegExp');
  for (const flag of ['exact', 'disabled', 'expanded', 'selected', 'includeHidden'])
    if (opts[flag] !== undefined && typeof opts[flag] !== 'boolean') throw __locatorProblem('getByRole ' + flag + ' must be a boolean');
  for (const flag of ['checked', 'pressed'])
    if (opts[flag] !== undefined && typeof opts[flag] !== 'boolean' && opts[flag] !== 'mixed')
      throw __locatorProblem('getByRole ' + flag + ' must be a boolean or "mixed"');
  if (opts.level !== undefined && (!Number.isInteger(opts.level) || opts.level < 1 || opts.level > 6))
    throw __locatorProblem('getByRole level must be an integer 1..6');
  const step = { kind: 'role', role: role.trim(), ...(opts.name !== undefined ? { name: opts.name } : {}), exact: opts.exact === true };
  for (const key of ['checked', 'disabled', 'expanded', 'selected', 'pressed', 'level']) if (opts[key] !== undefined) step[key] = opts[key];
  if (opts.includeHidden === true) step.includeHidden = true;
  return step;
};
const __parseTextStep = (kind, what, text, options = {}) => {
  if (!__isRegexSpec(text) && (typeof text !== 'string' || text.trim().length === 0))
    throw __locatorProblem(what + ' requires a nonempty string or RegExp');
  const opts = __only(what + ' options', options, ['exact']);
  if (opts.exact !== undefined && typeof opts.exact !== 'boolean') throw __locatorProblem(what + ' exact must be a boolean');
  return { kind, text, exact: opts.exact === true };
};
const __parseTestIdStep = (id) => {
  if (typeof id !== 'string' || id.length === 0 || id.length > 256)
    throw __locatorProblem('getByTestId requires a test id string of 1 to 256 characters');
  return { kind: 'testid', id };
};
// Splits a selector at >> outside quotes. In text=Don't the quote is a letter of the text.
const __splitSelector = (selector) => {
  const parts = [''];
  let quote = '';
  for (let at = 0; at < selector.length; at += 1) {
    const ch = selector[at];
    const last = parts.length - 1;
    const begun = parts[last].trim();
    if (ch === '\\') {
      parts[last] += ch + (selector[at + 1] ?? '');
      at += 1;
    } else if (quote === '' && ch === '>' && selector[at + 1] === '>') {
      if (selector[at + 2] === '>') throw __locatorProblem('locator does not take >>>; for an element in an open shadow root use its own selector alone, or its number from observe()');
      parts.push('');
      at += 1;
    } else {
      if (ch === quote) quote = '';
      else if (quote === '' && (ch === '"' || ch === "'") && (!begun.startsWith('text=') || begun === 'text=')) quote = ch;
      parts[last] += ch;
    }
  }
  return parts.map((part) => part.trim());
};
const __parseSelectorPart = (part, chained) => {
  if (part.length === 0) throw __locatorProblem('locator has an empty part; write for example "li >> nth=-1"');
  if (part.startsWith('nth=')) {
    if (!/^nth=-?\d{1,6}$/.test(part)) throw __locatorProblem('nth= takes a whole number, such as nth=0 or nth=-1');
    return { kind: 'nth', index: Number(part.slice(4)) };
  }
  if (part.startsWith('role=') && chained) throw __locatorProblem('role= stands alone; use locator(...).getByRole(role, { name }) in a chain');
  if (!part.startsWith('text=')) return { kind: 'css', selector: part.startsWith('css=') ? part.slice(4).trim() : part };
  const given = part.slice(5).trim();
  if (/^\/.+\/[gimsuy]*$/.test(given)) throw __locatorProblem('locator does not take text=/pattern/; use getByText(/pattern/)');
  const quoted = given.length > 1 && (given[0] === '"' || given[0] === "'") && given.endsWith(given[0]);
  const text = quoted ? given.slice(1, -1).replace(/\\(.)/g, '$1') : given;
  return __parseTextStep('text', 'locator text=', text, { exact: quoted });
};
const __parseSelectorSteps = (selector, scoped = false) => {
  if (typeof selector !== 'string' || selector.trim().length === 0)
    throw __locatorProblem('locator requires a nonempty CSS selector string');
  const parts = __splitSelector(selector);
  const alone = parts.length === 1 || (parts.length === 2 && parts[1].startsWith('nth='));
  const steps = parts.map((part) => __parseSelectorPart(part, scoped || !alone));
  if (!scoped && steps[0].kind === 'nth') throw __locatorProblem('nth= narrows a selector before it, such as "li >> nth=0"');
  return steps;
};
// Whether a target string needs the locator chain; any other string is the host's CSS selector.
const __isChainSelector = (target) =>
  typeof target === 'string' && (/^\s*(?:text|css|nth)=/.test(target) || __splitSelector(target).length > 1);

const __describeSteps = (steps) => 'locator ' + __safeStringify(steps);
const __combineCss = (steps) =>
  steps.length === 1 ? steps[0].selector : steps.map((step) => (step.selector.includes(',') ? ':is(' + step.selector + ')' : step.selector)).join(' ');
// The selector of a chain the host can resolve alone, and the one of all its matches. Such a chain never
// asks the page: GOAT refuses to fill a secret on a page a script has run on.
const __directSelector = (steps) => {
  const last = steps[steps.length - 1];
  const css = steps.length > 1 && last.kind === 'nth' ? steps.slice(0, -1) : steps;
  if (!css.every((step) => step.kind === 'css')) return undefined;
  const all = __combineCss(css);
  if (css === steps) return { all, one: all };
  if (all.startsWith('role=') && last.index !== 0) throw __locatorProblem('role= takes .first() only; use getByRole(role, { name }).nth(i)');
  return { all, one: all + ' >> nth=' + last.index };
};
// Optional leading CSS scope steps, one role step, then filter and nth steps: observe() answers these.
const __rolePlan = (steps) => {
  const at = steps.findIndex((step) => step.kind !== 'css');
  if (at < 0 || steps[at].kind !== 'role' || steps[at].includeHidden === true) return undefined;
  const tail = steps.slice(at + 1);
  if (!tail.every((step) => step.kind === 'filter' || step.kind === 'nth')) return undefined;
  return { scope: at > 0 ? __combineCss(steps.slice(0, at)) : undefined, role: steps[at], tail };
};
const __observedStatesFit = (item, step) => {
  const states = Array.isArray(item.states) ? item.states : [];
  const mixed = (on) => (states.includes('mixed') ? 'mixed' : on);
  if (step.disabled !== undefined && states.includes('disabled') !== step.disabled) return false;
  if (step.checked !== undefined && mixed(states.includes('checked') || item.field?.checked === true) !== step.checked) return false;
  if (step.pressed !== undefined && mixed(states.includes('pressed')) !== step.pressed) return false;
  if (step.selected !== undefined && states.includes('selected') !== step.selected) return false;
  if (step.expanded !== undefined && !states.includes(step.expanded ? 'expanded' : 'collapsed')) return false;
  return step.level === undefined || item.level === step.level;
};
const __matchObserved = (observation, plan) => {
  const wanted = plan.role.role.toLowerCase();
  const says = (item, text, exact) => [item.name, item.text].some((value) => __matchesTextOrRegex(typeof value === 'string' ? value : '', text, exact));
  let list = (observation && Array.isArray(observation.elements) ? observation.elements : []).filter((item) =>
    String(item.role ?? '').toLowerCase() === wanted && __observedStatesFit(item, plan.role) &&
    (plan.role.name === undefined || says(item, plan.role.name, plan.role.exact)));
  for (const step of plan.tail) {
    if (step.kind === 'nth') list = list.slice(step.index).slice(0, step.index < 0 && -step.index > list.length ? 0 : 1);
    else if (step.hasText !== undefined) list = list.filter((item) => says(item, step.hasText, false));
  }
  return list;
};
const __isCapTruncated = (observation) =>
  Boolean(observation && (observation.truncated === true ||
    (Array.isArray(observation.omitted) && observation.omitted.some((entry) => entry && entry.kind === 'cap'))));

const __ambiguous = (steps, count, candidates) => {
  const named = candidates.slice(0, 5).map((item) => {
    const role = /^[a-z][a-z-]{0,39}$/.test(item.role) ? item.role : 'element';
    const name = typeof item.name === 'string' && item.name.length > 0 && item.name.length <= 80 ? ' ' + __jsonStringify(item.name) : '';
    return (Number.isInteger(item.index) ? '[' + item.index + '] ' : '') + role + name;
  });
  const total = Number.isInteger(count) ? count : 'Several';
  const more = count > named.length && named.length > 0 ? ' and ' + (count - named.length) + ' more' : '';
  return new ScreenError('target_ambiguous', total + ' elements match ' + __describeSteps(steps) +
    (named.length > 0 ? ': ' + named.join(', ') + more : '') +
    '; narrow with .first(), .nth(i), or .filter({ hasText }). Nothing was sent.', true);
};
const __missing = (steps, waitMs) =>
  new ScreenError('target_missing', 'Nothing matches ' + __describeSteps(steps) + (waitMs > 0 ? ' within ' + waitMs + ' ms' : '') + '; nothing was sent.', true);
const __CUT = '…[truncated]';
// Where the text goes on in the one-line form after a secret: at the next lines of 12 characters that stand there, or at
// the last lines. A cell may not compute for long, so the search ends after a while and the rest stays hidden.
const __resume = (parts, from, line, at, search) => {
  for (let k = from; k < parts.length && search.left > 0; k += 1) {
    let end = k + 1;
    let run = parts[k];
    while (run.length < 12 && end < parts.length) run += ' ' + parts[end++];
    if (end === parts.length && run.endsWith(__CUT)) run = run.slice(0, -__CUT.length);
    search.left -= 1;
    const found = run.length < 12 ? (line.endsWith(' ' + run) ? line.length - run.length - 1 : -1) : line.indexOf(' ' + run, Math.max(0, at - 1));
    if (found >= Math.max(0, at - 1)) return { k, at: found + 1 };
  }
  return undefined;
};
// One text from its masked forms (the page's own, a break, the same on one line): what is hidden in either stays hidden.
const __textOfForms = (forms) => {
  const [own, , second] = Array.isArray(forms) ? forms : [];
  if (typeof second !== 'string') return __normNfc(own);
  const cut = second.endsWith(__CUT);
  const line = __normNfc(cut ? second.slice(0, -__CUT.length) : second);
  const parts = own.split(/[\r\n]+/).map(__normNfc).filter((part) => part !== '');
  const kept = [];
  const search = { left: 500 };
  for (let k = 0, at = 0; k < parts.length; k += 1) {
    // Desktop marks where it cut a text.
    const part = k === parts.length - 1 && parts[k].endsWith(__CUT) ? parts[k].slice(0, -__CUT.length) : parts[k];
    if (line.startsWith(part, at) && (part !== parts[k] || [undefined, ' '].includes(line[at + part.length]))) {
      kept.push(parts[k]);
      at += part.length + 1;
      continue;
    }
    if (cut && part.startsWith(line.slice(at))) return [...kept, line.slice(at) + __CUT].join(' ');
    kept.push('[REDACTED]');
    const next = __resume(parts, k + 1, line, at, search);
    if (next === undefined) break;
    ({ at } = next);
    k = next.k - 1;
  }
  return kept.join(' ');
};
// Asks the page itself, read-only. Answers undefined when nothing matches yet.
const __askPage = async (page, steps, mode) => {
  const spec = __safeStringify({ steps, mode });
  // The matcher is half of the script, and the host checks every byte of it.
  const matcher = steps.some((step) => __isRegexSpec(step.name ?? step.text ?? step.hasText)) ? __compileLinearRegex.toString() : 'null';
  const answer = await page.call('tab_evaluate', { expression: __LOCATOR_PAGE_FN + '(' + spec + ', ' + matcher + (mode === 'box' ? ', ' + __sentScript(__elementBox.toString()) : '') + ')' });
  const found = answer ? answer.result : undefined;
  if (!found || !['ok', 'missing', 'ambiguous', 'unreachable', 'invalid_selector'].includes(found.status) || (found.status === 'ok' && found[mode] === undefined))
    throw new ScreenError('unknown_outcome', 'The page gave the locator no readable answer. It may be masked after a secret on the page; use observe().', false);
  if (found.status === 'invalid_selector') throw __locatorProblem('Invalid CSS selector in locator');
  if (found.status === 'ambiguous')
    throw __ambiguous(steps, found.count, (Array.isArray(found.candidates) ? found.candidates : []).map((item) => ({ ...item, name: __textOfForms(item.name) })));
  if (found.status === 'unreachable')
    throw new ScreenError('target_missing', __describeSteps(steps) + ' matches an element inside a frame or shadow root; ' + (mode === 'box' ? 'take tab.annotatedScreenshot() and pass the box of its mark to tab.screenshot() as crop' : 'use its number from observe()') + '. Nothing was sent.', true);
  if (found.status === 'missing') return undefined;
  return mode === 'text' ? __textOfForms(found.text) : found[mode];
};
const __askObservation = async (page, steps, mode, plan, again) => {
  const read = () => page.observe({ diff: false, ...(plan.scope !== undefined ? { scope: plan.scope } : {}) });
  const fresh = again || page.stale(plan.scope);
  if (fresh) await read();
  let matches = __matchObserved(page.observation(), plan);
  if (matches.length === 0 && !fresh && mode !== 'count') {
    await read();
    matches = __matchObserved(page.observation(), plan);
  }
  const observation = page.observation();
  if (__isCapTruncated(observation) && (mode === 'count' || matches.length === 0)) return __askPage(page, steps, mode);
  if (mode === 'count') return matches.length;
  if (matches.length === 0) return undefined;
  if (matches.length > 1) throw __ambiguous(steps, matches.length, matches);
  const [match] = matches;
  if (mode === 'text') return String(match.text ?? match.name ?? '');
  const handle = Object.freeze({ elementHandle: observation.observationId + ':' + match.index });
  __handles.set(handle, Object.freeze({ ...match.ref }));
  return handle;
};
// Looks until the locator finds its element or the time is up. The last look comes after the last wait.
const __findLocator = async (page, steps, mode, waitMs) => {
  const plan = __rolePlan(steps);
  const end = __locatorNow() + waitMs;
  for (let turn = 0; ; turn += 1) {
    const found = plan && mode !== 'box' ? await __askObservation(page, steps, mode, plan, turn > 0) : await __askPage(page, steps, mode);
    if (found !== undefined) return found;
    const left = end - __locatorNow();
    if (left <= 0) throw __missing(steps, waitMs);
    await __sleep(Math.min(left, __LOCATOR_DELAYS_MS[Math.min(turn, __LOCATOR_DELAYS_MS.length - 1)]));
  }
};
const __cssPoint = (target) => target !== null && typeof target === 'object' && !Array.isArray(target) &&
  !__handles.has(target) && Reflect.ownKeys(target).length === 2 && 'x' in target && 'y' in target;
const __checkText = (tab, what, text, target, options) => {
  if (typeof text !== 'string' || Object.entries(options).some(([key, value]) => key !== 'waitForSettle' && value !== undefined && typeof value !== 'boolean'))
    throw __locatorProblem(what + ' needs text and boolean options');
  if (Array.isArray(target) || __winPt(target) || (tab && __cssPoint(target)))
    throw new ScreenError('invalid_argument', 'Click the point first, then ' + what + ' without a target.', true);
  if (tab && options.replace === true && target === undefined)
    throw __locatorProblem('replace needs the field it replaces: type(text, target, { replace: true })');
};
// How long a key or a button stays down. The whole hold is one call, which lets go of the input however it ends.
const __checkHold = (tab, { holdMs, count = 1, checked }) => {
  if (holdMs === undefined) return;
  const [least, most] = tab ? [1, 10000] : [0, 30000];
  if (!Number.isInteger(holdMs) || holdMs < least || holdMs > most) throw __locatorProblem('holdMs is a whole number from ' + least + ' to ' + most);
  if (count !== 1 || checked !== undefined) throw __locatorProblem('holdMs goes with one press, so leave out count and checked');
  if (tab && __goatBudgetState()[4] < holdMs + 2000) throw __locatorProblem('The cell ends before a hold of ' + holdMs + ' ms; run it in a new cell');
};
// Hands the page a paste with this text. The clipboard of the person is neither read nor changed.
const __pasteText = (tab, aim, act, text, target, given) => {
  if (!tab) throw new ScreenError('unsupported', 'paste is only available on tabs; use app.type for an app.', true);
  const options = __only('paste options', given, ['html', 'throwOnRefusal']);
  __checkText(tab, 'paste', text, target, options);
  return act('paste', 'tab_paste', { text, ...(target === undefined ? {} : aim(target)), ...(options.html === true ? { html: true } : {}) }, false, options.throwOnRefusal === true);
};
// What a field holds after it was written: the text it was given, or one it cut or formatted.
const __fieldText = (value) =>
  value === null || typeof value !== 'object' || typeof value.matches !== 'boolean' ? {}
    : value.matches ? { matches: true } : { matches: false, fieldNote: 'the field holds other text than given; read it before you go on' };
const __networkEntries = (answer) =>
  (answer && Array.isArray(answer.entries) ? answer.entries : []).filter((entry) => entry && Number.isSafeInteger(entry.seq));
const __newestSeq = (answer) => __networkEntries(answer).reduce((newest, entry) => Math.max(newest, entry.seq), 0);
const __networkOptions = (tab, what, given, more) => {
  if (!tab) throw new ScreenError('unsupported', 'Network inspection is only available on tabs.', true);
  return __only(what + ' options', given, ['url', 'method', 'status', 'resourceType', 'failedOnly', ...more]);
};
// tab.network() with a cursor: the number of the newest request in the answer.
const __readNetwork = async (tab, call, given) => {
  const answer = await call('tab_network', __networkOptions(tab, 'network', given, ['limit']));
  return { ...answer, cursor: __newestSeq(answer) };
};
// Waits for a request recorded after the cursor to be answered or to fail. The cursor is asked for, because a
// request that ended before the wait began would otherwise be missed without a word.
const __waitForResponse = async (tab, call, given) => {
  const { after, timeoutMs = 10000, ...query } = __networkOptions(tab, 'waitForResponse', given, ['after', 'timeoutMs']);
  if (!Number.isSafeInteger(after) || after < 0)
    throw __locatorProblem('waitForResponse needs after: read const { cursor } = await tab.network() before the action, then pass after: cursor');
  if (!Number.isInteger(timeoutMs) || timeoutMs < 0 || timeoutMs > __LOCATOR_MAX_WAIT_MS)
    throw __locatorProblem('timeoutMs is a whole number from 0 to ' + __LOCATOR_MAX_WAIT_MS + '; 0 looks once');
  // The browser asks a server of another origin for permission first. That preflight can have a later number than its
  // request and an earlier answer, so it would hide the real one. One that never got an answer has the type other.
  const asked = query.resourceType === 'preflight' || String(query.method).toUpperCase() === 'OPTIONS';
  const isPreflight = (entry) => entry.resourceType === 'preflight' || (entry.method === 'OPTIONS' && entry.resourceType === 'other');
  const end = __locatorNow() + timeoutMs;
  for (let turn = 0; ; turn += 1) {
    const answer = await call('tab_network', { ...query, limit: 200 });
    const entries = __networkEntries(answer);
    const response = entries
      .filter((entry) => entry.seq > after && (entry.status !== undefined || entry.failed !== undefined) && (asked || !isPreflight(entry)))
      .reduce((first, entry) => (first === undefined || entry.seq < first.seq ? entry : first), undefined);
    if (response !== undefined) {
      const cut = answer.truncated === true || answer.matched > entries.length || answer.dropped > 0;
      const omitted = cut && response.seq > after + 1 && entries.every((entry) => entry.seq > after);
      return { met: true, response, cursor: response.seq, ...(omitted ? { earlierOmitted: true } : {}) };
    }
    const left = end - __locatorNow();
    if (left <= 0) {
      // A tab that slept or was claimed again counts from the start.
      const restarted = after > 0 && __newestSeq(await call('tab_network', { limit: 1 })) < after;
      return restarted ? { met: false, reason: 'record_restarted', cursor: 0 } : { met: false, reason: 'timeout', cursor: after };
    }
    await __sleep(Math.min(left, __LOCATOR_DELAYS_MS[turn] ?? 2000));
  }
};
const __NO_ELEMENT = new Set(['target_missing', 'field_mismatch']);
const __foundNone = (answer, code) => Boolean(answer) && answer.nothingSent === true && __NO_ELEMENT.has(code);
// Runs an action on a selector. While the host finds no element and has sent nothing, the action waits
// for one to appear and runs again, until the time is up.
const __onSelector = async (page, steps, { all, one }, waitMs, run) => {
  const end = __locatorNow() + waitMs;
  for (let turn = 0; ; turn += 1) {
    let settle;
    try {
      const done = await run(one, Math.max(1, end - __locatorNow()));
      if (!done || done.verdict !== 'refused' || !__foundNone(done, done.refusalCode)) return done;
      settle = () => done;
    } catch (error) {
      if (error instanceof ScreenError && error.code === 'target_ambiguous' && error.nothingSent === true) throw __ambiguous(steps, undefined, []);
      if (!(error instanceof ScreenError) || !__foundNone(error, error.code)) throw error;
      settle = () => { throw error; };
    }
    if (waitMs === 0) return settle();
    const left = end - __locatorNow();
    if (turn > 0) {
      if (left <= 0) return settle();
      await __sleep(Math.min(left, __LOCATOR_DELAYS_MS[Math.min(turn, __LOCATOR_DELAYS_MS.length - 1)]));
      continue;
    }
    try {
      const { met } = await page.common.waitFor({ target: all, state: 'attached' }, { timeoutMs: Math.max(1, left) });
      if (!met) throw __missing(steps, waitMs);
    } catch (error) {
      // The host does not wait for some selectors, such as [href*="/cart"]. The action itself then asks again.
      if (!(error instanceof ScreenError) || error.code !== 'params_not_allowed' || error.nothingSent !== true) throw error;
    }
    if (left <= 0) return settle();
  }
};

const __locatorMethod = (fn, allowRegex = false) => (...args) => {
  const normalized = allowRegex ? args.map((arg) => __normalizeRegexValue(arg)) : args;
  __checkArgs(normalized, []);
  const plain = normalized.map((arg) => {
    if (arg === null || typeof arg !== 'object') return arg;
    let copy;
    try { copy = __jsonParse(__safeStringify(arg)); }
    catch { throw __locatorProblem('Arguments are plain data that JSON can carry'); }
    if (__handles.has(arg) || 'elementHandle' in arg || (copy !== null && typeof copy === 'object' && __argProblem(copy, false) === 'handle')) throw __handleRefusal();
    return copy;
  });
  __checkArgs(plain, []);
  return __publicResult(fn(...plain));
};
const __noArguments = (name, extra) => {
  if (extra.length > 0 && extra[0] !== undefined) throw __locatorProblem(name + '() takes no arguments');
};
// The options of an action without its wait, and the wait.
const __locatorOptions = (what, given, allowed) => {
  const { timeoutMs = __LOCATOR_WAIT_MS, ...options } = __only(what, given, [...allowed, 'timeoutMs']);
  if (!Number.isInteger(timeoutMs) || timeoutMs < 0 || timeoutMs > __LOCATOR_MAX_WAIT_MS)
    throw __locatorProblem('timeoutMs is a whole number from 0 to ' + __LOCATOR_MAX_WAIT_MS + '; 0 looks once');
  return { options, waitMs: timeoutMs };
};
const __requireText = (what, text) => {
  if (typeof text !== 'string') throw __locatorProblem(what + ' requires a text string');
};

// The target of a screenshot. A number of observe() names no element that the page script can find.
const __shotSteps = (target) => {
  if (typeof target === 'string') return __parseSelectorSteps(target);
  if (target === null || typeof target !== 'object' || Array.isArray(target) || __handles.has(target) || !('role' in target))
    throw __locatorProblem('The target of a screenshot is a selector or { role, name }. For a number of observe() take tab.annotatedScreenshot() and pass the box of its mark as crop');
  const { role, ...options } = __only('screenshot target', target, ['role', 'name', 'exact']);
  return [__parseRoleStep(role, options)];
};
const __withShotTarget = (locate, shoot) => async (arg = {}) => {
  const { target, ...options } = arg ?? {};
  return target === undefined ? shoot(arg) : locate(...__shotSteps(target)).screenshot(options);
};
const __makeLocator = (page, steps) => {
  const next = (...more) => __makeLocator(page, [...steps, ...more]);
  const act = async (waitMs, run) => {
    const selector = __directSelector(steps);
    return selector === undefined ? run(await __findLocator(page, steps, 'selector', waitMs)) : __onSelector(page, steps, selector, waitMs, run);
  };
  const loc = Object.create(__guestObjectPrototype);
  loc.nth = __locatorMethod((index) => {
    if (!Number.isInteger(index)) throw __locatorProblem('nth(index) requires an integer index');
    return next({ kind: 'nth', index });
  });
  loc.first = __locatorMethod((...extra) => { __noArguments('first', extra); return next({ kind: 'nth', index: 0 }); });
  loc.last = __locatorMethod((...extra) => { __noArguments('last', extra); return next({ kind: 'nth', index: -1 }); });
  loc.filter = __locatorMethod((options = {}) => {
    const { hasText } = __only('locator filter options', options, ['hasText']);
    if (hasText !== undefined && typeof hasText !== 'string' && !__isRegexSpec(hasText))
      throw __locatorProblem('filter({ hasText }) requires a string or RegExp');
    return next({ kind: 'filter', ...(hasText !== undefined ? { hasText } : {}) });
  }, true);
  loc.locator = __locatorMethod((selector) => next(...__parseSelectorSteps(selector, true)));
  loc.getByRole = __locatorMethod((role, options = {}) => next(__parseRoleStep(role, options)), true);
  loc.getByText = __locatorMethod((text, options = {}) => next(__parseTextStep('text', 'getByText', text, options)), true);
  loc.getByLabel = __locatorMethod((text, options = {}) => next(__parseTextStep('label', 'getByLabel', text, options)), true);
  loc.getByPlaceholder = __locatorMethod((text, options = {}) => next(__parseTextStep('placeholder', 'getByPlaceholder', text, options)), true);
  loc.getByTestId = __locatorMethod((id) => next(__parseTestIdStep(id)));
  // click and hover also give the host the time they were given, for a target that is covered or still moving.
  const timed = ({ options, waitMs }, given, left = waitMs) => (given && given.timeoutMs > 0 ? { ...options, timeoutMs: left } : options);
  loc.click = __locatorMethod(async (given = {}) => {
    const parsed = __locatorOptions('click options', given, ['button', 'count', 'send', 'verify', 'modifiers', 'throwOnRefusal', 'checked', 'holdMs']);
    return act(parsed.waitMs, (target, left) => page.common.click(target, timed(parsed, given, left)));
  });
  loc.hover = __locatorMethod(async (given = {}) => {
    const parsed = __locatorOptions('hover options', given, []);
    return act(parsed.waitMs, (target, left) => page.common.hover(target, timed(parsed, given, left)));
  });
  loc.type = __locatorMethod(async (text, given = {}) => {
    const { options, waitMs } = __locatorOptions('type options', given, ['send', 'replace', 'verify', 'throwOnRefusal']);
    __requireText('type(text, opts?)', text);
    return act(waitMs, (target) => page.common.type(text, target, options));
  });
  // The whole viewport is captured and masked, and then cut to the element.
  loc.screenshot = __locatorMethod(async (given = {}) => {
    const { options, waitMs } = __locatorOptions('element screenshot options', given, ['scale', 'detail', 'format', 'quality', 'dedupe', 'path', 'includeImage']);
    const { whole, moving, ...crop } = await __findLocator(page, steps, 'box', waitMs);
    const image = await page.own.screenshot({ ...options, crop });
    return Object.assign(image, whole === true ? {} : { cutOff: true }, moving === true ? { moving: true } : {});
  });
  loc.paste = __locatorMethod(async (text, given = {}) => {
    const { options, waitMs } = __locatorOptions('paste options', given, ['html', 'throwOnRefusal']);
    __requireText('paste(text, opts?)', text);
    return act(waitMs, (target) => page.own.paste(text, target, options));
  });
  loc.fill = __locatorMethod(async (text, given = {}) => {
    const { options, waitMs } = __locatorOptions('setValue options', given, ['throwOnRefusal']);
    __requireText('fill(text, opts?)', text);
    return act(waitMs, (target) => page.common.setValue(target, text, options));
  });
  loc.press = __locatorMethod(async (key, given = {}) => {
    __keys(key, true);
    const { options, waitMs } = __locatorOptions('press options', given, ['send', 'destructive', 'verify', 'holdMs', 'delivery_mode', 'deliveryMode', 'throwOnRefusal']);
    return act(waitMs, (target) => page.common.press(key, target, options));
  });
  loc.select = __locatorMethod(async (value, given = {}) => {
    const { waitMs } = __locatorOptions('select options', given, []);
    return act(waitMs, (target) => page.own.select(target, value));
  });
  loc.text = __locatorMethod(async (given = {}) => __findLocator(page, steps, 'text', __locatorOptions('text options', given, []).waitMs));
  loc.count = __locatorMethod((...extra) => { __noArguments('count', extra); return __findLocator(page, steps, 'count', 0); });
  __surfaces.add(loc);
  return Object.freeze(loc);
};
// tab.click('text=Save') and the like: the locator call for a target string that is a chain.
const __CHAIN_TARGETS = Object.assign(Object.create(null), {
  click: (loc, [, options]) => loc.click(options),
  hover: (loc, [, options]) => loc.hover(options),
  type: (loc, [text, , options]) => loc.type(text, options),
  paste: (loc, [text, , options]) => loc.paste(text, options),
  press: (loc, [key, , options]) => loc.press(key, options),
  setValue: (loc, [, value, options]) => loc.fill(value, options),
  select: (loc, [, value]) => loc.select(value),
});
// Waits for the next non-executable download started by this tab and returns a sanitized receipt.
const __waitForDownload = (tab, call, options = {}) => {
  if (!tab) throw new ScreenError('unsupported', 'waitForDownload is only available on tabs.', true);
  const opts = typeof options === 'number'
    ? { timeoutMs: options }
    : __only('waitForDownload options', options, ['timeoutMs', 'filenameGlob', 'filename', 'urlIncludes', 'url']);
  return call('tab_wait_for_download', opts);
};
