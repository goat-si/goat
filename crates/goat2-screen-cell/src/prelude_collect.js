// Structured reads of repeated page parts: tab.extract().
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
// Reads repeated rows as plain objects. The host masks secrets in what the page answers, a row's whole text included.
const __extractRows = async (tab, call, given) => {
  if (!tab) throw new ScreenError('unsupported', 'extract is only available on tabs.', true);
  const options = __only('extract options', given, ['rows', 'fields', 'maxRows', 'maxChars']);
  if (typeof options.rows !== 'string' || options.rows.trim() === '')
    throw __locatorProblem('extract needs rows: a CSS selector that matches each row');
  const fields = __extractFields(options.fields);
  const spec = {
    rows: options.rows,
    fields: fields.map(({ selector, get }) => ({ selector, get })),
    maxRows: __extractLimit('maxRows', options.maxRows ?? 50, 200),
    maxChars: __extractLimit('maxChars', options.maxChars ?? 20000, 48000),
  };
  const expression = __EXTRACT_PAGE_FN + '(' + __safeStringify(spec) + ')';
  // Desktop refuses a longer one without naming the reason.
  if (expression.length > 16384) throw __locatorProblem('The selectors of extract are too long');
  const answer = await call('tab_evaluate', { expression });
  const [status, more, total, read] = answer && Array.isArray(answer.result) ? answer.result : [];
  if (status === 'invalid_selector') throw __locatorProblem('extract got an invalid CSS selector');
  const whole = status === 'ok' && answer.truncated !== true && Array.isArray(read) &&
    read.every((row) => Array.isArray(row) && Array.isArray(row[0]) && Array.isArray(row[1]) && typeof row[2] === 'string');
  if (!whole)
    throw new ScreenError('unknown_outcome', 'extract got no whole answer from the page. It only reads, so try again with fewer rows.', false);
  let withheld = 0;
  const rows = read.map(([pieces, values, marks]) => {
    const lines = pieces.map(__normNfc);
    // Masked marks count nothing.
    const counts = /^[a-z]( [a-z])*$/.test(marks) ? marks.split(' ').map((mark) => mark.charCodeAt(0) - 97) : [];
    return Object.fromEntries(fields.map(({ name, get }, index) => {
      const value = typeof values[index] === 'string' ? __normNfc(values[index]) : values[index];
      if (value === null || value === '' || (get !== 'text' && value !== false)) return [name, value];
      // Every piece that had the text must still have it after masking: one alone may lack the word that shows a secret.
      if (value !== false && counts[index] > 0 && lines.filter((line) => line.includes(value)).length >= counts[index]) return [name, value];
      withheld += 1;
      return [name, null];
    }));
  });
  return { rows, total: typeof total === 'number' ? total : null, truncated: more !== false, ...(withheld > 0 ? { withheld } : {}) };
};
