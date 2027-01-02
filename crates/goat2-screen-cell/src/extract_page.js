// Reads rows of the page, read-only. A row's whole text comes with its fields, so the host masks a secret that a
// page spreads over several cells, and the cell keeps only what is still in that text.
// The answer has no names of its own: Desktop masks names like texts.
(function (spec) {
  // The host gets each text as the page has it: it looks for known secrets letter by letter, and some show only at the start
  // of a line. The cell cleans up after the masking.
  const { max, min, abs, round } = Math;
  const q = (e, s) => e.querySelector(s), qa = (e, s) => e.querySelectorAll(s), ga = (e, k) => e.getAttribute(k), tn = (e) => e.tagName;
  const css = (e) => getComputedStyle(e), rect = (e) => e.getBoundingClientRect();
  const raw = (s) => String(s ?? '').toWellFormed(), flat = (s) => s.normalize('NFC').replace(/\s+/g, ' ').trim();
  const part = (s, i, n) => s.slice(i, i + n).replace(/^[\uDC00-\uDFFF]|[\uD800-\uDBFF]$/g, '');
  // What a person typed is no page text. The text around an input or textarea never has it.
  const editor = ['[contenteditable]:not([contenteditable="false"])', '[role="textbox"]', '[role="searchbox"]'].map((k) => k + ':not(input, textarea)').join();
  // false says that a value is left out. A longer one could be part of a secret that no piece of the row has whole.
  const short = (v) => v.length <= 2000 && v;
  const textOf = (e) => (e.closest(editor + ', textarea') || q(e, editor) ? false : short(raw(e.innerText)));
  const linkOf = (e) => {
    const l = e.closest('a[href]') ?? q(e, 'a[href]');
    return l && typeof l.href === 'string' && /^https?:$/.test(l.protocol) && !l.username && !l.password ? short(l.href) : null;
  };
  const labelOf = (e) => { const l = raw(ga(e, 'aria-label') || ga(e, 'alt') || ga(e, 'title')); return l === '' ? null : short(l); };
  const read = (e, g) => (g === 'href' ? linkOf(e) : g === 'label' ? labelOf(e) : textOf(e));
  // A row can have no box of its own (display: contents).
  const isShown = (e) => { const rg = document.createRange(); rg.selectNodeContents(e); return e.getClientRects().length > 0 || rg.getClientRects().length > 0; };
  // Logical 2D table grid (colspan/rowspan within HTML5 row groups) and label-value bulletin formatting.
  const grids = new WeakMap();
  const rowGrid = (tr) => {
    const tb = tn(tr) === 'TR' && tr.closest('table');
    if (!tb) return null;
    let info = grids.get(tb);
    if (!info) {
      const m = new Map(), secs = [tb.tHead, ...tb.tBodies, tb.tFoot].filter(Boolean);
      let sp = 0;
      for (const trs of secs.length ? secs.map((s) => s.rows) : [tb.rows]) {
        const g = [];
        for (let i = 0; i < trs.length; i++) {
          const ln = (g[i] ??= []);
          let c = 0;
          for (const td of trs[i].cells) {
            while (ln[c]) c++;
            const cs = max(1, min(200, td.colSpan || 1));
            const rs = ga(td, 'rowspan') === '0' ? trs.length - i : max(1, min(trs.length - i, td.rowSpan || 1));
            sp |= cs > 1 || rs > 1;
            for (let y = 0; y < rs; y++) for (let x = 0; x < cs; x++) (g[i + y] ??= [])[c + x] = td;
            c += cs;
          }
          m.set(trs[i], ln);
        }
      }
      grids.set(tb, (info = { m, sp }));
    }
    const cs = info.m.get(tr);
    return cs && { cs, sp: info.sp };
  };
  const cellIn = (cs, sel) => {
    const s = sel.trim().replace(/^>\s*/, '');
    let m = /^(?:(td|th)|:is\([^)]+\))(?::(first|last|nth)-(child|of-type)(?:\((\d+)\))?)?(?:(?:\s*>\s*|\s+)([^+~].*))?$/i.exec(s), c, tail;
    if (m) {
      const tg = m[1]?.toUpperCase(), k = m[2]?.toLowerCase(), p = m[3]?.toLowerCase() === 'child' ? cs : tg ? cs.filter((x) => tn(x) === tg) : cs;
      c = k === 'last' ? p.at(-1) : k === 'nth' ? p[+m[4] - 1] : p[0];
      if (c && tg && tn(c) !== tg) c = null;
      tail = m[5];
    } else if ((m = /^((?:(?:td|th)\s*\+\s*)+(?:td|th))(?:(?:\s*>\s*|\s+)(.+))?$/i.exec(s))) {
      const ch = m[1].toUpperCase().split(/\s*\+\s*/), u = cs.filter((x, i) => x && x !== cs[i - 1]);
      c = ch.every((t) => t === ch[0]) ? cs.filter((x) => tn(x) === ch[0])[ch.length - 1]
        : u.find((_, i) => i >= ch.length - 1 && ch.every((t, k) => tn(u[i - ch.length + 1 + k]) === t));
      tail = m[2];
    } else return;
    return c ? (tail ? q(c, tail) : c) : null;
  };
  const fmt = (row, wit) => {
    const rd = (e) => (wit ? raw(e.innerText) : textOf(e)), g = rowGrid(row);
    const u = g ? g.cs.filter((c, i) => c && c !== g.cs[i - 1])
      : tn(row) === 'DL' ? [...row.children].flatMap((c) => (tn(c) === 'DIV' ? [...c.children] : [c])).filter((c) => tn(c) === 'DT' || tn(c) === 'DD') : 0;
    if (!u?.length) return null;
    const kt = g ? 'TH' : 'DT', vt = g ? 'TD' : 'DD', kv = u.some((c, i) => tn(c) === kt && u[i + 1] && tn(u[i + 1]) === vt);
    if (!kv && !g?.sp) return null;
    const out = [];
    for (let i = 0; i < u.length; ) {
      if (kv && tn(u[i]) === kt && u[i + 1] && tn(u[i + 1]) === vt) {
        const k = rd(u[i++]), vs = [];
        if (k === false) return false;
        while (i < u.length && tn(u[i]) === vt) { const v = rd(u[i++]); if (v === false) return false; vs.push(flat(v)); if (g) break; }
        const j = vs.filter(Boolean).join(', ');
        out.push(flat(k) ? flat(k) + ': ' + j : j);
      } else { const t = rd(u[i++]); if (t === false) return false; out.push(flat(t)); }
    }
    const s = out.join(' | ');
    return wit ? [s, u.map((c) => raw(c.innerText)).join(' ')] : short(s);
  };
  const valuesOf = (row) => {
    const g = rowGrid(row);
    return spec.fields.map(({ selector: s, get }) => {
      if (!s) return (get === 'text' ? fmt(row, false) : null) ?? read(row, get);
      let el = g?.sp ? cellIn(g.cs, s) : undefined;
      if (el === undefined) {
        el = q(row, s);
        if (!el && g?.sp) for (const c of new Set(g.cs)) if (c && !row.contains(c) && (el = c.matches(s) ? c : q(c, s))) break;
      }
      return el ? read(el, get) : null;
    });
  };
  const shownRows = () => [...document.querySelectorAll(spec.rows)].filter(isShown);
  try {
    for (const s of [spec.rows, spec.list?.box]) if (s) document.querySelector(s);
    for (const { selector: s } of spec.fields) if (s) document.querySelector(s);
  } catch (_) { return ['invalid_selector']; }
  const readFrom = (shown, from) => {
    const rows = [], enc = new TextEncoder();
    let left = spec.maxChars, room = 48000;
    for (const row of shown.slice(from, from + spec.maxRows)) {
      const vals = valuesOf(row), txs = vals.map((v, i) => (spec.fields[i].get === 'text' && v ? flat(v) : ''));
      const tx = raw(row.innerText), ex = fmt(row, true);
      const forms = ex ? [tx, flat(tx), ...ex.flatMap((s) => [s, flat(s)])] : [tx, flat(tx)];
      let pcs = [];
      for (const f of new Set(forms))
        for (let at = 0; at === 0 || at + 2800 < f.length; at += 800) {
          const p = part(f, at, 3600), ln = flat(p), h = txs.map((v) => v !== '' && ln.includes(v));
          if (h.includes(true)) pcs.push([p, h]);
        }
      const mk = txs.map((_, i) => String.fromCharCode(97 + min(25, pcs.filter(([, h]) => h[i]).length))).join(' ');
      pcs = pcs.map(([p]) => p);
      let ans = [pcs, vals, mk];
      if (enc.encode(JSON.stringify(ans)).length > 48000) ans = [[], vals.map((v, i) => (spec.fields[i].get === 'text' && v ? false : v)), mk];
      left -= ans[1].reduce((n, v) => n + (v || '').length, 0);
      room -= enc.encode(JSON.stringify(ans)).length;
      if (left < 0 || room < 0) break;
      rows.push(ans);
    }
    return ['ok', shown.length > from + rows.length, shown.length, rows];
  };
  if (!spec.list) return readFrom(shownRows(), 0);
  // A list that scrolls. Its rows can change at any time, so the text and links of all rows before a place make a print.
  const { known, print, before, waitMs, expected: exp, box: boxSel, kept, first, drops, dull } = spec.list;
  const up = (e) => e?.parentElement, tc = (e) => e.textContent.trim();
  const lettersOf = (tx) => {
    let a = 5381, b = 52711;
    for (const ch of tx) [a, b] = [(a * 33 ^ ch.codePointAt(0)) | 0, (b * 31 + ch.codePointAt(0)) | 0];
    // Letters, because masks take digits for a part of a secret.
    return [a, b].map((n) => (n >>> 0).toString(26).replace(/\d/g, (k) => 'qrstuvwxyz'[k])).join(' ');
  };
  const printOf = (rs) => lettersOf(rs.map((r) => [r.textContent, ...[r, ...qa(r, 'a[href], img, [aria-label], [title]')].map((e) => [e.href, e.currentSrc, ga(e, 'alt'), ga(e, 'aria-label'), ga(e, 'title')].join(' ')), '\n'].join('\n')).join(''));
  const scrolls = (e) => e.scrollHeight > e.clientHeight + 1 && /auto|scroll/.test(css(e).overflowY);
  const root = document.scrollingElement ?? document.documentElement;
  const isFilled = (r) => tc(r) !== '' || q(r, 'img, svg, video, canvas, input') !== null;
  const boxOf = (r) => { const rg = document.createRange(); rg.selectNodeContents(r); return rect(r.getClientRects().length > 0 ? r : rg); };
  const isPage = (e) => e === document.body || e === document.documentElement;
  const scrollerOf = (sh) => {
    const nm = boxSel ? document.querySelector(boxSel) : null;
    const ins = nm ? sh.filter((e) => nm.contains(e)) : [], rs = ins.length ? ins : sh;
    if (kept && nm && !ins.length) return [[nm, ...qa(nm, '*')].find(scrolls) ?? nm, 'named'];
    const row = rs.findLast(isFilled) ?? rs.at(-1);
    let l = up(row);
    while (l && l !== document.body && !scrolls(l)) l = up(l);
    const oth = l && !isPage(l);
    if (nm && !isPage(nm) && (!row || nm.contains(row)) && !/visible|clip/.test(css(nm).overflowY) &&
      (nm.scrollHeight > nm.clientHeight + 1 || nm.clientHeight <= (oth ? l.clientHeight : innerHeight))) return [nm, 'named'];
    if (oth && nm && nm !== l && nm.contains(l)) return [l, 'named'];
    const early = nm !== null && !isPage(nm) && !nm.contains(row);
    return oth ? [l, 'other', early] : [document.body.scrollTop > 0 ? document.body : root, 'page', early];
  };
  const holderOf = (rs, { iv, sc, inn }) => {
    if (!rs.length) return [sc, false];
    const ar = (a, b) => { let l = up(a); while (l && !l.contains(b)) l = up(l); return l; };
    let l = ar(rs[0], rs.at(-1));
    if (rs.length === 1) {
      if (inn) return [sc, false];
      while (!isPage(l) && l.children.length === 1) l = up(l);
      return [l, true];
    }
    if (isPage(l) && iv.length > 1) l = ar(iv[0].row, iv.at(-1).row);
    if (!isPage(l)) return [l, false];
    const lr = iv.reduce((f, x) => (f && f.box.bottom >= x.box.bottom ? f : x), null)?.row ?? rs.at(-1);
    return [up(lr), true];
  };
  const othersIn = (l, rs) => {
    const own = new Set(rs), hs = new Set([l]), ot = [];
    for (const r of rs) for (let e = up(r); e && !hs.has(e); e = up(e)) hs.add(e);
    const v = (e) => {
      if (own.has(e)) return;
      const box = rect(e);
      if (hs.has(e) || (e.children.length > 0 && box.height < 2)) [...e.children].forEach(v);
      else ot.push({ el: e, box, kind: tn(e) + ' ' + ga(e, 'class') });
    };
    v(l);
    return ot.sort((a, b) => a.box.top - b.box.top);
  };
  const ownersIn = (l, rs, ot) => {
    const io = (e) => { while (up(e) && up(e) !== l) e = up(e); return e; };
    const its = new Map(rs.map((r) => [io(r), r])), wr = rs.length > 1 && its.size === rs.length && !its.has(rs[0]);
    const ord = rs.map((r) => ({ row: r, top: boxOf(r).top })).sort((a, b) => a.top - b.top);
    let at = -1;
    for (const o of ot) {
      while (at + 1 < ord.length && ord[at + 1].top <= o.box.top) at++;
      o.owner = wr ? its.get(io(o.el)) : ord[at]?.row;
    }
    return wr;
  };
  const headings = 'h1, h2, h3, h4, h5, h6, dt, [role="heading"], tr:has(> th):not(:has(> td))';
  const ctrls = 'a[href], button', media = 'img, svg, video, canvas, iframe, input, button, a[href]';
  const whatOf = (e) => tc(e) || [...(e.matches('img') ? [e] : qa(e, 'img'))].map((i) => i.currentSrc).join(' ');
  const isEmpty = (e) => whatOf(e) === '' && !e.matches(media) && q(e, media) === null;
  const besides = (rs, vw) => {
    const [l, loose] = holderOf(rs, vw), al = rs.length === 1 && !vw.inn;
    const ot = othersIn(al ? document.body : l, rs).filter(({ el }) => !al || l.contains(el) || isEmpty(el));
    const wr = ownersIn(l, rs, ot), ks = new Map();
    for (const { el, kind, owner } of ot) {
      if (!owner) continue;
      if (!ks.has(kind)) ks.set(kind, { os: new Set(), ws: new Set() });
      ks.get(kind).os.add(owner);
      ks.get(kind).ws.add(whatOf(el));
    }
    const most = ({ kind, owner }) => owner && (ks.get(kind).os.size - 1) * (wr ? 2 : 1.25) >= rs.length - 1;
    return { ot, loose, wr, ks, most, half: max(vw.us, 20) / 2 };
  };
  const gapsIn = (rs, st, { ot, loose, wr, most, half }) => {
    if (loose && rs.length > 1) return [];
    const bx = rs.map(boxOf);
    return ot.filter((o) => {
      const { el, box } = o;
      if (box.bottom <= st + 1 || box.height <= half || box.width <= half || (wr && o.owner) || most(o)) return false;
      if (!isEmpty(el) || css(el).visibility === 'hidden' || !bx.some((r) => r.top >= box.bottom - 2)) return false;
      return !bx.some((r) => r.top < box.bottom - 2 && r.bottom > box.top + 2 && r.left < box.right - 2 && r.right > box.left + 2);
    });
  };
  const standsIn = (rs, { edge, low, us }, { ot, loose, ks, most, half }, cl) => {
    if (low >= edge - 1) return false;
    const used = new Set();
    const bl = (o) => {
      const { el, kind, owner } = o;
      if (whatOf(el) === '' || rs.length < 2 || !most(o)) return false;
      if (ks.get(kind).ws.size < 2 && !el.matches(ctrls) && !q(el, ctrls)) return false;
      const k = rs.indexOf(owner) + ' ' + kind;
      return !used.has(k) && used.add(k);
    };
    const isH = ({ el, box }) => el.matches(headings) && rs.some((r) => abs(boxOf(r).top - box.bottom) < half);
    let end = low;
    const lf = ot.filter((o) => {
      const { el, box } = o;
      if (box.top >= edge - 1 || box.height < 1 || box.bottom <= low + 2 || cl.includes(o)) return false;
      if ((loose && box.height >= us * 2 && whatOf(el) !== '') || css(el).visibility === 'hidden') return false;
      if (!bl(o) && !isH(o)) return true;
      end = max(end, box.bottom);
      return false;
    });
    return lf.some(({ box }) => (box.top >= low && box.height > half) || min(box.bottom, edge) - (box.top >= end - 2 ? end : low) > half);
  };
  const wordsOf = (r) => lettersOf(flat(raw(r.textContent)));
  const isShorter = (sh) => {
    if (!known || !first.length) return false;
    const now = sh.slice(0, 50).map(wordsOf), th = first.filter((w) => now.includes(w));
    return th.length < first.length - 1 || th.some((w) => now.indexOf(w) < first.indexOf(w));
  };
  const rep = new Set();
  const placeOf = (sh, lossy) => {
    const [sc, kind, early] = scrollerOf(sh), inn = kind !== 'page';
    const rs = inn ? sh.filter((r) => sc.contains(r)) : sh;
    const st = inn ? rect(sc).top + sc.clientTop : 0, h = inn ? sc.clientHeight : innerHeight, edge = st + h;
    const iv = rs.map((row) => ({ row, box: boxOf(row) })).filter(({ box }) => box.bottom > st + 1 && box.top < edge - 1);
    const bx = rs.filter(isFilled).map(boxOf).sort((a, b) => a.bottom - b.bottom);
    let reach = !iv.length && bx.length ? max(edge, bx[0].top) : edge;
    for (const b of bx) { if (b.top - reach > h / 2) break; reach = max(reach, b.bottom); }
    const hs = iv.map(({ box }) => box.height).sort((a, b) => a - b), us = hs[hs.length >> 1] ?? 0;
    const has = (v) => v !== null && v !== '' && (typeof v !== 'string' || flat(v) !== '');
    const seen = new Set(), all = iv.map(({ row }) => valuesOf(row));
    let ld = !sh.length && known > 0;
    for (const [at, { row, box }] of iv.entries()) {
      const vs = all[at];
      if (!vs.some(has)) {
        if (tc(row) === '' ? isFilled(row) || (box.height > us / 2 && box.height < us * 2) : vs.includes('')) ld = true;
        continue;
      }
      const sg = JSON.stringify(vs);
      if (seen.has(sg)) rep.add(sg);
      seen.add(sg);
      if (exp.some((i) => !has(vs[i]))) ld = true;
    }
    if ([...seen].some((s) => rep.has(s))) ld = true;
    const low = max(st, ...iv.map(({ box }) => box.bottom)) - 1;
    let gap = false, emp = [];
    if (rs.length || inn) {
      const vw = { st, edge, low, us, sc, inn, iv }, bs = besides(rs, vw), gs = gapsIn(rs, st, bs);
      gap = gs.length > 0;
      const op = gs.filter(({ kind: k }) => !dull.includes(lettersOf(k)));
      emp = op.filter(({ box }) => box.top < edge - 1).map(({ kind: k }) => lettersOf(k));
      if (standsIn(rs, vw, bs, gs.filter((g) => !op.includes(g)))) ld = true;
      if (lossy) {
        if (emp.length) ld = true;
        reach = min(reach, ...op.map(({ box }) => box.top).filter((x) => x >= edge - 1));
      }
    }
    const blank = before === null && (early || (all.length > 1 && spec.fields.some((_, i) => all.every((v) => v[i] === ''))));
    // Not named top: the host takes that for the window and refuses the script.
    const off = sc.scrollTop;
    return { below: round(reach - edge), h, inn, off: round(off), room: sc.scrollHeight - sc.clientHeight - off > 1,
      ahead: bx.length > 0 && bx.at(-1).bottom > edge + 1, ld, blank, kind, gap, emp };
  };
  const pause = () => new Promise((resolve) => setTimeout(resolve, 60));
  return (async () => {
    const end = performance.now() + waitMs;
    let was;
    for (;;) {
      const sh = shownRows(), gone = drops || isShorter(sh), pl = placeOf(sh, before === null || gone);
      const same = !known || (sh.length >= known && printOf(sh.slice(0, known)) === print);
      const moved = before !== null && pl.off !== before && pl.ahead;
      if (performance.now() >= end || (pl.off === was && !pl.ld && !pl.blank && (!same || sh.length > known || moved))) {
        const from = same ? known : 0, got = readFrom(sh, from);
        const { below, h, inn, off, room, ld, kind, gap, emp } = pl;
        // The break keeps Desktop from masking the rest after a row that ends in "password=".
        return [...got, '\n', [below, h, inn, off, room, ld, kind, gap, gone, emp.slice(0, 9), sh.slice(0, 3).map(wordsOf)], from, printOf(sh.slice(0, from + got[3].length))];
      }
      was = pl.off;
      await pause();
    }
  })();
})
