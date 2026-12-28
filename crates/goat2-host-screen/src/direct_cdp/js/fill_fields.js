(function (args) {
  // Types a secret, a login or a card into the page. Runs in the isolated world: the page's scripts cannot change the
  // prototypes, the origin check or the setter used here. The setter there also skips the accessor a framework puts on
  // the element, so its change tracker still holds the old value and it notices the input event.
  // Desktop counterpart: AutomationCredentialFill.ts.
  var reg = globalThis.__goat2_isolated_reg__;
  function lookup(id) {
    var ref = reg && reg.idToEl instanceof Map ? reg.idToEl.get(id) : null;
    var el = ref && typeof WeakRef === "function" && ref instanceof WeakRef ? ref.deref() : ref;
    return el && el.isConnected && el.ownerDocument && el.ownerDocument.defaultView ? el : null;
  }
  function focused() {
    var el = document.activeElement;
    while (el && el.shadowRoot && el.shadowRoot.activeElement) el = el.shadowRoot.activeElement;
    return el;
  }
  function fail(error, locatorError) {
    return { error: error, locator_error: locatorError };
  }
  var hasTarget = typeof args.id === "number";
  var self = hasTarget ? lookup(args.id) : focused();
  if (hasTarget && !self) return fail("target_gone", { reason: "element_not_found" });
  if (!self && args.kind === "secret") return fail("field_mismatch", { reason: "element_not_found" });
  if (!self) self = document.body || document.documentElement;
  var view = self && self.ownerDocument && self.ownerDocument.defaultView;
  // self.origin is the document's real origin; location.origin still names the site inside a sandboxed frame.
  if (!view || view.origin === "null" || view.origin !== args.origin || view.location.origin !== view.origin) return "origin_mismatch";

  function attr(el, name) { return (el.getAttribute(name) || "").toLowerCase(); }
  function typeOf(el) { return (el.type || "text").toLowerCase(); }
  function isInput(el) { return Boolean(el) && (el.tagName || "").toUpperCase() === "INPUT" && !el.disabled && !el.readOnly; }
  function inputsUnder(root) {
    var found = [];
    var budget = 50000;
    (function walk(node, depth) {
      if (node.shadowRoot && depth < 32) walk(node.shadowRoot, depth + 1);
      var all = typeof node.querySelectorAll === "function" ? node.querySelectorAll("*") : [];
      for (var i = 0; i < all.length; i += 1) {
        budget -= 1;
        if (budget < 0) return;
        if ((all[i].tagName || "").toUpperCase() === "INPUT") found.push(all[i]);
        if (all[i].shadowRoot && depth < 32) walk(all[i].shadowRoot, depth + 1);
      }
    })(root, 0);
    return found;
  }
  // A custom element that wraps exactly one usable input stands for that input.
  function innerInput(el, accept) {
    if (!el.shadowRoot || (el.tagName || "").toUpperCase() === "INPUT") return el;
    var inner = inputsUnder(el).filter(accept);
    return inner.length === 1 ? inner[0] : el;
  }
  // The nearest form around the element, looking out through shadow hosts, or its whole document.
  function scopeOf(el) {
    for (var at = el, hops = 0; at && hops < 32; hops += 1) {
      var form = typeof at.closest === "function" ? at.closest("form") : null;
      if (form) return form;
      var root = typeof at.getRootNode === "function" ? at.getRootNode() : null;
      at = root && root.host ? root.host : null;
    }
    return el.ownerDocument;
  }
  // Whether a person can see the field.
  function shown(el) {
    if (el.closest("[aria-hidden='true'],[inert]")) return false;
    if (typeof el.checkVisibility === "function" && !el.checkVisibility({ opacityProperty: true })) return false;
    var own = el.ownerDocument.defaultView;
    var style = own.getComputedStyle(el);
    if (style.display === "none" || style.visibility === "hidden" || style.visibility === "collapse") return false;
    var box = el.getBoundingClientRect();
    return box.width >= 2 && box.height >= 2 && box.right + own.scrollX > 0 && box.bottom + own.scrollY > 0;
  }
  function fieldIdOf(el) {
    return String((el && (el.id || el.name)) || (hasTarget ? args.id : "target"));
  }
  function classifyRejectedField(el) {
    var tag = (el && el.tagName ? el.tagName : "").toUpperCase();
    if (tag === "INPUT" && (el.disabled || el.readOnly)) return { reason: "field_not_editable" };
    if (tag === "INPUT" || tag === "TEXTAREA" || (el && el.isContentEditable)) return { reason: "field_type_mismatch" };
    return { reason: "field_invalid" };
  }
  function fill(el, value) {
    if (typeof el.focus === "function") el.focus();
    var realm = el.ownerDocument.defaultView;
    Object.getOwnPropertyDescriptor(realm.HTMLInputElement.prototype, "value").set.call(el, value);
    el.dispatchEvent(new realm.Event("input", { bubbles: true, composed: true }));
    el.dispatchEvent(new realm.Event("change", { bubbles: true, composed: true }));
  }
  function answer(filled, wanted) {
    return { delivery: filled.length === 0 ? "none" : filled.length >= wanted ? "complete" : "partial", filledFields: filled };
  }
  function notAField(el) { return hasTarget && ((el.tagName || "").toUpperCase() === "TEXTAREA" || el.isContentEditable); }

  if (typeof args.submitId === "number") {
    var submitEl = lookup(args.submitId);
    var submitTag = submitEl && submitEl.tagName ? submitEl.tagName.toUpperCase() : "";
    var submitValid = Boolean(submitEl) && !submitEl.disabled && shown(submitEl) &&
      (submitTag === "BUTTON" || (submitTag === "INPUT" && (typeOf(submitEl) === "submit" || typeOf(submitEl) === "button")));
    if (!submitValid) return fail("field_mismatch", { reason: "submit_invalid" });
  }

  if (args.kind === "secret" || args.kind === "one_time_code") {
    var accepts = function (el) {
      if (!isInput(el)) return false;
      var type = typeOf(el);
      if (type === "password") return true;
      if (args.kind === "secret") return false;
      var hints = [el.name, el.id, el.placeholder, el.getAttribute("aria-label")].join(" ");
      return type === "tel" || type === "number" || attr(el, "autocomplete") === "one-time-code" || attr(el, "inputmode") === "numeric" ||
        (type === "text" && (/otp|code|2fa|mfa|totp|pin|token|verif/i.test(hints) || (el.maxLength > 0 && el.maxLength <= 10)));
    };
    var field = innerInput(self, accepts);
    if (!accepts(field)) return fail("field_mismatch", classifyRejectedField(field));
    if (hasTarget && !shown(field)) return fail("field_mismatch", { field_id: fieldIdOf(field), reason: "not_user_visible" });
    fill(field, args.value);
    return { delivery: "complete" };
  }

  if (args.kind === "login") {
    var notUser = ["password", "hidden", "submit", "button", "checkbox", "radio", "file", "reset", "image"];
    var isPass = function (el) { return isInput(el) && typeOf(el) === "password"; };
    var isUser = function (el) { return isInput(el) && notUser.indexOf(typeOf(el)) === -1; };
    var at = innerInput(self, function (el) { return isPass(el) || isUser(el); });
    if (notAField(at)) return fail("field_mismatch", { reason: "field_type_mismatch" });
    // A sign-in component that holds its own fields is filled inside that component.
    var holds = hasTarget && at === self && Boolean(at.shadowRoot) && inputsUnder(at).some(isPass);
    var inputs = inputsUnder(holds ? at : scopeOf(at)).filter(isInput);
    var pass = isPass(at) ? at : inputs.find(isPass) || null;
    var user = isUser(at) ? at : inputs.find(function (el) {
      var hints = [attr(el, "autocomplete"), el.name, el.id, el.placeholder].join(" ").toLowerCase();
      return isUser(el) && (typeOf(el) === "email" || /\b(username|email|login|user|account|identifier)\b/.test(hints));
    }) || null;
    for (var i = pass && !user ? inputs.indexOf(pass) - 1 : -1; i >= 0 && !user; i -= 1) if (isUser(inputs[i])) user = inputs[i];
    // Next to a username field in view, only a password field in view is this step's.
    if (user && pass && pass !== at && !shown(pass) && shown(user)) pass = inputs.find(function (el) { return isPass(el) && shown(el); }) || null;
    var typed = [];
    if (user) { fill(user, args.username); typed.push("username"); }
    if (pass) { fill(pass, args.password); typed.push("password"); }
    return answer(typed, 2);
  }

  var notCard = ["hidden", "submit", "button", "checkbox", "radio", "file", "reset", "image"];
  var fillable = function (el) { return isInput(el) && notCard.indexOf(typeOf(el)) === -1; };
  var named = innerInput(self, fillable);
  if (notAField(named)) return fail("field_mismatch", { reason: "field_type_mismatch" });
  var group = hasTarget && named === self && Boolean(named.shadowRoot) && inputsUnder(named).some(fillable);
  var controls = inputsUnder(group ? named : scopeOf(named)).filter(fillable);
  if (hasTarget && fillable(named)) controls = [named].concat(controls.filter(function (el) { return el !== named; }));
  var used = [];
  function find(token, pattern) {
    var free = controls.filter(function (el) { return used.indexOf(el) === -1; });
    var found = free.find(function (el) { return attr(el, "autocomplete").trim().split(/\s+/).indexOf(token) !== -1; }) ||
      free.find(function (el) { return pattern.test([attr(el, "autocomplete"), el.name, el.id, el.placeholder, el.getAttribute("aria-label")].join(" ").toLowerCase()); }) || null;
    if (found) used.push(found);
    return found;
  }
  var done = [];
  function put(el, value, names) {
    if (!el) return;
    fill(el, value);
    done.push.apply(done, names);
  }
  put(find("cc-number", /card.?num|cc.?num|cardnumber|\bpan\b/), args.number, ["number"]);
  var month = find("cc-exp-month", /exp.?month|cc.?month|\bmonth\b/);
  var year = find("cc-exp-year", /exp.?year|cc.?year|\byear\b/);
  put(month, args.expiryMonth, ["expMonth"]);
  put(year, args.expiryYear, ["expYear"]);
  if (!month && !year) {
    put(find("cc-exp", /cc.?exp|expir|mm\s*\/\s*yy/), args.expiryMonth.padStart(2, "0") + "/" + args.expiryYear.slice(-2), ["expMonth", "expYear"]);
  }
  put(find("cc-csc", /cvc|cvv|csc|security.?code/), args.cvc, ["cvc"]);
  put(find("cc-name", /card.?name|cardholder|name.?on.?card/), args.name, ["name"]);
  return answer(done, 5);
})
