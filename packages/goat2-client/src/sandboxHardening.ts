/**
 * Shared zero-exfiltration sandbox hardening and flicker-free double-rAF reveal helpers
 * for untrusted artifact iframes and WebViews across Web, Desktop, and Mobile.
 */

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
 * Runtime guard against child frames, run right after the lockdown and before any author code. A child frame has a fresh
 * window with its own `RTCPeerConnection`. Chromium ignores `webrtc 'block'` and does not apply `frame-src` to
 * `srcdoc` and `javascript:` children, so the guard removes the frames before their document can commit:
 * - A `MutationObserver` on the document takes `iframe`, `frame` and `fencedframe` out in a microtask. A child document
 *   commits in a later task. Only added nodes are checked, so a busy visual pays nothing for the size of its page.
 * - `attachShadow` queues the microtask that observes the new root before it attaches it, so no error in between can leave
 *   a root unobserved. Roots are never clonable, because a clone would be a root nobody observes.
 * - A closed declarative shadow root cannot be observed at all, so the parser must not see one. `shadowrootmode` is renamed
 *   to `shadowrootmodx` in the page text (`neutralizeDeclarativeShadow`), in `document.write` and in every method that can
 *   parse one: `setHTML`, `parseHTML`, `appendHTML` and the like, with and without `Unsafe`. The safe ones drop frames but
 *   keep the root, and a frame can be added to it later. Their `stream*` forms throw. The guard attaches the renamed roots
 *   itself once parsing has ended.
 * - `document.write` can build one tag from several writes, nested ones included, so a rename alone is not enough. Every
 *   written `<template` gets an invalid `shadowrootmode` first: of two attributes with one name the parser keeps the first,
 *   whatever is written after it. A write that ends inside `<template` itself keeps those characters for the next write.
 * It keeps its own copies of the built-ins it needs and gives option objects a null prototype, so later changes by the
 * author do not reach it. It does not stop the frame from navigating itself.
 */
const SANDBOX_FRAME_GUARD_LINES = [
  '(function(){"use strict";',
  'var MO=window.MutationObserver;if(!MO||typeof document==="undefined"||typeof Element==="undefined"||!Element.prototype.attachShadow)return;',
  'var def=Object.defineProperty,desc=Object.getOwnPropertyDescriptor,names=Object.getOwnPropertyNames,run=Reflect.apply;',
  'var mark=desc(window,"__goatSandboxFrameGuard");if(mark&&mark.value===true&&mark.configurable===false&&mark.writable===false)return;',
  'function lock(obj,key,val){def(obj,key,{value:val,writable:false,configurable:false,enumerable:false});}',
  'function getter(type,key){return desc(type.prototype,key).get;}',
  'var EP=Element.prototype,DP=Document.prototype,FP=DocumentFragment.prototype,RP=RegExp.prototype;',
  'var attach=EP.attachShadow,remove=EP.remove,getAttr=EP.getAttribute,dropAttr=EP.removeAttribute,matches=EP.matches,findIn=EP.querySelector,findDoc=DP.querySelector,findRoot=FP.querySelector,append=FP.append;',
  'var observe=MO.prototype.observe,later=window.queueMicrotask,replace=RP[Symbol.replace],exec=RP.exec,lower=String.prototype.toLowerCase;',
  'var parentOf=getter(Node,"parentNode"),typeOf=getter(Node,"nodeType"),contentOf=getter(HTMLTemplateElement,"content"),stateOf=getter(Document,"readyState"),addedOf=getter(MutationRecord,"addedNodes"),countOf=getter(NodeList,"length");',
  'var FRAMES="iframe,frame,fencedframe",ROOTS="template[shadowrootmodx]",ANY=FRAMES+","+ROOTS;',
  'function sealed(re,flags){def(re,"exec",{value:exec});def(re,"flags",{value:flags});return re;}',
  'var modeName=sealed(/(shadowrootmod)e/gi,"gi"),openTag=sealed(/(<template)(?=[\\s\\/>])/gi,"gi"),cutTag=sealed(/<(?:t(?:e(?:m(?:p(?:l(?:a(?:te?)?)?)?)?)?)?)?$/i,"i"),slice=String.prototype.slice,held="",heldFor=null;',
  'function clean(html){return run(replace,modeName,[html,"$1x"]);}',
  'function has(el,name){return run(getAttr,el,["shadowroot"+name])!==null;}',
  'function sweep(root,find){var el,mode,host,made;while((el=run(find,root,[FRAMES])))run(remove,el,[]);',
  'if(run(stateOf,document,[])!=="loading")while((el=run(find,root,[ROOTS]))){mode=run(lower,run(getAttr,el,["shadowrootmodx"]),[]);run(dropAttr,el,["shadowrootmodx"]);if(mode!=="open"&&mode!=="closed")continue;host=run(parentOf,el,[]);try{made=run(attachGuarded,host,[{__proto__:null,mode:mode,delegatesFocus:has(el,"delegatesfocus"),serializable:has(el,"serializable")}]);run(append,made,[run(contentOf,el,[])]);run(remove,el,[]);}catch(_e){}}}',
  'function watch(root,find){run(observe,new MO(function(records){for(var i=0;i<records.length;i++){var list=run(addedOf,records[i],[]),n=run(countOf,list,[]);for(var j=0;j<n;j++)if(run(typeOf,list[j],[])===1&&(run(matches,list[j],[ANY])||run(findIn,list[j],[ANY]))){sweep(root,find);return;}}}),[root,{__proto__:null,childList:true,subtree:true}]);sweep(root,find);}',
  'function attachGuarded(init){var made=null,opts={__proto__:null,mode:init.mode,clonable:false},v;if((v=init.delegatesFocus)!==undefined)opts.delegatesFocus=v;if((v=init.slotAssignment)!==undefined)opts.slotAssignment=v;if((v=init.serializable)!==undefined)opts.serializable=v;if((v=init.customElementRegistry)!==undefined)opts.customElementRegistry=v;run(later,window,[function(){if(made)watch(made,findRoot);}]);made=run(attach,this,[opts]);return made;}',
  'function guardWrite(end){var orig=DP.write;return function(){var html=heldFor===this?held:"";for(var i=0;i<arguments.length;i++)html+=`${arguments[i]}`;html=run(replace,openTag,[clean(html+end),"$1 shadowrootmode=x"]);var cut=run(exec,cutTag,[html]);held=cut?run(slice,html,[cut.index]):"";heldFor=this;return run(orig,this,[cut?run(slice,html,[0,cut.index]):html]);};}',
  'function guardHtml(owner,key){var orig=owner[key];lock(owner,key,/^stream/i.test(key)?function(){throw new TypeError("Sandbox streaming HTML blocked");}:function(html,options){html=clean(`${html}`);return run(orig,this,options===undefined?[html]:[html,options]);});}',
  'lock(window,"__goatSandboxFrameGuard",true);watch(document,findDoc);document.addEventListener("DOMContentLoaded",function(){sweep(document,findDoc);});',
  'lock(EP,"attachShadow",attachGuarded);var write=guardWrite(""),writeln=guardWrite("\\n");lock(DP,"write",write);lock(DP,"writeln",writeln);',
  'var types=names(window);for(var i=0;i<types.length;i++){var own=desc(window,types[i]),type=own&&own.value;if(typeof type!=="function"||!type.prototype)continue;var sides=[type,type.prototype];for(var s=0;s<2;s++){var keys=names(sides[s]);for(var k=0;k<keys.length;k++)if(/^(?:set|parse|after|append|before|prepend|replaceWith|stream[A-Za-z]*)HTML(?:Unsafe)?$/.test(keys[k]))guardHtml(sides[s],keys[k]);}}',
  '})();',
];

