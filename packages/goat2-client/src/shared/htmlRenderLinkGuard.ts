// Symmetric frame + host external link guard for Visualize (`html_render`) and Live Visual shells.
// Enforces ASCII-only edge trimming (never Unicode `.trim()`), `\t\n\r` stripping before fragment/scheme
// inspection, explicit `http(s)://` authority parsing without a relative base URL, same-origin denial,
// embedded credential denial, C0/DEL control character denial, and a 32 KiB UTF-8 byte ceiling.

import { trimEdgeChars } from "./linearText.ts";

declare const TextEncoder: new () => { encode(input: string): Uint8Array };
declare const URL: new (input: string) => {
  readonly href: string;
  readonly origin: string;
  readonly protocol: string;
  readonly hostname: string;
  readonly pathname: string;
  readonly search: string;
  readonly hash: string;
  readonly username: string;
  readonly password: string;
};

export const GOAT_VIZ_OPEN_LINK_TYPE = "goat/open-link";
export const OPEN_LINK_METHOD = "ui/open-link";
export const HTML_RENDER_MAX_LINK_BYTES = 32 * 1024;

const ASCII_TAB_OR_NEWLINE_RE = /[\t\n\r]/g;
const C0_OR_DEL_CONTROL_RE = /[\u0000-\u001f\u007f]/;
const ABSOLUTE_HTTP_AUTHORITY_RE = /^https?:\/\/[^/\\]/i;

const linkUtf8Encoder = new TextEncoder();

export interface GoatVizOpenLinkMessage {
  readonly type: typeof GOAT_VIZ_OPEN_LINK_TYPE;
  readonly href: string;
  readonly metaKey: boolean;
  readonly ctrlKey: boolean;
}

export interface HtmlRenderLinkValidationOptions {
  readonly currentOrigin?: string | null | undefined;
  readonly blockedOrigins?: ReadonlyArray<string> | undefined;
}

function utf8ByteLength(value: string): number {
  return linkUtf8Encoder.encode(value).byteLength;
}

function normalizeOrigin(rawOrigin: string | null | undefined): string | undefined {
  if (typeof rawOrigin !== "string" || rawOrigin.length === 0 || rawOrigin === "null") {
    return undefined;
  }
  try {
    const parsed = new URL(rawOrigin);
    return parsed.origin !== "null" ? parsed.origin : undefined;
  } catch {
    return undefined;
  }
}

function defaultCurrentOrigin(): string | undefined {
  const loc = (globalThis as { readonly location?: { readonly origin?: unknown; readonly href?: unknown } }).location;
  if (!loc) return undefined;
  if (typeof loc.origin === "string") {
    const normalized = normalizeOrigin(loc.origin);
    if (normalized !== undefined) return normalized;
  }
  return typeof loc.href === "string" ? normalizeOrigin(loc.href) : undefined;
}

function collectBlockedOrigins(options?: HtmlRenderLinkValidationOptions): ReadonlySet<string> {
  const blocked = new Set<string>();
  const resolvedCurrent =
    options?.currentOrigin === undefined
      ? defaultCurrentOrigin()
      : normalizeOrigin(options.currentOrigin);
  if (resolvedCurrent !== undefined) blocked.add(resolvedCurrent);
  if (options?.blockedOrigins) {
    for (const entry of options.blockedOrigins) {
      const normalized = normalizeOrigin(entry);
      if (normalized !== undefined) blocked.add(normalized);
    }
  }
  return blocked;
}

