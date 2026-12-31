// Reads rows of the page, read-only. A row's whole text comes with its fields, so the host masks a secret that a
// page spreads over several cells, and the cell keeps only what is still in that text.
// The answer has no names of its own: Desktop masks names like texts.
(function (spec) {
  // The host gets each text as the page has it: it looks for known secrets letter by letter, and some show only at the start
  // of a line. The cell cleans up after the masking.
  const raw = (s) => String(s ?? '').toWellFormed();
  const flat = (s) => s.normalize('NFC').replace(/\s+/g, ' ').trim();
  const part = (s, from, length) => s.slice(from, from + length).replace(/^[\uDC00-\uDFFF]|[\uD800-\uDBFF]$/g, '');
  // What a person typed is no page text. The text around an input or textarea never has it.
  const editor = ['[contenteditable]:not([contenteditable="false"])', '[role="textbox"]', '[role="searchbox"]']
    .map((kind) => kind + ':not(input, textarea)').join();
  // false says that a value is left out. A longer one could be part of a secret that no piece of the row has whole.
  const short = (value) => value.length <= 2000 && value;
  const textOf = (el) => (el.closest(editor + ', textarea') || el.querySelector(editor) ? false : short(raw(el.innerText)));
  const linkOf = (el) => {
    const link = el.closest('a[href]') ?? el.querySelector('a[href]');
    if (!link || typeof link.href !== 'string' || !/^https?:$/.test(link.protocol) || link.username || link.password) return null;
    return short(link.href);
  };
  const labelOf = (el) => {
    const label = raw(el.getAttribute('aria-label') || el.getAttribute('alt') || el.getAttribute('title'));
    return label === '' ? null : short(label);
  };
  const read = (el, get) => (get === 'href' ? linkOf(el) : get === 'label' ? labelOf(el) : textOf(el));
  // A row can have no box of its own (display: contents).
  const isShown = (el) => {
    const inside = document.createRange();
    inside.selectNodeContents(el);
    return el.getClientRects().length > 0 || inside.getClientRects().length > 0;
  };
  // How far the last row ends below what is shown of its list, and how high that part is.
  const placeOf = (el) => {
    const inside = document.createRange();
    inside.selectNodeContents(el);
    const { bottom } = (el.getClientRects().length > 0 ? el : inside).getBoundingClientRect();
    let list = el.parentElement;
    while (list && list !== document.body && !(list.scrollHeight > list.clientHeight + 1 && /auto|scroll/.test(getComputedStyle(list).overflowY))) list = list.parentElement;
    const inner = Boolean(list) && list !== document.body && list !== document.documentElement;
    const box = inner ? list.getBoundingClientRect() : { top: 0, bottom: innerHeight };
    return [Math.round(bottom - Math.min(innerHeight, box.bottom)), Math.round(Math.min(innerHeight, box.bottom) - Math.max(0, box.top)), inner];
  };
  let found;
  try {
    found = Array.from(document.querySelectorAll(spec.rows));
    for (const { selector } of spec.fields) if (selector) document.querySelector(selector);
  } catch (_) { return ['invalid_selector']; }
  const shown = found.filter(isShown);
  const rows = [];
  const bytes = new TextEncoder();
  let left = spec.maxChars;
  // Desktop refuses an answer over 64,000 bytes, and masks can make it longer.
  let room = 48000;
  for (const row of shown.slice(spec.from, spec.from + spec.maxRows)) {
    const values = spec.fields.map(({ selector, get }) => {
      const el = selector ? row.querySelector(selector) : row;
      return el ? read(el, get) : null;
    });
    const texts = values.map((value, index) => (spec.fields[index].get === 'text' && value ? flat(value) : ''));
    // Desktop cuts a text over 4096 characters. Pieces overlap, so what stands up to 800 characters before or after a value is
    // in a piece with it. Other secrets show only on one line, so the text goes a second time without breaks.
    const text = raw(row.innerText);
    let pieces = [];
    for (const form of new Set([text, flat(text)]))
      for (let at = 0; at === 0 || at + 2800 < form.length; at += 800) {
        const piece = part(form, at, 3600);
        const line = flat(piece);
        const held = texts.map((value) => value !== '' && line.includes(value));
        if (held.includes(true)) pieces.push([piece, held]);
      }
    // For each field how many pieces have its value, as single letters: masks take digits or a word for part of a secret.
    const marks = texts.map((_, index) => String.fromCharCode(97 + Math.min(25, pieces.filter(([, held]) => held[index]).length))).join(' ');
    pieces = pieces.map(([piece]) => piece);
    let answer = [pieces, values, marks];
    // A row that no answer has room for keeps its place, without its texts.
    if (bytes.encode(JSON.stringify(answer)).length > 48000)
      answer = [[], values.map((value, index) => (spec.fields[index].get === 'text' && value ? false : value)), marks];
    left -= answer[1].reduce((sum, value) => sum + (value || '').length, 0);
    room -= bytes.encode(JSON.stringify(answer)).length;
    // Half a row is worse than none.
    if (left < 0 || room < 0) break;
    rows.push(answer);
  }
  return ['ok', shown.length > spec.from + rows.length, shown.length, rows, shown.length > 0 ? placeOf(shown[shown.length - 1]) : []];
})