/**
 * Runtime lockdown snippet injected at the start of sandboxed artifact / live-html bootstrap
 * scripts before any author code runs. Provides engine-level defense-in-depth alongside CSP:
 * - Neutralizes WebRTC (`RTCPeerConnection`, `webkitRTCPeerConnection`, `mozRTCPeerConnection`, `RTCDataChannel`)
 * - Neutralizes Workers & Service Workers (`Worker`, `SharedWorker`, `navigator.serviceWorker`)
 * - Neutralizes network streaming / beacons (`WebSocket`, `EventSource`, `navigator.sendBeacon`)
 * - Neutralizes media capture & popups (`navigator.mediaDevices`, `window.open`)
 * - Guards `fetch` and `XMLHttpRequest.prototype.open` against `http(s):`, `ws(s):`, and `//` egress
 *   while keeping `data:` and `blob:` usable for offline visualizations.
 * - Removes child frames before they run (`SANDBOX_FRAME_GUARD_LINES`)
 *
 * After a change, regenerate the two copies: `crates/goat2-host-assets/src/assets/sandbox_lockdown.js` (this text) and
 * `apps/web/public/live-visual-shell.html` (`buildLiveVisualShellHtml()`). Tests compare both byte for byte.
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
  ...SANDBOX_FRAME_GUARD_LINES,
].join("");

/**
 * Renames `shadowrootmode` to `shadowrootmodx` in a page's text (same length, still a valid identifier in a script), so the
 * parser creates no declarative shadow root before the frame guard can observe it. The guard attaches the roots after
 * parsing. The same rule as `neutralize_declarative_shadow` in `crates/goat2-host-assets`.
 */
export function neutralizeDeclarativeShadow(html: string): string {
  return html.replace(/(shadowrootmod)e/gi, "$1x");
}

/**
 * Prepends the runtime-idempotent zero-exfil lockdown script right after any leading
 * `<!doctype ...>` (preserving standards mode) so author scripts inside untrusted artifact
 * documents cannot invoke WebRTC, Workers, WebSocket, EventSource, sendBeacon, or network fetch/XHR.
 * Always injects unconditionally (never trusts substring markers in untrusted HTML); repeated
 * execution is a safe runtime no-op via the non-configurable `__goatSandboxEgressLocked` guard. Declarative shadow roots in
 * the document are renamed for the frame guard (`neutralizeDeclarativeShadow`).
 */
export function injectSandboxEgressLockdown(html: string): string {
  if (typeof html !== "string") {
    return html;
  }
  html = neutralizeDeclarativeShadow(html);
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
