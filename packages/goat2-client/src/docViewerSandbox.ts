/**
 * Zero-exfiltration document viewer (Files panel HTML documents on Web and Desktop).
 *
 * A document opened from disk or an attachment is untrusted: it is shown, never run. One policy is shared by the Web
 * shell (apps/web/public/doc-viewer-shell.html, generated from buildDocViewerShellHtml), the hosted headers
 * (apps/web/public/_headers) and the Desktop isolated session (apps/desktop/src/security/docViewerIsolation.ts copies
 * DOC_VIEWER_CSP and a parity test pins it here). Only DOC_VIEWER_BOOTSTRAP_SCRIPT may run inside the viewer: it
 * freezes the network APIs, adopts the document through an inert DOMParser pass, counts every blocked load and reports
 * the count and link clicks to the app.
 */

/** The bootstrap that runs inside the opaque-origin viewer before any document content exists. */
export const DOC_VIEWER_BOOTSTRAP_SCRIPT = [
  '(function(){"use strict";',
  "var w=window,d=document,def=Object.defineProperty,info=console.info.bind(console),stringify=JSON.stringify;",
  "var loaded=false,seen=Object.create(null),count=0,scripts=0,timer=0,top=w.parent===w;",
  'var nonce=(/^#([0-9a-f]{32})$/.exec(location.hash)||[])[1]||"";',
  'function post(m){if(top){info("goat-doc-viewer:"+stringify(m));}else{w.parent.postMessage(m,"*");}}',
  "function lock(o,k){if(!o)return;try{delete o[k];}catch(_e){}try{def(o,k,{value:undefined,writable:false,configurable:false,enumerable:false});}catch(_e){}}",
  'var off=["RTCPeerConnection","webkitRTCPeerConnection","RTCDataChannel","RTCRtpSender","RTCRtpReceiver","WebSocket","WebSocketStream","WebTransport","EventSource","Worker","SharedWorker","fetch","XMLHttpRequest","open"];',
  "for(var i=0;i<off.length;i++)lock(w,off[i]);",
  'lock(navigator,"sendBeacon");lock(navigator,"serviceWorker");lock(navigator,"mediaDevices");',
  'function report(){if(timer)return;timer=setTimeout(function(){timer=0;post({type:"goat.docViewer.blocked",count:count,scripts:scripts});},30);}',
  'var KEYWORDS={"":1,inline:1,eval:1,"wasm-eval":1,"trusted-types-policy":1,"trusted-types-sink":1,data:1,blob:1};',
  'function note(raw){var u=String(raw==null?"":raw).trim();if(KEYWORDS[u]||/^(data|blob|javascript|about):/i.test(u))return;',
  "try{u=new URL(u,d.baseURI).href;}catch(_e){}if(seen[u])return;seen[u]=1;count++;report();}",
  'w.addEventListener("securitypolicyviolation",function(e){if(e.isTrusted)note(e.blockedURI);},true);',
  'var FETCHING=/(^|\\s)(stylesheet|icon|apple-touch-icon|apple-touch-icon-precomposed|mask-icon|preload|prefetch|preconnect|dns-prefetch|prerender|modulepreload|manifest|import|compression-dictionary|expect)(\\s|$)/i;',
  'var XL="http://www.w3.org/1999/xlink";',
  'function isScript(el){var t=(el.getAttribute("type")||"").trim().toLowerCase();return !t||/javascript|ecmascript|jscript|livescript|^module$/.test(t);}',
  "function strip(doc){var all,el,j,k,a,name,value;",
  'all=doc.querySelectorAll("script");for(j=0;j<all.length;j++){el=all[j];if(isScript(el)&&!el.hasAttribute("src"))scripts++;note(el.getAttribute("src"));el.remove();}',
  'all=doc.querySelectorAll("iframe,frame,frameset,object,embed,portal,fencedframe,applet");for(j=0;j<all.length;j++){el=all[j];note(el.getAttribute("src"));note(el.getAttribute("data"));el.remove();}',
  'all=doc.querySelectorAll("base,meta[http-equiv]");for(j=0;j<all.length;j++){el=all[j];',
  'if(/^\\s*refresh\\s*$/i.test(el.getAttribute("http-equiv")||"")){value=/url\\s*=\\s*["\']?([^"\';]+)/i.exec(el.getAttribute("content")||"");if(value)note(value[1]);}el.remove();}',
  // Only a rel of exactly "stylesheet" stays (CSP then blocks its load): every rel token acts on its own, and resource
  // hints and prerender run outside CSP, so "stylesheet prerender" or "stylesheet dns-prefetch" must go.
  'all=doc.querySelectorAll("link");for(j=0;j<all.length;j++){el=all[j];value=el.getAttribute("rel")||"";',
  'if(/^\\s*stylesheet\\s*$/i.test(value)){el.setAttribute("rel","stylesheet");el.removeAttribute("as");el.removeAttribute("imagesrcset");el.removeAttribute("imagesizes");el.removeAttribute("blocking");continue;}',
  'if(FETCHING.test(value))note(el.getAttribute("href"));el.remove();}',
  'all=doc.querySelectorAll("set,animate");for(j=0;j<all.length;j++){el=all[j];value=(el.getAttribute("attributeName")||"").trim().toLowerCase();if(value==="href"||value==="xlink:href"||value==="src")el.remove();}',
  'all=doc.querySelectorAll("*");for(j=0;j<all.length;j++){el=all[j];for(k=el.attributes.length-1;k>=0;k--){a=el.attributes[k];name=a.name.toLowerCase();',
  'if(name.indexOf("on")===0){el.removeAttribute(a.name);scripts++;continue;}',
  'if(name==="ping"||name==="attributionsrc"||name==="srcdoc"){el.removeAttribute(a.name);continue;}',
  'if(/^\\s*javascript:/i.test(a.value)){el.removeAttribute(a.name);scripts++;}}}}',
  'function unwrap(doc){var all=doc.querySelectorAll("noscript"),j,el;for(j=0;j<all.length;j++){el=all[j];while(el.firstChild)el.parentNode.insertBefore(el.firstChild,el);el.remove();}}',
  "function load(html){if(loaded)return;loaded=true;",
  'var doc=new DOMParser().parseFromString(String(html),"text/html");strip(doc);unwrap(doc);strip(doc);',
  "var root=d.documentElement,src=doc.documentElement,a,k;",
  'for(k=0;k<src.attributes.length;k++){a=src.attributes[k];if(a.name.toLowerCase().indexOf("on")!==0){try{root.setAttribute(a.name,a.value);}catch(_e){}}}',
  "var kids=doc.head?Array.prototype.slice.call(doc.head.childNodes):[];for(k=0;k<kids.length;k++)d.head.appendChild(d.importNode(kids[k],true));",
  'var body=doc.body?d.importNode(doc.body,true):d.createElement("body");if(d.body)root.replaceChild(body,d.body);else root.appendChild(body);',
  "report();}",
  // Every link click is the viewer's to handle (an SVG animation can retarget a link the attributes call a fragment):
  // fragments scroll by hand, absolute http(s)/mailto links go to the app, nothing else happens.
  "function link(e){if(!e.isTrusted)return;var t=e.target,a=t&&t.closest?t.closest(\"a,area\"):null;if(!a)return;e.preventDefault();",
  'var href=(a.getAttribute("href")||a.getAttributeNS(XL,"href")||"").trim();',
  'if(href.charAt(0)==="#"){var id=href.slice(1),to=null;try{id=decodeURIComponent(id);}catch(_e){}if(id)to=d.getElementById(id)||d.getElementsByName(id)[0]||null;',
  'if(to)to.scrollIntoView();else if(!id||id.toLowerCase()==="top")w.scrollTo(0,0);return;}',
  'if(/^(https?:|mailto:)/i.test(href))post({type:"goat.docViewer.openLink",href:href,metaKey:!!e.metaKey,ctrlKey:!!e.ctrlKey});}',
  'd.addEventListener("click",link,true);d.addEventListener("auxclick",link,true);',
  'd.addEventListener("submit",function(e){e.preventDefault();},true);',
  'var payload=d.getElementById("goat-doc-viewer-payload");',
  'if(payload){var text=payload.textContent||"";payload.remove();d.addEventListener("DOMContentLoaded",function(){load(JSON.parse(text));});}',
  'else if(!top&&nonce){w.addEventListener("message",function(e){var m=e.data;if(loaded||e.source!==w.parent||!m||m.type!=="goat.docViewer.load"||m.nonce!==nonce||typeof m.html!=="string")return;load(m.html);});',
  'post({type:"goat.docViewer.hello",nonce:nonce});}',
  "})();",
].join("");

