(function(selector) {
  var el = null;
  try {
    el = document.querySelector(selector);
  } catch (e) {
    return null;
  }
  if (!el || !el.isConnected) return null;
  var preRect = el.getBoundingClientRect();
  if (preRect.width === 0 && preRect.height === 0) return null;
  if (typeof el.scrollIntoView === "function") {
    el.scrollIntoView({ block: "center", inline: "center" });
  }
  var rect = el.getBoundingClientRect();
  if (rect.width === 0 && rect.height === 0) return { hiddenAfterScroll: true };
  return { x: Math.round(rect.left + rect.width / 2), y: Math.round(rect.top + rect.height / 2) };
})
