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
  // The field a widget puts its token into stands beside its frame. A field that may be another widget's proves nothing.
  function answered(frame, name, frames) {
    for (var up = frame, hops = 0; up && hops < 3; up = outside(up), hops += 1) {
      var fields = up.querySelectorAll('[name="' + name + '"]');
      if (!fields.length) continue;
      return up.querySelectorAll(frames).length <= fields.length && Array.prototype.every.call(fields, function (field) { return Boolean(field.value); });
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
    if (recaptcha) return recaptcha[1] === "bframe" || !(idle || answered(frame, "g-recaptcha-response", 'iframe[src*="/anchor"]')) ? "recaptcha" : null;
    if (under(host, "hcaptcha.com")) return /[#&]frame=challenge(?:&|$)/.test(url.hash) || !(idle || answered(frame, "h-captcha-response", 'iframe[src*="hcaptcha.com"]')) ? "hcaptcha" : null;
    if (host === "challenges.cloudflare.com") return "turnstile";
    if (under(host, "captcha-delivery.com")) return "datadome";
    if (under(host, "arkoselabs.com") || under(host, "funcaptcha.com")) return "arkose";
    return null;
  }
  // Turnstile keeps its frame in a closed shadow root. Its field, whatever its name, has the widget's id and stands in the
  // widget's box. A container without one was set up to have none or is still loading.
  var TOKEN = '[id^="cf-chl-widget-"][id$="_response"]';
  function is(el, selector) { return Element.prototype.matches.call(el, selector); }
  function ofElement(el) {
    if (is(el, "#px-captcha")) return "perimeterx";
    if (is(el, TOKEN)) return el.value ? null : "turnstile";
    return is(el, ".cf-turnstile") && !el.querySelector(TOKEN) ? "turnstile" : null;
  }
  function interstitial(doc) {
    return doc.querySelector('script[src*="/cdn-cgi/challenge-platform/"][src*="/orchestrate/"], form[action*="__cf_chl_"]') ? "cloudflare" : null;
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
