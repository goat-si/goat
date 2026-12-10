function(budget) {
  var fields = [], texts = [], overflow = false, used = 0;
  var encoder = new TextEncoder();
  var roots = [document];
  function rect(r) {
    if (!r || ![r.left,r.top,r.width,r.height].every(Number.isFinite)) { overflow = true; return null; }
    return {x:r.left,y:r.top,width:r.width,height:r.height};
  }
  function labels(el) {
    var out = [], ids = (el.getAttribute('aria-labelledby') || '').trim().split(/\s+/);
    var root = el.getRootNode();
    ids.forEach(function(id) { var n = id && root.getElementById && root.getElementById(id); if (n && n.textContent) out.push(n.textContent.trim()); });
    if (el.labels) Array.from(el.labels).forEach(function(n) { if (n.textContent) out.push(n.textContent.trim()); });
    var parent = el.closest('label'); if (parent && parent.textContent) out.push(parent.textContent.trim());
    return Array.from(new Set(out.filter(Boolean)));
  }
  for (var ri = 0; ri < roots.length; ri++) {
    var root = roots[ri];
    root.querySelectorAll('*').forEach(function(el) { if (el.shadowRoot) roots.push(el.shadowRoot); });
    root.querySelectorAll('input,textarea,select').forEach(function(el) {
      var style = getComputedStyle(el), sec = (style.getPropertyValue('-webkit-text-security') || '').trim().toLowerCase();
      fields.push({index:fields.length,type:el.type || null,autocomplete:el.getAttribute('autocomplete'),name:el.getAttribute('name'),id:el.id || null,ariaLabel:el.getAttribute('aria-label'),placeholder:el.getAttribute('placeholder'),title:el.getAttribute('title'),labelTexts:labels(el),value:el.tagName === 'SELECT' ? Array.from(el.multiple || el.size > 1 ? el.options : el.selectedOptions).map(function(o) { return o.text; }).join('\n') : (typeof el.value === 'string' ? el.value : ''),maskedByCss:!!sec && sec !== 'none',rect:rect(el.getBoundingClientRect())});
    });
    var walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT), node;
    while ((node = walker.nextNode())) {
      var parent = node.parentElement;
      if (!parent || !(node.nodeValue || '').trim()) continue;
      var skip = false, cur = parent;
      while (cur) { if (/^(SCRIPT|STYLE|NOSCRIPT|TEMPLATE|TEXTAREA|OPTION|TITLE|DESC|METADATA)$/.test(cur.tagName)) { skip = true; break; } cur = cur.parentElement; }
      if (skip) continue;
      var value = node.nodeValue || '', size = encoder.encode(value).length;
      if (used + size > budget) { overflow = true; break; }
      used += size;
      var range = document.createRange(); range.selectNodeContents(node);
      Array.from(range.getClientRects()).forEach(function(r) { texts.push({index:texts.length,text:value,rect:rect(r)}); });
    }
    if (overflow) break;
  }
  return {fields:fields,texts:texts,overflow:overflow,dpr:window.devicePixelRatio || 1,viewportWidth:window.innerWidth,viewportHeight:window.innerHeight};
}
