// The dom_settle page script and its reply. The script equals page-scripts/dom_settle.js, which the direct
// browser engine embeds (browserCore.test.ts compares them).

export const DOM_SETTLE_DEFAULTS = { quietMs: 80, noisyCeilingMs: 600, timeoutMs: 1_500 } as const;
export const DOM_SETTLE_BOUNDS = { quietMs: [20, 1_000], noisyCeilingMs: [50, 5_000], timeoutMs: [50, 10_000] } as const;

export interface DomSettleArgs {
  readonly quietMs: number;
  readonly noisyCeilingMs: number;
  readonly timeoutMs: number;
}

/** noisy: a parsed page still changed at the ceiling. timeout: the time ran out first. */
export type DomSettleStatus = "settled" | "noisy" | "timeout";

export interface DomSettleReply {
  readonly status: DomSettleStatus;
  /** How many DOM changes the script saw. */
  readonly mutations: number;
}

export const DOM_SETTLE_FUNCTION = `(function (args) {
  var FRAME_FALLBACK_MS = 100;
  var MAX_SCANNED = 20000;
  var MAX_ROOTS = 256;
  var MAX_FRAME_DEPTH = 5;
  // One clock decides everything: a throttled page may run a timer late, never early.
  function now() { return performance.now(); }
  var started = now();
  return new Promise(function (resolve) {
    var mutations = 0;
    var lastAt = started;
    var parsedAt = null;
    var scanned = 0;
    var roots = 0;
    var timer = null;
    var frame = null;
    var done = false;
    var watchedRoots = typeof WeakSet === "function" ? new WeakSet() : null;
    var watchedFrames = typeof WeakSet === "function" ? new WeakSet() : null;
    var docDepth = typeof WeakMap === "function" ? new WeakMap() : null;
    var frameDocs = [];
    var listeners = [];
    var observer = new MutationObserver(note);
    function sameOriginDoc(el) {
      try {
        var doc = el.contentDocument;
        if (!doc || doc.nodeType !== 9) return null;
        var win = doc.defaultView;
        if (win && typeof window !== "undefined" && window.origin && window.origin !== "null" && win.origin !== window.origin) {
          return null;
        }
        // Touching documentElement verifies same-origin access even for opaque or mocked origins.
        void doc.documentElement;
        return doc;
      } catch (_) {
        return null;
      }
    }
    function recordFrameDoc(doc, depth) {
      if (docDepth) docDepth.set(doc, depth);
      if (frameDocs.indexOf(doc) === -1 && frameDocs.length < MAX_ROOTS) frameDocs.push(doc);
    }
    function watchFrame(el, depth) {
      if (depth >= MAX_FRAME_DEPTH || roots >= MAX_ROOTS) return;
      var doc = sameOriginDoc(el);
      if (doc) {
        recordFrameDoc(doc, depth + 1);
        watch(doc, depth + 1);
      }
      if (typeof el.addEventListener === "function" && listeners.length < MAX_ROOTS && (!watchedFrames || !watchedFrames.has(el))) {
        if (watchedFrames) watchedFrames.add(el);
        var onLoad = function () {
          if (done) return;
          var nextDoc = sameOriginDoc(el);
          if (!nextDoc) return;
          mutations += 1;
          lastAt = now();
          recordFrameDoc(nextDoc, depth + 1);
          watch(nextDoc, depth + 1);
        };
        el.addEventListener("load", onLoad);
        listeners.push([el, onLoad]);
      }
    }
    // A document observer does not see into shadow roots or same-origin iframes, so every open one is watched too.
    function watch(root, depth) {
      if (!root || roots >= MAX_ROOTS) return;
      if (watchedRoots && watchedRoots.has(root)) return;
      if (watchedRoots) watchedRoots.add(root);
      roots += 1;
      try {
        observer.observe(root, { subtree: true, childList: true, attributes: true, characterData: true });
      } catch (_) {
        return;
      }
      scan(root, depth);
    }
    function scan(node, depth) {
      var owner = node.nodeType === 9 ? node : (node.ownerDocument || document);
      var walker = (owner && typeof owner.createTreeWalker === "function" ? owner : document).createTreeWalker(node, 1);
      for (var el = node.nodeType === 1 ? node : walker.nextNode(); el && scanned < MAX_SCANNED && roots < MAX_ROOTS; el = walker.nextNode()) {
        scanned += 1;
        if (el.shadowRoot) {
          watch(el.shadowRoot, depth);
        }
        var tag = el.tagName;
        if (tag === "IFRAME" || tag === "FRAME" || tag === "iframe" || tag === "frame") {
          watchFrame(el, depth);
        }
      }
    }
    function note(records) {
      if (records.length === 0) return;
      mutations += records.length;
      lastAt = now();
      for (var i = 0; i < records.length; i += 1) {
        for (var j = 0; j < records[i].addedNodes.length; j += 1) {
          var added = records[i].addedNodes[j];
          if (added && added.nodeType === 1) {
            var depth = (docDepth && added.ownerDocument && docDepth.get(added.ownerDocument)) || 0;
            scan(added, depth);
          }
        }
      }
    }
    function anyLoading() {
      if (document.readyState === "loading") return true;
      for (var i = 0; i < frameDocs.length; i += 1) {
        try {
          if (frameDocs[i].defaultView && frameDocs[i].readyState === "loading") return true;
        } catch (_) {}
      }
      return false;
    }
    function clear() {
      if (timer !== null) clearTimeout(timer);
      if (frame !== null) cancelAnimationFrame(frame);
      timer = null;
      frame = null;
    }
    function finish(status) {
      done = true;
      clear();
      observer.disconnect();
      for (var i = 0; i < listeners.length; i += 1) {
        try { listeners[i][0].removeEventListener("load", listeners[i][1]); } catch (_) {}
      }
      listeners.length = 0;
      frameDocs.length = 0;
      resolve({ status: status, mutations: mutations });
    }
    function step() {
      if (done) return;
      clear();
      note(observer.takeRecords());
      var at = now();
      var left = args.timeoutMs - (at - started);
      if (anyLoading()) {
        if (left <= 0) finish("timeout");
        else timer = setTimeout(step, Math.min(args.quietMs, left));
        return;
      }
      if (parsedAt === null) parsedAt = at;
      var quietLeft = args.quietMs - (at - lastAt);
      var ceilingLeft = args.noisyCeilingMs - (at - parsedAt);
      if (quietLeft <= 0) {
        // A hidden page draws no frames and gets its timers late, so the quiet time decides alone.
        if (document.visibilityState === "hidden") finish("settled");
        else confirmOnFrame();
      }
      else if (ceilingLeft <= 0) finish("noisy");
      else if (left <= 0) finish("timeout");
      else timer = setTimeout(step, Math.min(quietLeft, ceilingLeft, left));
    }
    // Work queued for the next frame still counts. A visible page that draws no frames is checked on a timer.
    function confirmOnFrame() {
      var seen = mutations;
      var check = function () {
        if (done) return;
        clear();
        note(observer.takeRecords());
        if (mutations === seen) finish("settled");
        else if (now() - parsedAt >= args.noisyCeilingMs) finish("noisy");
        else if (now() - started >= args.timeoutMs) finish("timeout");
        else step();
      };
      frame = requestAnimationFrame(check);
      timer = setTimeout(check, Math.min(FRAME_FALLBACK_MS, Math.max(0, args.timeoutMs - (now() - started))));
    }
    if (docDepth) docDepth.set(document, 0);
    watch(document, 0);
    step();
  });
})
`;

export const domSettleExpression = (args: DomSettleArgs): string => `${DOM_SETTLE_FUNCTION.trimEnd()}(${JSON.stringify(args)})`;

export function parseDomSettleReply(raw: unknown): DomSettleReply | null {
  if (raw === null || typeof raw !== "object") return null;
  const { status, mutations } = raw as { readonly status?: unknown; readonly mutations?: unknown };
  if (status !== "settled" && status !== "noisy" && status !== "timeout") return null;
  return typeof mutations === "number" && Number.isSafeInteger(mutations) && mutations >= 0 ? { status, mutations } : null;
}
