(function () {
  // Whether the page shows a CAPTCHA or bot challenge a person has to answer, and whose it is. It only looks: it never
  // clicks, answers or waits for one. A challenge counts when a person can see it (30 by 30 pixels or more) and it is not
  // answered yet. Of an answer it reads only that there is one, never the token.
  // Not found: a widget inside a closed shadow root or a frame of another site, unless its container or field names it.
  var MIN = 30;
  function under(host, domain) { return host === domain || host.endsWith("." + domain); }
  function seen(el) {
    if (!el.isConnected || !el.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return false;
    var win = el.ownerDocument.defaultView, r = el.getBoundingClientRect();
    return r.width >= MIN && r.height >= MIN && r.right + win.scrollX > 0 && r.bottom + win.scrollY > 0;
  }
  function outside(el) {
    var root = el.getRootNode();
    return el.parentElement || (root && root.host) || null;
  }
  // The field a widget puts its token into stands inside or beside it. Fields inside another peer widget never count for this one.
  function insideOtherPeer(field, self, peers, stopAt) {
    for (var cur = field; cur && cur !== stopAt; cur = outside(cur)) {
      if (cur !== self && peers.indexOf(cur) !== -1) return true;
    }
    return false;
  }
  function answeredByName(node, fieldName, peerSelector, isSolved) {
    var solved = isSolved || function (field) { return Boolean(field.value); };
    var sel = '[name="' + fieldName + '"]';
    if (typeof node.querySelectorAll === "function") {
      var own = node.querySelectorAll(sel);
      if (own.length > 0) return Array.prototype.every.call(own, solved);
    }
    for (var up = outside(node), hops = 1; up && hops < 3; up = outside(up), hops += 1) {
      var peers = Array.prototype.filter.call(up.querySelectorAll(peerSelector), function (peer) {
        return !hasOuter(peer, peerSelector);
      });
      var fields = Array.prototype.filter.call(up.querySelectorAll(sel), function (field) {
        return !insideOtherPeer(field, node, peers, up);
      });
      if (!fields.length) continue;
      var unownedPeers = peers.filter(function (peer) {
        return peer === node || typeof peer.querySelectorAll !== "function" || peer.querySelectorAll(sel).length === 0;
      });
      return unownedPeers.length <= fields.length && fields.every(solved);
    }
    return false;
  }
  function answered(node, fieldNames, peerSelector, isSolved) {
    for (var i = 0; i < fieldNames.length; i += 1) {
      if (answeredByName(node, fieldNames[i], peerSelector, isSolved)) return true;
    }
    return false;
  }
  function visibleMark(el) {
    if (!el || !el.isConnected || !el.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return false;
    var win = el.ownerDocument && el.ownerDocument.defaultView, r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0 && (!win || (r.right + win.scrollX > 0 && r.bottom + win.scrollY > 0));
  }
  function hasVisibleMarker(root, markerSelector, peerSelector) {
    if (is(root, markerSelector) && visibleMark(root)) return true;
    if (typeof root.querySelectorAll !== "function") return false;
    var marks = root.querySelectorAll(markerSelector);
    if (!marks.length) return false;
    var peers = peerSelector ? Array.prototype.slice.call(root.querySelectorAll(peerSelector)) : [];
    for (var i = 0; i < marks.length; i += 1) {
      if (visibleMark(marks[i]) && !insideOtherPeer(marks[i], root, peers, root)) return true;
    }
    return false;
  }
  // FriendlyCaptcha completion uses visible, widget-local DOM markers only (zero reads of response value getters).
  function frcCompleted(el) {
    if (el.getAttribute("data-state") === "completed") return true;
    if (hasVisibleMarker(el, ".frc-success", ".frc-captcha")) return true;
    for (var up = outside(el), hops = 0; up && hops < 3; up = outside(up), hops += 1) {
      if (up.nodeType === 1 && is(up, ".frc-captcha")) {
        return up.getAttribute("data-state") === "completed" || hasVisibleMarker(up, ".frc-success", ".frc-captcha");
      }
    }
    return false;
  }
  function ofFrame(frame) {
    var url;
    try { url = new URL(frame.src, frame.baseURI); } catch (e) { return null; }
    if (!/^https?:$/.test(url.protocol)) return null;
    var host = url.hostname, path = url.pathname, idle = /(?:^|[?&#])size=invisible(?:&|$)/.test(url.search + url.hash);
    var recaptcha = (under(host, "google.com") || under(host, "recaptcha.net")) && /^\/recaptcha\/(?:api2|enterprise)\/(anchor|bframe)$/.exec(path);
    // An open puzzle is a challenge also when its widget is an invisible one.
    if (recaptcha) return recaptcha[1] === "bframe" || !(idle || answered(frame, ["g-recaptcha-response"], 'iframe[src*="/anchor"]')) ? "recaptcha" : null;
    if (under(host, "hcaptcha.com")) return /[#&]frame=challenge(?:&|$)/.test(url.hash) || !(idle || answered(frame, ["h-captcha-response"], 'iframe[src*="hcaptcha.com"]')) ? "hcaptcha" : null;
    if (host === "challenges.cloudflare.com") return "turnstile";
    if (under(host, "captcha-delivery.com")) return "datadome";
    if (under(host, "arkoselabs.com") || under(host, "funcaptcha.com")) return "arkose";
    if (under(host, "awswaf.com")) return "awswaf";
    if (under(host, "geetest.com")) return "geetest";
    if (under(host, "friendlycaptcha.com") || under(host, "frcapi.com")) {
      return frcCompleted(frame) ? null : "friendlycaptcha";
    }
    return null;
  }
  // Turnstile keeps its frame in a closed shadow root. Its field, whatever its name, has the widget's id and stands in the
  // widget's box. A container without one was set up to have none or is still loading.
  var TOKEN = '[id^="cf-chl-widget-"][id$="_response"]';
  var GEETEST_BOX = ".geetest_panel_box, .geetest_popup_box, .geetest_box";
  var GEETEST_ROOT = ".geetest_holder, .geetest_captcha, .geetest_widget";
  var GEETEST_DONE = ".geetest_success, .geetest_lock_success, .geetest_success_radar_tip, .geetest_success_box";
  var AWS_WIDGET = "awswaf-captcha, #amzn-captcha-verify-button, .amzn-captcha-modal, #aws-waf-captcha-container";
  function is(el, selector) { return Element.prototype.matches.call(el, selector); }
  function hasOuter(el, selector) {
    for (var up = outside(el), hops = 0; up && hops < 3; up = outside(up), hops += 1) {
      if (up.nodeType === 1 && is(up, selector)) return true;
    }
    return false;
  }
  function ofElement(el) {
    if (is(el, "#px-captcha")) return "perimeterx";
    if (is(el, TOKEN)) return el.value ? null : "turnstile";
    if (is(el, ".cf-turnstile")) return !el.querySelector(TOKEN) ? "turnstile" : null;
    if (is(el, AWS_WIDGET)) return "awswaf";
    if (is(el, GEETEST_BOX)) return "geetest";
    if (is(el, GEETEST_ROOT)) {
      if (hasOuter(el, GEETEST_ROOT)) return null;
      return hasVisibleMarker(el, GEETEST_DONE, ".geetest_holder, .geetest_captcha") ? null : "geetest";
    }
    if (is(el, ".frc-captcha")) return frcCompleted(el) ? null : "friendlycaptcha";
    if (is(el, "#sec-if-cpt-container, iframe#sec-cpt-if")) return "akamai";
    if (is(el, "#sec-overlay") && el.querySelector('#sec-text-container, #sec-cpt-if, #sec-if-cpt-container, [id^="sec-cpt"]')) return "akamai";
    return null;
  }
  function urlUnder(raw, base, domain, pathRe) {
    var url;
    try { url = new URL(raw, base); } catch (e) { return false; }
    return /^https?:$/.test(url.protocol) && under(url.hostname, domain) && (!pathRe || pathRe.test(url.pathname));
  }
  function hasAkamaiInterstitial(doc) {
    if (doc.querySelector("form#sec-cpt-form")) return true;
    var scripts = doc.querySelectorAll("script[src]");
    for (var s = 0; s < scripts.length; s += 1) {
      var url;
      try { url = new URL(scripts[s].getAttribute("src") || "", doc.baseURI); } catch (e) { continue; }
      if (/^https?:$/.test(url.protocol) && /^\/_sec\/(?:cp_challenge\/|verify(?:\/|$))/i.test(url.pathname)) return true;
    }
    return false;
  }
  function hasAwsWafInterstitial(doc) {
    var scripts = doc.querySelectorAll("script[src]");
    var hasChallengeSdk = false;
    for (var s = 0; s < scripts.length; s += 1) {
      var src = scripts[s].getAttribute("src") || "";
      if (urlUnder(src, doc.baseURI, "captcha.awswaf.com")) return true;
      if (urlUnder(src, doc.baseURI, "awswaf.com", /\/(?:challenge|captcha)\.js$/i)) hasChallengeSdk = true;
    }
    if (hasChallengeSdk && doc.querySelector("#captcha-container, #challenge-container, awswaf-captcha")) return true;
    var forms = doc.querySelectorAll("form[action]");
    for (var f = 0; f < forms.length; f += 1) {
      if (urlUnder(forms[f].getAttribute("action") || "", doc.baseURI, "awswaf.com")) return true;
    }
    return false;
  }
  function interstitial(doc) {
    if (doc.querySelector('script[src*="/cdn-cgi/challenge-platform/"][src*="/orchestrate/"], form[action*="__cf_chl_"]')) return "cloudflare";
    if (hasAkamaiInterstitial(doc)) return "akamai";
    if (hasAwsWafInterstitial(doc)) return "awswaf";
    return null;
  }
  var roots = [document];
  for (var i = 0; i < roots.length; i += 1) {
    var root = roots[i], found = root.nodeType === 9 && interstitial(root);
    if (found) return { vendor: found, kind: "page" };
    var walker = (root.ownerDocument || root).createTreeWalker(root, 1);
    for (var el = walker.nextNode(); el; el = walker.nextNode()) {
      // A form answers with its field of that name.
      if (el.shadowRoot && el.shadowRoot.nodeType === 11) roots.push(el.shadowRoot);
      var frame = el.tagName === "IFRAME", vendor = frame ? (ofFrame(el) || ofElement(el)) : ofElement(el);
      if (vendor && seen(is(el, TOKEN) ? el.parentElement || el : el)) return { vendor: vendor, kind: "widget" };
      // A same-origin frame that shows can hold one too.
      if (frame && el.contentDocument && el.contentDocument.documentElement && seen(el)) roots.push(el.contentDocument);
    }
  }
  return false;
})
