import {
  HTML_RENDER_COLUMN_WIDTH,
  HTML_RENDER_MAX_FIT_HEIGHT,
} from "@goat2/contracts/agentSurface/html";
import {
  HTML_RENDER_MIN_HEIGHT,
  HTML_RENDER_DEFAULT_HEIGHT,
  WIDGET_STREAM_MAX_BYTES,
  LIVE_VISUAL_HEIGHT_STEP_PX,
  LIVE_VISUAL_READY_MIN_HEIGHT_PX,
  clampHtmlRenderHeight,
  htmlRenderTheme,
  GOAT_VIZ_HANDSHAKE_TYPE,
  GOAT_VIZ_PATCH_TYPE,
  GOAT_VIZ_THEME_TYPE,
  GOAT_VIZ_READY_TYPE,
  GOAT_VIZ_SIZE_TYPE,
  GOAT_VIZ_ERROR_TYPE,
  GOAT_VIZ_OPEN_LINK_TYPE,
  HOST_CONTEXT_CHANGED_METHOD,
  OPEN_LINK_METHOD,
  SIZE_CHANGED_METHOD,
  GOAT_SHORTCUTS_METHOD,
  GOAT_KEY_DOWN_METHOD,
  GOAT_OPEN_IMAGE_METHOD,
  THEME_FRAGMENT_KEY,
  GOAT_VIZ_CSP,
  type HtmlRenderReference,
  type HtmlRenderTheme,
  GOAT_VIZ_STATE_WRITE_TYPE,
  WIDGET_STATE_MAX_BYTES,
  type GoatVizStateWriteMessage,
} from "@goat2/client/html-render";
import type { ThemeColors } from "@goat2/client/theme-palettes";
import { EVENT_CODE_SHORTCUT_KEYS } from "./keybindings.ts";

// The protocol and theme moved to @goat2/client (Cut 2B): the web seam imports them from there; v1 callers keep this
// path. Frame fitting stays here with the contract's height ceiling, and so does the frame document, which takes the
// default palettes from its caller (HtmlRenderDefaultPalettes): the web's code well differs from the phone's.
export * from "@goat2/client/html-render";
export { HTML_RENDER_COLUMN_WIDTH };

// Only v1 tests call this, so it stays with v1 instead of shipping in @goat2/client without a caller.
export function readGoatVizStateWrite(data: unknown): GoatVizStateWriteMessage | undefined {
  if (typeof data !== "object" || data === null) return undefined;
  const { type, modelContent, privateContent } = data as Record<string, unknown>;
  if (type !== GOAT_VIZ_STATE_WRITE_TYPE) return undefined;
  try {
    const serialized = JSON.stringify({ modelContent, privateContent });
    if (new TextEncoder().encode(serialized).byteLength > WIDGET_STATE_MAX_BYTES) return undefined;
  } catch {
    return undefined;
  }
  return { type: GOAT_VIZ_STATE_WRITE_TYPE, modelContent, privateContent };
}

/**
 * A page even a few pixels taller than its frame scrolls inside it and takes
 * the reader's scroll, so the frame fits the page. A client that measured the
 * live page passes `contentHeight`, which wins over any initial height hint.
 */
export function htmlRenderFrameHeight(
  reference: HtmlRenderReference,
  _width: number,
  contentHeight?: number,
): number {
  if (contentHeight !== undefined && Number.isFinite(contentHeight)) {
    return Math.min(
      HTML_RENDER_MAX_FIT_HEIGHT,
      Math.max(HTML_RENDER_MIN_HEIGHT, Math.ceil(contentHeight)),
    );
  }
  if (reference.height !== undefined && Number.isFinite(reference.height)) {
    return clampHtmlRenderHeight(reference.height);
  }
  return HTML_RENDER_DEFAULT_HEIGHT;
}

/**
 * Monotonic stepped height growth during streaming (64-80px quantum) to cut
 * virtualized timeline reflows by ~95%, snapping to the exact measured height
 * once `isFinal` is reached.
 */
export function stepLiveVisualHeight(
  currentHeight: number,
  reportedHeight: number,
  isFinal: boolean,
  stepPx: number = LIVE_VISUAL_HEIGHT_STEP_PX,
): number {
  if (!Number.isFinite(reportedHeight) || reportedHeight <= 0) {
    return currentHeight;
  }
  const bounded = Math.min(
    HTML_RENDER_MAX_FIT_HEIGHT,
    Math.max(LIVE_VISUAL_READY_MIN_HEIGHT_PX, Math.ceil(reportedHeight)),
  );
  if (isFinal) {
    return bounded;
  }
  const quantum = Math.max(64, Math.min(80, Math.round(stepPx)));
  const stepped = Math.ceil(bounded / quantum) * quantum;
  return Math.max(currentHeight, stepped);
}

function rootRule(theme: HtmlRenderTheme): string {
  const declarations = Object.entries(theme.variables)
    .map(([name, value]) => `${name}:${value};`)
    .join("");
  return `:root{color-scheme:${theme.appearance};${declarations}}`;
}

