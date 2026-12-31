(function(args, node) {
  // Three calls choose an option: "focus" finds it and focuses the list, "choose" selects it, "kept" reads the list again
  // once the page has reacted. Each is a call of its own, so a dialog the page opens stops the ones after it.
  // node is the element itself when the host resolved it (a closed shadow root's element has no walker id).
  var PIN_KEY = "__goat2_select_pin__";
  var pin = globalThis[PIN_KEY];
  if (pin && pin.key !== args.key) pin = null;

  function lookupId(id) {
    var reg = globalThis.__goat2_isolated_reg__;
    var ref = reg && reg.idToEl instanceof Map ? reg.idToEl.get(id) : null;
    var el = ref && typeof WeakRef === "function" && ref instanceof WeakRef ? ref.deref() : ref;
    // A removed same-origin frame keeps its elements connected to a document nobody sees.
    return el && el.isConnected && (!el.ownerDocument || el.ownerDocument.defaultView) ? el : null;
  }
  // The page may write Korean decomposed and the caller composed, or the other way round.
  function clean(text) { return String(text).normalize("NFC").trim(); }
  function labelOf(opt) { return clean(opt.label || opt.textContent || ""); }
  function groupOf(opt) { return typeof opt.closest === "function" ? opt.closest("optgroup") : null; }
  function isOff(opt) { var group = groupOf(opt); return Boolean(opt.disabled || (group && group.disabled)); }
  // Only what the option says of itself: a list hidden behind a styled widget still takes a choice.
  function isHidden(opt) {
    return [opt, groupOf(opt)].some(function(at) { return at && (at.hidden || getComputedStyle(at).display === "none"); });
  }
  // The option to take of those that fit, or why there is none.
  function settle(fitting, byLabel) {
    if (fitting.length === 0) return "not_found";
    var shown = fitting.filter(function(opt) { return !isHidden(opt); });
    if (shown.length === 0) return "field_mismatch";
    if (byLabel && shown.some(function(opt) { return opt.value !== shown[0].value; })) return "ambiguous_option";
    return isOff(shown[0]) ? "field_mismatch" : shown[0];
  }
  // The options to select, or the code of the refusal.
  function pick(el) {
    if (!el.tagName || el.tagName.toUpperCase() !== "SELECT" || el.disabled) return "field_mismatch";
    var all = Array.from(el.options || []);
    function withValue(value) { return all.filter(function(opt) { return opt.value === value; }); }
    function withLabel(label) { return all.filter(function(opt) { return labelOf(opt) === clean(label); }); }
    var picked;
    if (Array.isArray(args.values)) {
      if (args.values.length === 0) return "not_found";
      if (args.values.length > 1 && !el.multiple) return "not_multiple";
      picked = args.values.map(function(wanted) {
        var byValue = withValue(wanted);
        return byValue.length > 0 ? settle(byValue, false) : settle(withLabel(wanted), true);
      });
    } else if (typeof args.index === "number") {
      picked = [settle(all.slice(args.index, args.index + 1), false)];
    } else if (args.value === null) {
      picked = [settle(withLabel(args.label), true)];
    } else {
      picked = [settle(all.filter(function(opt) {
        return opt.value === args.value || (args.label !== null && labelOf(opt) === clean(args.label));
      }), false)];
    }
    var refused = picked.find(function(one) { return typeof one === "string"; });
    return refused || picked;
  }
  function sayOf(options) {
    return JSON.stringify(Array.from(options, function(opt) { return JSON.stringify([opt.value, labelOf(opt)]); }).sort());
  }

  if (args.phase === "focus") {
    delete globalThis[PIN_KEY];
    var el = node || lookupId(args.backendNodeId);
    if (!el) return "not_found";
    var found = pick(el);
    if (typeof found === "string") return found;
    globalThis[PIN_KEY] = { key: args.key, el: el, root: el.getRootNode(), id: el.id, name: el.name, says: null };
    el.focus({ preventScroll: true });
    return "ok";
  }
  if (!pin) return "gone";
  var list = pin.el;

  if (args.phase === "choose") {
    // Used once: the host may repeat a call whose answer it did not get.
    if (pin.says !== null || !list.isConnected || !list.ownerDocument.defaultView) return "gone";
    var chosen = pick(list);
    if (typeof chosen === "string") return chosen;
    pin.says = sayOf(new Set(chosen));
    pin.chosen = new Map(chosen.map(function(opt) { return [opt, opt.value]; }));
    var previous = list.value;
    if (list.multiple) {
      Array.from(list.options).forEach(function(opt) { opt.selected = chosen.indexOf(opt) !== -1; });
    } else {
      // The value goes through the setter of the element's own realm: a page may have shadowed it on the element. An
      // option that shares its value with an earlier one is then selected itself.
      var win = list.ownerDocument.defaultView;
      var ctor = (win && win.HTMLSelectElement) || HTMLSelectElement;
      Object.getOwnPropertyDescriptor(ctor.prototype, "value").set.call(list, chosen[0].value);
      chosen[0].selected = true;
    }
    if (list._valueTracker && typeof list._valueTracker.setValue === "function") list._valueTracker.setValue(previous);
    list.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
    list.dispatchEvent(new Event("change", { bubbles: true, composed: true }));
    return "ok";
  }

  // A framework puts the old option back as it hears of the choice, or a moment later.
  return new Promise(function(resolve) { setTimeout(resolve, 50); }).then(function() {
    if (globalThis[PIN_KEY] === pin) delete globalThis[PIN_KEY];
    if (!list.isConnected) {
      // Drawn anew: the list with the same id, or else the same name, when there is exactly one.
      var again = Array.from(pin.root.querySelectorAll("select")).filter(function(one) {
        return pin.id ? one.id === pin.id : Boolean(pin.name) && one.name === pin.name;
      });
      if (again.length !== 1) return "gone";
      list = again[0];
    }
    // An option may get a new label, as in a language menu that translates itself. A new one is known by what it says.
    var now = Array.from(list.selectedOptions);
    var same = now.length === pin.chosen.size && now.every(function(opt) { return pin.chosen.get(opt) === opt.value; });
    return same || sayOf(now) === pin.says ? "ok" : "reverted";
  });
})
