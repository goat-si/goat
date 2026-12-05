/** Delegated fragment interactions. Call goatKitInit after each content patch. */
export const LIVE_VISUAL_KIT_SCRIPT = String.raw`
var goatKitRoot = null;
var goatKitCleanup = null;
var goatKitMeasure = function() {};
var goatKitNextId = 0;

function goatKitInit(root, measure) {
  if (!root) return;
  if (goatKitCleanup) goatKitCleanup();
  goatKitRoot = root;
  goatKitMeasure = measure || function() {};

  var tabSelector = '[data-tab-target], [role="tab"]';
  function group(tab) {
    var nav = tab.closest('.nav, [role="tablist"]');
    return nav && root.contains(nav) ? nav : root;
  }
  function tabs(nav) {
    return Array.prototype.filter.call(nav.querySelectorAll(tabSelector), function(tab) {
      return group(tab) === nav;
    });
  }
  function enabled(tab) {
    return !tab.hasAttribute('disabled') && tab.getAttribute('aria-disabled') !== 'true';
  }
  function uniqueId(prefix) {
    var id;
    do { id = prefix + (++goatKitNextId); } while (document.getElementById(id));
    return id;
  }
  function panelFor(tab) {
    var id = tab.getAttribute('aria-controls');
    if (id) {
      var byId = document.getElementById(id);
      if (byId && root.contains(byId)) return byId;
    }
    var target = tab.getAttribute('data-tab-target');
    if (target === null) return null;
    return Array.prototype.find.call(root.querySelectorAll('[data-tab-panel]'), function(panel) {
      return panel.getAttribute('data-tab-panel') === target;
    }) || null;
  }
  function prepare(tab) {
    var panel = panelFor(tab);
    tab.setAttribute('role', 'tab');
    if (!tab.id) tab.id = uniqueId('goat-viz-tab-');
    if (panel) {
      if (!panel.id) panel.id = uniqueId('goat-viz-panel-');
      tab.setAttribute('aria-controls', panel.id);
      if (!panel.hasAttribute('role')) panel.setAttribute('role', 'tabpanel');
      if (!panel.hasAttribute('aria-labelledby')) panel.setAttribute('aria-labelledby', tab.id);
    }
  }
  function select(nav, chosen, focus) {
    tabs(nav).forEach(function(tab) {
      var on = tab === chosen;
      var panel = panelFor(tab);
      tab.setAttribute('aria-selected', on ? 'true' : 'false');
      tab.setAttribute('tabindex', on ? '0' : '-1');
      tab.classList.toggle('active', on);
      if (panel) panel.hidden = !on;
    });
    if (focus && chosen) chosen.focus();
    goatKitMeasure();
  }
  var groups = [];
  Array.prototype.forEach.call(root.querySelectorAll(tabSelector), function(tab) {
    var nav = group(tab);
    if (groups.indexOf(nav) < 0) groups.push(nav);
    prepare(tab);
  });
  groups.forEach(function(nav) {
    if (nav !== root && !nav.hasAttribute('role')) nav.setAttribute('role', 'tablist');
    var available = tabs(nav).filter(enabled);
    var chosen = available.find(function(tab) {
      return tab.getAttribute('aria-selected') === 'true' || tab.classList.contains('active');
    }) || available[0] || null;
    select(nav, chosen, false);
  });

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
    var text = el && el.getAttribute('data-tooltip');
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
    var tab = closest(event, tabSelector);
    if (tab && enabled(tab)) { event.preventDefault(); select(group(tab), tab, false); }
    var el = closest(event, '[data-tooltip]');
    if (el && (touchTarget === el || (window.matchMedia && window.matchMedia('(hover: none)').matches))) {
      if (touchTarget === el ? touchWasOpen : tipTarget === el) hide();
      else show(el);
    } else if (!el) hide();
    touchTarget = null;
  }
  function onKeydown(event) {
    if (event.key === 'Escape') { hide(); return; }
    var tab = closest(event, tabSelector);
    if (!tab) return;
    var nav = group(tab), available = tabs(nav).filter(enabled), index = available.indexOf(tab), next;
    if (index < 0) return;
    if (event.key === 'ArrowRight' || event.key === 'ArrowDown') next = (index + 1) % available.length;
    else if (event.key === 'ArrowLeft' || event.key === 'ArrowUp') next = (index + available.length - 1) % available.length;
    else if (event.key === 'Home') next = 0;
    else if (event.key === 'End') next = available.length - 1;
    else return;
    event.preventDefault();
    select(nav, available[next], true);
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