const GOAT_VIZ_KIT_CSS = [
  ":root{--hairline-width:1px}",
  "@media (resolution >= 1.5x){:root{--hairline-width:0.5px}}",
  "*,*::before,*::after{box-sizing:border-box}",
  "html{background:transparent;color:var(--foreground);font-family:var(--font-sans);font-size:max(12px,calc(14px * var(--goat-font-scale,1)));line-height:1.5;-webkit-font-smoothing:antialiased;-webkit-text-size-adjust:100%;scrollbar-width:none}",
  "html::-webkit-scrollbar{display:none}",
  "body{margin:0;padding:0;background:transparent;color:var(--foreground);overflow-x:hidden}",
  "body.goat-fullscreen{background:var(--surface-canvas,var(--background));padding:16px;padding-bottom:calc(16px + env(safe-area-inset-bottom,0px))}",
  "#goat-viz-root{width:100%;min-width:0;overflow-y:hidden;touch-action:pan-y}",
  "p,li,blockquote{line-height:1.65;word-break:keep-all;overflow-wrap:break-word}",
  "strong,b{font-weight:600}",
  "code,kbd,pre,samp{font-family:var(--font-mono)}",
  ":where(:not(pre)>code){font-size:max(12px,0.86em);padding:1px 5px;border-radius:6px;background:var(--surface-code-well,var(--code-background,var(--muted)));border:var(--hairline-width,1px) solid var(--border)}",
  "pre{margin:0 0 10px;padding:10px 12px;border-radius:var(--radius);background:var(--surface-code-well,var(--code-background,var(--muted)));color:var(--code-foreground,var(--foreground));border:var(--hairline-width,1px) solid var(--border);overflow-x:auto;font-size:max(12px,0.92em);line-height:1.55}",
  "pre code{padding:0;border:0;background:transparent}",
  "blockquote{margin:0 0 10px;padding:10px 12px;border:var(--hairline-width,1px) solid var(--border);border-radius:var(--radius);background:var(--surface-code-well,var(--muted));color:var(--foreground)}",
  ":where(:focus-visible){outline:2px solid var(--ring)}:focus-visible{outline-width:2px!important;outline-offset:-2px!important}",
  ":where(img:not(a[href] img,button img)){cursor:zoom-in;max-width:100%;height:auto}",
  "html[data-high-contrast='true']{--muted-foreground:#2e2e2e;--border:#bdbdbd;--input:#8f8f8f}",
  "html.dark[data-high-contrast='true']{--foreground:#ffffff;--muted-foreground:#d6d6d6;--border:rgba(255,255,255,0.26);--input:rgba(255,255,255,0.34)}",
  "html[data-reduced-motion='true'] *,html[data-reduced-motion='true'] *::before,html[data-reduced-motion='true'] *::after{animation-duration:0.001ms!important;animation-iteration-count:1!important;transition-duration:0.001ms!important;scroll-behavior:auto!important}",
  ".viz-grid{display:grid;gap:10px;grid-template-columns:repeat(auto-fit,minmax(min(100%,144px),1fr))}",
  ".card{background:var(--surface-card,var(--card));color:var(--card-foreground);border:var(--hairline-width,1px) solid var(--border);border-radius:var(--radius);padding:12px 14px;box-shadow:none}",
  ".viz-stat{display:flex;flex-direction:column;gap:2px;font-variant-numeric:tabular-nums}",
  ".viz-stat-value{font-size:clamp(1.2rem,3.5vw,1.65rem);font-weight:600;line-height:1.2;font-variant-numeric:tabular-nums}",
  ".viz-stat-label{font-size:12px;color:var(--muted-foreground)}",
  ".viz-row{display:flex;flex-wrap:wrap;align-items:center;gap:8px}",
  ".viz-controls{display:flex;flex-wrap:wrap;align-items:center;gap:6px;margin-bottom:10px}",
  ".btn{display:inline-flex;align-items:center;justify-content:center;gap:6px;padding:6px 10px;font-family:inherit;font-size:12px;font-weight:500;line-height:1.2;color:var(--foreground);background:var(--surface-card,var(--card));border:var(--hairline-width,1px) solid var(--border);border-radius:calc(var(--radius) - 2px);cursor:pointer;text-decoration:none}",
  ".btn:hover:not(:disabled){background:var(--accent-surface)}",
  ".btn:disabled{opacity:0.5;cursor:not-allowed}",
  ".btn-primary{background:var(--primary);color:var(--primary-foreground);border-color:var(--primary)}",
  ".btn-primary:hover:not(:disabled){opacity:0.9}",
  ".nav.nav-pills{display:inline-flex;flex-wrap:wrap;gap:4px;padding:3px;background:var(--surface-code-well,var(--muted));border:var(--hairline-width,1px) solid var(--border);border-radius:var(--radius)}",
  ".nav.nav-pills button,.nav.nav-pills [role='tab']{padding:5px 10px;font-family:inherit;font-size:12px;font-weight:500;color:var(--muted-foreground);background:transparent;border:0;border-radius:calc(var(--radius) - 3px);cursor:pointer}",
  ".nav.nav-pills [aria-selected='true'],.nav.nav-pills .active{background:var(--surface-card-raised,var(--card));color:var(--foreground);border:var(--hairline-width,1px) solid var(--border);font-weight:600}",
  ".viz-table-wrap,.viz-scroll-x{width:100%;max-width:100%;overflow-x:auto;-webkit-overflow-scrolling:touch;touch-action:pan-x pan-y}",
  ".table{width:100%;border-collapse:collapse;font-size:13px;font-variant-numeric:tabular-nums}",
  ".table th,.table td{padding:7px 10px;border-bottom:var(--hairline-width,1px) solid var(--border);text-align:left}",
  ".table th{font-size:12px;font-weight:600;color:var(--muted-foreground);background:var(--surface-code-well,var(--muted))}",
  "[data-goat-stream-enter]{animation:goat-viz-enter 140ms ease-out}",
  "@keyframes goat-viz-enter{from{opacity:0}to{opacity:1}}",
  "@media (pointer:coarse){.btn,.nav.nav-pills button,.nav.nav-pills [role='tab'],input,select{min-height:44px;min-width:44px}input,select,textarea{font-size:max(16px,1rem)}}",
  "#goat-viz-tooltip{position:fixed;z-index:9999;pointer-events:none;max-width:260px;padding:5px 8px;font-size:12px;line-height:1.35;color:var(--popover-foreground);background:var(--surface-overlay,var(--popover));border:var(--hairline-width,1px) solid var(--border);border-radius:6px;display:none}",
].join("");

