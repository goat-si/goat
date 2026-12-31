// Structured reads of repeated page parts: tab.extract() and tab.collect().
const __EXTRACT_PAGE_FN = __EXTRACT_PAGE.slice(__EXTRACT_PAGE.indexOf('(function'));
const __EXTRACT_GETS = ['text', 'href', 'label'];
const __extractFields = (given) => {
  const entries = Object.entries(given ?? { text: {}, href: { get: 'href' } });
  if (entries.length === 0 || entries.length > 12) throw __locatorProblem('extract takes 1 to 12 fields');
  return entries.map(([name, field]) => {
    if (!/^[A-Za-z][\w-]{0,39}$/.test(name)) throw __locatorProblem('A field name is a letter and up to 39 letters, digits, _ or -');
    const { selector, get = 'text' } = typeof field === 'string' ? { selector: field } : __only('extract field ' + name, field, ['selector', 'get']);
    if (!__EXTRACT_GETS.includes(get)) throw __locatorProblem('get is ' + __EXTRACT_GETS.join(', '));
    if (selector !== undefined && (typeof selector !== 'string' || selector.trim() === '')) throw __locatorProblem('The selector of ' + name + ' is a CSS selector inside the row');
    return { name, get, ...(selector === undefined ? {} : { selector }) };
  });
};
const __extractLimit = (name, value, most) => {
  if (!Number.isInteger(value) || value < 1 || value > most) throw __locatorProblem(name + ' is a whole number from 1 to ' + most);
  return value;
};
const __rowOptions = (tab, what, given, more) => {
  if (!tab) throw new ScreenError('unsupported', what + ' is only available on tabs.', true);
  const options = __only(what + ' options', given, ['rows', 'fields', 'maxRows', ...more]);
  if (typeof options.rows !== 'string' || options.rows.trim() === '')
    throw __locatorProblem(what + ' needs rows: a CSS selector that matches each row');
  return { options, fields: __extractFields(options.fields) };
};
// Reads repeated rows as plain objects. The host masks secrets in what the page answers, a row's whole text included.
const __readRows = async (call, what, fields, limits) => {
  const spec = { ...limits, fields: fields.map(({ selector, get }) => ({ selector, get })) };
  const expression = __EXTRACT_PAGE_FN + '(' + __safeStringify(spec) + ')';
  // Desktop refuses a longer one without naming the reason.
  if (expression.length > 16384) throw __locatorProblem('The selectors of ' + what + ' are too long');
  const answer = await call('tab_evaluate', { expression });
  const [status, more, total, read, place] = answer && Array.isArray(answer.result) ? answer.result : [];
  if (status === 'invalid_selector') throw __locatorProblem(what + ' got an invalid CSS selector');
  const whole = status === 'ok' && answer.truncated !== true && Array.isArray(read) &&
    read.every((row) => Array.isArray(row) && Array.isArray(row[0]) && Array.isArray(row[1]) && typeof row[2] === 'string');
  if (!whole)
    throw new ScreenError('unknown_outcome', what + ' got no whole answer from the page. It only reads, so try again with fewer rows.', false);
  const rows = read.map(([pieces, values, marks]) => {
    const lines = pieces.map(__normNfc);
    // Masked marks count nothing.
    const counts = /^[a-z]( [a-z])*$/.test(marks) ? marks.split(' ').map((mark) => mark.charCodeAt(0) - 97) : [];
    let withheld = 0;
    const row = Object.fromEntries(fields.map(({ name, get }, index) => {
      const value = typeof values[index] === 'string' ? __normNfc(values[index]) : values[index];
      if (value === null || value === '' || (get !== 'text' && value !== false)) return [name, value];
      // Every piece that had the text must still have it after masking: one alone may lack the word that shows a secret.
      if (value !== false && counts[index] > 0 && lines.filter((line) => line.includes(value)).length >= counts[index]) return [name, value];
      withheld += 1;
      return [name, null];
    }));
    return { row, withheld };
  });
  return { rows, total: typeof total === 'number' ? total : null, more: more !== false, place: Array.isArray(place) ? place : [] };
};
const __withheldIn = (read) => {
  const withheld = read.reduce((sum, row) => sum + row.withheld, 0);
  return withheld > 0 ? { withheld } : {};
};
const __extractRows = async (tab, call, given) => {
  const { options, fields } = __rowOptions(tab, 'extract', given, ['maxChars']);
  const { rows, total, more } = await __readRows(call, 'extract', fields, {
    rows: options.rows, from: 0,
    maxRows: __extractLimit('maxRows', options.maxRows ?? 50, 200), maxChars: __extractLimit('maxChars', options.maxChars ?? 20000, 48000),
  });
  return { rows: rows.map(({ row }) => row), total, truncated: more, ...__withheldIn(rows) };
};
const __collectOptions = (tab, given) => {
  const { options, fields } = __rowOptions(tab, 'collect', given, ['key', 'in', 'from', 'maxScrolls', 'waitMs']);
  const { key, in: list, from = { rows: [] }, waitMs = 2000 } = options;
  if (key !== undefined && !fields.some(({ name }) => name === key)) throw __locatorProblem('key is the name of one of the fields');
  if (list !== undefined && (typeof list !== 'string' || list.trim() === '')) throw __locatorProblem('in is the CSS selector of the element that scrolls');
  if (!Number.isInteger(waitMs) || waitMs < 0 || waitMs > 10000) throw __locatorProblem('waitMs is a whole number from 0 to 10000');
  if (!from || !Array.isArray(from.rows) || from.rows.length > 1000 || !from.rows.every((row) => row && typeof row === 'object'))
    throw __locatorProblem('from is what an earlier collect returned');
  return {
    rows: options.rows, fields, key, list, waitMs, known: from.rows,
    maxRows: __extractLimit('maxRows', options.maxRows ?? 200, 1000), maxScrolls: __extractLimit('maxScrolls', options.maxScrolls ?? 10, 30),
  };
};
// The rows of a list found so far. A row counts once, by its key or by all its fields.
const __rowList = (call, { rows, fields, key, known, maxRows }) => {
  const whole = (row) => __safeStringify(fields.map(({ name }) => row[name] ?? null));
  const sign = (row) => (key === undefined || (row[key] ?? null) === null ? whole(row) : __safeStringify(row[key]));
  const list = { found: new Map(known.map((row) => [sign(row), { row, withheld: 0 }])), calls: 0, stuck: false, below: 0, height: 600, inner: false };
  let next = 0;
  let last;
  let reused = false;
  // Reads the rows after the last known one. A list that reuses its elements has another row there and is read from its start.
  list.read = async () => {
    let check = next > 0 && !reused;
    let at = check ? next - 1 : 0;
    for (;;) {
      list.calls += 1;
      const got = await __readRows(call, 'collect', fields, { rows, from: at, maxRows: 200, maxChars: 48000 });
      if (check && (got.rows.length === 0 || whole(got.rows[0].row) !== last)) { reused = true; check = false; at = 0; continue; }
      check = false;
      for (const item of got.rows) if (list.found.size < maxRows && !list.found.has(sign(item.row))) list.found.set(sign(item.row), item);
      at += got.rows.length;
      next = at;
      if (got.rows.length > 0) last = whole(got.rows[got.rows.length - 1].row);
      if (got.more && got.rows.length > 0 && list.found.size < maxRows) continue;
      const [below, height, inner] = got.place;
      Object.assign(list, { stuck: got.more && got.rows.length === 0, below: Number(below) || 0, height: Number(height) || 600, inner: inner === true });
      return;
    }
  };
  return list;
};
const __whyStop = (list, scrolls, { maxRows, maxScrolls, waitMs }) => {
  if (list.found.size >= maxRows) return 'max_rows';
  if (list.stuck) return 'row_too_long';
  if (scrolls >= maxScrolls) return 'max_scrolls';
  if (__goatBudgetState()[4] < waitMs + 3000) return 'time';
  // A cell has 64 calls, and the rest of it needs some.
  return list.calls + scrolls >= 48 ? 'max_calls' : undefined;
};
// Waits for rows after a scroll. False when the list neither grew nor moved.
const __awaitRows = async (list, waitMs) => {
  const { size } = list.found;
  const { below } = list;
  const end = __locatorNow() + waitMs;
  for (let turn = 0; ; turn += 1) {
    await __sleep(__LOCATOR_DELAYS_MS[Math.min(turn, __LOCATOR_DELAYS_MS.length - 1)]);
    await list.read();
    if (list.found.size > size || list.stuck) return true;
    if (__locatorNow() >= end) return list.below !== below;
  }
};
// Reads a list that shows more rows as it scrolls.
const __collectRows = async (tab, call, act, given) => {
  const options = __collectOptions(tab, given);
  const list = __rowList(call, options);
  let scrolls = 0;
  let stopped;
  try {
    await list.read();
    if (list.inner && options.list === undefined) throw __locatorProblem('These rows scroll inside an element of the page; pass its CSS selector as in');
    for (;;) {
      stopped = __whyStop(list, scrolls, options);
      if (stopped !== undefined) break;
      // The last row stays in sight, so a list that reuses its elements skips none.
      const deltaY = Math.min(20000, Math.max(0, list.below) + Math.max(50, Math.round(list.height / 2)));
      await act('scroll', 'scroll', { ...(options.list === undefined ? {} : { selector: options.list }), deltaY }, false, true);
      scrolls += 1;
      if (await __awaitRows(list, options.waitMs)) continue;
      stopped = 'no_new_rows';
      break;
    }
  } catch (error) {
    // A person took the tab, or a limit was reached: what was read is kept.
    if (!(error instanceof ScreenError) || error.code === 'invalid_argument' || list.found.size === options.known.length) throw error;
    stopped = error.code;
  }
  const kept = Array.from(list.found.values());
  return { rows: kept.map(({ row }) => row), stopped, scrolls, ...__withheldIn(kept) };
};