/**
 * SHA-256 (base64) of DOC_VIEWER_BOOTSTRAP_SCRIPT, the only script DOC_VIEWER_CSP allows. docViewerSandbox.test.ts
 * recomputes it, so an edit to the script without a new hash fails there (and the viewer would stay blank).
 */
export const DOC_VIEWER_BOOTSTRAP_SHA256 = "4zwS4jkdwLlZsSAyKbw+duo9+vGjgdzieCjf3xNINXc=";

/**
 * The shared zero-exfiltration policy: nothing but the bootstrap runs, nothing leaves, nothing frames it but the app.
 * webrtc 'block' is a second layer for engines that know the directive. Chromium does not (it logs it as unrecognized):
 * there the bootstrap, which removes the RTC constructors, is what keeps a document off WebRTC.
 */
export const DOC_VIEWER_CSP = [
  "default-src 'none'",
  `script-src 'sha256-${DOC_VIEWER_BOOTSTRAP_SHA256}'`,
  "style-src 'unsafe-inline'",
  "img-src data: blob:",
  "media-src data: blob:",
  "font-src data:",
  "connect-src 'none'",
  "worker-src 'none'",
  "child-src 'none'",
  "frame-src 'none'",
  "object-src 'none'",
  "form-action 'none'",
  "webrtc 'block'",
  "base-uri 'none'",
  "frame-ancestors 'self'",
].join("; ");