/**
 * The palettes a frame shows before its host sends a theme, dark by default and light under prefers-color-scheme.
 * Each client passes its own: the web's GOAT palettes use DESIGN.md's --surface-code-well as the code background,
 * the phone keeps @goat2/shared/themePalettes until its Phase 2 design pass (DESIGN.md 10.2).
 */
export interface HtmlRenderDefaultPalettes {
  readonly dark: ThemeColors;
  readonly light: ThemeColors;
}

function defaultThemeCss(palettes: HtmlRenderDefaultPalettes): string {
  const dark = htmlRenderTheme(palettes.dark, "dark");
  const light = htmlRenderTheme(palettes.light, "light");
  return `${rootRule(dark)}@media (prefers-color-scheme: light){${rootRule(light)}}${GOAT_VIZ_KIT_CSS}`;
}

/**
 * Canonical GOAT 2 Visualize Bootstrap v2 runtime script.
 * Aligned with `crates/goat2-host-assets/src/assets/html_bootstrap.html` so
 * `viz-v4-merge` can wire single-SSOT seamlessly.
 */
const GOAT_VIZ_BOOTSTRAP_SCRIPT = [
  '(function(){"use strict";',
  'var RApply=Reflect.apply,ObjCreate=Object.create,ObjDefProp=Object.defineProperty,ObjGetDesc=Object.getOwnPropertyDescriptor,HasOwn=Object.prototype.hasOwnProperty,JsonStr=JSON.stringify;',
  'var MP=typeof MessagePort!=="undefined"?MessagePort.prototype:null,mpPost=MP&&MP.postMessage,mpAdd=MP&&MP.addEventListener,mpStart=MP&&MP.start;',
  'var ME=typeof MessageEvent!=="undefined"?MessageEvent.prototype:null,meData=ME?ObjGetDesc(ME,"data"):null,mePorts=ME?ObjGetDesc(ME,"ports"):null,meSource=ME?ObjGetDesc(ME,"source"):null;',
  'var getData=meData&&meData.get?function(e){return RApply(meData.get,e,[]);}:function(e){return e.data;};',
  'var getPorts=mePorts&&mePorts.get?function(e){return RApply(mePorts.get,e,[]);}:function(e){return e.ports;};',
  'var getSource=meSource&&meSource.get?function(e){return RApply(meSource.get,e,[]);}:function(e){return e.source;};',
  'var rnBridge=window.ReactNativeWebView,rnPost=rnBridge&&typeof rnBridge.postMessage==="function"?rnBridge.postMessage:null;if(rnBridge){try{delete window.ReactNativeWebView;}catch(_e){}try{ObjDefProp(window,"ReactNativeWebView",{value:undefined,writable:false,configurable:false});}catch(_e){}}',
  'var NP=typeof Node!=="undefined"?Node.prototype:null,EP=typeof Element!=="undefined"?Element.prototype:null,AP=typeof Attr!=="undefined"?Attr.prototype:null;',
  'function bindGet(P,k){var d=P?ObjGetDesc(P,k):null;return d&&d.get?function(o){return RApply(d.get,o,[]);}:function(o){return o[k];};}',
  'var gNodeType=bindGet(NP,"nodeType"),gNodeVal=bindGet(NP,"nodeValue"),gChildNodes=bindGet(NP,"childNodes"),gParentNode=bindGet(NP,"parentNode"),gLastChild=bindGet(NP,"lastChild");',
  'var mAppend=NP&&NP.appendChild,mReplace=NP&&NP.replaceChild,mRemove=NP&&NP.removeChild;',
  'var gTagName=bindGet(EP,"tagName"),gNsUri=bindGet(EP,"namespaceURI"),gAttrs=bindGet(EP,"attributes");',
  'var mGetAttr=EP&&EP.getAttribute,mGetAttrNS=EP&&EP.getAttributeNS,mSetAttr=EP&&EP.setAttribute,mSetAttrNS=EP&&EP.setAttributeNS,mHasAttr=EP&&EP.hasAttribute,mHasAttrNS=EP&&EP.hasAttributeNS,mRemAttr=EP&&EP.removeAttribute,mRemAttrNS=EP&&EP.removeAttributeNS;',
  'var gAttrName=bindGet(AP,"name"),gAttrLocal=bindGet(AP,"localName"),gAttrNs=bindGet(AP,"namespaceURI"),gAttrVal=bindGet(AP,"value");',
  'function aGet(el,n){return mGetAttr?RApply(mGetAttr,el,[n]):el.getAttribute(n);}function aSet(el,n,v){return mSetAttr?RApply(mSetAttr,el,[n,v]):el.setAttribute(n,v);}function aHas(el,n){return mHasAttr?RApply(mHasAttr,el,[n]):el.hasAttribute(n);}function aRem(el,n){return mRemAttr?RApply(mRemAttr,el,[n]):el.removeAttribute(n);}',
  'function aGetNS(el,ns,l){return mGetAttrNS?RApply(mGetAttrNS,el,[ns,l]):el.getAttributeNS(ns,l);}function aSetNS(el,ns,n,v){return mSetAttrNS?RApply(mSetAttrNS,el,[ns,n,v]):el.setAttributeNS(ns,n,v);}function aHasNS(el,ns,l){return mHasAttrNS?RApply(mHasAttrNS,el,[ns,l]):el.hasAttributeNS(ns,l);}function aRemNS(el,ns,l){return mRemAttrNS?RApply(mRemAttrNS,el,[ns,l]):el.removeAttributeNS(ns,l);}',
  'function nAppend(p,c){return mAppend?RApply(mAppend,p,[c]):p.appendChild(c);}function nReplace(p,n,o){return mReplace?RApply(mReplace,p,[n,o]):p.replaceChild(n,o);}function nRemove(p,c){return mRemove?RApply(mRemove,p,[c]):p.removeChild(c);}',
  'function nullObj(src){var out=ObjCreate(null);for(var k in src){if(RApply(HasOwn,src,[k])&&src[k]!==undefined)out[k]=src[k];}return out;}',
  `var styleEl=document.getElementById("goat-theme"),vizRoot=document.getElementById("goat-viz-root"),baseCss=${JSON.stringify(GOAT_VIZ_KIT_CSS)},codeMap=${JSON.stringify(EVENT_CODE_SHORTCUT_KEYS)};`,
  "function getVizRoot(){if(!vizRoot)vizRoot=document.getElementById('goat-viz-root');return vizRoot||document.body;}",
  "var hostPort=null,readySent=false,lastSeq=-1,finalReported=false,lastReportedH=0,reportTimes=[],uniqueHeights=new Set(),frozenUntil=0,lastVpH=window.innerHeight||0,vhLoopCount=0,measureRaf=0,shortcuts=[],blockedShortcuts=[],linkSeq=0;",
  'function sendHost(raw){var m=nullObj(raw);if(hostPort&&mpPost){try{RApply(mpPost,hostPort,[m]);return;}catch(_e){}}if(rnBridge&&rnPost){try{RApply(rnPost,rnBridge,[RApply(JsonStr,null,[m])]);return;}catch(_e){}}if(window.parent&&window.parent!==window){try{window.parent.postMessage(m,"*");}catch(_e){}}}',
  'function applyTheme(t){if(!t||typeof t!=="object")return;var mode=t.mode==="light"||t.appearance==="light"?"light":"dark",vars=t.tokens||t.variables||(t.styles&&t.styles.variables),hc=t.highContrast===true,rm=t.reducedMotion===true,fs=typeof t.fontScale==="number"&&isFinite(t.fontScale)?Math.min(1.35,Math.max(0.85,t.fontScale)):1,docEl=document.documentElement;if(docEl){docEl.classList.toggle("dark",mode==="dark");docEl.classList.toggle("light",mode==="light");aSet(docEl,"data-theme",mode);if(hc)aSet(docEl,"data-high-contrast","true");else aRem(docEl,"data-high-contrast");if(rm)aSet(docEl,"data-reduced-motion","true");else aRem(docEl,"data-reduced-motion");}if(typeof t.fullscreen==="boolean"&&document.body){document.body.classList.toggle("goat-fullscreen",t.fullscreen);}if(styleEl&&vars&&typeof vars==="object"){var css=":root{color-scheme:"+mode+";--goat-font-scale:"+fs+";";for(var k in vars){if(RApply(HasOwn,vars,[k])&&/^--[a-z0-9-]+$/.test(k))css+=k+":"+String(vars[k]).replace(/[;{}<>]/g,"")+";";}styleEl.textContent=css+"}"+baseCss;}try{window.dispatchEvent(new CustomEvent("themechange",{detail:{mode:mode,highContrast:hc,reducedMotion:rm,fontScale:fs,tokens:vars||{}}}));}catch(_e){}}',
  `try{var hm=/[#&]${THEME_FRAGMENT_KEY}=([^&]*)/.exec(location.hash||"");if(hm){applyTheme(JSON.parse(decodeURIComponent(hm[1])));if(history&&history.replaceState)history.replaceState(history.state,"",location.pathname+location.search);}}catch(_e){}`,
  'function trimUnclosed(html,fin){if(fin||!html)return html||"";var out=html,low=out.toLowerCase(),tags=["style","script"];for(var ti=0;ti<tags.length;ti++){var tk=tags[ti],sIdx=low.lastIndexOf("<"+tk);if(sIdx!==-1&&low.indexOf("</"+tk+">",sIdx)===-1){out=out.slice(0,sIdx);low=out.toLowerCase();}}var lt=out.lastIndexOf("<"),gt=out.lastIndexOf(">");if(lt>gt)out=out.slice(0,lt);return out;}',
  'function isUnsafeUrl(name,val){var clean=val.replace(/[\\u0000-\\u0020]+/g,"").toLowerCase();if(!/^(?:javascript|vbscript|data):/i.test(clean))return false;if((name==="src"||name==="xlink:href")&&/^data:image\\/(?:png|jpeg|jpg|gif|webp|avif|bmp|x-icon);/i.test(clean))return false;return true;}',
  'function stripPartialAttrs(el,fin){if(!el||gNodeType(el)!==1)return;var attrs=gAttrs(el);if(attrs){for(var i=attrs.length-1;i>=0;i--){var a=attrs[i],n=gAttrName(a).toLowerCase(),ns=gAttrNs(a),loc=gAttrLocal(a),v=gAttrVal(a)||"";var stripEvent=!fin&&n.indexOf("on")===0;if(stripEvent||n==="srcdoc"||((n==="href"||n==="src"||n==="action"||n==="formaction"||n==="xlink:href")&&isUnsafeUrl(n,v))){if(ns)aRemNS(el,ns,loc);else aRem(el,gAttrName(a));}}}if(!fin){var tag=String(gTagName(el)||"").toUpperCase();if(tag==="BUTTON"||tag==="INPUT"||tag==="SELECT"||tag==="TEXTAREA"){if(!aHas(el,"disabled")){aSet(el,"disabled","");aSet(el,"data-goat-stream-disabled","1");}}else if(tag==="A"){aSet(el,"aria-disabled","true");aSet(el,"data-goat-stream-disabled","1");}if(aHas(el,"contenteditable")){aSet(el,"data-goat-stream-ce",aGet(el,"contenteditable")||"");aSet(el,"contenteditable","false");}}var kids=gChildNodes(el);for(var j=0;j<kids.length;j++){if(gNodeType(kids[j])===1)stripPartialAttrs(kids[j],fin);}}',
  'function unlockControls(root){if(!root||!root.querySelectorAll)return;var dis=root.querySelectorAll("[data-goat-stream-disabled]");for(var i=0;i<dis.length;i++){var n=dis[i];aRem(n,"data-goat-stream-disabled");if(String(gTagName(n)||"").toUpperCase()==="A")aRem(n,"aria-disabled");else aRem(n,"disabled");}var ces=root.querySelectorAll("[data-goat-stream-ce]");for(var k=0;k<ces.length;k++){var c=ces[k],o=aGet(c,"data-goat-stream-ce");aRem(c,"data-goat-stream-ce");if(o!==null)aSet(c,"contenteditable",o);}}',
  'function syncNode(cur,next,fin){var nt=gNodeType(cur);if(nt!==gNodeType(next))return false;if(nt===3||nt===8){var nv=gNodeVal(next);if(gNodeVal(cur)!==nv)cur.nodeValue=nv;return true;}if(nt!==1||gTagName(cur)!==gTagName(next)||gNsUri(cur)!==gNsUri(next))return false;var cAttrs=gAttrs(cur),nAttrs=gAttrs(next);for(var i=cAttrs.length-1;i>=0;i--){var ca=cAttrs[i],cn=gAttrName(ca),cns=gAttrNs(ca),cloc=gAttrLocal(ca);if(cn==="data-goat-stream-enter")continue;if(cns?!aHasNS(next,cns,cloc):!aHas(next,cn)){if(cns)aRemNS(cur,cns,cloc);else aRem(cur,cn);}}for(var j=0;j<nAttrs.length;j++){var na=nAttrs[j],nn=gAttrName(na),nns=gAttrNs(na),nloc=gAttrLocal(na),nval=gAttrVal(na);if(nns){if(aGetNS(cur,nns,nloc)!==nval)aSetNS(cur,nns,nn,nval);}else{if(aGet(cur,nn)!==nval)aSet(cur,nn,nval);}}syncChildren(cur,next,fin);return true;}',
  'function syncChildren(target,source,fin){var src=Array.prototype.slice.call(gChildNodes(source)),tKids=gChildNodes(target);for(var i=0;i<src.length;i++){var next=src[i],cur=tKids[i];if(!cur){if(!fin&&gNodeType(next)===1&&aGet(document.documentElement,"data-reduced-motion")!=="true"){aSet(next,"data-goat-stream-enter","1");next.addEventListener("animationend",function(){aRem(this,"data-goat-stream-enter");},{once:true});}nAppend(target,next);}else if(!syncNode(cur,next,fin)){nReplace(target,next,cur);}}if(fin){while(gChildNodes(target).length>src.length)nRemove(target,gLastChild(target));}}',
  'function initTabsAndTooltips(root){if(!root||!root.querySelectorAll)return;var btns=root.querySelectorAll("[data-tab-target]");for(var i=0;i<btns.length;i++){var btn=btns[i];if(aGet(btn,"data-goat-tab-bound")==="1")continue;aSet(btn,"data-goat-tab-bound","1");btn.addEventListener("click",function(ev){var b=ev.currentTarget,tid=aGet(b,"data-tab-target"),grp=b.closest(".nav")||root,sibs=grp.querySelectorAll("[data-tab-target]");for(var s=0;s<sibs.length;s++){var sb=sibs[s],sel=sb===b;aSet(sb,"aria-selected",sel?"true":"false");sb.classList.toggle("active",sel);var pid=aGet(sb,"data-tab-target"),p=pid?root.querySelector(\'[data-tab-panel="\'+pid+\'"]\'):null;if(p)p.hidden=!sel;}if(tid){var ap=root.querySelector(\'[data-tab-panel="\'+tid+\'"]\');if(ap)ap.hidden=false;}scheduleMeasure();});}}',
  `function applyPatch(p){if(!p||typeof p!=="object")return;var seq=typeof p.seq==="number"?p.seq:lastSeq+1;if(seq<lastSeq)return;lastSeq=seq;var fin=p.isFinal===true;var root=getVizRoot();if(!root)return;var raw=typeof p.html==="string"?p.html:"";if(raw.length>${WIDGET_STREAM_MAX_BYTES})raw=raw.slice(0,${WIDGET_STREAM_MAX_BYTES});var tpl=document.createElement("template");tpl.innerHTML=trimUnclosed(raw,fin);var blocked=tpl.content.querySelectorAll("meta[http-equiv],base,link,iframe,object,embed");for(var b=0;b<blocked.length;b++){var bp=gParentNode(blocked[b]);if(bp)nRemove(bp,blocked[b]);}var scripts=[],found=tpl.content.querySelectorAll("script");for(var i=0;i<found.length;i++){var sc=found[i];scripts.push({type:sc.type||"",text:sc.textContent||""});var sp=gParentNode(sc);if(sp)nRemove(sp,sc);}var topKids=gChildNodes(tpl.content);for(var c=0;c<topKids.length;c++){if(gNodeType(topKids[c])===1)stripPartialAttrs(topKids[c],fin);}syncChildren(root,tpl.content,fin);if(fin){unlockControls(root);if(aGet(root,"data-goat-executed")!=="1"){aSet(root,"data-goat-executed","1");if(typeof p.runtimeJs==="string"&&p.runtimeJs.length>0&&!window.__goatChartRuntimeLoaded){window.__goatChartRuntimeLoaded=true;try{var rt=document.createElement("script");rt.id="goat-viz-chart-runtime";rt.textContent=p.runtimeJs;nAppend(document.head||root,rt);}catch(err){sendHost({type:${JSON.stringify(GOAT_VIZ_ERROR_TYPE)},kind:"script",message:String(err&&err.message?err.message:err)});}}for(var s=0;s<scripts.length;s++){var en=scripts[s];if(en.type&&en.type!=="text/javascript"&&en.type!=="application/javascript"&&en.type!=="module")continue;try{var ex=document.createElement("script");if(en.type)ex.type=en.type;ex.textContent=en.text;nAppend(root,ex);}catch(err){sendHost({type:${JSON.stringify(GOAT_VIZ_ERROR_TYPE)},kind:"script",message:String(err&&err.message?err.message:err)});}}}initTabsAndTooltips(root);}var emitFinal=fin&&!finalReported;if(emitFinal)finalReported=true;measureAndReport(emitFinal);}`,
  'function measureContentHeight(){var root=getVizRoot(),docEl=document.documentElement,body=document.body,h=0;if(root&&typeof root.getBoundingClientRect==="function"){var r=root.getBoundingClientRect();h=Math.max(root.scrollHeight||0,Math.ceil(r.height||0));}else if(docEl){h=Math.max(docEl.scrollHeight||0,body?body.scrollHeight||0:0,typeof docEl.getBoundingClientRect==="function"?Math.ceil(docEl.getBoundingClientRect().height||0):0);}var vpH=window.innerHeight||0;if(vpH>0&&Math.abs(h-vpH)<=1&&vpH>lastVpH){vhLoopCount++;if(vhLoopCount>=2&&root&&root.style){root.style.minHeight="0px";root.style.height="auto";h=Math.min(h,Math.ceil(root.scrollHeight||vpH));}}else{vhLoopCount=0;}lastVpH=vpH;return Math.min(20000,Math.max(0,Math.ceil(h)));}',
  `function measureAndReport(forceFinal){var now=Date.now(),h=measureContentHeight(),root=getVizRoot(),hasText=root&&root.textContent&&root.textContent.trim().length>0;if(!readySent&&(h>=${LIVE_VISUAL_READY_MIN_HEIGHT_PX}||hasText)){readySent=true;sendHost({type:${JSON.stringify(GOAT_VIZ_READY_TYPE)},height:Math.max(${LIVE_VISUAL_READY_MIN_HEIGHT_PX},h)});}if(h<24)return;if(!forceFinal&&now<frozenUntil)return;if(!forceFinal&&Math.abs(h-lastReportedH)<=4)return;reportTimes.push(now);uniqueHeights.add(h);while(reportTimes.length>0&&now-reportTimes[0]>2000)reportTimes.shift();if(!forceFinal&&reportTimes.length>40&&uniqueHeights.size<=8){frozenUntil=now+2000;reportTimes=[];uniqueHeights.clear();return;}if(reportTimes.length<=1)uniqueHeights.clear();lastReportedH=h;sendHost({type:${JSON.stringify(GOAT_VIZ_SIZE_TYPE)},height:h,isFinal:forceFinal===true});if(!hostPort&&window.parent&&window.parent!==window)sendHost({jsonrpc:"2.0",method:${JSON.stringify(SIZE_CHANGED_METHOD)},params:{height:h}});}`,
  'function scheduleMeasure(){if(measureRaf)return;if(typeof requestAnimationFrame==="function"){measureRaf=requestAnimationFrame(function(){measureRaf=0;measureAndReport(false);});}else{measureAndReport(false);}}',
  `function onHostMessage(ev){var d=getData(ev);if(!d||typeof d!=="object")return;if(d.type===${JSON.stringify(GOAT_VIZ_PATCH_TYPE)}){applyPatch(d);return;}if(d.type===${JSON.stringify(GOAT_VIZ_THEME_TYPE)}){applyTheme(d);return;}var p=d.params;if(d.jsonrpc==="2.0"&&d.method===${JSON.stringify(HOST_CONTEXT_CHANGED_METHOD)}&&p&&p.styles){applyTheme({mode:p.theme,highContrast:p.highContrast,reducedMotion:p.reducedMotion,fontScale:p.fontScale,tokens:p.styles.variables});return;}if(d.jsonrpc==="2.0"&&d.method===${JSON.stringify(GOAT_SHORTCUTS_METHOD)}&&p&&Array.isArray(p.shortcuts)&&Array.isArray(p.blocked)){shortcuts=p.shortcuts;blockedShortcuts=p.blocked;}}`,
  `window.addEventListener("message",function(ev){if(getSource(ev)!==window.parent)return;var d=getData(ev);if(d&&d.type===${JSON.stringify(GOAT_VIZ_HANDSHAKE_TYPE)}){var ports=getPorts(ev);if(ports&&ports[0]&&mpAdd&&mpStart){hostPort=ports[0];RApply(mpAdd,hostPort,["message",onHostMessage]);RApply(mpStart,hostPort,[]);scheduleMeasure();}return;}onHostMessage(ev);});`,
  'try{ObjDefProp(window,"__goatVizPatch",{value:applyPatch,writable:false,configurable:false});ObjDefProp(window,"__goatVizTheme",{value:applyTheme,writable:false,configurable:false});ObjDefProp(window,"__goatVizApplyTheme",{value:applyTheme,writable:false,configurable:false});}catch(_e){}',
  `window.addEventListener("error",function(ev){var msg=String((ev&&ev.message)||"Runtime error");if(msg.indexOf("ResizeObserver loop")!==-1)return;sendHost({type:${JSON.stringify(GOAT_VIZ_ERROR_TYPE)},kind:"runtime",message:msg,line:ev&&typeof ev.lineno==="number"?ev.lineno:undefined});});`,
  `window.addEventListener("unhandledrejection",function(ev){var r=ev&&ev.reason,msg=r&&r.message?String(r.message):String(r||"Unhandled promise rejection");if(msg.indexOf("ResizeObserver loop")!==-1)return;sendHost({type:${JSON.stringify(GOAT_VIZ_ERROR_TYPE)},kind:"promise",message:msg});});`,
  `document.addEventListener("click",function(e){var path=e.composedPath?e.composedPath():[e.target],link=null;for(var i=0;i<path.length;i++){var n=path[i];if(n&&n.matches&&n.matches("a[href]")){link=n;break;}}if(!link)return;var rawHref=aGet(link,"href")||"";if(rawHref.charAt(0)==="#"){e.preventDefault();var tid=rawHref.slice(1),tgt=tid?document.getElementById(tid):null;if(tgt&&tgt.scrollIntoView)tgt.scrollIntoView({behavior:aGet(document.documentElement,"data-reduced-motion")==="true"?"auto":"smooth"});return;}e.preventDefault();if(!e.isTrusted)return;var parsed;try{parsed=new URL(rawHref,document.baseURI);}catch(_x){return;}if(!/^https?:$/.test(parsed.protocol))return;if(window.parent!==window){if(hostPort)sendHost({type:${JSON.stringify(GOAT_VIZ_OPEN_LINK_TYPE)},href:parsed.href,metaKey:!!e.metaKey,ctrlKey:!!e.ctrlKey});else sendHost({jsonrpc:"2.0",id:"goat-link-"+(++linkSeq),method:${JSON.stringify(OPEN_LINK_METHOD)},params:{url:parsed.href,metaKey:!!e.metaKey,ctrlKey:!!e.ctrlKey}});}else{aSet(link,"target","_blank");aSet(link,"rel","noopener");}},true);`,
  `window.addEventListener("click",function(e){var t=e.composedPath?e.composedPath()[0]:e.target;if(!e.isTrusted||e.defaultPrevented||e.button!==0||e.metaKey||e.ctrlKey||e.shiftKey||e.altKey||!t||t.tagName!=="IMG"||(t.closest&&t.closest("a[href],button")))return;var u=t.currentSrc||t.src;if(u)setTimeout(function(){if(e.defaultPrevented)return;var imgs=[],idx=-1;Array.prototype.forEach.call(document.images||[],function(m){var v=m.currentSrc||m.src;if(!v||(m.closest&&m.closest("a[href],button")))return;if(m===t)idx=imgs.length;imgs.push({src:v,name:m.alt||m.title||""});});sendHost({jsonrpc:"2.0",method:${JSON.stringify(GOAT_OPEN_IMAGE_METHOD)},params:{src:u,name:t.alt||t.title||"",images:imgs,index:idx}});});});`,
  `window.addEventListener("keydown",function(e){var t=e.composedPath?e.composedPath()[0]:e.target,c=e.code||"",l=(e.key||"").toLowerCase(),x=/^[a-z]$/.test(l)?[l]:[l,/^Key[A-Z]$/.test(c)?c.slice(3).toLowerCase():"",l==="+"&&!e.shiftKey&&!e.altKey&&!/^Digit/.test(c)?"":RApply(HasOwn,codeMap,[c])?codeMap[c]:""],matches=function(s){return s&&s.metaKey===e.metaKey&&s.ctrlKey===e.ctrlKey&&s.shiftKey===e.shiftKey&&s.altKey===e.altKey&&x.indexOf(s.key)>-1;};if(!e.isTrusted||e.isComposing||(e.getModifierState&&e.getModifierState("AltGraph")&&!/^[a-z0-9]$/i.test(e.key))||(t&&(t.isContentEditable||/^(?:INPUT|TEXTAREA|SELECT)$/.test(t.tagName)))||!shortcuts.some(matches)||blockedShortcuts.some(matches))return;var fin=function(v){window.removeEventListener("keydown",fin);if(v!==e||e.defaultPrevented)return;e.preventDefault();sendHost({jsonrpc:"2.0",method:${JSON.stringify(GOAT_KEY_DOWN_METHOD)},params:{key:e.key,code:e.code,metaKey:e.metaKey,ctrlKey:e.ctrlKey,shiftKey:e.shiftKey,altKey:e.altKey,repeat:e.repeat}});};window.addEventListener("keydown",fin);setTimeout(function(){window.removeEventListener("keydown",fin);});},true);`,
  'var tipEl=null;function showTip(tg){var tx=tg&&tg.getAttribute?aGet(tg,"data-tooltip"):null;if(!tx)return;if(!tipEl){tipEl=document.createElement("div");tipEl.id="goat-viz-tooltip";nAppend(document.body,tipEl);}tipEl.textContent=tx;tipEl.style.display="block";var r=tg.getBoundingClientRect(),tr=tipEl.getBoundingClientRect(),lf=Math.max(6,Math.min(window.innerWidth-tr.width-6,r.left+(r.width-tr.width)/2)),tp=r.top-tr.height-6;if(tp<6)tp=r.bottom+6;tipEl.style.left=lf+"px";tipEl.style.top=tp+"px";}function hideTip(){if(tipEl)tipEl.style.display="none";}document.addEventListener("pointerover",function(e){var t=e.target&&e.target.closest?e.target.closest("[data-tooltip]"):null;if(t)showTip(t);},true);document.addEventListener("pointerout",function(e){var t=e.target&&e.target.closest?e.target.closest("[data-tooltip]"):null;if(t)hideTip(t);},true);',
  'if(typeof ResizeObserver!=="undefined"){var ro=new ResizeObserver(function(){scheduleMeasure();});if(document.documentElement)ro.observe(document.documentElement);document.addEventListener("DOMContentLoaded",function(){var rt=getVizRoot();if(rt)ro.observe(rt);scheduleMeasure();});}window.addEventListener("load",function(){scheduleMeasure();});',
  "})();",
].join("\n");

