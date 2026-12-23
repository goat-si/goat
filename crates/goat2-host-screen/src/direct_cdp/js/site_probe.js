(function () {
  var nav = performance.getEntriesByType("navigation")[0];
  var ms = function (v) { return typeof v === "number" && v >= 0 ? Math.round(v) : null; };
  var timing = nav ? {
    ttfbMs: ms(nav.responseStart - nav.requestStart),
    domContentLoadedMs: ms(nav.domContentLoadedEventEnd - nav.startTime),
    loadMs: ms(nav.loadEventEnd - nav.startTime),
    transferBytes: ms(nav.transferSize)
  } : null;
  // Key names only: a stored value is never read.
  var keys = function (area) {
    try {
      var store = window[area];
      var out = [];
      for (var i = 0; i < Math.min(store.length, 64); i += 1) {
        var key = store.key(i);
        if (typeof key === "string" && key.length <= 128) out.push(key);
      }
      return { keys: out, total: store.length };
    } catch (e) { return null; }
  };
  return {
    title: String(document.title || ""),
    timing: timing,
    dom: {
      elements: document.getElementsByTagName("*").length,
      frames: window.frames.length,
      scripts: document.scripts.length,
      images: document.images.length,
      forms: document.forms.length,
      links: document.links.length
    },
    storage: { local: keys("localStorage"), session: keys("sessionStorage") }
  };
})
