// tab.crawl(): reads the pages of one site, one after the other, by following its links.
const __CRAWL_PAGE_FN = __CRAWL_PAGE.slice(__CRAWL_PAGE.indexOf('(function')).replace(/^ +(\/\/.*\n)?/gm, '');
// The parts of a web address, or undefined. The port a scheme has anyway is left out.
const __crawlUrl = (given) => {
  const parts = /^(https?):\/\/([\w.-]+|\[[\da-f:.]+\])(:\d+)?([/?#]\S*)?$/i.exec(typeof given === 'string' ? given.trim() : '');
  if (!parts) return undefined;
  const [scheme, name] = [parts[1].toLowerCase(), parts[2].toLowerCase()];
  const host = name + (parts[3] === (scheme === 'http' ? ':80' : ':443') ? '' : parts[3] ?? '');
  return { url: scheme + '://' + host + (parts[4] ?? '').replace(/^(?!\/)/, '/'), host };
};
// The same page with and without a slash at its end or www, and over http and https.
const __crawlKey = (url) => url.replace(/^https?:\/\/(www\.)?/i, '').replace(/#(?!!?\/).*$/, '').replace(/\/(?=[?#]|$)/, '');
const __crawlOptions = (tab, given) => {
  if (!tab) throw new ScreenError('unsupported', 'crawl is only available on tabs.', true);
  const options = __only('crawl options', given, ['urls', 'links', 'match', 'rows', 'fields', 'maxPages', 'maxDepth', 'maxChars', 'waitMs', 'from']);
  const { links = 'a[href]', match, rows, from, waitMs = 3000, maxDepth = 2 } = options;
  if (typeof links !== 'string' || links.trim() === '') throw __locatorProblem('links is the CSS selector of the links to follow');
  const parts = match === undefined ? [''] : [match].flat();
  if (parts.length === 0 || !parts.every((part) => typeof part === 'string' && (part !== '' || match === undefined))) throw __locatorProblem('match is a part of the address, or a list of them');
  if (!Number.isInteger(maxDepth) || maxDepth < 0 || maxDepth > 10) throw __locatorProblem('maxDepth is a whole number from 0 to 10');
  if (!Number.isInteger(waitMs) || waitMs < 0 || waitMs > 4000) throw __locatorProblem('waitMs is a whole number from 0 to 4000');
  if (rows === undefined && options.fields !== undefined) throw __locatorProblem('fields needs rows: a CSS selector that matches each row');
  const isEarlier = (earlier) => earlier && ['pages', 'queue', 'skipped'].every((name) => Array.isArray(earlier[name]) && earlier[name].length <= 2000 && earlier[name].every((item) => item && typeof item.url === 'string')) &&
    (earlier.read === undefined || (Array.isArray(earlier.read) && earlier.read.length <= 4000 && earlier.read.every((url) => typeof url === 'string'))) &&
    Array.isArray(earlier.hosts) && earlier.queue.every(({ url }) => earlier.hosts.includes(__crawlUrl(url)?.host));
  if (from !== undefined && !isEarlier(from)) throw __locatorProblem('from is what an earlier crawl returned');
  if (from !== undefined && options.urls !== undefined) throw __locatorProblem('from goes on with its own addresses, so leave out urls');
  const starts = (options.urls === undefined ? [] : [options.urls].flat()).map(__crawlUrl);
  if (starts.length > 50 || starts.includes(undefined)) throw __locatorProblem('urls is an http or https address, or a list of up to 50. Write a host with other letters in its xn-- form');
  return {
    links, waitMs, maxDepth, from, starts, fits: (url) => parts.some((part) => url.includes(part)),
    list: rows === undefined ? undefined : __rowOptions(tab, 'crawl', { rows, fields: options.fields }, []),
    maxPages: __extractLimit('maxPages', options.maxPages ?? 10, 20), maxChars: __extractLimit('maxChars', options.maxChars ?? 2000, 20000),
  };
};
// How long a value is as JSON in UTF-8. A cell returns at most 64 KB.
const __crawlSize = (value) => {
  const text = __safeStringify(value);
  let size = text.length;
  for (let at = 0; at < text.length; at += 1) size += text.charCodeAt(at) < 0x80 ? 0 : text.charCodeAt(at) < 0x800 ? 1 : 2;
  return size;
};
// The most a result can hold, and how much of it the lists of addresses take.
const __CRAWL_SIZE = 60000, __CRAWL_LISTS = 16000;
// What was found so far. Each address is looked at once. The pages of an earlier crawl are not returned again, only their addresses.
const __crawlState = ({ from, starts }) => {
  const state = { pages: [], queue: [], skipped: [], hosts: [], left: Number.isInteger(from?.left) ? from.left : 0 };
  state.read = [...from?.read ?? [], ...(from?.pages ?? []).flatMap(({ url, asked }) => asked === undefined ? [url] : [url, asked])];
  for (const name of ['queue', 'skipped', 'hosts']) state[name].push(...from?.[name] ?? []);
  const seen = new Set([...state.read, ...[...state.queue, ...state.skipped].map(({ url }) => url)].map(__crawlKey));
  const lists = () => __crawlSize([state.queue, state.skipped, state.read, state.hosts]);
  let room = __CRAWL_LISTS - lists();
  state.fits = () => __crawlSize(state.pages) + Math.max(__CRAWL_LISTS, lists()) <= __CRAWL_SIZE;
  state.isNew = (url) => !seen.has(__crawlKey(url)) && seen.add(__crawlKey(url)) && true;
  state.skip = (url, reason) => {
    room -= url.length + 40;
    if (room > 0) state.skipped.push({ url, reason });
    else state.left += 1;
  };
  state.add = (url, depth) => {
    if (!state.isNew(url)) return;
    room -= url.length + 24;
    if (room > 0 || depth === 0) state.queue.push({ url, depth });
    else state.left += 1;
  };
  for (const { url, host } of starts) {
    state.add(url, 0);
    if (!state.hosts.includes(host)) state.hosts.push(host);
  }
  return state;
};
const __crawlLook = async (call, { links, waitMs }) => {
  const expression = __CRAWL_PAGE_FN + '(' + __safeStringify({ links, waitMs, maxLinks: 200 }) + ')';
  const answer = await call('tab_evaluate', { expression });
  const [status, url, title, found, more] = answer && Array.isArray(answer.result) ? answer.result : [];
  if (status === 'invalid_selector') throw __locatorProblem('crawl got an invalid CSS selector in links');
  return { url: String(url), title: typeof title === 'string' ? title : '', more: Number.isInteger(more) && more > 0 ? more : 0,
    found: Array.isArray(found) ? found.filter((link) => Array.isArray(link) && typeof link[0] === 'string' && typeof link[1] === 'string') : [] };
};
// The HTTP status of the page, or 0. The list of requests has it, with addresses that lack their query.
const __crawlStatus = async (call, url) => {
  const bare = (address) => String(address).replace(/[?#].*$/, '');
  const { entries } = (await call('tab_network', { resourceType: 'document', limit: 20 }).catch((error) => {
    if (error instanceof ScreenError && ['redaction_refused', 'unsupported', 'unsupported_op'].includes(error.code)) return undefined;
    throw error;
  })) ?? {};
  const own = Array.isArray(entries) ? entries.filter((entry) => entry && bare(entry.url) === bare(url)) : [];
  return Number(own.at(-1)?.status) || 0;
};
// The content with the address the host gives for it. Rows are read by a script, so the host is asked before and after.
const __crawlContent = async (call, { list, maxChars }) => {
  if (list === undefined) {
    const { text, truncated, url, authWall } = (await call('read_page', { maxChars })) ?? {};
    return { seenAt: [url], authWall, content: { text: typeof text === 'string' ? text : '', ...(truncated === true ? { truncated } : {}) } };
  }
  const first = (await call('tab_status')) ?? {};
  const { rows, more } = await __readRows(call, 'crawl', list.fields, { rows: list.options.rows, maxRows: 100, maxChars: 20000 });
  const last = (await call('tab_status')) ?? {};
  return { seenAt: [last.url, first.url], authWall: first.authWall ?? last.authWall, content: { rows: rows.map(({ row }) => row), ...(more ? { truncated: true } : {}), ...__withheldIn(rows) } };
};
// A page that never answers would use up the cell, and all pages read so far would be lost with it. The host ends the call before that.
const __crawlLimit = () => Math.max(0, Math.min(15000, __goatBudgetState()[4] - 3000));
// Opens and reads one page. Answers { stop }, { skip } or { page, found }.
const __crawlVisit = async (call, act, options, hosts, { url: asked, depth }, open) => {
  if (!open) {
    await act('goto', 'navigate_tab', { url: asked, limitMs: __crawlLimit() }, false, true);
    // Some pages go on to another one at once.
    await __sleep(300);
  }
  const { url: claimed, title, found, more } = await __crawlLook(call, options);
  const http = await __crawlStatus(call, claimed);
  if (http === 429 || http === 503) return { stop: 'rate_limited' };
  const { seenAt, authWall, content } = await __crawlContent(call, options);
  if (authWall) return { stop: 'auth_wall' };
  const at = seenAt.map(__crawlUrl);
  if (at.includes(undefined)) return { skip: 'no_web_page' };
  // A start address can lead to the same site with or without www.
  const bare = (host) => host.replace(/^www\./, '');
  const isOwn = ({ host }) => hosts.includes(host) || (depth === 0 && hosts.some((known) => bare(known) === bare(host)));
  if (!at.every(isOwn)) return { skip: 'other_host' };
  if (http >= 400) return { skip: 'http_' + http };
  return { host: at[0].host, found, more, page: { url: seenAt[0], ...(__crawlKey(seenAt[0]) === __crawlKey(asked) ? {} : { asked }), depth, title, ...content } };
};
const __crawlKeep = (state, options, { host, page, found, more }) => {
  if (!state.hosts.includes(host)) state.hosts.push(host);
  // Another address led here before.
  if (page.asked !== undefined && !/redacted/i.test(page.url) && !state.isNew(page.url)) return state.skip(page.asked, 'same_page') ?? true;
  state.pages.push(page);
  while (!state.fits()) {
    // The next call gets this page. A page that is too long on its own is cut.
    const rest = page.text ?? page.rows;
    if (state.pages.length > 1 || rest.length === 0) return void state.pages.pop();
    Object.assign(page, { [page.rows ? 'rows' : 'text']: rest.slice(0, Math.floor(rest.length * 0.8)), truncated: true });
  }
  if (page.depth >= options.maxDepth) return true;
  state.left += more;
  for (const [to, kind] of found) {
    if (!state.hosts.includes(__crawlUrl(to)?.host) || !options.fits(to)) continue;
    // An address with a masked part leads nowhere.
    if (/redacted/i.test(to)) state.left += 1;
    else if (kind === '') state.add(to, page.depth + 1);
    else if (state.isNew(to)) state.skip(to, kind);
  }
  return true;
};
// These are about the page, so it is left out. Any other error is about the tab, the cell or the person, and the page can be read later.
const __CRAWL_SKIPS = ['unknown_outcome', 'no_answer', 'evaluation_failed', 'redaction_refused', 'reply_too_large'];
const __crawlWhyStop = (state, options) => {
  if (state.pages.length >= options.maxPages) return 'max_pages';
  if (__crawlSize(state.pages) > 36000) return 'max_size';
  if (__callsRunOut()) return 'max_calls';
  return __goatBudgetState()[4] < options.waitMs + 6000 ? 'time' : undefined;
};
const __crawlPages = async (tab, ask, act, given) => {
  // The host has the list of requests at hand, so that call needs no limit and takes none.
  const call = (method, args) => ask(method, method === 'tab_network' ? args : { ...args, limitMs: __crawlLimit() });
  const options = __crawlOptions(tab, given);
  const state = __crawlState(options);
  let open = options.from === undefined && options.starts.length === 0;
  if (open) {
    const here = __crawlUrl(((await call('tab_status')) ?? {}).url);
    if (!here) throw __locatorProblem('No web page is open in this tab, so pass urls');
    state.hosts.push(here.host);
    state.add(here.url, 0);
  }
  let stopped;
  while (stopped === undefined && state.queue.length > 0) {
    stopped = __crawlWhyStop(state, options);
    if (stopped !== undefined) break;
    const [next] = state.queue;
    const had = __goatBudgetState()[4];
    let result;
    try {
      result = await __crawlVisit(call, act, options, state.hosts, next, open);
    } catch (error) {
      if (!(error instanceof ScreenError) || error.code === 'invalid_argument') throw error;
      if (state.pages.length + state.read.length === 0 && state.queue.length === 1) throw error;
      result = { stop: error.code, ...(__CRAWL_SKIPS.includes(error.code) ? { skip: error.code } : {}) };
      // Too little time was left for this page, so it gets another try.
      if ((result.skip || ['not_sent', 'expired'].includes(error.code)) && had < 18000 && __goatBudgetState()[4] < 3500) result = { stop: 'time' };
    }
    open = false;
    stopped = result.stop;
    if (result.page && !__crawlKeep(state, options, result)) {
      stopped = 'max_size';
      break;
    }
    if (result.skip) state.skip(next.url, result.skip);
    if (result.page || result.skip) state.queue.splice(state.queue.indexOf(next), 1);
    // A page that asks for a sign-in each time must not keep the next calls from the others.
    else if (stopped !== 'time') state.queue.push(...state.queue.splice(state.queue.indexOf(next), 1));
  }
  const { pages, queue, skipped, hosts, read, left } = state;
  return { pages, stopped: stopped ?? 'done', queue, skipped, hosts, ...(read.length > 0 ? { read } : {}), ...(left > 0 ? { left } : {}) };
};
