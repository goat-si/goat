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
    function rectangles(list, x, y, clip) {
      const result = [];
      for (const r of list) {
        if (![r.left, r.top, r.width, r.height].every(Number.isFinite)) throw Error('invalid rect');
        const left = Math.max(r.left + x, clip.x), top = Math.max(r.top + y, clip.y);
        const right = Math.min(r.left + x + r.width, clip.x + clip.width);
        const bottom = Math.min(r.top + y + r.height, clip.y + clip.height);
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
    function walk(root, doc, x, y, clip) {
      const walker = doc.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
      let n = walker.nextNode();
      while (n) {
        if (n.nodeType === 1) {
          const tag = n.tagName.toUpperCase();
          const style = doc.defaultView.getComputedStyle(n);
          const visible = style.display !== 'none' && style.visibility !== 'hidden' && style.visibility !== 'collapse' && Number(style.opacity) !== 0;
          const boxes = visible ? rectangles([rectOf.call(n)], x, y, clip) : [];
          if (boxes.length && (tag === 'IFRAME' || tag === 'FRAME' || tag === 'EMBED' || tag === 'OBJECT')) {
            let child = null;
            if (tag === 'IFRAME' || tag === 'FRAME') {
              try { child = n.contentDocument; if (child) void child.documentElement; } catch (_) { child = null; }
            }
            // A transformed frame needs a coordinate mapping this collector cannot prove.
            if (child && child.defaultView && style.transform === 'none' && Math.abs(rectOf.call(n).width - n.offsetWidth) < 1 && Math.abs(rectOf.call(n).height - n.offsetHeight) < 1) {
              const r = rectOf.call(n), cx = x + r.left + n.clientLeft, cy = y + r.top + n.clientTop;
              const inner = {x:Math.max(boxes[0].x,cx), y:Math.max(boxes[0].y,cy), width:0, height:0};
              inner.width = Math.min(boxes[0].x+boxes[0].width,cx+n.clientWidth)-inner.x;
              inner.height = Math.min(boxes[0].y+boxes[0].height,cy+n.clientHeight)-inner.y;
              if (inner.width > 0 && inner.height > 0) walk(child, child, cx, cy, inner);
            } else opaque.push({reason:tag.toLowerCase(), rect:boxes[0]});
          }
          const type = tag === 'INPUT' ? (n.type || 'text').toLowerCase() : (tag === 'TEXTAREA' ? 'textarea' : tag === 'SELECT' ? 'select' : 'contenteditable');
          const editable = n.isContentEditable && !(n.parentElement && n.parentElement.isContentEditable);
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
          if (n.shadowRoot) walk(n.shadowRoot, doc, x, y, clip);
        } else if (n.nodeType === 3 && n.parentElement && (n.nodeValue || '').trim()) {
          let el = n.parentElement, skip = false;
          while (el) {
            if (/^(SCRIPT|STYLE|TEMPLATE|TEXTAREA|OPTION|TITLE|DESC|METADATA)$/.test(el.tagName)) { skip = true; break; }
            const style = doc.defaultView.getComputedStyle(el);
            if (style.display === 'none' || style.visibility === 'hidden' || style.visibility === 'collapse' || Number(style.opacity) === 0) { skip = true; break; }
            el = el.parentElement;
          }
          if (!skip) {
            const range = doc.createRange(); range.selectNodeContents(n);
            const boxes = rectangles(rangeRects.call(range), x, y, clip);
            if (boxes.length) {
              const value = n.nodeValue, size = encoder.encode(value).length;
              if (used + size > limit) overflow = true;
              else { used += size; texts.push({index:texts.length,text:value,rects:boxes}); }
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
    walk(topDocument, topDocument, 0, 0, {x:0,y:0,width:fullPage ? docWidth : viewportWidth,height:fullPage ? docHeight : viewportHeight});
    return {ok:true,origin:String(topWindow.origin),dpr:topWindow.devicePixelRatio,viewportWidth,viewportHeight,pageScale,scrollX:topWindow.scrollX,scrollY:topWindow.scrollY,docWidth,docHeight,fields,texts,opaque,overflow};
  } catch (_) { return {ok:false}; }
})