/** DOC_VIEWER_CSP as a header, which (unlike a meta element) can also sandbox the document into an opaque origin. */
export const DOC_VIEWER_HEADER_CSP = `${DOC_VIEWER_CSP}; sandbox allow-scripts`;

/** DOC_VIEWER_CSP as a meta element can carry it: frame-ancestors only works as a header. */
export const DOC_VIEWER_META_CSP = DOC_VIEWER_CSP.split("; ")
  .filter((directive) => !directive.startsWith("frame-ancestors "))
  .join("; ");

/** Permissions-Policy header of every viewer response. */
export const DOC_VIEWER_PERMISSIONS_POLICY =
  "camera=(), microphone=(), geolocation=(), interest-cohort=(), browsing-topics=()";

/** The viewer iframe's sandbox: scripts for the bootstrap only (the CSP allows nothing else); never same-origin,
 * forms, popups, downloads or top navigation. */
export const DOC_VIEWER_IFRAME_SANDBOX = "allow-scripts";

/** The viewer iframe's container policy (the frame-side twin of DOC_VIEWER_PERMISSIONS_POLICY). */
export const DOC_VIEWER_IFRAME_ALLOW = "camera 'none'; microphone 'none'; geolocation 'none'; browsing-topics 'none'";

/** Where the Web shell is served (Vite public folder, hosted _headers, the Desktop app scheme). */
export const DOC_VIEWER_SHELL_PATH = "/doc-viewer-shell.html";

/** Largest document the viewer takes (the html.render page cap, MAX_PAGE_BYTES in goat2-host-assets). */
export const DOC_VIEWER_MAX_DOCUMENT_BYTES = 25 * 1024 * 1024;

/** The console line prefix a top-level (Desktop webview) viewer reports through; main reads it. */
export const DOC_VIEWER_CONSOLE_PREFIX = "goat-doc-viewer:";

export const DOC_VIEWER_LOAD_TYPE = "goat.docViewer.load";
export const DOC_VIEWER_HELLO_TYPE = "goat.docViewer.hello";
export const DOC_VIEWER_BLOCKED_TYPE = "goat.docViewer.blocked";
export const DOC_VIEWER_OPEN_LINK_TYPE = "goat.docViewer.openLink";

const PAYLOAD_ID = "goat-doc-viewer-payload";

function shellHtml(payload: string): string {
  return [
    "<!doctype html>",
    '<html data-goat-doc-viewer="1">',
    "<head>",
    '<meta charset="utf-8">',
    `<meta http-equiv="Content-Security-Policy" content="${DOC_VIEWER_META_CSP}">`,
    '<meta http-equiv="x-dns-prefetch-control" content="off">',
    '<meta name="referrer" content="no-referrer">',
    '<meta name="viewport" content="width=device-width,initial-scale=1">',
    payload,
    `<script>${DOC_VIEWER_BOOTSTRAP_SCRIPT}</script>`,
    "</head>",
    "<body></body>",
    "</html>",
    "",
  ].join("\n");
}

