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
  const valuesOf = (row) => spec.fields.map(({ selector, get }) => {
    const el = selector ? row.querySelector(selector) : row;
    return el ? read(el, get) : null;
  });
  const shownRows = () => Array.from(document.querySelectorAll(spec.rows)).filter(isShown);
  try {
    for (const selector of [spec.rows, spec.list?.box]) if (selector) document.querySelector(selector);
    for (const { selector } of spec.fields) if (selector) document.querySelector(selector);
  } catch (_) { return ['invalid_selector']; }
  const readFrom = (shown, from) => {
    const rows = [];
    const bytes = new TextEncoder();
    let left = spec.maxChars;
    // Desktop refuses an answer over 64,000 bytes, and masks can make it longer.
    let room = 48000;
    for (const row of shown.slice(from, from + spec.maxRows)) {
      const values = valuesOf(row);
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
  const { known, print, before, waitMs, expected, box: boxSelector } = spec.list;
  const printOf = (rows) => {
    let [a, b] = [5381, 52711];
    for (const row of rows) {
      const links = [row, ...row.querySelectorAll('a[href], img, [aria-label], [title]')]
        .map((el) => [el.href, el.currentSrc, ...['alt', 'aria-label', 'title'].map((key) => el.getAttribute(key))].join(' '));
      for (const char of [row.textContent, ...links, '\n'].join('\n')) [a, b] = [(a * 33 ^ char.codePointAt(0)) | 0, (b * 31 + char.codePointAt(0)) | 0];
    }
    // Letters, because masks take digits for a part of a secret.
    return [a, b].map((n) => (n >>> 0).toString(26).replace(/\d/g, (digit) => 'qrstuvwxyz'[digit])).join(' ');
  };
  const scrolls = (el) => el.scrollHeight > el.clientHeight + 1 && /auto|scroll/.test(getComputedStyle(el).overflowY);
  const root = document.scrollingElement ?? document.documentElement;
  const isFilled = (row) => row.textContent.trim() !== '' || row.querySelector('img, svg, video, canvas, input') !== null;
  const boxOf = (row) => {
    const inside = document.createRange();
    inside.selectNodeContents(row);
    return (row.getClientRects().length > 0 ? row : inside).getBoundingClientRect();
  };
  const isPage = (el) => el === document.body || el === document.documentElement;
  const scrollerOf = (rows) => {
    // The same selector can match things outside the named element, such as a footer.
    const named = boxSelector ? document.querySelector(boxSelector) : null;
    const row = rows.findLast((el) => named?.contains(el)) ?? rows.at(-1);
    let list = row?.parentElement;
    while (list && list !== document.body && !scrolls(list)) list = list.parentElement;
    const other = list && !isPage(list);
    // A named element that is taller than the view and has no room in it does not scroll, such as the frame of a wide table.
    // A smaller one can have all its rows in view.
    if (named && !isPage(named) && (!row || named.contains(row)) && !/visible|clip/.test(getComputedStyle(named).overflowY) &&
      (named.scrollHeight > named.clientHeight + 1 || named.clientHeight <= (other ? list.clientHeight : innerHeight))) return [named, 'named'];
    // The rows of the named element can still come.
    const early = named !== null && !isPage(named) && !named.contains(row);
    return other ? [list, 'other', early] : [document.body.scrollTop > 0 ? document.body : root, 'page', early];
  };
  // The element that holds the rows, and whether what follows them in it can be something else, such as the footer of the page.
  const holderOf = (rows, inView, { scroller, inner }) => {
    if (rows.length === 0) return [scroller, false];
    const around = (first, last) => {
      let list = first.parentElement;
      while (list && !list.contains(last)) list = list.parentElement;
      return list;
    };
    let list = around(rows[0], rows.at(-1));
    if (rows.length === 1) {
      if (inner) return [scroller, false];
      while (!isPage(list) && list.children.length === 1) list = list.parentElement;
      return [list, true];
    }
    if (isPage(list) && inView.length > 1) list = around(inView[0].row, inView.at(-1).row);
    if (!isPage(list)) return [list, false];
    const lowest = inView.reduce((found, item) => (found && found.box.bottom >= item.box.bottom ? found : item), null)?.row ?? rows.at(-1);
    return [lowest.parentElement, true];
  };
  // All that is no row in the list. An element that starts above the place and ends below it counts by its parts.
  const othersIn = (list, own, low) => {
    const holders = new Set([list]);
    for (const row of own) for (let el = row.parentElement; el && !holders.has(el); el = el.parentElement) holders.add(el);
    const others = [];
    const visit = (el) => {
      if (own.has(el)) return;
      const box = el.getBoundingClientRect();
      if (holders.has(el) || (el.children.length > 0 && (box.height < 2 || (box.top < low && box.bottom > low + 2)))) Array.from(el.children).forEach(visit);
      else others.push({ el, box, kind: el.tagName + ' ' + el.getAttribute('class'), words: el.textContent.trim() !== '' });
    };
    visit(list);
    return others;
  };
  // When each row has a wrapper of its own in the list, all in the wrapper belongs to the row.
  const itemsOf = (list, rows) => {
    const items = new Set(rows.map((row) => {
      let item = row;
      while (item.parentElement && item.parentElement !== list) item = item.parentElement;
      return item;
    }));
    return rows.length > 1 && items.size === rows.length ? items : new Set(rows);
  };
  const headings = 'h1, h2, h3, h4, h5, h6, dt, [role="heading"], tr:has(> th):not(:has(> td))';
  // Whether something stands in the place of rows below the last one in view. Placeholders have no common form: each can have a
  // wrapper, one can stand for many rows, some have words, and they can come before the rows in the document. So all that is no row
  // counts, by where it shows, except what surely belongs to a row.
  const standsIn = (rows, inView, view) => {
    const { start, edge, usual, inner } = view;
    if ((rows.length === 0 && !inner) || view.low >= edge - 1) return false;
    const [list, loose] = holderOf(rows, inView, view);
    const items = itemsOf(list, rows);
    const ends = Array.from(items, (item) => boxOf(item)).filter((box) => box.top < edge - 1).map((box) => box.bottom);
    const low = Math.max(view.low, ...ends.map((bottom) => bottom - 1));
    const others = othersIn(list, items, low);
    // A line below each title, the last one included.
    const lines = new Map();
    for (const { box, kind, words } of others) if (words && box.bottom > start && box.top < low) lines.set(kind, (lines.get(kind) ?? 0) + 1);
    const half = Math.max(usual, 20) / 2;
    const isLine = (kind) => inView.length > 1 && lines.get(kind) >= inView.length - 1 && lines.delete(kind);
    const isHeading = (el, box) => el.matches(headings) && rows.some((row) => Math.abs(boxOf(row).top - box.bottom) < half);
    const shows = ({ el, box }) => box.top < edge - 1 && box.height >= 1 && box.bottom > low + 2 && !(loose && box.height >= usual * 2) &&
      getComputedStyle(el).visibility !== 'hidden';
    let end = low;
    const left = others.filter(shows).filter(({ el, box, kind, words }) => {
      if (!words || !(isLine(kind) || isHeading(el, box))) return true;
      end = Math.max(end, box.bottom);
      return false;
    });
    // Short ones count by how far they reach together.
    return left.some(({ box }) => (box.top >= low && box.height > half) || Math.min(box.bottom, edge) - end > half);
  };
  const repeated = new Set();
  const placeOf = (shown) => {
    const [scroller, kind, early] = scrollerOf(shown.some(isFilled) ? shown.filter(isFilled) : shown);
    const inner = kind !== 'page';
    const rows = inner ? shown.filter((row) => scroller.contains(row)) : shown;
    const start = inner ? scroller.getBoundingClientRect().top + scroller.clientTop : 0;
    const height = inner ? scroller.clientHeight : innerHeight;
    const edge = start + height;
    const inView = rows.map((row) => ({ row, box: boxOf(row) })).filter(({ box }) => box.bottom > start + 1 && box.top < edge - 1);
    const boxes = rows.filter(isFilled).map(boxOf).sort((a, b) => a.bottom - b.bottom);
    // How far the rows go on below the edge. After a gap the rows between can be missing, as above the last row of a table that
    // shows a part of its rows. A list that starts below the edge has none there.
    let reach = inView.length === 0 && boxes.length > 0 ? Math.max(edge, boxes[0].top) : edge;
    for (const box of boxes) {
      if (box.top - reach > height / 2) break;
      reach = Math.max(reach, box.bottom);
    }
    // Rows in view that are still loading: the fields asked for are empty, or lack what every row before had, or are the same as
    // in another row. An empty row of another height is a spacer.
    const heights = inView.map(({ box }) => box.height).sort((a, b) => a - b);
    const usual = heights[Math.floor(heights.length / 2)] ?? 0;
    const has = (value) => value !== null && value !== '' && (typeof value !== 'string' || flat(value) !== '');
    const seen = new Set();
    const all = inView.map(({ row }) => valuesOf(row));
    // No row is left of a list that had some: all of them are drawn again.
    let loading = shown.length === 0 && known > 0;
    for (const [at, { row, box }] of inView.entries()) {
      const values = all[at];
      if (!values.some(has)) {
        const sized = box.height > usual / 2 && box.height < usual * 2;
        // A heading between the rows has words and none of the fields.
        if (row.textContent.trim() === '' ? isFilled(row) || sized : values.includes('')) loading = true;
        continue;
      }
      const sign = JSON.stringify(values);
      if (seen.has(sign)) repeated.add(sign);
      seen.add(sign);
      if (expected.some((index) => !has(values[index]))) loading = true;
    }
    if (Array.from(seen).some((sign) => repeated.has(sign))) loading = true;
    const low = Math.max(start, ...inView.map(({ box }) => box.bottom)) - 1;
    if (!loading) loading = standsIn(rows, inView, { start, edge, low, usual, scroller, inner });
    // A field that is empty in every row can be one that loads later. Waited for once, because it can be really empty.
    const blank = before === null && (early || (all.length > 1 && spec.fields.some((_, index) => all.every((values) => values[index] === ''))));
    // Not named top: the host takes that for the window and refuses the script.
    const offset = scroller.scrollTop;
    return { below: Math.round(reach - edge), height, inner, offset: Math.round(offset), room: scroller.scrollHeight - scroller.clientHeight - offset > 1,
      ahead: boxes.length > 0 && boxes.at(-1).bottom > edge + 1, loading, blank, kind };
  };
  const pause = () => new Promise((resolve) => setTimeout(resolve, 60));
  return (async () => {
    const end = performance.now() + waitMs;
    let was;
    for (;;) {
      const shown = shownRows();
      const place = placeOf(shown);
      const same = known === 0 || (shown.length >= known && printOf(shown.slice(0, known)) === print);
      const changed = !same || shown.length > known;
      // Rows below the edge are read already. Without them, rows may still come.
      const moved = before !== null && place.offset !== before && place.ahead;
      if (performance.now() >= end || (place.offset === was && !place.loading && !place.blank && (changed || moved))) {
        const from = same ? known : 0;
        const read = readFrom(shown, from);
        const { below, height, inner, offset, room, loading, kind } = place;
        // The break keeps Desktop from masking the rest after a row that ends in "password=".
        return [...read, '\n', [below, height, inner, offset, room, loading, kind], from, printOf(shown.slice(0, from + read[3].length))];
      }
      was = place.offset;
      await pause();
    }
  })();
})
