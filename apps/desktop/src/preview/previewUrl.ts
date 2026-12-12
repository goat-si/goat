// GOAT v1 normalizePreviewUrl for the desktop browser's navigate (v1 Manager.ts imports it from @goat/shared/preview):
// - packages/shared/src/preview.ts:81-123 (PreviewUrlNormalizationError, previewUrlProtocol, the URL patterns and
//   KNOWN_NON_WEB_SCHEMES) and :211-257 (normalizePreviewUrl) @ 916b5ccc1b2
// - packages/shared/src/hostClassification.ts:1-13,76-80 (normalizeHostname, parseIpv4Address, isLocalLoopbackHost)
// Adapted: PreviewUrlNormalizationError is a plain Error with v1's _tag, fields and message (no Effect Schema).

import { isLocalPreviewUrl, LOCAL_PREVIEW_SCHEME } from "./LocalPreviewProtocol.ts";

export const normalizeHostname = (host: string): string =>
  host
    .toLowerCase()
    .replace(/^\[|\]$/g, "")
    .replace(/\.+$/u, "");

const parseIpv4Address = (host: string): readonly number[] | null => {
  const parts = normalizeHostname(host).split(".").map(Number);
  return parts.length === 4 &&
    parts.every((part) => Number.isInteger(part) && part >= 0 && part <= 255)
    ? parts
    : null;
};

export const isLocalLoopbackHost = (host: string): boolean => {
  const normalized = normalizeHostname(host);
  if (normalized === "localhost" || normalized === "::1") return true;
  return parseIpv4Address(normalized)?.[0] === 127;
};

export class PreviewUrlNormalizationError extends Error {
  readonly _tag = "PreviewUrlNormalizationError";
  readonly inputLength: number;
  readonly reason: "empty" | "parse" | "unsupported-protocol";
  readonly protocol: string | undefined;
  constructor(input: {
    readonly inputLength: number;
    readonly reason: "empty" | "parse" | "unsupported-protocol";
    readonly protocol?: string | undefined;
    readonly cause?: unknown;
  }) {
    const protocol = input.protocol === undefined ? "" : `: ${input.protocol}`;
    super(
      `Invalid preview URL (${input.reason}${protocol}; input length ${input.inputLength}). Use an http(s) URL or a schemeless host such as localhost:5173. With goat_preview_open, omit url when creating a new tab to open a blank tab.`,
      input.cause === undefined ? undefined : { cause: input.cause },
    );
    this.name = "PreviewUrlNormalizationError";
    this.inputLength = input.inputLength;
    this.reason = input.reason;
    this.protocol = input.protocol;
  }
}

function previewUrlProtocol(rawUrl: string): string | undefined {
  return /^([A-Za-z][A-Za-z\d+.-]*):/.exec(rawUrl)?.[1]?.toLowerCase().concat(":");
}

const LOOPBACK_PREFIX_PATTERN = /^(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1?\])(?::|\/|$)/i;
const URL_SCHEME_WITH_AUTHORITY_PATTERN = /^[a-z][a-z\d+.-]*:\/\//i;
const KNOWN_NON_WEB_SCHEMES: ReadonlySet<string> = new Set([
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

export function normalizePreviewUrl(rawUrl: string): string {
  const trimmed = rawUrl.trim();
  if (trimmed.length === 0) {
    throw new PreviewUrlNormalizationError({ inputLength: rawUrl.length, reason: "empty" });
  }
  const explicitProtocol = previewUrlProtocol(trimmed);
  if (explicitProtocol === `${LOCAL_PREVIEW_SCHEME}:`) {
    if (!isLocalPreviewUrl(trimmed)) {
      throw new PreviewUrlNormalizationError({
        inputLength: rawUrl.length,
        reason: "parse",
        protocol: explicitProtocol,
      });
    }
    return new URL(trimmed).href;
  }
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
  } catch (cause) {
    throw new PreviewUrlNormalizationError({
      inputLength: rawUrl.length,
      reason: "parse",
      protocol: previewUrlProtocol(candidate),
      cause,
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
