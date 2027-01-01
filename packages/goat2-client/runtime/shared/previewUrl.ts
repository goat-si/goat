import { isLocalLoopbackHost, normalizeHostname } from "@goat2/client/host-classification";

/** Removes URL userinfo while preserving addresses that have no credentials. */
export function stripPreviewUrlUserinfo(rawUrl: string): string {
  if (!rawUrl.includes("@")) return rawUrl;
  try {
    const url = new URL(rawUrl);
    if (!url.username && !url.password) return rawUrl;
    url.username = "";
    url.password = "";
    return url.href;
  } catch {
    return rawUrl;
  }
}

const LOOPBACK_PREFIX_PATTERN = /^(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1?\])(?::|\/|$)/i;

export function previewUrlProtocol(rawUrl: string): string | undefined {
  return /^([A-Za-z][A-Za-z\d+.-]*):/.exec(rawUrl)?.[1]?.toLowerCase().concat(":");
}

export const URL_SCHEME_WITH_AUTHORITY_PATTERN = /^[a-z][a-z\d+.-]*:\/\//i;
export const KNOWN_NON_WEB_SCHEMES: ReadonlySet<string> = new Set([
  "about:",
  "blob:",
  "chrome:",
  "data:",
  "file:",
  "ftp:",
  "javascript:",
  "mailto:",
  "sms:",
  "ssh:",
  "tel:",
  "view-source:",
  "ws:",
  "wss:",
]);

/** Starts of searches whose next word is often an email address, and times. */
const SEARCH_START_PATTERN =
  /^(?:-?(?:site|(?:all)?in(?:url|title|text)|filetype|ext|from|to|cc|author|lang|related|cache|define|before|after):|\d{1,2}:\d{2}\b)/i;
/** user:password@host, where the user can be an email address. */
const TYPED_PASSWORD_PATTERN = /^[^\s/?#:]+:[^\s@]\S*@[^\s@]/;
/** The same with spaces in the password. The host has to look like one, because "node:fs types @types/node" is a search. */
const SPACED_PASSWORD_PATTERN = /^[^\s/?#:]+:\S.*@(?:localhost|\[[\da-f:.]+\]|[^\s@/?#.:]+[.:][^\s@/?#]+)(?:[\s/?#:]|$)/is;

/** A local file, a script, page content or an address with a password. A search engine must not get it. */
export function isPrivateAddressText(text: string): boolean {
  const start = text.replace(/^[\p{C}\s"'“”‘’]+/u, "");
  // Paths of Windows, and an address with a password anywhere in the text.
  if (/^(?:[a-z]:[\\/]|\\\\[^\s\\])/i.test(start) || /\/\/[^\s/?#@:]+:[^/?#]*@/.test(start)) return true;
  if (/^file:\s+(?:[~./\\]|[a-z]:[\\/])/i.test(start) || /^javascript:.*[(){}=;]/is.test(start)) return true;
  // "data: science" is a search. Without the space it is a data URL.
  const protocol = previewUrlProtocol(start);
  if (protocol !== undefined && KNOWN_NON_WEB_SCHEMES.has(protocol) && /^[^:]+:\S/.test(start)) return true;
  return !SEARCH_START_PATTERN.test(start) && (TYPED_PASSWORD_PATTERN.test(start) || SPACED_PASSWORD_PATTERN.test(start));
}

export interface PreviewUrlErrorFields {
  readonly inputLength: number;
  readonly reason: "empty" | "parse" | "unsupported-protocol";
  readonly protocol?: string | undefined;
}

export function previewUrlErrorMessage({ protocol, reason, inputLength }: PreviewUrlErrorFields): string {
  const scheme = protocol === undefined ? "" : `: ${protocol}`;
  return `Invalid preview URL (${reason}${scheme}; input length ${inputLength}). Use an http(s) URL or a schemeless host such as localhost:5173. With goat_preview_open, omit url when creating a new tab to open a blank tab.`;
}

export function normalizeWebPreviewUrl(
  rawUrl: string,
  PreviewUrlNormalizationError: new (fields: PreviewUrlErrorFields) => Error,
): string {
  const trimmed = rawUrl.trim();
  if (trimmed.length === 0) {
    throw new PreviewUrlNormalizationError({ inputLength: rawUrl.length, reason: "empty" });
  }
  const explicitProtocol = previewUrlProtocol(trimmed);
  if (explicitProtocol !== undefined && KNOWN_NON_WEB_SCHEMES.has(explicitProtocol)) {
    throw new PreviewUrlNormalizationError({
      inputLength: rawUrl.length,
      reason: "unsupported-protocol",
      protocol: explicitProtocol,
    });
  }
  const useHttp = LOOPBACK_PREFIX_PATTERN.test(trimmed);
  const hasExplicitScheme = URL_SCHEME_WITH_AUTHORITY_PATTERN.test(trimmed);
  const candidate = hasExplicitScheme ? trimmed : `${useHttp ? "http" : "https"}://${trimmed}`;
  let parsed: URL;
  try {
    parsed = new URL(candidate);
  } catch {
    throw new PreviewUrlNormalizationError({
      inputLength: rawUrl.length,
      reason: "parse",
      protocol: previewUrlProtocol(candidate),
    });
  }
  // The server preview browser reports page URLs unredacted; a data: URL would put its
  // content in tool results and logs.
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    throw new PreviewUrlNormalizationError({
      inputLength: rawUrl.length,
      reason: "unsupported-protocol",
      protocol: parsed.protocol,
    });
  }
  // RFC 6761 keeps every *.localhost name on loopback, and Chromium resolves them there.
  const loopback =
    isLocalLoopbackHost(parsed.hostname) ||
    normalizeHostname(parsed.hostname).endsWith(".localhost");
  // Re-parse rather than swap the protocol so an explicit :443 survives as a non-default HTTP port.
  if (!hasExplicitScheme && !useHttp && loopback) {
    parsed = new URL(`http://${trimmed}`);
  }
  parsed.username = "";
  parsed.password = "";
  return parsed.href;
}
