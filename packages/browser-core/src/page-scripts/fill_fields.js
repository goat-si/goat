(function (args, target) {
  // Types a secret, a login or a card into the page. Runs in the isolated world: the page's scripts cannot change the
  // prototypes, the origin check or the setter used here. The setter there also skips the accessor a framework puts on
  // the element, so its change tracker still holds the old value and it notices the input event.
  // args.id is a walker id. A host that resolved the element itself passes it as target. Without either, the focused
  // field is meant. A username, password or card part that is not given is left alone. With args.probe a card fill types
  // nothing and names the parts it would fill, so a payment gateway's frame is sent only those. args.seen leaves out fields
  // nobody can see, and args.wide looks at the whole document. args.rest: other parts went elsewhere, so what is left goes only into a field that asks for it.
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
  var hasTarget = Boolean(target) || typeof args.id === "number";
  var self = target ? (target.isConnected ? target : null) : hasTarget ? lookup(args.id) : focused();
  if (hasTarget && !self) return fail("target_gone", { reason: "element_not_found" });
  if (!self && args.kind === "secret") return fail("field_mismatch", { reason: "element_not_found" });
  if (!self) self = document.body || document.documentElement;
  var view = self && self.ownerDocument && self.ownerDocument.defaultView;
  // self.origin is the document's real origin; location.origin still names the site inside a sandboxed frame.
  // Reading them in a document of another origin throws.
  try {
    if (!view || view.origin === "null" || view.origin !== args.origin || view.location.origin !== view.origin) return "origin_mismatch";
  } catch (e) {
    return "origin_mismatch";
  }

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
  function fill(el, value, isSecret) {
    if (args.probe) return;
    if (isSecret !== false) {
      try {
        var watcher = globalThis.__goat2_filled_input_watcher__;
        if (watcher && typeof watcher.arm === "function") watcher.arm(el, 60000);
      } catch (_) {}
    }
    if (typeof el.focus === "function") el.focus();
    var realm = el.ownerDocument.defaultView;
    Object.getOwnPropertyDescriptor(realm.HTMLInputElement.prototype, "value").set.call(el, value);
    el.dispatchEvent(new realm.Event("input", { bubbles: true, composed: true }));
    el.dispatchEvent(new realm.Event("change", { bubbles: true, composed: true }));
  }
  function answer(filled, wanted) {
    return { delivery: filled.length === 0 ? "none" : filled.length >= wanted ? "complete" : "partial", filledFields: filled };
  }
  function given(value) { return value !== undefined && value !== null; }
  function notAField(el) { return hasTarget && ((el.tagName || "").toUpperCase() === "TEXTAREA" || el.isContentEditable); }

  if (typeof args.submitId === "number") {
    var submitEl = lookup(args.submitId);
    var submitTag = submitEl && submitEl.tagName ? submitEl.tagName.toUpperCase() : "";
    var submitValid = Boolean(submitEl) && !submitEl.disabled && shown(submitEl) &&
      (submitTag === "BUTTON" || (submitTag === "INPUT" && (typeOf(submitEl) === "submit" || typeOf(submitEl) === "button")));
    if (!submitValid) return fail("field_mismatch", { reason: "submit_invalid" });
  }

  if (args.kind === "secret" || args.kind === "one_time_code" || args.kind === "custom_secret") {
    var accepts = function (el) {
      if (!isInput(el)) return false;
      var type = typeOf(el);
      if (type === "password") return true;
      if (args.kind === "secret") return false;
      if (args.kind === "custom_secret") {
        return type === "text" || type === "tel" || type === "number";
      }
      var hints = [el.name, el.id, el.placeholder, el.getAttribute("aria-label")].join(" ");
      return type === "tel" || type === "number" || attr(el, "autocomplete") === "one-time-code" || attr(el, "inputmode") === "numeric" ||
        (type === "text" && (/otp|code|2fa|mfa|totp|pin|token|verif/i.test(hints) || (el.maxLength > 0 && el.maxLength <= 10)));
    };
    var field = innerInput(self, accepts);
    if (!accepts(field)) return fail("field_mismatch", classifyRejectedField(field));
    if (hasTarget && !shown(field)) return fail("field_mismatch", { field_id: fieldIdOf(field), reason: "not_user_visible" });
    fill(field, args.value, true);
    return { delivery: "complete" };
  }

  if (args.kind === "login") {
    var notUser = ["password", "hidden", "submit", "button", "checkbox", "radio", "file", "reset", "image"];
    var isPass = function (el) { return isInput(el) && typeOf(el) === "password"; };
    var isUser = function (el) { return isInput(el) && notUser.indexOf(typeOf(el)) === -1; };
    var at = innerInput(self, function (el) { return isPass(el) || isUser(el); });
    if (notAField(at)) return fail("field_mismatch", { reason: "field_type_mismatch" });
    // A sign-in component that holds its own fields is filled inside that component.
    var wantsUser = given(args.username);
    var wantsPass = given(args.password);
    var holds = hasTarget && at === self && Boolean(at.shadowRoot) && inputsUnder(at).some(isPass);
    if (hasTarget && wantsPass && !wantsUser && !isPass(at) && !holds) return fail("field_mismatch", { reason: "field_type_mismatch" });
    var inputs = inputsUnder(holds ? at : scopeOf(at)).filter(isInput);
    var pass = isPass(at) ? at : inputs.find(isPass) || null;
    var user = isUser(at) ? at : inputs.find(function (el) {
      var hints = [attr(el, "autocomplete"), el.name, el.id, el.placeholder].join(" ").toLowerCase();
      return isUser(el) && (typeOf(el) === "email" || /\b(username|email|login|user|account|identifier)\b/.test(hints));
    }) || null;
    for (var i = pass && !user ? inputs.indexOf(pass) - 1 : -1; i >= 0 && !user; i -= 1) if (isUser(inputs[i])) user = inputs[i];
    // Next to a username field in view, only a password field in view is this step's.
    if (wantsPass && !wantsUser && !pass) return fail("field_mismatch", { reason: "element_not_found" });
    if (wantsUser && user && pass && pass !== at && !shown(pass) && shown(user)) pass = inputs.find(function (el) { return isPass(el) && shown(el); }) || null;
    var typed = [];
    if (wantsUser && user) { fill(user, args.username, false); typed.push("username"); }
    if (wantsPass && pass) { fill(pass, args.password, true); typed.push("password"); }
    return answer(typed, Number(wantsUser) + Number(wantsPass));
  }

  var notCard = ["hidden", "submit", "button", "checkbox", "radio", "file", "reset", "image"];
  var fillable = function (el) { return isInput(el) && notCard.indexOf(typeOf(el)) === -1; };
  var named = innerInput(self, fillable);
  if (notAField(named)) return fail("field_mismatch", { reason: "field_type_mismatch" });
  var group = hasTarget && named === self && Boolean(named.shadowRoot) && inputsUnder(named).some(fillable);
  var controls = inputsUnder(group ? named : args.wide ? named.ownerDocument : scopeOf(named)).filter(function (el) { return fillable(el) && (!args.seen || shown(el)); });
  var wanted = [args.number, args.expiryMonth, args.expiryYear, args.cvc, args.name].filter(given).length;
  var used = [];
  // Gift, loyalty, rewards and discount cards, coupons, promo codes and vouchers have numbers and codes too, and a
  // payment card must never land there. Every attribute is judged alone: words of two attributes never add up to one.
  var orElse = "(?: (?:and|or))+";
  var article = "(?: (?:a|an|any|e|my|the|your))* ";
  var cardPart = "(?:cards?|certificates?|codes?|num(?:bers?)?|cc|security|cvv|cvc|csc|(?:no|pan|pin)\\b)";
  var cardParts = "(?: ?" + cardPart + ")*";
  var ticket = "(?:coupon|promo(?:tion(?:al)?)?|voucher)s?";
  var otherKind = "(?:gift|loyalty|rewards?|discount|" + ticket + ")";
  var linked = "(?: ?(?:account|and|club|e|member|membership|or|points|program|programme|scheme|shop|store))*";
  var paymentCard = "(?:(?:bank|credit|debit|payment) ?card|american express|amex|discover|master ?card|visa)s?";
  // "credit or gift card" names a payment card. "store credit or gift card" does not: that credit is a balance.
  var credit = "(?:^|\\b(?:a|add|an|and|any|by|card|checkout|digits?|enter|input|major|my|new|no|number|or|pay|payment|the|use|using|valid|via|with|your) )credit";
  // between is what may stand between the word and the part of a card it belongs to.
  function rulesFor(between) {
    var otherCard = otherKind + between + " ?" + cardPart;
    var fieldEnd = "(?: ?(?:box|entry|field|input|text|value))?(?: \\d+)?$";
    var other = "(?:" + otherCard + "|" + ticket + "\\b)";
    var list = cardParts + "(?:" + orElse + " \\w+" + cardParts + ")?" + orElse + article;
    return {
      other: new RegExp(otherCard +
        // "cvv_gift", "card number on your voucher", "card number (loyalty program)"
        "|" + cardPart + "(?: (?:for|from|of|on))?(?: (?:a|an|my|the|your))? ?(?:e ?)?" + otherKind + "(?:" + linked + " ?" + otherKind + ")?" + linked + fieldEnd +
        // "voucher", "promo input 2"
        "|" + ticket + linked + fieldEnd),
      paymentToo: new RegExp("(?:(?:" + paymentCard + "|\\bdebit|" + credit + ")" + list + "(?:(?:digital|prepaid|store) )?" + other +
        "|" + other + list + paymentCard + ")(?:" + cardParts + orElse + article + other + ")*"),
    };
  }
  // A name or an id often starts with the names of the boxes around the field ("promo-banner-card-number"), so only
  // these words may stand between. In a text for people the word is about the card ("Gift/store card number"),
  // unless a payment card follows ("Rewards credit card number") or the sentence ends.
  var nameRules = rulesFor(linked);
  var textRules = rulesFor("(?: (?!(?:american|amex|bank|credit|debit|discover|master|mastercard|payment|visa)\\b)\\w+){0,3}");
  function wordsOf(text) {
    return text.slice(0, 1000).replace(/([a-z])([A-Z])/g, "$1 $2").replace(/([A-Z])([A-Z][a-z])/g, "$1 $2")
      .replace(/([A-Za-z])(\d)/g, "$1 $2").replace(/(\d)([A-Za-z])/g, "$1 $2")
      .toLowerCase().replace(/[^a-z0-9.]+/g, " ").replace(/^[ .]+|[ .]+$/g, "");
  }
  // Signs join kinds of cards too, and a dot stays as the end of a sentence.
  function textWords(text) {
    return wordsOf((text || "").slice(0, 1000).replace(/\b(?:optional|required)\b/gi, "").replace(/[\/,&|+]+/g, " or ").replace(/[.:;!?]+/g, " . "));
  }
  // "gift-card-order-card-number" is the card number of a gift card order: what stands before the page is left out.
  function nameWords(text) {
    var words = wordsOf((text || "").replace(/\./g, " "));
    var own = words.replace(/^.*(?:basket|billing|cart|checkout|order|page|purchase)s?\b/, "");
    return /\bcard|\bcc\b|\bpan\b|cvc|cvv|csc|security ?code/.test(own) ? own.trim() : words;
  }
  function isOtherCard(el) {
    var names = (el.getAttribute("autocomplete") || "").split(/\s+/).map(wordsOf).concat(nameWords(el.name), nameWords(el.id));
    var texts = [textWords(el.placeholder), textWords(el.getAttribute("aria-label"))];
    function some(test) {
      return names.some(function (words) { return test(words, nameRules); }) || texts.some(function (words) { return test(words, textRules); });
    }
    return some(function (words, rules) { return rules.other.test(words); }) && !some(function (words, rules) {
      return rules.paymentToo.test(words) && !rules.other.test(words.replace(rules.paymentToo, " "));
    });
  }
  // The named field comes first when it is one for this part, or when this is the only part to fill.
  function find(token, pattern, refuses) {
    var free = controls.filter(function (el) { return used.indexOf(el) === -1 && !(refuses && refuses(el)); });
    var hasToken = function (el) { return attr(el, "autocomplete").trim().split(/\s+/).indexOf(token) !== -1; };
    var reads = function (el) { return pattern.test([attr(el, "autocomplete"), el.name, el.id, el.placeholder, el.getAttribute("aria-label")].join(" ").toLowerCase()); };
    var own = hasTarget && free.indexOf(named) !== -1 && (hasToken(named) || reads(named) || (wanted === 1 && !refuses && !args.rest));
    var found = own ? named : free.find(hasToken) || free.find(reads) || null;
    if (found) used.push(found);
    return found;
  }
  var done = [];
  function put(el, value, names) {
    if (!el) return;
    fill(el, value, true);
    done.push.apply(done, names);
  }
  var hasMonth = given(args.expiryMonth);
  var hasYear = given(args.expiryYear);
  if (given(args.number)) put(find("cc-number", /card.?num|cc.?num|cardnumber|\bpan\b/, isOtherCard), args.number, ["number"]);
  var month = hasMonth ? find("cc-exp-month", /exp.?month|cc.?month|\bmonth\b/) : null;
  var year = hasYear ? find("cc-exp-year", /exp.?year|cc.?year|\byear\b/) : null;
  put(month, args.expiryMonth, ["expMonth"]);
  put(year, args.expiryYear, ["expYear"]);
  if (!month && !year && (hasMonth || hasYear)) {
    var parts = [];
    if (hasMonth) parts.push(args.expiryMonth.padStart(2, "0"));
    if (hasYear) parts.push(args.expiryYear.slice(-2));
    put(find("cc-exp", /cc.?exp|expir|mm\s*\/\s*yy/), parts.join("/"), [].concat(hasMonth ? ["expMonth"] : [], hasYear ? ["expYear"] : []));
  }
  if (given(args.cvc)) put(find("cc-csc", /cvc|cvv|csc|security.?code/, isOtherCard), args.cvc, ["cvc"]);
  if (given(args.name)) put(find("cc-name", /card.?name|cardholder|name.?on.?card/), args.name, ["name"]);
  return answer(done, wanted);
})
