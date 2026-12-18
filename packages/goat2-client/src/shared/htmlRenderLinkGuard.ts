// Symmetric frame + host external link guard for Visualize (`html_render`) and Live Visual shells.
// Enforces ASCII-only edge trimming (never Unicode `.trim()`), `\t\n\r` stripping before fragment/scheme
// inspection, explicit `http(s)://` authority parsing without a relative base URL, same-origin denial,
// embedded credential denial, C0/DEL control character denial, and a 32 KiB UTF-8 byte ceiling.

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

const ASCII_EDGE_SPACE_OR_C0_RE = /^[\u0000-\u0020]+|[\u0000-\u0020]+$/g;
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

  const cleaned = raw
    .replace(ASCII_EDGE_SPACE_OR_C0_RE, "")
    .replace(ASCII_TAB_OR_NEWLINE_RE, "");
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
 * Canonical frame-side link click/auxclick guard snippet embedded in both the shared Visualize
 * bootstrap (`@goat2/shared/htmlRender`) and the Live Visual shell (`liveVisualShell.ts`).
 * Relies on the enclosing bootstrap IIFE's captured primordials (`RApply`, `gTagName`, `aGet`,
 * `aGetNS`, `aHasNS`, `aSet`, `hostPort`, `hostOrigin`, `linkSeq`, `sendHost`).
 */
export const HTML_RENDER_LINK_GUARD_SNIPPET = [
  'var NativeURL=typeof URL==="function"?URL:null,NativeTE=typeof TextEncoder==="function"?new TextEncoder():null,teEncode=NativeTE&&typeof NativeTE.encode==="function"?NativeTE.encode.bind(NativeTE):null;',
  'var strRep=String.prototype.replace,strSl=String.prototype.slice,strIdx=String.prototype.indexOf,strSrch=String.prototype.search,strAt=String.prototype.charAt,regTest=RegExp.prototype.test;',
  `var MAX_LINK_BYTES=${HTML_RENDER_MAX_LINK_BYTES},XL_NS="http://www.w3.org/1999/xlink";`,
  'function linkUtf8Len(s){if(s.length>MAX_LINK_BYTES)return s.length;if(teEncode)return teEncode(s).byteLength;var n=0;for(var i=0;i<s.length;i++){var c=s.charCodeAt(i);if(c<128)n+=1;else if(c<2048)n+=2;else if(c>=55296&&c<=56319&&i+1<s.length){var c2=s.charCodeAt(i+1);if(c2>=56320&&c2<=57343){n+=4;i++;}else n+=3;}else n+=3;}return n;}',
  'function linkOriginOf(u){if(!NativeURL||typeof u!=="string"||!u||u==="null")return "";try{var o=new NativeURL(u).origin;return o&&o!=="null"?o:"";}catch(_e){return "";}}',
  'function cleanRawHref(s){return RApply(strRep,RApply(strRep,s,[/^[\\u0000-\\u0020]+|[\\u0000-\\u0020]+$/g,""]),[/[\\t\\n\\r]/g,""]);}',
  'function isSameOriginLink(p){var po=p&&p.origin;if(!po||po==="null")return true;if(hostOrigin&&po===hostOrigin)return true;var lo=typeof location!=="undefined"&&location?linkOriginOf(location.href||location.origin):"";if(lo&&po===lo)return true;var bo=typeof document!=="undefined"&&document?linkOriginOf(document.baseURI):"";if(bo&&po===bo)return true;var ro=typeof document!=="undefined"&&document?linkOriginOf(document.referrer):"";if(ro&&po===ro)return true;return false;}',
  'function parseSafeExternalHref(raw){if(typeof raw!=="string"||!raw||linkUtf8Len(raw)>MAX_LINK_BYTES)return null;if(RApply(regTest,/[\\u0000-\\u001f\\u007f]/,[raw]))return null;var c=cleanRawHref(raw);if(!c||RApply(strAt,c,[0])==="#")return null;if(!RApply(regTest,/^https?:\\/\\/[^/\\\\]/i,[c]))return null;var sep=RApply(strIdx,c,["://"]),after=RApply(strSl,c,[sep+3]),end=RApply(strSrch,after,[/[/?#\\\\]/]),auth=end===-1?after:RApply(strSl,after,[0,end]);if(RApply(strIdx,auth,["@"])!==-1)return null;if(!NativeURL)return null;var p;try{p=new NativeURL(c);}catch(_x){return null;}if(p.protocol!=="https:"&&p.protocol!=="http:")return null;if(!p.hostname||p.username!==""||p.password!=="")return null;if(linkUtf8Len(p.href)>MAX_LINK_BYTES||RApply(regTest,/[\\u0000-\\u001f\\u007f]/,[p.href]))return null;if(isSameOriginLink(p))return null;return p.href;}',
  'function isLinkElement(n){if(!n)return false;if(typeof n.matches==="function"){try{if(n.matches("a[href],area[href]"))return true;}catch(_m){}}var tn=String(gTagName(n)||"").toLowerCase();return tn==="a"&&typeof n.hasAttributeNS==="function"&&aHasNS(n,XL_NS,"href");}',
  `function handleLinkActivation(e){var path=e.composedPath?e.composedPath():[e.target],link=null;for(var i=0;i<path.length;i++){if(isLinkElement(path[i])){link=path[i];break;}}if(!link)return;var rawHref=aGet(link,"href");if(rawHref===null||rawHref===undefined)rawHref=typeof link.getAttributeNS==="function"?aGetNS(link,XL_NS,"href"):"";if(typeof rawHref!=="string")rawHref="";e.preventDefault();if(linkUtf8Len(rawHref)>MAX_LINK_BYTES)return;var cleaned=cleanRawHref(rawHref);if(RApply(strAt,cleaned,[0])==="#"){if(e.type==="click"&&!RApply(regTest,/[\\u0000-\\u001f\\u007f]/,[rawHref])){var tid=RApply(strSl,cleaned,[1]),tgt=tid?document.getElementById(tid):null;if(tgt&&tgt.scrollIntoView)tgt.scrollIntoView({behavior:aGet(document.documentElement,"data-reduced-motion")==="true"?"auto":"smooth"});}return;}if(!e.isTrusted)return;if(e.type==="auxclick"){if(e.button!==1)return;}else if(e.button!==undefined&&e.button!==0){return;}var safeHref=parseSafeExternalHref(rawHref);if(!safeHref)return;var meta=!!(e.metaKey||e.button===1);if(window.parent!==window){if(hostPort)sendHost({type:${JSON.stringify(GOAT_VIZ_OPEN_LINK_TYPE)},href:safeHref,metaKey:meta,ctrlKey:!!e.ctrlKey});else sendHost({jsonrpc:"2.0",id:"goat-link-"+(++linkSeq),method:${JSON.stringify(OPEN_LINK_METHOD)},params:{url:safeHref,metaKey:meta,ctrlKey:!!e.ctrlKey}});}else{aSet(link,"target","_blank");aSet(link,"rel","noopener noreferrer");}}`,
  'document.addEventListener("click",handleLinkActivation,true);document.addEventListener("auxclick",handleLinkActivation,true);',
].join("\n");
