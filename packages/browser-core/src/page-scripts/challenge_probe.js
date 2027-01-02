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
  // The field a widget puts its token into stands beside its frame or container. A field that may be another widget's proves nothing.
  function answered(node, fieldSelector, peerSelector, isSolved) {
    var solved = isSolved || function (field) { return Boolean(field.value); };
    for (var up = node, hops = 0; up && hops < 3; up = outside(up), hops += 1) {
      var fields = up.querySelectorAll(fieldSelector);
      if (!fields.length) continue;
      var peers = Array.prototype.filter.call(up.querySelectorAll(peerSelector), function (peer) {
        return !hasOuter(peer, peerSelector);
      });
      return peers.length <= fields.length && Array.prototype.every.call(fields, solved);
    }
    return false;
  }
  function frcSolved(field) {
    var v = typeof field.value === "string" ? field.value.trim() : "";
    // FriendlyCaptcha writes dot-prefixed status sentinels (.UNSTARTED, .SOLVING, .EXPIRED, ...) until solved.
    return v.length > 0 && v.charAt(0) !== ".";
  }
  function ofFrame(frame) {
    var url;
    try { url = new URL(frame.src, frame.baseURI); } catch (e) { return null; }
    if (!/^https?:$/.test(url.protocol)) return null;
    var host = url.hostname, path = url.pathname, idle = /(?:^|[?&#])size=invisible(?:&|$)/.test(url.search + url.hash);
    var recaptcha = (under(host, "google.com") || under(host, "recaptcha.net")) && /^\/recaptcha\/(?:api2|enterprise)\/(anchor|bframe)$/.exec(path);
    // An open puzzle is a challenge also when its widget is an invisible one.
    if (recaptcha) return recaptcha[1] === "bframe" || !(idle || answered(frame, '[name="g-recaptcha-response"]', 'iframe[src*="/anchor"]')) ? "recaptcha" : null;
    if (under(host, "hcaptcha.com")) return /[#&]frame=challenge(?:&|$)/.test(url.hash) || !(idle || answered(frame, '[name="h-captcha-response"]', 'iframe[src*="hcaptcha.com"]')) ? "hcaptcha" : null;
    if (host === "challenges.cloudflare.com") return "turnstile";
    if (under(host, "captcha-delivery.com")) return "datadome";
    if (under(host, "arkoselabs.com") || under(host, "funcaptcha.com")) return "arkose";
    if (under(host, "awswaf.com")) return "awswaf";
    if (under(host, "geetest.com")) return "geetest";
    if (under(host, "friendlycaptcha.com") || under(host, "frcapi.com")) {
      return answered(frame, 'input[name="frc-captcha-solution"], input[name="frc-captcha-response"]', 'iframe[src*="friendlycaptcha.com"], iframe[src*="frcapi.com"], .frc-captcha', frcSolved) ? null : "friendlycaptcha";
    }
    return null;
  }
  // Turnstile keeps its frame in a closed shadow root. Its field, whatever its name, has the widget's id and stands in the
  // widget's box. A container without one was set up to have none or is still loading.
  var TOKEN = '[id^="cf-chl-widget-"][id$="_response"]';
  var GEETEST_BOX = ".geetest_panel_box, .geetest_popup_box, .geetest_box";
  var GEETEST_ROOT = ".geetest_holder, .geetest_captcha, .geetest_widget";
  var GEETEST_TOKEN = 'input[name="geetest_validate"], input[name="captcha_output"]';
  var FRC_TOKEN = 'input[name="frc-captcha-solution"], input[name="frc-captcha-response"]';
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
      return answered(el, GEETEST_TOKEN, GEETEST_ROOT) ? null : "geetest";
    }
    if (is(el, ".frc-captcha")) return answered(el, FRC_TOKEN, ".frc-captcha", frcSolved) ? null : "friendlycaptcha";
    if (is(el, "#sec-overlay") && el.querySelector('#sec-text-container, #sec-cpt-if, #sec-if-cpt-container, [id^="sec-cpt"]')) return "akamai";
    return null;
  }
  function urlUnder(raw, base, domain, pathRe) {
    var url;
    try { url = new URL(raw, base); } catch (e) { return false; }
    return /^https?:$/.test(url.protocol) && under(url.hostname, domain) && (!pathRe || pathRe.test(url.pathname));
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
    if (doc.querySelector('script[src*="/_sec/cp_challenge/"], script[src*="/_sec/verify"], form#sec-cpt-form, #sec-if-cpt-container, iframe#sec-cpt-if')) return "akamai";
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
      var frame = el.tagName === "IFRAME", vendor = frame ? ofFrame(el) : ofElement(el);
      if (vendor && seen(is(el, TOKEN) ? el.parentElement || el : el)) return { vendor: vendor, kind: "widget" };
      // A same-origin frame that shows can hold one too.
      if (frame && el.contentDocument && el.contentDocument.documentElement && seen(el)) roots.push(el.contentDocument);
    }
  }
  return false;
})
