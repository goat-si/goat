// Adapted from opencode (MIT). Copyright (c) 2025 opencode. See LICENSE.opencode.
import { parseUrl } from "@goat2/client/runtime/shared/parseUrl";

import type { WordLink } from "./word-protocol";

/** Schemes the host may open outside the app; refuses javascript:, file:, data:, mailto:, etc. */
const schemes = new Set(["http:", "https:"]);

/** A document's link address, normalized, when the host may open it; undefined otherwise. */
export function externalUrl(href: string): string | undefined {
  const url = parseUrl(href);
  return url && schemes.has(url.protocol) ? url.href : undefined;
}

/** Where a Word link leads: an internal document bookmark, or an allowed external URL. */
export function wordLink(href: string | undefined): WordLink | undefined {
  if (!href) return undefined;
  if (href.startsWith("#")) {
    return href.length > 1 ? { kind: "internal", bookmark: href.slice(1) } : undefined;
  }
  const url = externalUrl(href);
  return url ? { kind: "external", url } : undefined;
}
