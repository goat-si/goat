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
  const shownRows = () => Array.from(document.querySelectorAll(spec.rows)).filter(isShown);
  try {
    document.querySelector(spec.rows);
    for (const { selector } of spec.fields) if (selector) document.querySelector(selector);
  } catch (_) { return ['invalid_selector']; }
  const readFrom = (shown, from) => {
    const rows = [];
    const bytes = new TextEncoder();
    let left = spec.maxChars;
    // Desktop refuses an answer over 64,000 bytes, and masks can make it longer.
    let room = 48000;
    for (const row of shown.slice(from, from + spec.maxRows)) {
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
    return ['ok', shown.length > from + rows.length, shown.length, rows];
  };
  if (!spec.list) return readFrom(shownRows(), 0);
  // A list that scrolls. Its rows can change at any time, so the text and links of all rows before a place make a print.
  const { known, print, before, waitMs } = spec.list;
  const printOf = (rows) => {
    let [a, b] = [5381, 52711];
    for (const row of rows) {
      const links = Array.from(row.querySelectorAll('a[href], img'), (el) => (el.href ?? el.currentSrc) + el.getAttribute('alt'));
      for (const char of [row.textContent, ...links, '\n'].join('\n')) [a, b] = [(a * 33 ^ char.codePointAt(0)) | 0, (b * 31 + char.codePointAt(0)) | 0];
    }
    // Letters, because masks take digits for a part of a secret.
    return [a, b].map((n) => (n >>> 0).toString(26).replace(/\d/g, (digit) => 'qrstuvwxyz'[digit])).join(' ');
  };
  const scrolls = (el) => el.scrollHeight > el.clientHeight + 1 && /auto|scroll/.test(getComputedStyle(el).overflowY);
  const root = document.scrollingElement ?? document.documentElement;
  const placeOf = (shown) => {
    // A spacer row holds the room of rows that are not there.
    const last = shown.findLast((row) => row.textContent.trim() !== '' || row.querySelector('img, svg, video, canvas, input')) ?? shown.at(-1);
    let list = last?.parentElement;
    while (list && list !== document.body && !scrolls(list)) list = list.parentElement;
    const inner = Boolean(list) && list !== document.body && list !== document.documentElement;
    const scroller = inner ? list : document.body.scrollTop > 0 ? document.body : root;
    const bottom = inner ? list.getBoundingClientRect().top + list.clientTop + list.clientHeight : innerHeight;
    const inside = document.createRange();
    if (last) inside.selectNodeContents(last);
    const box = (last?.getClientRects().length > 0 ? last : inside).getBoundingClientRect();
    // Not named top: the host takes that for the window and refuses the script.
    const offset = scroller.scrollTop;
    return { below: last ? Math.round(box.bottom - bottom) : 0, height: inner ? list.clientHeight : innerHeight, inner, offset: Math.round(offset),
      room: scroller.scrollHeight - scroller.clientHeight - offset > 1 };
  };
  const pause = () => new Promise((resolve) => setTimeout(resolve, 60));
  return (async () => {
    const end = performance.now() + waitMs;
    let was;
    for (;;) {
      const shown = shownRows();
      const place = placeOf(shown);
      const same = shown.length >= known && printOf(shown.slice(0, known)) === print;
      const changed = !same || shown.length > known;
      // Rows below the edge are read already. Without them, rows may still come.
      const moved = before !== null && place.offset !== before && place.below > 0;
      if (performance.now() >= end || (place.offset === was && (changed || moved))) {
        const from = same ? known : 0;
        const read = readFrom(shown, from);
        const { below, height, inner, offset, room } = place;
        return [...read, [below, height, inner, offset, room], from, printOf(shown.slice(0, from + read[3].length))];
      }
      was = place.offset;
      await pause();
    }
  })();
})
