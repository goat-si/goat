// Which pages and frames agents must not read. The lists live in packages/secret-redaction/sensitive-surfaces.json, and the
// headless browser applies the same ones (crates/goat2-host-screen/src/direct_cdp/pierce/origin.rs and oopif.rs).
import { sensitiveSurfaces } from "@goat2/secret-redaction";

const HOST_SUFFIXES: ReadonlyArray<string> = [...sensitiveSurfaces.hostSuffixes, ...sensitiveSurfaces.blockedHosts];
const HOST_LABELS: ReadonlySet<string> = new Set(sensitiveSurfaces.hostLabels);
const PATH_PARTS: ReadonlySet<string> = new Set(sensitiveSurfaces.pathParts);
const MAX_HOST_LENGTH = 253;

export interface FenceOptions {
  readonly fencedOrigins?: ReadonlySet<string>;
  readonly isFencedOrigin?: (origin: string) => boolean;
}

function parseUrl(raw: string): URL | null {
  try {
    return new URL(raw);
  } catch {
    return null;
  }
}

const isWebUrl = (url: URL): boolean => url.protocol === "http:" || url.protocol === "https:";

/** Whether a URL's hostname is a listed host, a subdomain of one, or starts with a listed label. A malformed one counts. */
export function isSensitiveOriginHost(hostname: string): boolean {
  const host = hostname.toLowerCase().replace(/\.+$/, "");
  const labels = host.split(".");
  if (host.length > MAX_HOST_LENGTH || labels.includes("")) return true;
  return HOST_LABELS.has(labels[0] as string) || HOST_SUFFIXES.some((suffix) => host === suffix || host.endsWith(`.${suffix}`));
}

/** The host rule alone, for screenshots and hibernation posters, which also see pages that are no web page. */
export const isSensitiveSubframeUrl = (rawUrl: string | undefined): boolean => {
  const url = rawUrl ? parseUrl(rawUrl) : null;
  return url !== null && isWebUrl(url) && isSensitiveOriginHost(url.hostname);
};

/** The page rule: whether a page's own address keeps its closed shadow roots out of reach. Fails closed. */
export function isSensitiveOrigin(urlOrOrigin: string, options?: FenceOptions): boolean {
  const url = parseUrl(urlOrOrigin);
  if (url === null || !isWebUrl(url) || url.username !== "" || url.password !== "" || isSensitiveOriginHost(url.hostname)) return true;
  if (options?.fencedOrigins?.has(url.origin)) return true;
  try {
    return options?.isFencedOrigin?.(url.origin) ?? false;
  } catch {
    return true;
  }
}

/** The frame rule: whether a cross-origin child frame at this address stays closed. Adds sign-in, consent, payment and CAPTCHA paths. */
export function isSensitiveOopifOrigin(urlOrOrigin: string, options?: FenceOptions): boolean {
  if (isSensitiveOrigin(urlOrOrigin, options)) return true;
  const url = new URL(urlOrOrigin);
  // Every label counts here except the last one: "id" is a country's domain there.
  if (url.hostname.split(".").slice(0, -1).some((label) => HOST_LABELS.has(label))) return true;
  if (url.pathname.split("/").some((part) => PATH_PARTS.has((part.split(".")[0] as string).toLowerCase()))) return true;
  return sensitiveSurfaces.queryKeys.some((keys) => keys.every((key) => url.searchParams.has(key)));
}
