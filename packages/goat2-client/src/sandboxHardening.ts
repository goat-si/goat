/**
 * Shared zero-exfiltration sandbox hardening and flicker-free double-rAF reveal helpers
 * for untrusted artifact iframes and WebViews across Web, Desktop, and Mobile.
 */

export const SANDBOX_BLOCKED_EGRESS_SCHEMES = ["http:", "https:", "ws:", "wss:"] as const;

/**
 * Strict iframe `allow` attribute permissions policy denying hardware, sensor, clipboard,
 * payment, and capture features inside untrusted artifact and live-html frames.
 */
export const ARTIFACT_IFRAME_PERMISSIONS_POLICY = [
  "accelerometer 'none'",
  "autoplay 'none'",
  "bluetooth 'none'",
  "camera 'none'",
  "clipboard-read 'none'",
  "clipboard-write 'none'",
  "display-capture 'none'",
  "encrypted-media 'none'",
  "fullscreen 'none'",
  "gamepad 'none'",
  "geolocation 'none'",
  "gyroscope 'none'",
  "hid 'none'",
  "idle-detection 'none'",
  "local-fonts 'none'",
  "magnetometer 'none'",
  "microphone 'none'",
  "midi 'none'",
  "payment 'none'",
  "picture-in-picture 'none'",
  "publickey-credentials-create 'none'",
  "publickey-credentials-get 'none'",
  "screen-wake-lock 'none'",
  "serial 'none'",
  "storage-access 'none'",
  "usb 'none'",
  "web-share 'none'",
  "window-management 'none'",
  "xr-spatial-tracking 'none'",
].join("; ");

/**
 * Returns true if `rawUrl` targets an external network scheme (`http:`, `https:`, `ws:`, `wss:`,
 * or protocol-relative `//`) that must be blocked inside zero-exfil sandboxes.
 * Inline `data:` and `blob:` resources remain permitted for offline canvases and charts.
 */
export function isBlockedSandboxEgressUrl(rawUrl: string): boolean {
  if (typeof rawUrl !== "string") return false;
  const normalized = rawUrl.replace(/[\u0000-\u0020]+/g, "").toLowerCase();
  if (normalized.length === 0) return false;
  if (normalized.startsWith("//")) return true;
  return SANDBOX_BLOCKED_EGRESS_SCHEMES.some((scheme) => normalized.startsWith(scheme));
}

/**
 * Runtime lockdown snippet injected at the start of sandboxed artifact / live-html bootstrap
 * scripts before any author code runs. Provides engine-level defense-in-depth alongside CSP:
 * - Neutralizes WebRTC (`RTCPeerConnection`, `webkitRTCPeerConnection`, `mozRTCPeerConnection`, `RTCDataChannel`)
 * - Neutralizes Workers & Service Workers (`Worker`, `SharedWorker`, `navigator.serviceWorker`)
 * - Neutralizes network streaming / beacons (`WebSocket`, `EventSource`, `navigator.sendBeacon`)
 * - Neutralizes media capture & popups (`navigator.mediaDevices`, `window.open`)
 * - Guards `fetch` and `XMLHttpRequest.prototype.open` against `http(s):`, `ws(s):`, and `//` egress
 *   while keeping `data:` and `blob:` usable for offline visualizations.
 */
