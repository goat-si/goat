import type { BrowserSearchEngine } from "@goat2/contracts";
import { normalizeBlockedBrowserHost } from "@goat2/contracts";
import * as Schema from "effect/Schema";

import {
  isPrivateAddressText,
  KNOWN_NON_WEB_SCHEMES,
  normalizeWebPreviewUrl,
  previewUrlErrorMessage,
  previewUrlProtocol,
  stripPreviewUrlUserinfo,
  URL_SCHEME_WITH_AUTHORITY_PATTERN,
} from "./previewUrl.ts";

export { stripPreviewUrlUserinfo };

export function isBlockedBrowserUrl(url: string, hosts: readonly string[]): boolean {
  try {
    const parsed = new URL(url);
    const target = parsed.protocol === "blob:" ? new URL(parsed.origin) : parsed;
    if (!["http:", "https:", "ws:", "wss:"].includes(target.protocol)) return false;
    const host = target.hostname.replace(/\.$/, "");
    return hosts.some((entry) => {
      const blocked = normalizeBlockedBrowserHost(entry);
      if (blocked === null) return false;
      if (host === blocked) return true;
      if (blocked.startsWith("[") || /^\d+(?:\.\d+){3}$/.test(blocked)) return false;
      return host.endsWith(`.${blocked}`);
    });
  } catch {
    return false;
  }
}

const LOOPBACK_HOSTS: ReadonlySet<string> = new Set(["localhost", "127.0.0.1", "0.0.0.0", "::1"]);

export function isLoopbackHost(host: string): boolean {
  if (LOOPBACK_HOSTS.has(host)) return true;
  if (host === "[::1]") return true;
  return false;
}

export class PreviewUrlNormalizationError extends Schema.TaggedError<PreviewUrlNormalizationError>()(
  "PreviewUrlNormalizationError",
  {
    inputLength: Schema.Number,
    reason: Schema.Literals(["empty", "parse", "unsupported-protocol"]),
    protocol: Schema.optional(Schema.String),
  },
) {
  override get message(): string {
    return previewUrlErrorMessage(this);
  }
}

export const isPreviewUrlNormalizationError = Schema.is(PreviewUrlNormalizationError);

const SEARCH_URL = "https://duckduckgo.com/?q=";
/** The URL resolveAddressBarInput produces when it treats the input as a search. */
export const addressBarSearchUrl = (query: string) =>
  `${SEARCH_URL}${encodeURIComponent(query.trim())}`;
/** A bare host that is always an address: localhost, an IPv4 literal, or a bracketed IPv6 one. */
const ADDRESS_HOST_PATTERN = /^(?:localhost|\d{1,3}(?:\.\d{1,3}){3}|\[[\da-f:.]+\])$/i;
const BARE_HOST_PORT_PATTERN = /^[^/?#:@]+:\d+(?:[/?#]|$)/;
/** Address bar search URL templates; `%s` is replaced with the encoded query. */
const BROWSER_SEARCH_URL_TEMPLATES = {
  duckduckgo: "https://duckduckgo.com/?q=%s",
  google: "https://www.google.com/search?q=%s",
  bing: "https://www.bing.com/search?q=%s",
  brave: "https://search.brave.com/search?q=%s",
  kagi: "https://kagi.com/search?q=%s",
  ecosia: "https://www.ecosia.org/search?q=%s",
} satisfies Record<Exclude<BrowserSearchEngine, "custom">, string>;

function fillSearchUrlTemplate(template: string, query: string): string {
  return template.replaceAll("%s", encodeURIComponent(query));
}

/**
 * Whether a custom search URL is an http(s) URL with `%s` where the query goes.
 * `%s` in the host or credentials is rejected: the query would never reach a
 * search page, and a query with spaces would make the host unreachable.
 */
export function isValidSearchUrlTemplate(template: string): boolean {
  if (!template.includes("%s")) return false;
  try {
    // Two queries land on different authorities only when `%s` sits before the path.
    const authority = (url: URL) => `${url.username}:${url.password}@${url.host}`;
    const url = new URL(fillSearchUrlTemplate(template, "a"));
    const other = new URL(fillSearchUrlTemplate(template, "b"));
    return (
      (url.protocol === "http:" || url.protocol === "https:") && authority(url) === authority(other)
    );
  } catch {
    return false;
  }
}

/**
 * The search URL template for the chosen engine. An unusable custom template
 * falls back to DuckDuckGo so a query typed in the address bar always searches.
 */
export function resolveSearchUrlTemplate(settings: {
  readonly browserSearchEngine: BrowserSearchEngine;
  readonly browserCustomSearchUrl: string;
}): string {
  if (settings.browserSearchEngine !== "custom") {
    return BROWSER_SEARCH_URL_TEMPLATES[settings.browserSearchEngine];
  }
  const custom = settings.browserCustomSearchUrl.trim();
  return isValidSearchUrlTemplate(custom) ? custom : BROWSER_SEARCH_URL_TEMPLATES.duckduckgo;
}

export function resolveAddressBarInput(
  rawInput: string,
  searchUrlTemplate: string = BROWSER_SEARCH_URL_TEMPLATES.duckduckgo,
): string {
  // Browsers take a web address with one slash or none, and "https" would be read as its host here.
  const trimmed = rawInput.trim().replace(/^(https?):(?=\/|\S+$)\/*(?=.)/i, "$1://");
  if (URL_SCHEME_WITH_AUTHORITY_PATTERN.test(trimmed) || trimmed.length === 0)
    return normalizePreviewUrl(trimmed);
  if (!/\s/.test(trimmed)) {
    // Reject explicit schemes before URL normalization can misread mailto as bare-host credentials.
    const protocol = previewUrlProtocol(trimmed);
    if (
      protocol !== undefined &&
      (KNOWN_NON_WEB_SCHEMES.has(protocol) || !BARE_HOST_PORT_PATTERN.test(trimmed))
    ) {
      if (protocol !== "http:" && protocol !== "https:") {
        throw new PreviewUrlNormalizationError({
          inputLength: rawInput.length,
          reason: "unsupported-protocol",
          protocol,
        });
      }
      return normalizePreviewUrl(trimmed);
    }
    const authority = trimmed.split(/[/?#]/, 1)[0] ?? "";
    const host = authority.replace(/^[^@]*@/, "").replace(/:\d+$/, "");
    const hasPort = host.length < authority.replace(/^[^@]*@/, "").length;
    if (hasPort || ADDRESS_HOST_PATTERN.test(host) || /^[^.]+(?:\.[^.]+)+\.?$/.test(host)) {
      try {
        return normalizePreviewUrl(trimmed);
      } catch {}
    }
  }
  if (isPrivateAddressText(trimmed)) {
    throw new PreviewUrlNormalizationError({ inputLength: rawInput.length, reason: "unsupported-protocol" });
  }
  return stripPreviewUrlUserinfo(fillSearchUrlTemplate(searchUrlTemplate, trimmed));
}

export function normalizePreviewUrl(rawUrl: string): string {
  return normalizeWebPreviewUrl(rawUrl, PreviewUrlNormalizationError);
}
