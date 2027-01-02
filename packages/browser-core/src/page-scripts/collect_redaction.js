(function(fullPage) {
  try {
    const fields = [], texts = [], opaque = [];
    const encoder = new TextEncoder(), limit = 256 * 1024;
    let used = 0, overflow = false;
    const topWindow = window, topDocument = document;
    const rectOf = Element.prototype.getBoundingClientRect;
    const rangeRects = Range.prototype.getClientRects;
    const attr = Element.prototype.getAttribute;
    const tracker = globalThis.__goat2_sensitive_tracker__ || null;
    if (tracker && typeof tracker.ensureDocument === 'function') {
      try { tracker.ensureDocument(topDocument); } catch (_) {}
    }
    const inputValDesc = typeof HTMLInputElement !== 'undefined' ? Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value') : null;
    const textareaValDesc = typeof HTMLTextAreaElement !== 'undefined' ? Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value') : null;
    function readNativeVal(el, tag) {
      try {
        if (tracker && typeof tracker.readInputValue === 'function' && (tag === 'INPUT' || tag === 'TEXTAREA')) return tracker.readInputValue(el);
        if (tag === 'INPUT' && inputValDesc && typeof inputValDesc.get === 'function') return String(inputValDesc.get.call(el) || '');
        if (tag === 'TEXTAREA' && textareaValDesc && typeof textareaValDesc.get === 'function') return String(textareaValDesc.get.call(el) || '');
        return String(el.value || '');
      } catch (_) { return ''; }
    }
    // map: where a box of the document being walked is drawn on the top page, as {x, y, sx, sy}.
    function rectangles(list, map, clip) {
      const result = [];
      for (const r of list) {
        if (![r.left, r.top, r.width, r.height].every(Number.isFinite)) throw Error('invalid rect');
        const left = Math.max(r.left * map.sx + map.x, clip.x), top = Math.max(r.top * map.sy + map.y, clip.y);
        const right = Math.min((r.left + r.width) * map.sx + map.x, clip.x + clip.width);
        const bottom = Math.min((r.top + r.height) * map.sy + map.y, clip.y + clip.height);
        if (right > left && bottom > top) result.push({x:left, y:top, width:right-left, height:bottom-top});
      }
      return result;
    }
    function labels(el) {
      const out = [], root = el.getRootNode();
      for (const id of (attr.call(el, 'aria-labelledby') || '').trim().split(/\s+/)) {
        const label = id && root.getElementById && root.getElementById(id);
        if (label && label.textContent) out.push(label.textContent.trim());
      }
      if (el.labels) for (const label of el.labels) if (label.textContent) out.push(label.textContent.trim());
      const wrapping = el.closest('label');
      if (wrapping && wrapping.textContent) out.push(wrapping.textContent.trim());
      return [...new Set(out.filter(Boolean))];
    }
    // The content box of an iframe and its plain scale, or null when it may be turned, skewed, mirrored or in 3D.
    function contentBox(frame, view) {
      const set = (value) => value !== undefined && value !== '' && value !== 'none';
      let knownX = Number(frame.currentCSSZoom) || 1, knownY = knownX;
      for (let el = frame; el;) {
        const style = view.getComputedStyle(el);
        if (set(style.rotate) || set(style.offsetPath)) return null;
        if (set(style.translate) && style.translate.split(' ').length > 2) return null;
        if (set(style.scale) && (style.scale.split(' ').length > 2 || style.scale.split(' ').some(part => !(parseFloat(part) > 0)))) return null;
        if (set(style.scale)) {
          const parts = style.scale.split(' ').map(parseFloat);
          knownX *= parts[0]; knownY *= parts.length > 1 ? parts[1] : parts[0];
        }
        if (set(style.transform)) {
          const m = new DOMMatrix(style.transform);
          if (!m.is2D || Math.abs(m.b) > 1e-6 || Math.abs(m.c) > 1e-6 || !(m.a > 0) || !(m.d > 0)) return null;
          knownX *= m.a; knownY *= m.d;
        }
        const parent = el.assignedSlot || el.parentNode;
        el = parent && parent.nodeType === 11 ? parent.host : parent && parent.nodeType === 1 ? parent : null;
      }
      const style = view.getComputedStyle(frame), px = (value) => parseFloat(value) || 0, r = rectOf.call(frame);
      const edges = {left:px(style.borderLeftWidth)+px(style.paddingLeft), right:px(style.borderRightWidth)+px(style.paddingRight), top:px(style.borderTopWidth)+px(style.paddingTop), bottom:px(style.borderBottomWidth)+px(style.paddingBottom)};
      const whole = style.boxSizing === 'border-box';
      const width = px(style.width) - (whole ? edges.left + edges.right : 0), height = px(style.height) - (whole ? edges.top + edges.bottom : 0);
      const fullWidth = width + edges.left + edges.right, fullHeight = height + edges.top + edges.bottom;
      if (!(width > 0) || !(height > 0) || Math.abs(fullWidth - frame.offsetWidth) > 1 || Math.abs(fullHeight - frame.offsetHeight) > 1) return null;
      const sx = r.width / fullWidth, sy = r.height / fullHeight;
      if (!(sx > 0) || !(sy > 0) || !Number.isFinite(sx) || !Number.isFinite(sy)) return null;
      // A closed shadow root or an SVG may draw the frame through elements not seen here, which may also turn it.
      // The limit is how far a box inside could be off. Layout itself is exact to 1/64 px.
      if (Math.abs(r.width - fullWidth * knownX) > 0.1 || Math.abs(r.height - fullHeight * knownY) > 0.1) return null;
      const inside = frame.contentWindow;
      if ((Math.abs(sx - 1) > 1e-3 || Math.abs(sy - 1) > 1e-3) && (Math.abs(inside.innerWidth - width) > 1 || Math.abs(inside.innerHeight - height) > 1)) return null;
      return {left:r.left + edges.left * sx, top:r.top + edges.top * sy, width:width * sx, height:height * sy, sx, sy};
    }
    // The element that styles a text: its parent, or the host of the shadow root it sits in directly.
    function textOwner(text) { return text.parentElement || (text.parentNode && text.parentNode.host) || null; }
    // The outermost element of an editable text, or one drawn as a text field.
    function isEditable(n, tag) {
      if (n.isContentEditable && !(n.parentElement && n.parentElement.isContentEditable)) return true;
      return !/^(INPUT|TEXTAREA|SELECT)$/.test(tag) && attr.call(n, 'role') === 'textbox';
    }
    function recordSensitive(n, boxes) {
      if (!boxes.length) return;
      const dataSensitive = attr.call(n, 'data-sensitive');
      if (dataSensitive !== null && dataSensitive.toLowerCase() !== 'false') opaque.push({reason:'data-sensitive', rect:boxes[0]});
    }
    function walk(root, doc, map, clip) {
      const walker = doc.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
      let n = walker.nextNode();
      while (n) {
        if (n.nodeType === 1) {
          const tag = n.tagName.toUpperCase();
          const style = doc.defaultView.getComputedStyle(n);
          const visible = style.display !== 'none' && style.visibility !== 'hidden' && style.visibility !== 'collapse' && Number(style.opacity) !== 0;
          const boxes = visible ? rectangles([rectOf.call(n)], map, clip) : [];
          recordSensitive(n, boxes);
          if (boxes.length && (tag === 'IFRAME' || tag === 'FRAME' || tag === 'EMBED' || tag === 'OBJECT')) {
            let child = null;
            if (tag === 'IFRAME' || tag === 'FRAME') {
              try { child = n.contentDocument; if (child) void child.documentElement; } catch (_) { child = null; }
            }
            // Boxes inside are mapped through a plain scale. Any other transform keeps the whole frame masked.
            let box = null;
            if (child && child.defaultView) try { box = contentBox(n, doc.defaultView); } catch (_) { box = null; }
            if (box) {
              const [inner] = rectangles([box], map, boxes[0]);
              if (inner) walk(child, child, {x:map.x+box.left*map.sx, y:map.y+box.top*map.sy, sx:map.sx*box.sx, sy:map.sy*box.sy}, inner);
            } else opaque.push({reason:tag.toLowerCase(), rect:boxes[0]});
          }
          const type = tag === 'INPUT' ? (n.type || 'text').toLowerCase() : (tag === 'TEXTAREA' ? 'textarea' : tag === 'SELECT' ? 'select' : 'contenteditable');
          const editable = isEditable(n, tag);
          const trackedSensitive = tracker && typeof tracker.isTrackedSensitive === 'function' ? Boolean(tracker.isTrackedSensitive(n)) : false;
          if (boxes.length && (trackedSensitive || tag === 'TEXTAREA' || tag === 'SELECT' || (tag === 'INPUT' && !/^(hidden|button|submit|reset|image|checkbox|radio|range|color|file)$/.test(type)) || editable)) {
            try {
              const sec = (style.getPropertyValue('-webkit-text-security') || '').trim().toLowerCase();
              const effectiveType = trackedSensitive ? 'password' : type;
              const value = tag === 'SELECT' ? Array.from(n.multiple || n.size > 1 ? n.options : n.selectedOptions, o => o.text).join('\n') : editable ? (n.textContent || '') : readNativeVal(n, tag);
              fields.push({index:fields.length,type:effectiveType,autocomplete:attr.call(n,'autocomplete'),name:attr.call(n,'name'),id:attr.call(n,'id'),ariaLabel:attr.call(n,'aria-label'),placeholder:attr.call(n,'placeholder'),title:attr.call(n,'title'),labelTexts:labels(n),value,maskedByCss:trackedSensitive || (!!sec && sec !== 'none'),rects:boxes});
            } catch (_) {
              fields.push({index:fields.length,type:'password',autocomplete:null,name:null,id:null,ariaLabel:null,placeholder:null,title:null,labelTexts:[],value:'',maskedByCss:true,rects:boxes});
            }
          }
          if (n.shadowRoot) walk(n.shadowRoot, doc, map, clip);
        } else if (n.nodeType === 3 && textOwner(n) && (n.nodeValue || '').trim()) {
          const owner = textOwner(n);
          let el = owner, skip = false;
          while (el) {
            if (/^(SCRIPT|STYLE|TEMPLATE|TEXTAREA|OPTION|TITLE|DESC|METADATA)$/.test(el.tagName)) { skip = true; break; }
            const style = doc.defaultView.getComputedStyle(el);
            if (style.display === 'none' || style.visibility === 'hidden' || style.visibility === 'collapse' || Number(style.opacity) === 0) { skip = true; break; }
            el = el.parentElement;
          }
          if (!skip) {
            const range = doc.createRange(); range.selectNodeContents(n);
            const boxes = rectangles(rangeRects.call(range), map, clip);
            if (boxes.length) {
              const value = n.nodeValue, size = encoder.encode(value).length;
              if (used + size > limit) overflow = true;
              else {
                used += size;
                // Inherited, so the parent says how the text is drawn, wherever its own box is.
                const sec = (doc.defaultView.getComputedStyle(owner).getPropertyValue('-webkit-text-security') || '').trim().toLowerCase();
                texts.push({index:texts.length,text:value,maskedByCss:!!sec && sec !== 'none',rects:boxes});
              }
            }
          }
        }
        n = walker.nextNode();
      }
    }
    const viewportWidth = topWindow.innerWidth, viewportHeight = topWindow.innerHeight;
    const de = topDocument.documentElement, body = topDocument.body;
    const docWidth = Math.max(de.scrollWidth,de.clientWidth,body ? body.scrollWidth : 0);
    const docHeight = Math.max(de.scrollHeight,de.clientHeight,body ? body.scrollHeight : 0);
    const visual = topWindow.visualViewport;
    if (!fullPage && visual && (visual.offsetLeft || visual.offsetTop)) return {ok:false};
    const pageScale = visual ? visual.scale : 1;
    walk(topDocument, topDocument, {x:0,y:0,sx:1,sy:1}, {x:0,y:0,width:fullPage ? docWidth : viewportWidth,height:fullPage ? docHeight : viewportHeight});
    return {ok:true,origin:String(topWindow.origin),dpr:topWindow.devicePixelRatio,viewportWidth,viewportHeight,pageScale,scrollX:topWindow.scrollX,scrollY:topWindow.scrollY,docWidth,docHeight,fields,texts,opaque,overflow};
  } catch (_) { return {ok:false}; }
})