/** The static Web shell (apps/web/public/doc-viewer-shell.html); the document arrives by postMessage. */
export function buildDocViewerShellHtml(): string {
  return shellHtml("");
}

/**
 * The shell with the document carried as an inert JSON data block (Desktop serves this from memory). Every "<" is
 * escaped so the document can never close the block or open a comment in it.
 */
export function buildDocViewerDocument(html: string): string {
  const json = JSON.stringify(html)
    .replace(/</g, "\\u003c")
    .replace(/\u2028/g, "\\u2028")
    .replace(/\u2029/g, "\\u2029");
  return shellHtml(`<script type="application/json" id="${PAYLOAD_ID}">${json}</script>`);
}

/** The app -> viewer message that hands over the document (only to the frame whose hello carried this nonce). */
export function docViewerLoadMessage(
  nonce: string,
  html: string,
): { readonly type: typeof DOC_VIEWER_LOAD_TYPE; readonly nonce: string; readonly html: string } {
  return { type: DOC_VIEWER_LOAD_TYPE, nonce, html };
}

export type DocViewerReport =
  | { readonly kind: "hello"; readonly nonce: string }
  | {
      /** Distinct external URLs the viewer kept the document from reaching. */
      readonly kind: "blocked";
      readonly count: number;
      /** Scripts, handlers and javascript: URLs removed from the document (they never run in the viewer). */
      readonly scripts: number;
    }
  | {
      readonly kind: "open-link";
      readonly href: string;
      readonly metaKey: boolean;
      readonly ctrlKey: boolean;
    };

const MAX_HREF_LENGTH = 8192;
const NONCE_PATTERN = /^[0-9a-f]{32}$/;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function readCount(value: unknown): number | undefined {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : undefined;
}

/** A fresh 128-bit hex nonce for one viewer mount (the caller supplies the random bytes). */
export function docViewerNonce(bytes: Uint8Array): string {
  if (bytes.length !== 16) throw new Error("a document viewer nonce takes 16 random bytes");
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** The shell URL for one mount: the nonce rides in the fragment, which only the shell itself reads. */
export function docViewerShellUrl(nonce: string): string {
  if (!NONCE_PATTERN.test(nonce)) throw new Error("invalid document viewer nonce");
  return `${DOC_VIEWER_SHELL_PATH}#${nonce}`;
}

/** A viewer -> app message (frame postMessage data or a parsed console line), or undefined for anything else. */
export function readDocViewerReport(data: unknown): DocViewerReport | undefined {
  if (!isRecord(data)) return undefined;
  if (data.type === DOC_VIEWER_HELLO_TYPE) {
    return typeof data.nonce === "string" && NONCE_PATTERN.test(data.nonce) ? { kind: "hello", nonce: data.nonce } : undefined;
  }
  if (data.type === DOC_VIEWER_BLOCKED_TYPE) {
    const count = readCount(data.count);
    const scripts = readCount(data.scripts);
    if (count === undefined || scripts === undefined) return undefined;
    return { kind: "blocked", count, scripts };
  }
  if (data.type === DOC_VIEWER_OPEN_LINK_TYPE) {
    const href = data.href;
    if (typeof href !== "string" || href.length === 0 || href.length > MAX_HREF_LENGTH) return undefined;
    if (!/^(https?:|mailto:)/i.test(href)) return undefined;
    return { kind: "open-link", href, metaKey: data.metaKey === true, ctrlKey: data.ctrlKey === true };
  }
  return undefined;
}

/** A Desktop viewer's console line, or undefined when it is not one of the bootstrap's reports. */
export function readDocViewerConsoleReport(message: unknown): DocViewerReport | undefined {
  if (typeof message !== "string" || !message.startsWith(DOC_VIEWER_CONSOLE_PREFIX)) return undefined;
  if (message.length > MAX_HREF_LENGTH + 256) return undefined;
  try {
    return readDocViewerReport(JSON.parse(message.slice(DOC_VIEWER_CONSOLE_PREFIX.length)));
  } catch {
    return undefined;
  }
}