/** The frame's theme style and bootstrap script, themed with the caller's default palettes. */
export function goatVizBootstrapHtml(palettes: HtmlRenderDefaultPalettes): string {
  return `<style id="goat-theme">${defaultThemeCss(palettes)}</style><script>${GOAT_VIZ_BOOTSTRAP_SCRIPT}</script>`;
}

/**
 * Builds the 1-time opaque-origin `srcdoc` HTML shell for `LiveVisualFrame`.
 * Never reassigned per streaming token — incremental fragments stream over `MessageChannel` (`goat/patch`).
 * Without an initial theme it starts with the caller's default palettes.
 */
export function buildLiveVisualShellHtml(
  initialTheme: HtmlRenderTheme | undefined,
  defaultPalettes: HtmlRenderDefaultPalettes,
): string {
  const mode = initialTheme?.appearance === "light" ? "light" : "dark";
  const hcAttr = initialTheme?.highContrast === true ? ' data-high-contrast="true"' : "";
  const rmAttr = initialTheme?.reducedMotion === true ? ' data-reduced-motion="true"' : "";
  const initialStyle = initialTheme
    ? `<style id="goat-theme">${rootRule(initialTheme)}${GOAT_VIZ_KIT_CSS}</style><script>${GOAT_VIZ_BOOTSTRAP_SCRIPT}</script>`
    : goatVizBootstrapHtml(defaultPalettes);
  return [
    "<!doctype html>",
    `<html class="${mode}" data-theme="${mode}"${hcAttr}${rmAttr}>`,
    "<head>",
    '<meta charset="utf-8">',
    '<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">',
    '<meta http-equiv="x-dns-prefetch-control" content="off">',
    `<meta http-equiv="Content-Security-Policy" content="${GOAT_VIZ_CSP}">`,
    initialStyle,
    "</head>",
    '<body><div id="goat-viz-root"></div></body>',
    "</html>",
  ].join("");
}