export const SANDBOX_EGRESS_LOCKDOWN_SNIPPET = [
  '(function(){"use strict";',
  'var d=Object.getOwnPropertyDescriptor(window,"__goatSandboxEgressLocked");if(d&&d.value===true&&d.configurable===false&&d.writable===false)return;',
  'var def=Object.defineProperty,refApply=Reflect.apply;',
  'function lock(obj,key,val){if(!obj)return;try{delete obj[key];}catch(_e){}try{def(obj,key,{value:val,writable:false,configurable:false,enumerable:false});}catch(_e){}}',
  'lock(window,"__goatSandboxEgressLocked",true);',
  'function isBlockedUrl(raw){var s=String(raw==null?"":raw).replace(/[\\u0000-\\u0020]+/g,"").toLowerCase();return s.indexOf("//")===0||/^(?:https?:|wss?:)/.test(s);}',
  'var blockedGlobals=["RTCPeerConnection","webkitRTCPeerConnection","mozRTCPeerConnection","RTCDataChannel","Worker","SharedWorker","WebSocket","EventSource"];',
  'for(var i=0;i<blockedGlobals.length;i++){lock(window,blockedGlobals[i],undefined);}',
  'lock(window,"open",function(){return null;});',
  'if(typeof navigator!=="undefined"&&navigator){lock(navigator,"serviceWorker",undefined);lock(navigator,"mediaDevices",undefined);lock(navigator,"sendBeacon",function(){return false;});}',
  'if(typeof window.fetch==="function"){var origFetch=window.fetch;lock(window,"fetch",function(input,init){var u=typeof input==="string"?input:(input&&typeof input==="object"&&"url" in input?input.url:String(input));if(isBlockedUrl(u)){return Promise.reject(new TypeError("Sandbox network egress blocked"));}return refApply(origFetch,this,[input,init]);});}',
  'if(typeof window.XMLHttpRequest==="function"&&window.XMLHttpRequest.prototype&&typeof window.XMLHttpRequest.prototype.open==="function"){var origOpen=window.XMLHttpRequest.prototype.open;lock(window.XMLHttpRequest.prototype,"open",function(method,url){if(isBlockedUrl(url)){throw new TypeError("Sandbox network egress blocked");}return refApply(origOpen,this,arguments);});}',
  '})();',
].join("");

/**
 * Prepends the runtime-idempotent zero-exfil lockdown script right after any leading
 * `<!doctype ...>` (preserving standards mode) so author scripts inside untrusted artifact
 * documents cannot invoke WebRTC, Workers, WebSocket, EventSource, sendBeacon, or network fetch/XHR.
 * Always injects unconditionally (never trusts substring markers in untrusted HTML); repeated
 * execution is a safe runtime no-op via the non-configurable `__goatSandboxEgressLocked` guard.
 */
export function injectSandboxEgressLockdown(html: string): string {
  if (typeof html !== "string") {
    return html;
  }
  const scriptTag = `<script>${SANDBOX_EGRESS_LOCKDOWN_SNIPPET}</script>`;
  const trimmed = html.replace(/^[\uFEFF \t\r\n]+/, "");
  const lead = html.length - trimmed.length;
  if (trimmed.slice(0, 9).toLowerCase() === "<!doctype") {
    const end = trimmed.indexOf(">");
    if (end !== -1) {
      const at = lead + end + 1;
      return html.slice(0, at) + scriptTag + html.slice(at);
    }
  }
  return scriptTag + html;
}

export type AnimationFrameCallback = (timestamp: number) => void;

export interface DoubleRafScheduler {
  readonly requestAnimationFrame: (callback: AnimationFrameCallback) => number;
  readonly cancelAnimationFrame: (handle: number) => void;
}

interface GlobalWithRaf {
  readonly requestAnimationFrame?: (callback: AnimationFrameCallback) => number;
  readonly cancelAnimationFrame?: (handle: number) => void;
}

/**
 * Defers revealing a newly loaded artifact frame or WebView across two animation frames
 * so the browser/WebView completes layout and first paint before opacity transitions to 1,
 * eliminating white/unstyled flash. Returns a cleanup function that cancels pending frames.
 */
export function scheduleDoubleRafReveal(
  onReveal: () => void,
  scheduler?: DoubleRafScheduler,
): () => void {
  const host = globalThis as unknown as GlobalWithRaf;
  const raf =
    scheduler?.requestAnimationFrame ??
    (typeof host.requestAnimationFrame === "function"
      ? host.requestAnimationFrame.bind(globalThis)
      : null);
  const caf =
    scheduler?.cancelAnimationFrame ??
    (typeof host.cancelAnimationFrame === "function"
      ? host.cancelAnimationFrame.bind(globalThis)
      : null);

  if (raf === null) {
    onReveal();
    return () => {};
  }

  let cancelled = false;
  let frame1: number | null = null;
  let frame2: number | null = null;

  frame1 = raf(() => {
    frame1 = null;
    if (cancelled) return;
    frame2 = raf(() => {
      frame2 = null;
      if (cancelled) return;
      onReveal();
    });
  });

  return () => {
    cancelled = true;
    if (frame1 !== null && caf !== null) caf(frame1);
    if (frame2 !== null && caf !== null) caf(frame2);
    frame1 = null;
    frame2 = null;
  };
}
