// Structured reads of repeated page parts: tab.extract() and tab.collect().
// Without indents and comment lines, which would take room from the selectors.
const __EXTRACT_PAGE_FN = __EXTRACT_PAGE.slice(__EXTRACT_PAGE.indexOf('(function')).replace(/^ +(\/\/.*\n)?/gm, '');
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
  const answer = await call('tab_evaluate', { expression, readOnly: true });
  const [status, more, total, read, , place, from, print] = answer && Array.isArray(answer.result) ? answer.result : [];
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
  return { rows, total: typeof total === 'number' ? total : null, more: more !== false, place: Array.isArray(place) ? place : [], from, print };
};
const __withheldIn = (read) => {
  const withheld = read.reduce((sum, row) => sum + row.withheld, 0);
  return withheld > 0 ? { withheld } : {};
};
const __extractRows = async (tab, call, given) => {
  const { options, fields } = __rowOptions(tab, 'extract', given, ['maxChars']);
  const { rows, total, more } = await __readRows(call, 'extract', fields, {
    rows: options.rows,
    maxRows: __extractLimit('maxRows', options.maxRows ?? 50, 200), maxChars: __extractLimit('maxChars', options.maxChars ?? 20000, 48000),
  });
  return { rows: rows.map(({ row }) => row), total, truncated: more, ...__withheldIn(rows) };
};
const __collectOptions = (tab, given) => {
  const { options, fields } = __rowOptions(tab, 'collect', given, ['key', 'in', 'from', 'maxScrolls', 'waitMs']);
  const { key, in: list, from = { rows: [] }, waitMs = 2000 } = options;
  if (key !== undefined && !fields.some(({ name }) => name === key)) throw __locatorProblem('key is the name of one of the fields');
  if (list !== undefined && (typeof list !== 'string' || list.trim() === '')) throw __locatorProblem('in is the CSS selector of the element that scrolls');
  if (!Number.isInteger(waitMs) || waitMs < 0 || waitMs > 4000) throw __locatorProblem('waitMs is a whole number from 0 to 4000');
  if (!from || !Array.isArray(from.rows) || from.rows.length > 1000 || !from.rows.every((row) => row && typeof row === 'object'))
    throw __locatorProblem('from is what an earlier collect returned');
  return {
    rows: options.rows, fields, key, list, waitMs, known: from.rows, incomplete: from.incomplete === true, withheld: Number.isInteger(from.withheld) ? from.withheld : 0,
    maxRows: Math.max(from.rows.length, __extractLimit('maxRows', options.maxRows ?? 200, 1000)), maxScrolls: __extractLimit('maxScrolls', options.maxScrolls ?? 10, 30),
  };
};
// A cell has 64 calls, and the rest of it needs some.
const __callsRunOut = () => __goatBudgetState()[5] <= 10;
// The rows of a list found so far. A row counts once, by its key or by all its fields.
const __rowList = (call, { rows, fields, key, maxRows, list: box, incomplete }) => {
  const whole = (row) => __safeStringify(fields.map(({ name }) => row[name] ?? null));
  const sign = (row) => (key === undefined || (row[key] ?? null) === null ? whole(row) : __safeStringify(row[key]));
  const list = { found: new Map(), stuck: false, drops: false, late: false, first: [], dull: [], place: [], known: 0, print: '', scrolls: 0, incomplete };
  // The fields that every row so far had.
  let common = fields.map((_, index) => index);
  // With a key, a later look at a row replaces an earlier one, which may have been half loaded.
  list.add = (item) => {
    // A row without anything is a spacer.
    if (item.withheld === 0 && Object.values(item.row).every((value) => value === null || value === '')) return;
    const mark = sign(item.row);
    common = common.filter((index) => (item.row[fields[index].name] ?? '') !== '');
    if (list.found.has(mark) ? key !== undefined : list.found.size < maxRows) list.found.set(mark, item);
  };
  // Waits in the page until rows come or the list has moved, and reads what is new. A list that changed is read from its start.
  list.read = async (before, waitMs) => {
    for (let wait = waitMs; ; wait = 0) {
      const got = await __readRows(call, 'collect', fields, { rows, maxRows: 200, maxChars: 48000, list: { known: list.known, print: list.print, before, waitMs: wait, box, kept: list.place[6] === 'named', first: list.first, drops: list.drops, dull: list.dull, expected: list.found.size < 10 ? [] : common } });
      got.rows.forEach(list.add);
      // The time was over and rows in view were still loading.
      if (got.place[5] === true) list.incomplete = true;
      list.drops ||= got.place[8] === true;
      // The first rows came after the first scroll, and can be gone.
      if (list.drops && list.late) list.incomplete = true;
      if (got.place[5] === true && wait > 0 && Array.isArray(got.place[9])) list.dull = [...new Set([...list.dull, ...got.place[9]])].slice(-9);
      if (list.first.length === 0 && Array.isArray(got.place[10])) list.first = got.place[10];
      Object.assign(list, { known: (Number(got.from) || 0) + got.rows.length, print: String(got.print), place: got.place, stuck: got.more && got.rows.length === 0 });
      if (!got.more || list.stuck || list.found.size >= maxRows || __callsRunOut()) return;
    }
  };
  return list;
};
const __whyStop = (list, { maxRows, maxScrolls, waitMs }) => {
  if (list.found.size >= maxRows) return 'max_rows';
  if (list.stuck) return 'row_too_long';
  if (list.scrolls >= maxScrolls) return 'max_scrolls';
  if (__goatBudgetState()[4] < waitMs + 4000) return 'time';
  return __callsRunOut() ? 'max_calls' : undefined;
};
// Scrolls once and reads. Answers why the list gave nothing more, or undefined when it grew or moved.
const __scrollOn = async (list, act, { list: box, waitMs }) => {
  const { size } = list.found;
  const [below, height, , before, , , kind] = list.place;
  // The last row stays in sight, so a list that reuses its elements skips none.
  const deltaY = Math.min(20000, Math.max(0, Number(below) || 0) + Math.max(50, Math.round((Number(height) || 600) / 2)));
  await act('scroll', 'scroll', { ...(box === undefined || kind === 'page' ? {} : { selector: box }), deltaY }, false, true);
  list.scrolls += 1;
  const end = __locatorNow() + waitMs;
  for (;;) {
    await list.read(before, Math.max(0, Math.round(end - __locatorNow())));
    const [, , , top, room] = list.place;
    if (list.found.size > size || list.stuck || top !== before) return undefined;
    if (__locatorNow() >= end || __callsRunOut()) return room === true ? 'not_scrolled' : 'no_new_rows';
    // Something else on the rows changes, such as a clock.
    await __sleep(200);
  }
};
// Reads a list that shows more rows as it scrolls.
const __collectRows = async (tab, call, act, given) => {
  const options = __collectOptions(tab, given);
  const list = __rowList(call, options);
  for (const [index, row] of options.known.entries()) {
    list.add({ row, withheld: 0 });
    // A cell may not compute for long at a time.
    if (index % 50 === 49) await __sleep(1);
  }
  const { size } = list.found;
  let stopped;
  try {
    await list.read(null, options.waitMs);
    list.late = list.known === 0;
    for (;;) {
      // Later the rows read so far are worth more.
      const first = list.scrolls === 0;
      if (first && list.place[2] === true && options.list === undefined)
        throw __locatorProblem('These rows scroll inside an element of the page; pass its CSS selector as in');
      if (first && options.list !== undefined && list.place[6] === 'other')
        throw __locatorProblem('in names an element that does not scroll these rows; name the one with the scroll bar');
      stopped ??= __whyStop(list, options);
      if (stopped !== undefined) break;
      stopped = await __scrollOn(list, act, options);
    }
    // Rows that were scrolled past can have come in the meantime.
    if (stopped === 'max_scrolls' && list.scrolls > 0 && list.place[7] === true) await list.read(null, options.waitMs);
  } catch (error) {
    // A person took the tab, or a limit was reached: what was read is kept.
    if (!(error instanceof ScreenError) || error.code === 'invalid_argument' || list.found.size === size) throw error;
    stopped = error.code;
  }
  // Nothing more comes, and there are still empty places between the rows.
  if (list.place[7] === true && (stopped === 'no_new_rows' || stopped === 'not_scrolled')) list.incomplete = true;
  const kept = Array.from(list.found.values());
  const withheld = options.withheld + (__withheldIn(kept).withheld ?? 0);
  return { rows: kept.map(({ row }) => row), stopped, scrolls: list.scrolls, ...(list.incomplete ? { incomplete: true } : {}), ...(withheld > 0 ? { withheld } : {}) };
};
