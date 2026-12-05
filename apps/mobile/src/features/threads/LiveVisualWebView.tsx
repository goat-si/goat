import { useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import * as ReactNative from "react-native";
import { Platform, Pressable, View } from "react-native";
import { WebView, type WebViewMessageEvent } from "react-native-webview";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import {
  buildGoatVizThemeInjectScript,
  createGoatVizThemePayload,
  mobileHtmlRenderTheme,
  type GoatVizThemePayload,
  type MobileHtmlRenderTheme,
  type MobileSafeAreaInsets,
} from "../../lib/htmlRenderTheme";
import { tryOpenWebLink } from "../../lib/openExternalUrl";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import {
  generateBridgeSecret,
  getCachedWidgetHeight,
  mobileWidgetWebViewLru,
  setCachedWidgetHeight,
  ThreadWidgetVisibilityContext,
  useWidgetWebViewSlot,
  type WidgetWebViewLruPool,
} from "./widgetWebViewLru";

export { generateBridgeSecret };

export const LIVE_VISUAL_BASE_URL = "about:blank";
// Narrowed to about:blank ONLY: react-native-webview originWhitelist is not a deny policy,
// data:* is unnecessary for <img src="data:..."> subresources and risks top-level data:text/html nav.
export const LIVE_VISUAL_ORIGIN_WHITELIST: ReadonlyArray<string> = ["about:blank"];
export const LIVE_VISUAL_PATCH_THROTTLE_MS = 135;
export const LIVE_VISUAL_HEIGHT_STEP_PX = 64;
export const LIVE_VISUAL_HEIGHT_DEBOUNCE_MS = 250;
export const LIVE_VISUAL_MIN_HEIGHT = 80;
export const LIVE_VISUAL_MAX_HEIGHT = 2000;
export const LIVE_VISUAL_DEFAULT_HEIGHT = 220;
export const LIVE_VISUAL_TOUCH_RECENCY_MS = 1500;
export const WIDGET_STREAM_MAX_BYTES = 256 * 1024;
export const LIVE_VISUAL_MAX_CRASH_RECOVERIES = 3;

export const LIVE_VISUAL_CSP =
  "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src blob: data:; worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';";

export type LiveVisualMode = "inline" | "wide";

export interface LiveVisualRuntimeError {
  readonly kind: "runtime" | "promise" | "script";
  readonly message: string;
  readonly line?: number | undefined;
}

export type LiveVisualBridgeMessage =
  | { readonly type: "goat/ready"; readonly height: number }
  | { readonly type: "goat/size"; readonly height: number; readonly isFinal: boolean }
  | { readonly type: "goat/overflow"; readonly x: boolean; readonly y: boolean }
  | {
      readonly type: "goat/error";
      readonly kind: "runtime" | "promise" | "script";
      readonly message: string;
      readonly line?: number | undefined;
    }
  | { readonly type: "goat/open-link"; readonly href: string }
  | {
      readonly type: "goat/follow-up";
      readonly prompt: string;
      readonly title?: string | undefined;
    };

export interface LiveVisualPatchPayload {
  readonly html: string;
  readonly isFinal: boolean;
  readonly seq: number;
  readonly runtimeJs?: string | undefined;
}

type VizChartRuntimeModule = typeof import("@goat/shared/vizChartRuntime");

// Matches `@goat/shared/vizChartRuntime`'s `needsChartRuntime` so non-chart
// widgets never trigger a dynamic import or inject a single byte of runtime.
const MOBILE_CHART_RUNTIME_PRECHECK_RE =
  /\b(?:new\s+(?:window\.)?Chart\s*\(|Chart\.register\b|Chart\.defaults\b|GoatViz\b)|(?:cdn\.jsdelivr\.net\/npm\/chart\.js|cdnjs\.cloudflare\.com\/ajax\/libs\/Chart\.js|unpkg\.com\/chart\.js|chart(?:\.umd)?(?:\.min)?\.js)/i;

let cachedVizChartRuntimeModule: VizChartRuntimeModule | null = null;
let pendingVizChartRuntimePromise: Promise<VizChartRuntimeModule> | null = null;

function loadVizChartRuntimeModule(): Promise<VizChartRuntimeModule> {
  if (cachedVizChartRuntimeModule) {
    return Promise.resolve(cachedVizChartRuntimeModule);
  }
  if (!pendingVizChartRuntimePromise) {
    pendingVizChartRuntimePromise = import("@goat/shared/vizChartRuntime").then(
      (mod) => {
        cachedVizChartRuntimeModule = mod;
        return mod;
      },
      (err: unknown) => {
        pendingVizChartRuntimePromise = null;
        throw err;
      },
    );
  }
  return pendingVizChartRuntimePromise;
}

const BRIDGE_SECRET_HEX_LENGTH = 32;

function timingSafeEqualString(left: string, right: string): boolean {
  if (left.length !== right.length) return false;
  let diff = 0;
  for (let index = 0; index < left.length; index += 1) {
    diff |= left.charCodeAt(index) ^ right.charCodeAt(index);
  }
  return diff === 0;
}

const withoutFragment = (url: string) => url.split("#", 1)[0] ?? "";

export function isRecentNativeTouch(lastTouchEndAt: number, now = Date.now()): boolean {
  return lastTouchEndAt > 0 && now >= lastTouchEndAt && now - lastTouchEndAt <= LIVE_VISUAL_TOUCH_RECENCY_MS;
}

/**
 * Blocks all top-level and subframe navigation away from `about:blank`.
 * External links must use the authenticated `goat/open-link` bridge with native touch recency.
 */
export function shouldAllowLiveVisualNavigation(request: {
  readonly url: string;
  readonly isTopFrame?: boolean | undefined;
}): boolean {
  if (typeof request.url !== "string") return false;
  return withoutFragment(request.url) === LIVE_VISUAL_BASE_URL;
}

/**
 * Validates the per-instance 128-bit `bridgeSecret` on every `onMessage` event
 * (hardening Android's `ReactNativeWebView` against spoofed messages) and parses
 * canonical `goat/*` messages only.
 */
export function parseLiveVisualBridgeMessage(
  raw: string,
  expectedSecret: string,
): LiveVisualBridgeMessage | null {
  if (
    typeof raw !== "string" ||
    typeof expectedSecret !== "string" ||
    expectedSecret.length !== BRIDGE_SECRET_HEX_LENGTH
  ) {
    return null;
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (typeof parsed !== "object" || parsed === null) return null;
  const record = parsed as Record<string, unknown>;
  if (
    typeof record.secret !== "string" ||
    !timingSafeEqualString(record.secret, expectedSecret)
  ) {
    return null;
  }
  switch (record.type) {
    case "goat/ready": {
      if (typeof record.height !== "number" || !Number.isFinite(record.height)) return null;
      return { type: "goat/ready", height: Math.max(0, record.height) };
    }
    case "goat/size": {
      if (typeof record.height !== "number" || !Number.isFinite(record.height)) return null;
      return {
        type: "goat/size",
        height: Math.max(0, record.height),
        isFinal: record.isFinal === true,
      };
    }
    case "goat/overflow": {
      if (typeof record.x !== "boolean" || typeof record.y !== "boolean") return null;
      return { type: "goat/overflow", x: record.x, y: record.y };
    }
    case "goat/error": {
      const kind =
        record.kind === "promise" || record.kind === "script" ? record.kind : "runtime";
      const message =
        typeof record.message === "string" && record.message.trim().length > 0
          ? record.message.trim().slice(0, 500)
          : "Render error";
      const line =
        typeof record.line === "number" && Number.isFinite(record.line) ? record.line : undefined;
      return { type: "goat/error", kind, message, ...(line !== undefined ? { line } : {}) };
    }
    case "goat/open-link": {
      if (typeof record.href !== "string" || !/^https?:\/\//i.test(record.href)) return null;
      return { type: "goat/open-link", href: record.href };
    }
    case "goat/follow-up": {
      if (typeof record.prompt !== "string" || record.prompt.trim().length === 0) return null;
      const title = typeof record.title === "string" ? record.title.trim().slice(0, 120) : undefined;
      return {
        type: "goat/follow-up",
        prompt: record.prompt.trim().slice(0, 4000),
        ...(title ? { title } : {}),
      };
    }
    default:
      return null;
  }
}

export function clampLiveVisualHeight(height: number): number {
  if (!Number.isFinite(height) || height <= 0) return LIVE_VISUAL_MIN_HEIGHT;
  return Math.min(LIVE_VISUAL_MAX_HEIGHT, Math.max(LIVE_VISUAL_MIN_HEIGHT, Math.ceil(height)));
}

/**
 * Quantizes height monotonically in 64px steps during streaming to avoid
 * LegendList reflow thrashing, then snaps once to exact measured height on final.
 */
export function computeSteppedStreamHeight(
  currentHeight: number,
  measuredHeight: number,
  isFinal: boolean,
): number {
  const clamped = clampLiveVisualHeight(measuredHeight);
  if (isFinal) return clamped;
  const stepped = Math.ceil(clamped / LIVE_VISUAL_HEIGHT_STEP_PX) * LIVE_VISUAL_HEIGHT_STEP_PX;
  return Math.min(LIVE_VISUAL_MAX_HEIGHT, Math.max(currentHeight, stepped));
}

function serializeScriptValue(value: unknown): string {
  return JSON.stringify(value)
    .replace(/</g, "\\u003c")
    .replace(/\u2028/g, "\\u2028")
    .replace(/\u2029/g, "\\u2029");
}

function sanitizeCssValue(value: string): string {
  return String(value).replace(/[;{}<>]/g, "");
}

function buildInitialThemeCss(theme?: GoatVizThemePayload): string {
  if (!theme) return ":root{color-scheme:dark;}";
  const entries = Object.entries(theme.tokens)
    .filter(([name]) => /^--[a-z0-9-]+$/.test(name))
    .map(([name, value]) => `${name}:${sanitizeCssValue(value)};`)
    .join("");
  return `:root{color-scheme:${theme.mode === "light" ? "light" : "dark"};${entries}}`;
}

const LIVE_VISUAL_KIT_CSS = [
  "html{background:transparent;color:var(--foreground,CanvasText);font-family:var(--font-sans,-apple-system,BlinkMacSystemFont,system-ui,sans-serif);font-size:calc(14px * var(--goat-font-scale,1));line-height:1.5;-webkit-font-smoothing:antialiased;-webkit-text-size-adjust:100%;scrollbar-width:none}",
  "html::-webkit-scrollbar{display:none}",
  "body{margin:0;padding:0;background:transparent;color:var(--foreground,CanvasText);overflow-x:hidden}",
  "body.goat-fullscreen{background:var(--background,transparent);padding:12px 16px max(env(safe-area-inset-bottom,0px),var(--goat-safe-area-bottom,0px));overflow-y:auto}",
  "#goat-viz-root{width:100%;box-sizing:border-box;overflow-y:hidden;touch-action:pan-y}",
  "body.goat-fullscreen #goat-viz-root{overflow-y:visible;touch-action:auto}",
  "*,*::before,*::after{box-sizing:border-box}",
  "code,kbd,pre,samp{font-family:var(--font-mono,Menlo,Consolas,monospace)}",
  ".viz-grid{display:grid;gap:10px;grid-template-columns:repeat(auto-fit,minmax(min(100%,144px),1fr))}",
  ".card{background:var(--card,transparent);color:var(--card-foreground,var(--foreground,inherit));border:1px solid var(--border,currentColor);border-radius:var(--radius,10px);padding:12px 14px;box-shadow:none}",
  ".viz-stat{background:var(--card,transparent);border:1px solid var(--border,currentColor);border-radius:var(--radius,10px);padding:12px 14px;font-variant-numeric:tabular-nums}",
  ".viz-stat-value{font-size:clamp(1.2rem,3.5vw,1.65rem);font-weight:600;line-height:1.2;font-variant-numeric:tabular-nums}",
  ".viz-stat-label{font-size:0.85rem;color:var(--muted-foreground,inherit)}",
  ".viz-row{display:flex;flex-wrap:wrap;align-items:center;gap:8px}",
  ".viz-controls{display:flex;flex-wrap:wrap;align-items:center;gap:6px;margin-bottom:10px}",
  ".btn{display:inline-flex;align-items:center;justify-content:center;gap:6px;padding:6px 12px;border-radius:var(--radius,8px);border:1px solid var(--border,currentColor);background:var(--secondary,transparent);color:var(--secondary-foreground,var(--foreground,inherit));font:inherit;font-size:0.875rem;font-weight:500;cursor:pointer}",
  ".btn-primary{background:var(--primary,currentColor);color:var(--primary-foreground,var(--background,inherit));border-color:var(--primary,currentColor)}",
  ".nav.nav-pills{display:flex;flex-wrap:wrap;gap:6px;padding:0;margin:0 0 10px 0;list-style:none}",
  ".nav.nav-pills button{border:1px solid var(--border,currentColor);background:var(--muted,transparent);color:var(--foreground,inherit);border-radius:var(--radius,8px);padding:6px 12px;font:inherit;font-size:0.875rem;cursor:pointer}",
  '.nav.nav-pills button[aria-selected="true"]{background:var(--primary,currentColor);color:var(--primary-foreground,var(--background,inherit));border-color:var(--primary,currentColor)}',
  ".viz-table-wrap,.viz-scroll-x{overflow-x:auto;-webkit-overflow-scrolling:touch;touch-action:pan-x pan-y;max-width:100%}",
  ".table{width:100%;border-collapse:collapse;font-size:0.875rem;font-variant-numeric:tabular-nums}",
  ".table th,.table td{padding:8px 10px;border-bottom:1px solid var(--border,currentColor);text-align:left}",
  ".table th{background:var(--muted,transparent);color:var(--muted-foreground,inherit);font-weight:600}",
  "[data-goat-stream-enter]{animation:goatVizFadeIn 140ms ease-out}",
  "@keyframes goatVizFadeIn{from{opacity:0}to{opacity:1}}",
  'html[data-reduced-motion="true"] [data-goat-stream-enter]{animation:none}',
  "@media (prefers-reduced-motion:reduce){[data-goat-stream-enter]{animation:none}}",
  'html[data-high-contrast="true"] .card,html[data-high-contrast="true"] .btn{border-width:2px}',
  "@media (pointer:coarse){.btn,.nav.nav-pills button,input,select,[role=tab]{min-height:44px;min-width:44px}input,select,textarea{font-size:max(16px,1rem)}}",
  ":where(:focus-visible){outline:2px solid var(--ring,currentColor);outline-offset:-2px}",
].join("");

/**
 * Builds the 1-time static bootstrap shell loaded into the WebView at `about:blank`.
 * Streaming chunks are injected via `window.__goatVizPatch(...)` without reloading.
 * Hardened against same-realm prototype pollution (`Object.prototype.toJSON`),
 * DOM clobbering (`<form><input name="attributes">`), DNS prefetch, self-navigation
 * elements, SVG/MathML namespace mismatches, and ResizeObserver/MutationObserver thrashing.
 */
export function buildLiveVisualBootstrapShell(
  bridgeSecret: string,
  initialTheme?: GoatVizThemePayload,
  fullscreen = false,
): string {
  const modeClass = initialTheme?.mode === "light" ? "light" : "dark";
  const highContrastAttr = initialTheme?.highContrast ? ' data-high-contrast="true"' : "";
  const reducedMotionAttr = initialTheme?.reducedMotion ? ' data-reduced-motion="true"' : "";
  const bodyClass = fullscreen ? ' class="goat-fullscreen"' : "";
  const themeCss = buildInitialThemeCss(initialTheme);
  const encodedSecret = serializeScriptValue(bridgeSecret);

  const runtimeScript = `(function(){
var secret=${encodedSecret};
var MAX_BYTES=${WIDGET_STREAM_MAX_BYTES};
var MIN_H=24,MAX_H=20000,SLACK=4;

// Capture built-ins & RN bridge before any widget script runs (prevents Object.prototype.toJSON & prototype theft).
var apply=Reflect.apply;
var defineProp=Object.defineProperty;
var getDesc=Object.getOwnPropertyDescriptor;
var createNull=Object.create;
var hasOwn=Object.prototype.hasOwnProperty;
var jsonStringify=JSON.stringify;
var arraySlice=Array.prototype.slice;
var rnBridge=window.ReactNativeWebView;
var rnPost=rnBridge&&typeof rnBridge.postMessage==="function"?rnBridge.postMessage:null;
try{delete window.ReactNativeWebView;}catch(e){}
try{defineProp(window,"ReactNativeWebView",{value:undefined,writable:false,configurable:false});}catch(e){}

// Capture Node/Element/Attr prototype getters & methods to defeat DOM Clobbering.
var nodeProto=Node.prototype;
var elemProto=Element.prototype;
var attrProto=typeof Attr!=="undefined"?Attr.prototype:null;
var getNodeTypeDesc=getDesc(nodeProto,"nodeType");
var getFirstChildDesc=getDesc(nodeProto,"firstChild");
var getNextSiblingDesc=getDesc(nodeProto,"nextSibling");
var getParentNodeDesc=getDesc(nodeProto,"parentNode");
var getChildNodesDesc=getDesc(nodeProto,"childNodes");
var nodeValueDesc=getDesc(nodeProto,"nodeValue");
var textContentDesc=getDesc(nodeProto,"textContent");
var getTagNameDesc=getDesc(elemProto,"tagName");
var getNSDesc=getDesc(elemProto,"namespaceURI");
var getAttrsDesc=getDesc(elemProto,"attributes");
var getAttrNameDesc=attrProto?getDesc(attrProto,"name"):null;
var getAttrValDesc=attrProto?getDesc(attrProto,"value"):null;
var getAttrNSDesc=attrProto?getDesc(attrProto,"namespaceURI"):null;

var appendChildFn=nodeProto.appendChild;
var replaceChildFn=nodeProto.replaceChild;
var removeChildFn=nodeProto.removeChild;
var getAttrFn=elemProto.getAttribute;
var getAttrNSFn=elemProto.getAttributeNS;
var setAttrFn=elemProto.setAttribute;
var setAttrNSFn=elemProto.setAttributeNS;
var hasAttrFn=elemProto.hasAttribute;
var hasAttrNSFn=elemProto.hasAttributeNS;
var removeAttrFn=elemProto.removeAttribute;
var removeAttrNSFn=elemProto.removeAttributeNS;
var addEventFn=EventTarget.prototype.addEventListener;
var removeEventFn=EventTarget.prototype.removeEventListener;

function gNodeType(n){return getNodeTypeDesc&&getNodeTypeDesc.get?apply(getNodeTypeDesc.get,n,[]):n.nodeType;}
function gFirstChild(n){return getFirstChildDesc&&getFirstChildDesc.get?apply(getFirstChildDesc.get,n,[]):n.firstChild;}
function gNextSibling(n){return getNextSiblingDesc&&getNextSiblingDesc.get?apply(getNextSiblingDesc.get,n,[]):n.nextSibling;}
function gParentNode(n){return getParentNodeDesc&&getParentNodeDesc.get?apply(getParentNodeDesc.get,n,[]):n.parentNode;}
function gChildNodes(n){var list=getChildNodesDesc&&getChildNodesDesc.get?apply(getChildNodesDesc.get,n,[]):n.childNodes;return apply(arraySlice,list,[]);}
function gNodeValue(n){return nodeValueDesc&&nodeValueDesc.get?apply(nodeValueDesc.get,n,[]):n.nodeValue;}
function sNodeValue(n,v){if(nodeValueDesc&&nodeValueDesc.set){apply(nodeValueDesc.set,n,[v]);}else{n.nodeValue=v;}}
function gTextContent(n){return textContentDesc&&textContentDesc.get?apply(textContentDesc.get,n,[]):n.textContent;}
function gTagName(el){return getTagNameDesc&&getTagNameDesc.get?apply(getTagNameDesc.get,el,[]):el.tagName;}
function gNS(el){return getNSDesc&&getNSDesc.get?apply(getNSDesc.get,el,[]):el.namespaceURI;}
function gAttrs(el){var list=getAttrsDesc&&getAttrsDesc.get?apply(getAttrsDesc.get,el,[]):el.attributes;return list?apply(arraySlice,list,[]):[];}
function gAttrName(a){return getAttrNameDesc&&getAttrNameDesc.get?apply(getAttrNameDesc.get,a,[]):a.name;}
function gAttrVal(a){return getAttrValDesc&&getAttrValDesc.get?apply(getAttrValDesc.get,a,[]):a.value;}
function gAttrNS(a){return getAttrNSDesc&&getAttrNSDesc.get?apply(getAttrNSDesc.get,a,[]):a.namespaceURI;}

var root=document.getElementById("goat-viz-root");
var themeStyle=document.getElementById("goat-viz-theme");
var lastSeq=-1,readySent=false,executedFinal=false,lastReportedH=0,lastOverflow="";
var sizeTimes=[],sizeVals=[],frozenUntil=0,vhClamped=false,rafPending=false;
var tooltipEl=null;

function post(payload){
  if(!rnPost||!rnBridge)return;
  var out=createNull(null);
  out.secret=secret;
  for(var k in payload){
    if(apply(hasOwn,payload,[k])){
      var v=payload[k];
      if(v!==undefined)out[k]=v;
    }
  }
  try{
    var serialized=apply(jsonStringify,JSON,[out]);
    apply(rnPost,rnBridge,[serialized]);
  }catch(e){}
}

function reportError(kind,msg,line){
  var text=String(msg||"Render error");
  if(text.indexOf("ResizeObserver loop")!==-1)return;
  post({type:"goat/error",kind:kind,message:text.slice(0,500),line:typeof line==="number"?line:undefined});
}

apply(addEventFn,window,["error",function(e){
  reportError("runtime",e&&(e.message||String(e.error||"")),e&&e.lineno);
}]);
apply(addEventFn,window,["unhandledrejection",function(e){
  var r=e&&e.reason;
  reportError("promise",r&&r.message?r.message:String(r||"Unhandled rejection"));
}]);

function trimUnclosedTail(html,isFinal){
  if(isFinal)return html;
  var out=html;
  var lower=out.toLowerCase();
  var styleOpen=lower.lastIndexOf("<style");
  if(styleOpen!==-1&&lower.indexOf("</"+"style>",styleOpen)===-1){
    out=out.slice(0,styleOpen);
    lower=out.toLowerCase();
  }
  var scriptOpen=lower.lastIndexOf("<script");
  if(scriptOpen!==-1&&lower.indexOf("</"+"script>",scriptOpen)===-1){
    out=out.slice(0,scriptOpen);
  }
  var lastLt=out.lastIndexOf("<");
  var lastGt=out.lastIndexOf(">");
  if(lastLt>lastGt){
    out=out.slice(0,lastLt);
  }
  return out;
}

var URL_ATTRS={href:1,src:1,action:1,formaction:1,"xlink:href":1};
var FORBIDDEN_TAGS={BASE:1,LINK:1,IFRAME:1,OBJECT:1,EMBED:1};

function normalizeUrlScheme(val){
  return String(val||"").replace(/[\\u0000-\\u0020]+/g,"").toLowerCase();
}

function isDangerousUrl(attrName,val,isFinal){
  var norm=normalizeUrlScheme(val);
  if(/^(?:javascript|vbscript):/i.test(norm))return true;
  if(/^data:/i.test(norm)){
    if(!isFinal)return true;
    if((attrName==="src"||attrName==="xlink:href")&&/^data:image\\/(?:png|jpeg|jpg|gif|webp|avif|bmp|x-icon);/i.test(norm))return false;
    return true;
  }
  return false;
}

function sanitizeAndCollectScripts(node,isFinal,scriptsOut){
  var child=gFirstChild(node);
  while(child){
    var next=gNextSibling(child);
    if(gNodeType(child)===1){
      var tag=String(gTagName(child)||"").toUpperCase();
      if(tag==="SCRIPT"){
        scriptsOut.push(child);
        var p=gParentNode(child);
        if(p)apply(removeChildFn,p,[child]);
        child=next;
        continue;
      }
      if(FORBIDDEN_TAGS[tag]||(tag==="META"&&apply(hasAttrFn,child,["http-equiv"]))){
        var fp=gParentNode(child);
        if(fp)apply(removeChildFn,fp,[child]);
        child=next;
        continue;
      }
      var attrs=gAttrs(child);
      for(var i=attrs.length-1;i>=0;i--){
        var a=attrs[i];
        var aName=gAttrName(a);
        var aLower=String(aName||"").toLowerCase();
        var aVal=gAttrVal(a);
        var aNS=gAttrNS(a);
        var removeIt=false;
        if(aLower==="srcdoc"){
          removeIt=true;
        }else if(!isFinal&&aLower.indexOf("on")===0){
          removeIt=true;
        }else if(URL_ATTRS[aLower]&&isDangerousUrl(aLower,aVal,isFinal)){
          removeIt=true;
        }
        if(removeIt){
          if(aNS){apply(removeAttrNSFn,child,[aNS,aName.indexOf(":")!==-1?aName.split(":")[1]:aName]);}
          else{apply(removeAttrFn,child,[aName]);}
        }
      }
      if(!isFinal){
        if(tag==="BUTTON"||tag==="INPUT"||tag==="SELECT"||tag==="TEXTAREA"){
          apply(setAttrFn,child,["disabled","disabled"]);
        }else if(tag==="A"){
          apply(setAttrFn,child,["aria-disabled","true"]);
        }
        if(apply(hasAttrFn,child,["contenteditable"])){
          apply(setAttrFn,child,["contenteditable","false"]);
        }
      }
      sanitizeAndCollectScripts(child,isFinal,scriptsOut);
    }
    child=next;
  }
}

function syncElementAttrs(target,source){
  var tAttrs=gAttrs(target);
  for(var i=tAttrs.length-1;i>=0;i--){
    var ta=tAttrs[i];
    var tName=gAttrName(ta);
    var tNS=gAttrNS(ta);
    if(tName==="data-goat-stream-enter"||tName==="data-goat-executed")continue;
    var localName=tNS&&tName.indexOf(":")!==-1?tName.split(":")[1]:tName;
    var exists=tNS?apply(hasAttrNSFn,source,[tNS,localName]):apply(hasAttrFn,source,[tName]);
    if(!exists){
      if(tNS){apply(removeAttrNSFn,target,[tNS,localName]);}
      else{apply(removeAttrFn,target,[tName]);}
    }
  }
  var sAttrs=gAttrs(source);
  for(var j=0;j<sAttrs.length;j++){
    var sa=sAttrs[j];
    var sName=gAttrName(sa);
    var sVal=gAttrVal(sa);
    var sNS=gAttrNS(sa);
    if(sNS){
      var sLocal=sName.indexOf(":")!==-1?sName.split(":")[1]:sName;
      if(apply(getAttrNSFn,target,[sNS,sLocal])!==sVal){
        apply(setAttrNSFn,target,[sNS,sName,sVal]);
      }
    }else if(apply(getAttrFn,target,[sName])!==sVal){
      apply(setAttrFn,target,[sName,sVal]);
    }
  }
}

function synchronizeChildren(target,source,isFinal){
  var sNodes=gChildNodes(source);
  var tNodes=gChildNodes(target);
  for(var i=0;i<sNodes.length;i++){
    var incoming=sNodes[i];
    var existing=tNodes[i];
    if(!existing){
      if(!isFinal&&gNodeType(incoming)===1){
        apply(setAttrFn,incoming,["data-goat-stream-enter","1"]);
        apply(addEventFn,incoming,["animationend",function(){apply(removeAttrFn,this,["data-goat-stream-enter"]);},{once:true}]);
      }
      apply(appendChildFn,target,[incoming]);
    }else if(gNodeType(existing)===gNodeType(incoming)){
      var nt=gNodeType(existing);
      if(nt===3||nt===8){
        if(gNodeValue(existing)!==gNodeValue(incoming))sNodeValue(existing,gNodeValue(incoming));
      }else if(nt===1&&gTagName(existing)===gTagName(incoming)&&gNS(existing)===gNS(incoming)){
        syncElementAttrs(existing,incoming);
        synchronizeChildren(existing,incoming,isFinal);
      }else{
        apply(replaceChildFn,target,[incoming,existing]);
      }
    }else{
      apply(replaceChildFn,target,[incoming,existing]);
    }
  }
  if(isFinal){
    var currentNodes=gChildNodes(target);
    for(var k=currentNodes.length-1;k>=sNodes.length;k--){
      apply(removeChildFn,target,[currentNodes[k]]);
    }
  }
}

function initAutoTabs(){
  var navs=root.querySelectorAll(".nav.nav-pills");
  for(var i=0;i<navs.length;i++){
    var buttons=navs[i].querySelectorAll("[data-tab-target]");
    for(var j=0;j<buttons.length;j++){
      (function(btn,group){
        if(apply(getAttrFn,btn,["data-goat-tab-bound"])==="1")return;
        apply(setAttrFn,btn,["data-goat-tab-bound","1"]);
        apply(addEventFn,btn,["click",function(){
          for(var k=0;k<group.length;k++){
            var b=group[k];
            var active=b===btn;
            apply(setAttrFn,b,["aria-selected",active?"true":"false"]);
            var panelId=apply(getAttrFn,b,["data-tab-target"]);
            if(panelId){
              var panel=root.querySelector('[data-tab-panel="'+panelId.replace(/"/g,"")+'"]');
              if(panel)panel.style.display=active?"":"none";
            }
          }
          scheduleMeasure();
        }]);
      })(buttons[j],buttons);
    }
  }
}

function initTooltips(){
  if(tooltipEl)return;
  tooltipEl=document.createElement("div");
  tooltipEl.style.cssText="position:fixed;z-index:9999;pointer-events:none;display:none;max-width:240px;padding:6px 10px;border-radius:8px;font-size:12px;background:var(--popover,var(--card));color:var(--popover-foreground,var(--foreground));border:1px solid var(--border)";
  apply(appendChildFn,document.body,[tooltipEl]);
  apply(addEventFn,root,["click",function(e){
    var el=e.target&&e.target.closest?e.target.closest("[data-tooltip]"):null;
    if(!el){tooltipEl.style.display="none";return;}
    var text=apply(getAttrFn,el,["data-tooltip"]);
    if(!text)return;
    tooltipEl.textContent=text;
    tooltipEl.style.display="block";
    var r=el.getBoundingClientRect();
    var left=Math.max(8,Math.min(window.innerWidth-248,r.left));
    var top=Math.max(8,r.top-36);
    tooltipEl.style.left=left+"px";
    tooltipEl.style.top=top+"px";
  }]);
}

function runPendingScripts(scripts){
  if(executedFinal)return;
  executedFinal=true;
  for(var i=0;i<scripts.length;i++){
    var src=scripts[i];
    if(apply(getAttrFn,src,["data-goat-executed"])==="1")continue;
    var el=document.createElement("script");
    apply(setAttrFn,el,["data-goat-executed","1"]);
    var attrs=gAttrs(src);
    for(var j=0;j<attrs.length;j++){
      var a=attrs[j];
      var aName=gAttrName(a);
      if(String(aName||"").toLowerCase()==="src")continue;
      apply(setAttrFn,el,[aName,gAttrVal(a)]);
    }
    el.textContent=gTextContent(src)||"";
    try{
      apply(appendChildFn,root,[el]);
    }catch(err){
      reportError("script",err&&err.message?err.message:String(err));
    }
  }
}

function checkOverflow(){
  var d=document.documentElement,b=document.body;
  var x=Math.max(d.scrollWidth,b?b.scrollWidth:0,root?root.scrollWidth:0)>window.innerWidth+1;
  var y=Math.max(d.scrollHeight,b?b.scrollHeight:0)>window.innerHeight+1;
  var key=x+","+y;
  if(key===lastOverflow)return;
  lastOverflow=key;
  post({type:"goat/overflow",x:x,y:y});
}

function measureContentHeight(){
  if(!root)return 0;
  var h=Math.ceil(Math.max(root.scrollHeight,root.getBoundingClientRect().height));
  if(window.innerHeight>0&&Math.abs(h-window.innerHeight)<=1&&!vhClamped){
    vhClamped=true;
    var prev=root.style.minHeight;
    root.style.minHeight="0px";
    var clamped=Math.ceil(root.getBoundingClientRect().height);
    root.style.minHeight=prev;
    if(clamped>0&&clamped<h)h=clamped;
    vhClamped=false;
  }
  return Math.max(MIN_H,Math.min(MAX_H,h));
}

function measureAndReport(isFinal){
  checkOverflow();
  var now=Date.now();
  if(!isFinal&&now<frozenUntil)return;
  var h=measureContentHeight();
  var rootText=root?gTextContent(root):"";
  if(!readySent&&(h>=32||(rootText&&rootText.trim().length>0))){
    readySent=true;
    post({type:"goat/ready",height:h});
  }
  if(!isFinal&&Math.abs(h-lastReportedH)<SLACK)return;
  sizeTimes.push(now);
  sizeVals.push(h);
  while(sizeTimes.length>0&&now-sizeTimes[0]>2000){
    sizeTimes.shift();
    sizeVals.shift();
  }
  if(!isFinal&&sizeTimes.length>40){
    var uniq=createNull(null);
    var count=0;
    for(var i=0;i<sizeVals.length;i++){
      if(!uniq[sizeVals[i]]){uniq[sizeVals[i]]=1;count++;}
    }
    if(count<=8){
      frozenUntil=now+2000;
      return;
    }
  }
  lastReportedH=h;
  post({type:"goat/size",height:h,isFinal:!!isFinal});
}

function scheduleMeasure(){
  if(rafPending)return;
  rafPending=true;
  var raf=typeof window.requestAnimationFrame==="function"?window.requestAnimationFrame:function(cb){return setTimeout(cb,16);};
  raf(function(){
    rafPending=false;
    measureAndReport(false);
  });
}

function applyPatch(payload){
  if(!payload||typeof payload!=="object"||!root)return;
  var seq=typeof payload.seq==="number"?payload.seq:lastSeq+1;
  if(seq<=lastSeq)return;
  lastSeq=seq;
  var isFinal=payload.isFinal===true;
  var rawHtml=typeof payload.html==="string"?payload.html:"";
  if(rawHtml.length>MAX_BYTES){
    rawHtml=rawHtml.slice(0,MAX_BYTES);
  }
  var safeHtml=trimUnclosedTail(rawHtml,isFinal);
  var tpl=document.createElement("template");
  tpl.innerHTML=safeHtml;
  var scripts=[];
  sanitizeAndCollectScripts(tpl.content,isFinal,scripts);
  synchronizeChildren(root,tpl.content,isFinal);
  var emitFinal=isFinal&&!executedFinal;
  if(isFinal){
    if(typeof payload.runtimeJs==="string"&&payload.runtimeJs.length>0&&!window.__goatChartRuntimeLoaded){
      window.__goatChartRuntimeLoaded=true;
      var rtEl=document.createElement("script");
      apply(setAttrFn,rtEl,["id","goat-viz-chart-runtime"]);
      apply(setAttrFn,rtEl,["data-goat-executed","1"]);
      rtEl.textContent=payload.runtimeJs;
      try{
        apply(appendChildFn,document.head||root,[rtEl]);
      }catch(rtErr){
        reportError("script",rtErr&&rtErr.message?rtErr.message:String(rtErr));
      }
    }
    runPendingScripts(scripts);
    initAutoTabs();
    initTooltips();
  }
  measureAndReport(emitFinal);
}

function applyTheme(theme){
  if(!theme||typeof theme!=="object"||!theme.tokens||typeof theme.tokens!=="object")return;
  var mode=theme.mode==="light"?"light":"dark";
  document.documentElement.classList.toggle("dark",mode==="dark");
  document.documentElement.classList.toggle("light",mode==="light");
  if(theme.highContrast){apply(setAttrFn,document.documentElement,["data-high-contrast","true"]);}
  else{apply(removeAttrFn,document.documentElement,["data-high-contrast"]);}
  if(theme.reducedMotion){apply(setAttrFn,document.documentElement,["data-reduced-motion","true"]);}
  else{apply(removeAttrFn,document.documentElement,["data-reduced-motion"]);}
  var css=":root{color-scheme:"+mode+";";
  for(var k in theme.tokens){
    if(apply(hasOwn,theme.tokens,[k])&&/^--[a-z0-9-]+$/.test(k)){
      css+=k+":"+String(theme.tokens[k]).replace(/[;{}<>]/g,"")+";";
    }
  }
  css+="}";
  if(themeStyle)themeStyle.textContent=css;
  try{
    window.dispatchEvent(new CustomEvent("themechange",{detail:theme}));
  }catch(e){}
}

defineProp(window,"__goatVizPatch",{value:applyPatch,writable:false,configurable:false,enumerable:false});
defineProp(window,"__goatVizApplyTheme",{value:applyTheme,writable:false,configurable:false,enumerable:false});

apply(addEventFn,document,["click",function(e){
  var a=e.target&&e.target.closest?e.target.closest("a[href]"):null;
  if(!a)return;
  var href=apply(getAttrFn,a,["href"])||"";
  if(href.charAt(0)==="#"){
    e.preventDefault();
    var targetId=href.slice(1);
    var target=targetId?document.getElementById(targetId):null;
    if(target&&typeof target.scrollIntoView==="function"){
      target.scrollIntoView({behavior:"smooth",block:"nearest"});
    }
    return;
  }
  e.preventDefault();
  if(e.isTrusted&&/^https?:\\/\\//i.test(href)){
    post({type:"goat/open-link",href:href});
  }
},true]);

// Single rAF-coalesced ResizeObserver always reporting isFinal=false (never bypasses SLACK/oscillation breaker).
if(window.ResizeObserver&&root){
  var ro=new ResizeObserver(scheduleMeasure);
  ro.observe(root);
}
})();`;

  return `<!doctype html><html class="${modeClass}"${highContrastAttr}${reducedMotionAttr}><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover"><meta http-equiv="x-dns-prefetch-control" content="off"><meta http-equiv="Content-Security-Policy" content="${LIVE_VISUAL_CSP}"><style id="goat-viz-theme">${themeCss}</style><style id="goat-viz-kit">${LIVE_VISUAL_KIT_CSS}</style></head><body${bodyClass}><div id="goat-viz-root"></div><script>${runtimeScript}</script></body></html>`;
}

export function buildLiveVisualPatchScript(payload: LiveVisualPatchPayload): string {
  const cappedHtml =
    payload.html.length > WIDGET_STREAM_MAX_BYTES
      ? payload.html.slice(0, WIDGET_STREAM_MAX_BYTES)
      : payload.html;
  const patchBody: {
    html: string;
    isFinal: boolean;
    seq: number;
    runtimeJs?: string;
  } = {
    html: cappedHtml,
    isFinal: payload.isFinal,
    seq: payload.seq,
  };
  if (typeof payload.runtimeJs === "string" && payload.runtimeJs.length > 0) {
    patchBody.runtimeJs = payload.runtimeJs;
  }
  const encoded = serializeScriptValue(patchBody);
  return `(function(){if(typeof window.__goatVizPatch==="function"){window.__goatVizPatch(${encoded});}})();true;`;
}

function readOptionalRnExport<K extends keyof typeof ReactNative>(
  key: K,
): (typeof ReactNative)[K] | undefined {
  try {
    return ReactNative[key];
  } catch {
    return undefined;
  }
}

function useLiveVisualTheme(safeAreaInsets?: Partial<MobileSafeAreaInsets> | null): MobileHtmlRenderTheme {
  const { themeId, themeAppearance, themeVariables, systemColorsActive } =
    useAppearancePreferences();
  const [reducedMotion, setReducedMotion] = useState(false);

  useEffect(() => {
    let active = true;
    const accessibility = readOptionalRnExport("AccessibilityInfo");
    if (typeof accessibility?.isReduceMotionEnabled === "function") {
      void accessibility
        .isReduceMotionEnabled()
        .then((enabled) => {
          if (active) setReducedMotion(Boolean(enabled));
        })
        .catch(() => {});
    }
    const subscription =
      typeof accessibility?.addEventListener === "function"
        ? accessibility.addEventListener("reduceMotionChanged", (enabled) => {
            setReducedMotion(Boolean(enabled));
          })
        : null;
    return () => {
      active = false;
      subscription?.remove();
    };
  }, []);

  return useMemo(
    () =>
      mobileHtmlRenderTheme({
        themeId,
        appearance: themeAppearance,
        variables: themeVariables,
        systemColors: systemColorsActive,
        platform: Platform.OS,
        reducedMotion,
        safeAreaInsets,
      }),
    [themeId, themeAppearance, themeVariables, systemColorsActive, reducedMotion, safeAreaInsets],
  );
}

interface LiveVisualWebViewSurfaceProps {
  readonly html: string;
  readonly isFinal: boolean;
  readonly title: string;
  readonly theme: MobileHtmlRenderTheme;
  readonly fullscreen: boolean;
  readonly onReady?: (height: number) => void;
  readonly onHeightChange?: (height: number, isFinal: boolean) => void;
  readonly onError?: (error: LiveVisualRuntimeError) => void;
  readonly onFollowUp?: (prompt: string, title?: string) => void;
}

function LiveVisualWebViewSurface(props: LiveVisualWebViewSurfaceProps) {
  const { onReady, onHeightChange, onError, onFollowUp } = props;
  const [bridgeSecret] = useState(generateBridgeSecret);
  const [initialTheme] = useState(() => createGoatVizThemePayload(props.theme));
  const [generation, setGeneration] = useState(0);
  const [ready, setReady] = useState(false);
  const [overflow, setOverflow] = useState({ x: false, y: false });
  const webViewRef = useRef<WebView<object>>(null);
  const shellLoadedRef = useRef(false);
  const seqRef = useRef(0);
  const lastInjectedAtRef = useRef(0);
  const lastTouchEndAtRef = useRef(0);
  const throttleTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const latestContentRef = useRef({ html: props.html, isFinal: props.isFinal });
  const latestThemeScriptRef = useRef("");
  const lastInjectedThemeScriptRef = useRef("");
  const crashCountRef = useRef(0);
  const generationRef = useRef(0);
  const runtimeInjectedGenRef = useRef(-1);
  const mountedRef = useRef(true);
  const themeScript = useMemo(() => buildGoatVizThemeInjectScript(props.theme), [props.theme]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    latestContentRef.current = { html: props.html, isFinal: props.isFinal };
  }, [props.html, props.isFinal]);

  useEffect(() => {
    latestThemeScriptRef.current = themeScript;
  }, [themeScript]);

  // 1-time static bootstrap shell per (bridgeSecret, generation); streaming chunks NEVER change `source`.
  // Crash recovery bumps `generation`, which must hand the remounted WebView a fresh `source` object.
  const source = useMemo(
    () => {
      void generation;
      return {
        html: buildLiveVisualBootstrapShell(bridgeSecret, initialTheme, props.fullscreen),
        baseUrl: LIVE_VISUAL_BASE_URL,
      };
    },
    [bridgeSecret, initialTheme, props.fullscreen, generation],
  );

  const injectPatch = useCallback(
    (rawHtml: string, isFinal: boolean, runtimeMod?: VizChartRuntimeModule) => {
      if (!shellLoadedRef.current || !webViewRef.current) return;
      const html = runtimeMod ? runtimeMod.rewriteExternalChartScripts(rawHtml) : rawHtml;
      let runtimeJs: string | undefined;
      if (
        isFinal &&
        runtimeMod &&
        runtimeMod.needsChartRuntime(rawHtml) &&
        runtimeInjectedGenRef.current !== generationRef.current
      ) {
        runtimeJs = runtimeMod.GOAT_VIZ_CHART_RUNTIME_JS;
        runtimeInjectedGenRef.current = generationRef.current;
      }
      seqRef.current += 1;
      lastInjectedAtRef.current = Date.now();
      webViewRef.current.injectJavaScript(
        buildLiveVisualPatchScript({
          html,
          isFinal,
          seq: seqRef.current,
          ...(runtimeJs ? { runtimeJs } : {}),
        }),
      );
    },
    [],
  );

  const flushPatchNow = useCallback(() => {
    if (throttleTimerRef.current !== null) {
      clearTimeout(throttleTimerRef.current);
      throttleTimerRef.current = null;
    }
    if (!shellLoadedRef.current || !webViewRef.current) return;
    const { html, isFinal } = latestContentRef.current;
    if (isFinal && MOBILE_CHART_RUNTIME_PRECHECK_RE.test(html)) {
      if (cachedVizChartRuntimeModule) {
        injectPatch(html, isFinal, cachedVizChartRuntimeModule);
        return;
      }
      const targetGen = generationRef.current;
      void loadVizChartRuntimeModule().then(
        (mod) => {
          if (
            !mountedRef.current ||
            !shellLoadedRef.current ||
            !webViewRef.current ||
            generationRef.current !== targetGen
          ) {
            return;
          }
          const latest = latestContentRef.current;
          injectPatch(latest.html, latest.isFinal, mod);
        },
        () => {
          if (
            !mountedRef.current ||
            !shellLoadedRef.current ||
            !webViewRef.current ||
            generationRef.current !== targetGen
          ) {
            return;
          }
          const latest = latestContentRef.current;
          injectPatch(latest.html, latest.isFinal);
        },
      );
      return;
    }
    injectPatch(html, isFinal);
  }, [injectPatch]);

  useEffect(() => {
    if (!shellLoadedRef.current) return;
    if (props.isFinal) {
      flushPatchNow();
      return;
    }
    const elapsed = Date.now() - lastInjectedAtRef.current;
    if (elapsed >= LIVE_VISUAL_PATCH_THROTTLE_MS) {
      flushPatchNow();
      return;
    }
    if (throttleTimerRef.current === null) {
      throttleTimerRef.current = setTimeout(() => {
        throttleTimerRef.current = null;
        flushPatchNow();
      }, LIVE_VISUAL_PATCH_THROTTLE_MS - elapsed);
    }
  }, [props.html, props.isFinal, flushPatchNow]);

  useEffect(() => {
    return () => {
      if (throttleTimerRef.current !== null) {
        clearTimeout(throttleTimerRef.current);
        throttleTimerRef.current = null;
      }
    };
  }, []);

  useEffect(() => {
    if (!shellLoadedRef.current || !webViewRef.current) return;
    if (lastInjectedThemeScriptRef.current === themeScript) return;
    lastInjectedThemeScriptRef.current = themeScript;
    webViewRef.current.injectJavaScript(themeScript);
  }, [themeScript]);

  const handleLoadEnd = useCallback(() => {
    shellLoadedRef.current = true;
    const nextThemeScript = latestThemeScriptRef.current || themeScript;
    lastInjectedThemeScriptRef.current = nextThemeScript;
    webViewRef.current?.injectJavaScript(nextThemeScript);
    flushPatchNow();
  }, [flushPatchNow, themeScript]);

  const handleProcessTerminated = useCallback(() => {
    crashCountRef.current += 1;
    if (crashCountRef.current > LIVE_VISUAL_MAX_CRASH_RECOVERIES) {
      onError?.({
        kind: "runtime",
        message: "Visual process terminated repeatedly.",
      });
      return;
    }
    shellLoadedRef.current = false;
    lastInjectedThemeScriptRef.current = "";
    setReady(false);
    setOverflow({ x: false, y: false });
    generationRef.current += 1;
    setGeneration(generationRef.current);
  }, [onError]);

  const handleMessage = useCallback(
    (event: WebViewMessageEvent) => {
      const message = parseLiveVisualBridgeMessage(event.nativeEvent.data, bridgeSecret);
      if (message === null) return;
      switch (message.type) {
        case "goat/ready":
          setReady(true);
          onReady?.(message.height);
          break;
        case "goat/size":
          setReady(true);
          onHeightChange?.(message.height, message.isFinal);
          break;
        case "goat/overflow":
          setOverflow({ x: message.x, y: message.y });
          break;
        case "goat/error":
          onError?.({
            kind: message.kind,
            message: message.message,
            line: message.line,
          });
          break;
        case "goat/open-link":
          if (isRecentNativeTouch(lastTouchEndAtRef.current)) {
            void tryOpenWebLink(message.href, "external-link");
          }
          break;
        case "goat/follow-up":
          if (isRecentNativeTouch(lastTouchEndAtRef.current)) {
            onFollowUp?.(message.prompt, message.title);
          }
          break;
      }
    },
    [bridgeSecret, onReady, onHeightChange, onError, onFollowUp],
  );

  // Gesture arbitration:
  // Inline disables outer vertical scroll (`scrollEnabled={false}`) so vertical thread swipes
  // stay with LegendList; Android's patched RNCWebView retains horizontal drags (`distanceX > distanceY`)
  // for `.viz-table-wrap`/`.viz-scroll-x`. Fullscreen enables full scrolling (`nestedScrollEnabled`).
  const scrollEnabled = props.fullscreen;
  const nestedScrollEnabled = props.fullscreen || (overflow.x && Platform.OS === "ios");

  return (
    <View
      className="flex-1"
      onTouchEnd={() => {
        lastTouchEndAtRef.current = Date.now();
      }}
    >
      <WebView<object>
        key={generation}
        ref={webViewRef}
        source={source}
        originWhitelist={[...LIVE_VISUAL_ORIGIN_WHITELIST]}
        javaScriptEnabled
        allowFileAccess={false}
        allowFileAccessFromFileURLs={false}
        allowUniversalAccessFromFileURLs={false}
        mixedContentMode="never"
        javaScriptCanOpenWindowsAutomatically={false}
        setSupportMultipleWindows={true}
        accessibilityLabel={props.title}
        style={{ flex: 1, backgroundColor: "transparent" }}
        allowsInlineMediaPlayback
        contentInsetAdjustmentBehavior={props.fullscreen ? "automatic" : "never"}
        bounces={props.fullscreen}
        showsVerticalScrollIndicator={props.fullscreen}
        showsHorizontalScrollIndicator={props.fullscreen || overflow.x}
        scrollEnabled={scrollEnabled}
        nestedScrollEnabled={nestedScrollEnabled}
        overScrollMode={props.fullscreen ? "always" : "never"}
        onShouldStartLoadWithRequest={shouldAllowLiveVisualNavigation}
        onOpenWindow={(event) => {
          const url = event.nativeEvent.targetUrl;
          if (
            isRecentNativeTouch(lastTouchEndAtRef.current) &&
            typeof url === "string" &&
            /^https?:\/\//i.test(url)
          ) {
            void tryOpenWebLink(url, "external-link");
          }
        }}
        onLoadEnd={handleLoadEnd}
        onMessage={handleMessage}
        onContentProcessDidTerminate={handleProcessTerminated}
        onRenderProcessGone={handleProcessTerminated}
      />
      {ready ? null : (
        <View
          pointerEvents="none"
          className="absolute inset-0 items-center justify-center bg-transparent"
        >
          <AppActivityIndicator />
        </View>
      )}
    </View>
  );
}

export interface LiveVisualWebViewProps {
  readonly id: string;
  readonly html: string;
  readonly isFinal: boolean;
  readonly mode?: LiveVisualMode | undefined;
  readonly title?: string | undefined;
  readonly initialHeight?: number | undefined;
  readonly visible?: boolean | undefined;
  readonly safeAreaInsets?: Partial<MobileSafeAreaInsets> | null | undefined;
  readonly pool?: WidgetWebViewLruPool | undefined;
  readonly onRequestFix?: ((errorMessage: string) => void) | undefined;
  readonly onFollowUp?: ((prompt: string, title?: string) => void) | undefined;
}

export function LiveVisualWebView(props: LiveVisualWebViewProps) {
  const theme = useLiveVisualTheme(props.safeAreaInsets);
  const feedVisibility = useContext(ThreadWidgetVisibilityContext);
  const pool = props.pool ?? mobileWidgetWebViewLru;
  const effectiveVisible =
    props.visible !== undefined ? props.visible : (feedVisibility?.visible ?? true);
  const sizeVisible = feedVisibility?.sizeVisible;

  const [fullscreenOpen, setFullscreenOpen] = useState(false);
  const [runtimeError, setRuntimeError] = useState<LiveVisualRuntimeError | null>(null);
  const [height, setHeight] = useState<number>(
    () =>
      pool.getCachedHeight(props.id) ??
      getCachedWidgetHeight(props.id) ??
      clampLiveVisualHeight(props.initialHeight ?? LIVE_VISUAL_DEFAULT_HEIGHT),
  );
  const heightDebounceRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingHeightRef = useRef<number | null>(null);

  const active = useWidgetWebViewSlot(props.id, {
    visible: effectiveVisible && !fullscreenOpen,
    streaming: !props.isFinal && !fullscreenOpen,
    sizeVisible,
    pool,
  });

  useEffect(() => {
    return () => {
      if (heightDebounceRef.current !== null) {
        clearTimeout(heightDebounceRef.current);
        heightDebounceRef.current = null;
      }
    };
  }, []);

  const commitHeight = useCallback(
    (nextHeight: number) => {
      setHeight(nextHeight);
      pool.setCachedHeight(props.id, nextHeight);
      if (pool !== mobileWidgetWebViewLru) {
        setCachedWidgetHeight(props.id, nextHeight);
      }
    },
    [pool, props.id],
  );

  const handleReady = useCallback(
    (measuredHeight: number) => {
      if (measuredHeight <= 0) return;
      const next = computeSteppedStreamHeight(height, measuredHeight, props.isFinal);
      if (next !== height) {
        commitHeight(next);
      }
    },
    [commitHeight, height, props.isFinal],
  );

  const handleHeightChange = useCallback(
    (measuredHeight: number, isFinal: boolean) => {
      if (isFinal) {
        if (heightDebounceRef.current !== null) {
          clearTimeout(heightDebounceRef.current);
          heightDebounceRef.current = null;
        }
        pendingHeightRef.current = null;
        const exact = computeSteppedStreamHeight(height, measuredHeight, true);
        commitHeight(exact);
        return;
      }
      const stepped = computeSteppedStreamHeight(height, measuredHeight, false);
      if (stepped === height) return;
      pendingHeightRef.current = stepped;
      if (heightDebounceRef.current === null) {
        heightDebounceRef.current = setTimeout(() => {
          heightDebounceRef.current = null;
          if (pendingHeightRef.current !== null) {
            commitHeight(pendingHeightRef.current);
            pendingHeightRef.current = null;
          }
        }, LIVE_VISUAL_HEIGHT_DEBOUNCE_MS);
      }
    },
    [commitHeight, height],
  );

  const title = props.title?.trim() || "Live Visual";
  const NativeModal = readOptionalRnExport("Modal");

  return (
    <View className="my-2 w-full">
      <View className="mb-1 flex-row items-center justify-between gap-2">
        <Text className="min-w-0 shrink text-xs text-foreground-muted" numberOfLines={1}>
          {title}
          {props.mode === "wide" ? " (Wide)" : ""}
        </Text>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={`Expand ${title}`}
          hitSlop={8}
          className="min-h-11 min-w-11 items-center justify-center rounded-full border border-border bg-card"
          onPress={() => setFullscreenOpen(true)}
        >
          <SymbolView
            name="arrow.up.left.and.arrow.down.right"
            size={14}
            tintColorClassName="accent-foreground-muted"
            type="monochrome"
          />
        </Pressable>
      </View>

      <View
        style={{ height }}
        className="w-full overflow-hidden rounded-xl border border-border bg-transparent"
      >
        {active ? (
          <LiveVisualWebViewSurface
            html={props.html}
            isFinal={props.isFinal}
            title={title}
            theme={theme}
            fullscreen={false}
            onReady={handleReady}
            onHeightChange={handleHeightChange}
            onError={setRuntimeError}
            onFollowUp={props.onFollowUp}
          />
        ) : (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={`Restore ${title}`}
            className="flex-1 items-center justify-center gap-1 bg-card px-4"
            onPress={() => pool.touchSlot(props.id)}
          >
            <Text className="font-goat-medium text-sm text-foreground" numberOfLines={1}>
              {title}
            </Text>
            <Text className="text-xs text-foreground-muted">
              Tap or scroll to restore visual
            </Text>
          </Pressable>
        )}
      </View>

      {runtimeError ? (
        <View
          accessibilityRole="alert"
          className="mt-1.5 flex-row items-center justify-between gap-2 rounded-xl border border-danger-border bg-danger px-3 py-2"
        >
          <Text className="min-w-0 flex-1 text-xs text-danger-foreground" numberOfLines={2}>
            Visual error: {runtimeError.message}
          </Text>
          <View className="flex-row items-center gap-1.5">
            {props.onRequestFix ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel="Fix visual error"
                className="min-h-11 items-center justify-center rounded-lg bg-primary px-3"
                onPress={() => props.onRequestFix?.(runtimeError.message)}
              >
                <Text className="font-goat-medium text-xs text-primary-foreground">Fix</Text>
              </Pressable>
            ) : null}
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Dismiss visual error"
              hitSlop={6}
              className="min-h-11 min-w-11 items-center justify-center rounded-lg border border-border bg-card"
              onPress={() => setRuntimeError(null)}
            >
              <Text className="text-xs text-foreground">Dismiss</Text>
            </Pressable>
          </View>
        </View>
      ) : null}

      {fullscreenOpen && NativeModal ? (
        <NativeModal
          visible={fullscreenOpen}
          animationType="slide"
          presentationStyle="pageSheet"
          onRequestClose={() => setFullscreenOpen(false)}
        >
          <View className="flex-1 bg-screen">
            <View className="flex-row items-center justify-between border-b border-border px-4 py-3">
              <Text className="min-w-0 flex-1 font-goat-semibold text-base text-foreground" numberOfLines={1}>
                {title}
              </Text>
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={`Close ${title}`}
                className="min-h-11 min-w-11 items-center justify-center rounded-full border border-border bg-card px-3"
                onPress={() => setFullscreenOpen(false)}
              >
                <Text className="font-goat-medium text-sm text-foreground">Done</Text>
              </Pressable>
            </View>
            <LiveVisualWebViewSurface
              html={props.html}
              isFinal={props.isFinal}
              title={title}
              theme={theme}
              fullscreen
              onError={setRuntimeError}
              onFollowUp={props.onFollowUp}
            />
          </View>
        </NativeModal>
      ) : null}
    </View>
  );
}
