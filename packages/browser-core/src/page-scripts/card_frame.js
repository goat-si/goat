(function () {
  // What the page shows of an <iframe> (this): the address the page gave it, whether a person can see it, where it is on
  // the page, and whether the page or that address names a gift, loyalty or voucher card. A frame is not seen when it is
  // hidden, tiny, cut away, or where nobody can scroll to. Same-origin frames around it are followed outwards.
  var kind = "(?:e?gift[-_]?card|(?:loyalty|rewards?)[-_]?card|gift[-_]?certificate|voucher)";
  var name = new RegExp("(?:^|[-_])" + kind + "(?:[-_]*(?:form|fields?|container|wrapper|panel|section|number|input|box|code|redeem))*$", "i");
  var address = new URL(this.src, this.baseURI);
  var answer = { src: address.href, shown: false, gift: new RegExp("[?&#](?:type|brand|component|variant)=" + kind, "i").test(address.search + address.hash) };
  function marked(el) {
    var names = [el.getAttribute("id") || "", el.getAttribute("name") || ""].concat((el.getAttribute("class") || "").split(/\s+/));
    var text = [el.getAttribute("title"), el.getAttribute("aria-label")].join(" ");
    return names.some(function (each) { return name.test(each.replace(/([a-z])([A-Z])/g, "$1-$2")); }) ||
      (/gift|loyalty|voucher/i.test(text) && !/credit|debit|bank|payment/i.test(text));
  }
  function outside(el) {
    var root = el.getRootNode();
    return el.assignedSlot || el.parentElement || (root && root.host) || null;
  }
  // The part of [from, to] that a box leaves to see. What a scroll box can scroll back is where the box is.
  function cut(from, to, start, end, overflow, scrolled, least, most) {
    if (overflow === "visible") return [from, to];
    if (!/auto|scroll/.test(overflow)) return [Math.max(from, start), Math.min(to, end)];
    return to - start + scrolled > least && from - start + scrolled < most ? [start, end] : [0, 0];
  }
  var x = 0, y = 0;
  for (var at = this, hops = 0; hops < 8; hops += 1) {
    var win = at.isConnected && at.ownerDocument.defaultView;
    if (!win || !at.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return answer;
    var r = at.getBoundingClientRect(), across = [r.left, r.right], down = [r.top, r.bottom];
    if (r.width < 10 || r.height < 10) return answer;
    var position = win.getComputedStyle(at).position, level = 0;
    for (var up = at; up && up !== at.ownerDocument.body; up = outside(up), level += 1) {
      if (level < 6 && marked(up)) answer.gift = true;
      if (level === 0) continue;
      var style = win.getComputedStyle(up), b = up.getBoundingClientRect();
      // A fixed or absolute box is cut only by the boxes that hold it.
      var holds = style.transform !== "none" || (position === "fixed" ? false : position !== "absolute" || style.position !== "static");
      if (!holds || style.display === "contents") continue;
      position = style.position;
      var left = style.direction === "rtl" ? up.clientWidth - up.scrollWidth : 0;
      across = cut(across[0], across[1], b.left, b.right, style.overflowX, up.scrollLeft, left, left + up.scrollWidth);
      down = cut(down[0], down[1], b.top, b.bottom, style.overflowY, up.scrollTop, 0, up.scrollHeight);
    }
    var page = at.ownerDocument.scrollingElement || at.ownerDocument.documentElement;
    var fixed = position === "fixed", dx = fixed ? 0 : win.scrollX, dy = fixed ? 0 : win.scrollY;
    across = [Math.max(across[0] + dx, 0), Math.min(across[1] + dx, fixed ? win.innerWidth : page.scrollWidth)];
    down = [Math.max(down[0] + dy, 0), Math.min(down[1] + dy, fixed ? win.innerHeight : page.scrollHeight)];
    if (across[1] - across[0] < 10 || down[1] - down[0] < 10) return answer;
    x += r.left + win.scrollX; y += r.top + win.scrollY;
    at = win.frameElement;
    if (!at) return Object.assign(answer, { shown: true, x: x, y: y });
  }
  return answer;
})