function hasAuthorityUserinfoMarker(cleanedHttpUrl: string): boolean {
  const schemeSep = cleanedHttpUrl.indexOf("://");
  if (schemeSep === -1) return true;
  const afterScheme = cleanedHttpUrl.slice(schemeSep + 3);
  const authorityEnd = afterScheme.search(/[/?#\\]/);
  const rawAuthority = authorityEnd === -1 ? afterScheme : afterScheme.slice(0, authorityEnd);
  return rawAuthority.includes("@");
}

/**
 * Validates and normalizes an external `http:` / `https:` URL from an untrusted visual frame.
 * Rejects relative paths, fragments, non-ASCII edge spaces, C0/DEL control chars, single-slash/backslash
 * scheme differentials (`https:/path`), embedded credentials, > 32 KiB URLs, and same-origin targets.
 */
export function normalizeSafeExternalHttpUrl(
  raw: unknown,
  options?: HtmlRenderLinkValidationOptions,
): string | undefined {
  if (typeof raw !== "string" || raw.length === 0) return undefined;
  if (raw.length > HTML_RENDER_MAX_LINK_BYTES || utf8ByteLength(raw) > HTML_RENDER_MAX_LINK_BYTES) {
    return undefined;
  }
  if (C0_OR_DEL_CONTROL_RE.test(raw)) return undefined;

  const cleaned = trimEdgeChars(raw, (ch) => ch.charCodeAt(0) <= 0x20).replace(
    ASCII_TAB_OR_NEWLINE_RE,
    "",
  );
  if (cleaned.length === 0 || cleaned.charAt(0) === "#") return undefined;
  if (!ABSOLUTE_HTTP_AUTHORITY_RE.test(cleaned)) return undefined;
  if (hasAuthorityUserinfoMarker(cleaned)) return undefined;

  let parsed: InstanceType<typeof URL>;
  try {
    parsed = new URL(cleaned);
  } catch {
    return undefined;
  }
  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") return undefined;
  if (!parsed.hostname || parsed.username !== "" || parsed.password !== "") return undefined;
  if (parsed.origin === "null") return undefined;
  if (
    parsed.href.length > HTML_RENDER_MAX_LINK_BYTES ||
    utf8ByteLength(parsed.href) > HTML_RENDER_MAX_LINK_BYTES ||
    C0_OR_DEL_CONTROL_RE.test(parsed.href)
  ) {
    return undefined;
  }
  if (collectBlockedOrigins(options).has(parsed.origin)) return undefined;

  // Preserve exact bare-origin spelling (`https://example.com`) when already canonical.
  if (
    parsed.pathname === "/" &&
    parsed.search === "" &&
    parsed.hash === "" &&
    `${cleaned}/` === parsed.href
  ) {
    return cleaned;
  }
  return parsed.href;
}

export function readGoatVizOpenLink(
  data: unknown,
  options?: HtmlRenderLinkValidationOptions,
): GoatVizOpenLinkMessage | undefined {
  if (typeof data !== "object" || data === null) return undefined;
  const { type, href, metaKey, ctrlKey } = data as Record<string, unknown>;
  if (type !== GOAT_VIZ_OPEN_LINK_TYPE) return undefined;
  const safeHref = normalizeSafeExternalHttpUrl(href, options);
  if (safeHref === undefined) return undefined;
  return {
    type: GOAT_VIZ_OPEN_LINK_TYPE,
    href: safeHref,
    metaKey: metaKey === true,
    ctrlKey: ctrlKey === true,
  };
}

export function readHtmlRenderLinkRequest(
  data: unknown,
  options?: HtmlRenderLinkValidationOptions,
):
  | {
      readonly id: string | number;
      readonly url: string;
      readonly metaKey: boolean;
      readonly ctrlKey: boolean;
    }
  | undefined {
  if (typeof data !== "object" || data === null) return undefined;
  const { jsonrpc, id, method, params } = data as Record<string, unknown>;
  if (jsonrpc !== "2.0" || method !== OPEN_LINK_METHOD) return undefined;
  if (typeof id !== "string" && typeof id !== "number") return undefined;
  if (typeof params !== "object" || params === null) return undefined;
  const { url, metaKey, ctrlKey } = params as Record<string, unknown>;
  const safeUrl = normalizeSafeExternalHttpUrl(url, options);
  return safeUrl !== undefined
    ? { id, url: safeUrl, metaKey: metaKey === true, ctrlKey: ctrlKey === true }
    : undefined;
}

/**
 * Canonical prototype-hardened frame-side link guard snippet embedded in both the shared Visualize
 * bootstrap (`@goat2/client/runtime/shared/htmlRender`) and the Live Visual shell (`liveVisualShell.ts`).
 * Uses zero `RegExp.prototype` calls, captures all `URL`/`Event`/`MouseEvent`/`Element`/`String`
 * primordials at bootstrap init, snapshots initial frame origins before widget script runs, and
 * guards `isLinkElement` against non-`Element` nodes in `composedPath()`.
 */
export const HTML_RENDER_LINK_GUARD_SNIPPET = [
  'var NativeURL=typeof URL==="function"?URL:null,UP=NativeURL?NativeURL.prototype:null;',
  'var gUrlOrigin=bindGet(UP,"origin"),gUrlProto=bindGet(UP,"protocol"),gUrlHost=bindGet(UP,"hostname"),gUrlUser=bindGet(UP,"username"),gUrlPass=bindGet(UP,"password"),gUrlHref=bindGet(UP,"href");',
  'var EV=typeof Event!=="undefined"?Event.prototype:null,MV=typeof MouseEvent!=="undefined"?MouseEvent.prototype:null;',
  'var mEvPath=EV&&EV.composedPath,mEvPrevent=EV&&EV.preventDefault,gEvTarget=bindGet(EV,"target"),gEvType=bindGet(EV,"type"),gEvTrusted=bindGet(EV,"isTrusted");',
  'var gMvBtn=bindGet(MV,"button"),gMvMeta=bindGet(MV,"metaKey"),gMvCtrl=bindGet(MV,"ctrlKey"),mMatches=EP&&EP.matches,mGetById=typeof Document!=="undefined"&&Document.prototype?Document.prototype.getElementById:null;',
  'var strSl=String.prototype.slice,strIdx=String.prototype.indexOf,strCode=String.prototype.charCodeAt,strLow=String.prototype.toLowerCase;',
  'function safeRead(fn,o,fb){try{return fn(o);}catch(_e){return fb;}}',
  `var MAX_LINK_BYTES=${HTML_RENDER_MAX_LINK_BYTES},XL_NS="http://www.w3.org/1999/xlink";`,
  'function linkUtf8Len(s){if(s.length>MAX_LINK_BYTES)return s.length;var n=0;for(var i=0;i<s.length;i++){var c=RApply(strCode,s,[i]);if(c<128)n+=1;else if(c<2048)n+=2;else if(c>=55296&&c<=56319&&i+1<s.length){var c2=RApply(strCode,s,[i+1]);if(c2>=56320&&c2<=57343){n+=4;i++;}else n+=3;}else n+=3;if(n>MAX_LINK_BYTES)return n;}return n;}',
  'function hasC0OrDel(s){for(var i=0;i<s.length;i++){var c=RApply(strCode,s,[i]);if(c<=31||c===127)return true;}return false;}',
  'function cleanRawHref(s){var st=0,en=s.length;while(st<en&&RApply(strCode,s,[st])<=32)st++;while(en>st&&RApply(strCode,s,[en-1])<=32)en--;var out="",seg=st;for(var i=st;i<en;i++){var c=RApply(strCode,s,[i]);if(c===9||c===10||c===13){if(i>seg)out+=RApply(strSl,s,[seg,i]);seg=i+1;}}if(seg===st)return RApply(strSl,s,[st,en]);if(en>seg)out+=RApply(strSl,s,[seg,en]);return out;}',
  'function hasHttpAuthorityPrefix(c){var pfx=RApply(strLow,RApply(strSl,c,[0,8]),[]);var sepLen=0;if(pfx==="https://")sepLen=8;else if(RApply(strSl,pfx,[0,7])==="http://")sepLen=7;else return false;if(c.length<=sepLen)return false;var ch=RApply(strCode,c,[sepLen]);return ch!==47&&ch!==92;}',
  'function hasAuthorityAt(c){var sep=RApply(strIdx,c,["://"]);if(sep===-1)return true;for(var i=sep+3;i<c.length;i++){var ch=RApply(strCode,c,[i]);if(ch===47||ch===63||ch===35||ch===92)return false;if(ch===64)return true;}return false;}',
  'function linkOriginOf(u){if(!NativeURL||typeof u!=="string"||!u||u==="null")return "";try{var p=new NativeURL(u),o=gUrlOrigin(p);return typeof o==="string"&&o&&o!=="null"?o:"";}catch(_e){return "";}}',
  'var initLinkOrigins=[];function recordInitOrigin(u){var o=linkOriginOf(u);if(!o)return;for(var i=0;i<initLinkOrigins.length;i++){if(initLinkOrigins[i]===o)return;}initLinkOrigins[initLinkOrigins.length]=o;}',
  'if(typeof location!=="undefined"&&location){recordInitOrigin(location.href);recordInitOrigin(location.origin);}if(typeof document!=="undefined"&&document){recordInitOrigin(document.baseURI);recordInitOrigin(document.referrer);}',
  'function isSameOriginLink(p){var po=gUrlOrigin(p);if(typeof po!=="string"||!po||po==="null")return true;if(hostOrigin&&po===hostOrigin)return true;for(var i=0;i<initLinkOrigins.length;i++){if(po===initLinkOrigins[i])return true;}if(typeof location!=="undefined"&&location){var lh=linkOriginOf(location.href);if(lh&&po===lh)return true;var lo=linkOriginOf(location.origin);if(lo&&po===lo)return true;}if(typeof document!=="undefined"&&document){var bo=linkOriginOf(document.baseURI);if(bo&&po===bo)return true;var ro=linkOriginOf(document.referrer);if(ro&&po===ro)return true;}return false;}',
  'function isUnsafeLinkAttr(name,val,isXlink){if(typeof val!=="string")return false;if((name==="href"||name==="action"||name==="formaction")&&(linkUtf8Len(val)>MAX_LINK_BYTES||hasC0OrDel(val)))return true;var cl=RApply(strLow,cleanRawHref(val),[]);var isJs=RApply(strSl,cl,[0,11])==="javascript:",isVb=RApply(strSl,cl,[0,9])==="vbscript:",isData=RApply(strSl,cl,[0,5])==="data:";if(!isJs&&!isVb&&!isData)return false;if(isData&&(name==="src"||name==="xlink:href"||isXlink)){var sub=RApply(strSl,cl,[5,24]);if(RApply(strIdx,sub,["image/png;"])===0||RApply(strIdx,sub,["image/jpeg;"])===0||RApply(strIdx,sub,["image/jpg;"])===0||RApply(strIdx,sub,["image/gif;"])===0||RApply(strIdx,sub,["image/webp;"])===0||RApply(strIdx,sub,["image/avif;"])===0||RApply(strIdx,sub,["image/bmp;"])===0||RApply(strIdx,sub,["image/x-icon;"])===0)return false;}return true;}',
  'function parseSafeExternalHref(raw){if(typeof raw!=="string"||!raw||linkUtf8Len(raw)>MAX_LINK_BYTES)return null;if(hasC0OrDel(raw))return null;var c=cleanRawHref(raw);if(!c||RApply(strCode,c,[0])===35)return null;if(!hasHttpAuthorityPrefix(c))return null;if(hasAuthorityAt(c))return null;if(!NativeURL)return null;var p;try{p=new NativeURL(c);}catch(_x){return null;}var pr=gUrlProto(p);if(pr!=="https:"&&pr!=="http:")return null;var hn=gUrlHost(p),un=gUrlUser(p),pw=gUrlPass(p),hr=gUrlHref(p);if(!hn||un!==""||pw!==""||typeof hr!=="string")return null;if(linkUtf8Len(hr)>MAX_LINK_BYTES||hasC0OrDel(hr))return null;if(isSameOriginLink(p))return null;return hr;}',
  'function isLinkElement(n){if(!n||typeof n!=="object")return false;if(NP){var nt;try{nt=gNodeType(n);}catch(_e){return false;}if(nt!==1)return false;}if(mMatches){try{if(RApply(mMatches,n,["a[href],area[href]"]))return true;}catch(_m){}}else if(typeof n.matches==="function"){try{if(n.matches("a[href],area[href]"))return true;}catch(_m){}}if(EP){var tn=RApply(strLow,String(gTagName(n)||""),[]);return tn==="a"&&(mHasAttrNS?aHasNS(n,XL_NS,"href"):false);}return false;}',
  'function evPrevent(e){if(mEvPrevent){try{RApply(mEvPrevent,e,[]);return;}catch(_p){}}if(typeof e.preventDefault==="function")e.preventDefault();}',
  'function readEvPath(e){if(mEvPath){try{var p=RApply(mEvPath,e,[]);if(p&&typeof p.length==="number")return p;}catch(_p){}}if(typeof e.composedPath==="function")return e.composedPath();return [gEvTarget(e)];}',
  `function handleLinkActivation(e){var path=readEvPath(e),link=null;for(var i=0;i<path.length;i++){if(isLinkElement(path[i])){link=path[i];break;}}if(!link)return;var rawHref=aGet(link,"href"),usedXlink=false;if(rawHref===null||rawHref===undefined){if(mGetAttrNS){rawHref=aGetNS(link,XL_NS,"href");usedXlink=rawHref!==null&&rawHref!==undefined;}else if(typeof link.getAttributeNS==="function"){rawHref=link.getAttributeNS(XL_NS,"href");usedXlink=rawHref!==null&&rawHref!==undefined;}}if(typeof rawHref!=="string")rawHref="";var framed=window.parent!==window;if(framed)evPrevent(e);if(linkUtf8Len(rawHref)>MAX_LINK_BYTES){if(!framed)evPrevent(e);return;}var cleaned=cleanRawHref(rawHref);var evType=safeRead(gEvType,e,"");if(RApply(strCode,cleaned,[0])===35){if(!framed)evPrevent(e);if(evType==="click"&&!hasC0OrDel(rawHref)){var tid=RApply(strSl,cleaned,[1]),tgt=tid?(mGetById?RApply(mGetById,document,[tid]):document.getElementById(tid)):null;if(tgt&&tgt.scrollIntoView)tgt.scrollIntoView({behavior:aGet(document.documentElement,"data-reduced-motion")==="true"?"auto":"smooth"});}return;}if(safeRead(gEvTrusted,e,false)!==true){if(!framed)evPrevent(e);return;}var btn=safeRead(gMvBtn,e,undefined);if(evType==="auxclick"){if(btn!==1){if(!framed)evPrevent(e);return;}}else if(btn!==undefined&&btn!==0){if(!framed)evPrevent(e);return;}var safeHref=parseSafeExternalHref(rawHref);if(!safeHref){if(!framed)evPrevent(e);return;}var meta=!!(safeRead(gMvMeta,e,false)||btn===1),ctrl=!!safeRead(gMvCtrl,e,false);if(framed){if(hostPort)sendHost({type:${JSON.stringify(GOAT_VIZ_OPEN_LINK_TYPE)},href:safeHref,metaKey:meta,ctrlKey:ctrl});else sendHost({jsonrpc:"2.0",id:"goat-link-"+(++linkSeq),method:${JSON.stringify(OPEN_LINK_METHOD)},params:{url:safeHref,metaKey:meta,ctrlKey:ctrl}});}else{if(usedXlink&&mSetAttrNS)aSetNS(link,XL_NS,"xlink:href",safeHref);else aSet(link,"href",safeHref);aSet(link,"target","_blank");aSet(link,"rel","noopener noreferrer");}}`,
  'document.addEventListener("click",handleLinkActivation,true);document.addEventListener("auxclick",handleLinkActivation,true);',
].join("\n");
