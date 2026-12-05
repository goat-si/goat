/** Delegated fragment interactions. Call goatKitInit after each content patch. */
export const LIVE_VISUAL_KIT_SCRIPT = String.raw`
var goatKitCleanup = null;
var goatKitNextId = 0;

function goatKitInit(root, measure) {
  if (!root) return;
  if (goatKitCleanup) goatKitCleanup();

  Array.prototype.forEach.call(root.querySelectorAll('.nav.nav-pills'), function(nav) {
    if (!nav.hasAttribute('role')) nav.setAttribute('role', 'tablist');
    Array.prototype.forEach.call(nav.querySelectorAll('[data-tab-target]'), function(tab) {
      var target = tab.getAttribute('data-tab-target');
      var panel = Array.prototype.find.call(root.querySelectorAll('[data-tab-panel]'), function(p) { return p.getAttribute('data-tab-panel') === target; });
      tab.setAttribute('role', 'tab');
      if (!tab.id) tab.id = uniqueId('goat-viz-tab-');
      if (panel) {
        if (!panel.id) panel.id = uniqueId('goat-viz-panel-');
        tab.setAttribute('aria-controls', panel.id);
        if (!panel.hasAttribute('role')) panel.setAttribute('role', 'tabpanel');
        if (!panel.hasAttribute('aria-labelledby')) panel.setAttribute('aria-labelledby', tab.id);
      }
    });
  });
  function uniqueId(prefix) {
    var id;
    do { id = prefix + (++goatKitNextId); } while (document.getElementById(id));
    return id;
  }

  var tip = null;
  var tipTarget = null;
  var touchTarget = null;
  var touchWasOpen = false;
  function removeDescription(el) {
    if (!el || !tip) return;
    var ids = (el.getAttribute('aria-describedby') || '').split(/\s+/).filter(function(id) {
      return id && id !== tip.id;
    });
    if (ids.length) el.setAttribute('aria-describedby', ids.join(' '));
    else el.removeAttribute('aria-describedby');
  }
  function hide() {
    removeDescription(tipTarget);
    if (tip) tip.style.display = 'none';
    tipTarget = null;
  }
  function show(el) {
    var text = el && (el.getAttribute('data-tooltip') || el.getAttribute('title'));
    if (!text) return;
    if (tipTarget !== el) hide();
    if (!tip) {
      tip = document.createElement('div');
      tip.id = 'goat-viz-tooltip';
      tip.setAttribute('role', 'tooltip');
      document.body.appendChild(tip);
    }
    tipTarget = el;
    var ids = (el.getAttribute('aria-describedby') || '').split(/\s+/).filter(Boolean);
    if (ids.indexOf(tip.id) < 0) ids.push(tip.id);
    el.setAttribute('aria-describedby', ids.join(' '));
    tip.textContent = text;
    tip.style.display = 'block';
    var r = el.getBoundingClientRect();
    var t = tip.getBoundingClientRect();
    var place = el.getAttribute('data-tooltip-placement') || el.getAttribute('data-placement') || 'top';
    var x = r.left + (r.width - t.width) / 2;
    var y = r.top - t.height - 6;
    if (place === 'bottom') y = r.bottom + 6;
    if (place === 'left') { x = r.left - t.width - 6; y = r.top + (r.height - t.height) / 2; }
    if (place === 'right') { x = r.right + 6; y = r.top + (r.height - t.height) / 2; }
    if (place === 'top' && y < 6) y = r.bottom + 6;
    tip.style.left = Math.max(6, Math.min(window.innerWidth - t.width - 6, x)) + 'px';
    tip.style.top = Math.max(6, Math.min(window.innerHeight - t.height - 6, y)) + 'px';
  }
  function closest(event, selector) {
    var el = event.target.closest && event.target.closest(selector);
    return el && root.contains(el) ? el : null;
  }
  function onClick(event) {
    var el = closest(event, '[data-tooltip]');
    if (el && (touchTarget === el || (window.matchMedia && window.matchMedia('(hover: none)').matches))) {
      if (touchTarget === el ? touchWasOpen : tipTarget === el) hide();
      else show(el);
    } else if (!el) hide();
    touchTarget = null;
  }
  function onKeydown(event) {
    if (event.key === 'Escape') { hide(); return; }

  }
  function onPointerDown(event) {
    if (event.pointerType !== 'touch') return;
    touchTarget = closest(event, '[data-tooltip]');
    touchWasOpen = !!touchTarget && tipTarget === touchTarget;
  }
  function onPointerOver(event) {
    if (event.pointerType !== 'touch') show(closest(event, '[data-tooltip]'));
  }
  function onPointerOut(event) {
    if (event.pointerType !== 'touch' && tipTarget && (!event.relatedTarget || !tipTarget.contains(event.relatedTarget)) && !tipTarget.contains(document.activeElement)) hide();
  }
  function onFocusIn(event) { show(closest(event, '[data-tooltip]')); }
  function onFocusOut(event) {
    if (tipTarget && (!event.relatedTarget || !tipTarget.contains(event.relatedTarget))) hide();
  }
  root.addEventListener('click', onClick);
  root.addEventListener('pointerdown', onPointerDown);
  root.addEventListener('pointerover', onPointerOver);
  root.addEventListener('pointerout', onPointerOut);
  root.addEventListener('focusin', onFocusIn);
  root.addEventListener('focusout', onFocusOut);
  document.addEventListener('keydown', onKeydown);
  goatKitCleanup = function() {
    hide();
    if (tip) tip.remove();
    root.removeEventListener('click', onClick);
    root.removeEventListener('pointerdown', onPointerDown);
    root.removeEventListener('pointerover', onPointerOver);
    root.removeEventListener('pointerout', onPointerOut);
    root.removeEventListener('focusin', onFocusIn);
    root.removeEventListener('focusout', onFocusOut);
    document.removeEventListener('keydown', onKeydown);
  };
}
`;
