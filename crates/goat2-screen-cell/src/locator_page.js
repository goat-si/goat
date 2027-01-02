// Finds the elements a locator chain names, read-only, inside the page. compileLin is the cell's
// linear regular expression matcher, or null when no step has a pattern, and boxOf is __elementBox or null. The chain starts from
// [document], and the evaluate guard treats a list holding document as document itself (so
// a[0].cookie stays refused). Never index into nodes: use slice and destructuring.
(function (spec, compileLin, boxOf) {
  const norm = (s) => {
    const raw = String(s ?? '');
    const nfc = typeof raw.normalize === 'function' ? raw.normalize('NFC') : raw;
    return nfc.replace(/\s+/g, ' ').trim();
  };
  const rawText = (el) => String(el.innerText ?? el.textContent ?? '');
  const textOf = (el) => norm(rawText(el));
  // What leaves the page goes as the page has it and once more on one line: the host finds some secrets only in one of the two.
  // The break after each keeps Desktop from reading one into the other, or into the next answer. The host refuses a reply
  // over 64 KB.
  const formsOf = (text) => {
    const own = text.toWellFormed();
    const fits = (forms) => new TextEncoder().encode(JSON.stringify(forms)).length <= 60000;
    const both = [own, '\n', norm(own), '\n'];
    if (own !== both[2] && fits(both)) return both;
    // The lines still tell a header. Only the indentation goes, which a long text can be full of.
    return [fits([own]) ? own : own.replace(/([\r\n])\s+/g, '$1'), '\n'];
  };
  const isRegex = (v) => v !== null && typeof v === 'object' && v.__goatRegex === true && typeof v.source === 'string';
  const regexCache = new Map();
  const matchVal = (candidate, wanted, exact) => {
    const got = norm(candidate);
    if (isRegex(wanted)) {
      const key = wanted.source + '\u0000' + (wanted.flags || '');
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
  // As the host resolves a selector: open shadow roots and frames of the page's own origin only count
  // when the page itself has no match.
  const queryAll = (root, selector) => {
    const found = Array.from(root.querySelectorAll(selector));
    if (found.length > 0 || root !== document) return found;
    for (const el of collectAll(root)) {
      let inner = el.shadowRoot;
      try { inner = inner || el.contentDocument; } catch (_) {}
      if (inner) found.push(...inner.querySelectorAll(selector));
    }
    return found;
  };
  // The same names as in observe().
  const rolesOfTags = new Map(('button:button textarea:textbox li:listitem tr:row td:cell th:columnheader main:main nav:navigation dialog:dialog ' +
    'img:img table:table fieldset:group figure:figure ul:list ol:list article:article section:region form:form aside:complementary ' +
    'header:banner footer:contentinfo canvas:canvas p:paragraph').split(' ').map((pair) => pair.split(':')));
  const implicitRole = (el) => {
    const explicit = el.getAttribute && el.getAttribute('role');
    if (explicit && explicit.trim()) return explicit.trim().split(/\s+/)[0].toLowerCase();
    const tag = (el.tagName || '').toLowerCase();
    const isEditor = /^(p|section|article)$/.test(tag) && /^(true)?$/.test(el.getAttribute('contenteditable') ?? 'no');
    if (rolesOfTags.has(tag) && !isEditor) return rolesOfTags.get(tag);
    if (tag === 'a' && el.hasAttribute && el.hasAttribute('href')) return 'link';
    if (tag === 'select') return el.multiple ? 'listbox' : 'combobox';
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
  // The words of the elements an attribute such as aria-labelledby names.
  const wordsOf = (el, attribute) => {
    const ids = el.getAttribute && el.getAttribute(attribute);
    if (!ids || !ids.trim()) return '';
    const parts = ids.trim().split(/\s+/).map((id) => {
      const ref = lookupById(el, id);
      return ref ? textOf(ref) : '';
    }).filter(Boolean);
    return norm(parts.join(' '));
  };
  const captions = new Map([['fieldset', 'legend'], ['table', 'caption'], ['figure', 'figcaption'], ['svg', 'title']]);
  const captionOf = (el, tag) => {
    const caption = captions.has(tag) ? el.querySelector(':scope > ' + captions.get(tag)) : null;
    return caption ? textOf(caption) : '';
  };
  const fieldNameOf = (el, tag) => {
    if (tag !== 'input' && tag !== 'textarea') return '';
    const t = tag === 'input' ? (el.getAttribute('type') || 'text').toLowerCase() : '';
    const alt = t === 'image' ? el.getAttribute('alt') : '';
    if (alt) return norm(alt);
    if ((t === 'button' || t === 'submit' || t === 'reset') && el.value) return norm(el.value);
    return norm(el.getAttribute('placeholder'));
  };
  const accessibleName = (el) => {
    const ariaLabel = el.getAttribute && el.getAttribute('aria-label');
    if (ariaLabel && ariaLabel.trim()) return norm(ariaLabel);
    const labelled = wordsOf(el, 'aria-labelledby') || (el.labels ? norm(Array.from(el.labels).map(textOf).filter(Boolean).join(' ')) : '');
    if (labelled) return labelled;
    const tag = (el.tagName || '').toLowerCase();
    const own = captionOf(el, tag) || fieldNameOf(el, tag);
    if (own) return own;
    const attribute = (name) => norm(el.getAttribute && el.getAttribute(name));
    return attribute('alt') || textOf(el) || attribute('title') || wordsOf(el, 'aria-describedby');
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
        try { found = queryAll(root, step.selector); }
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
          const joined = labelledBy.trim().split(/\s+/).map((id) => lookupById(el, id)).filter(Boolean).map(textOf).join(' ');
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
  if (nodes.length > 1) {
    // A name is whole or left out: the host cannot recognise half a secret, and a field's words were typed.
    const boxes = '[role="textbox"], [role="searchbox"]';
    const nameOf = (el) => {
      const name = el.isContentEditable || el.matches(boxes) || el.querySelector('input, textarea, [contenteditable], ' + boxes) ? '' : accessibleName(el);
      if (name === '' || name.length > 80) return [];
      const joined = (els) => Array.from(els || []).filter(Boolean).map(rawText).join('\n');
      const named = (key) => joined((el.getAttribute(key) || '').trim().split(/\s+/).map((id) => lookupById(el, id)));
      const sources = [rawText(el), joined(el.labels), named('aria-labelledby'), named('aria-describedby'),
        joined(el.querySelectorAll(':scope > legend, :scope > caption, :scope > figcaption, :scope > title')),
        ...['aria-label', 'alt', 'title', 'placeholder', 'value'].map((key) => el.getAttribute(key) || '')];
      const own = sources.find((source) => norm(source) === name);
      return own === undefined ? [] : formsOf(own);
    };
    const candidates = nodes.slice(0, 5).map((el) => ({ role: implicitRole(el) || el.tagName.toLowerCase(), name: nameOf(el) }));
    return { status: 'ambiguous', count: nodes.length, candidates };
  }
  const [only] = nodes;
  if (spec.mode === 'text') return { status: 'ok', text: formsOf(rawText(only)) };
  if (spec.mode === 'box') return only.ownerDocument === document ? boxOf(only, isVisibleEl) : { status: 'unreachable' };
  const sel = uniqueSelector(only);
  return sel ? { status: 'ok', selector: sel } : { status: 'unreachable' };
})
