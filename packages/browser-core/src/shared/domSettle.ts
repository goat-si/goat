// The dom_settle batch step's page script and its reply. The script equals page-scripts/dom_settle.js, which the direct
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
    var observer = new MutationObserver(note);
    // A document observer does not see into shadow roots, so every open one is watched too.
    function watch(root) {
      observer.observe(root, { subtree: true, childList: true, attributes: true, characterData: true });
      scan(root);
    }
    function scan(node) {
      var walker = document.createTreeWalker(node, 1);
      for (var el = node.nodeType === 1 ? node : walker.nextNode(); el && scanned < MAX_SCANNED && roots < MAX_ROOTS; el = walker.nextNode()) {
        scanned += 1;
        if (el.shadowRoot) {
          roots += 1;
          watch(el.shadowRoot);
        }
      }
    }
    function note(records) {
      if (records.length === 0) return;
      mutations += records.length;
      lastAt = now();
      for (var i = 0; i < records.length; i += 1) {
        for (var j = 0; j < records[i].addedNodes.length; j += 1) {
          if (records[i].addedNodes[j].nodeType === 1) scan(records[i].addedNodes[j]);
        }
      }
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
      resolve({ status: status, mutations: mutations });
    }
    function step() {
      if (done) return;
      clear();
      note(observer.takeRecords());
      var at = now();
      var left = args.timeoutMs - (at - started);
      if (document.readyState === "loading") {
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
    watch(document);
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
