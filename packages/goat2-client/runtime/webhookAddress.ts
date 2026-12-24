import type { ScheduledTaskWebhookEndpoint } from "@goat2/contracts";
import { GOAT_CONNECT_COMING_SOON, isGoatConnectEnabled } from "@goat2/client/goat-connect";
import { isLocalLoopbackHost } from "@goat2/client/host-classification";

export interface WebhookAddress {
  readonly address: string;
  readonly copyable: boolean;
  readonly note: string | null;
}

/** Longest address the host stores (crates/goat2-contracts/src/public_webhook_base_url.rs). */
export const PUBLIC_WEBHOOK_BASE_URL_MAX_LENGTH = 2048;

/**
 * Absolute https URL with a host, no userinfo, no query, no fragment, and no trailing slash.
 * Display only: callers never fetch this value.
 */
export function parsePublicWebhookBaseUrl(raw: string): string | null {
  if (raw.length === 0 || raw.length > PUBLIC_WEBHOOK_BASE_URL_MAX_LENGTH || raw !== raw.trim()) return null;
  if (!raw.startsWith("https://")) return null;
  if (raw.endsWith("/")) return null;
  if (raw.includes("?") || raw.includes("#") || raw.includes("\\") || /\s/.test(raw)) return null;
  let parsed: URL;
  try {
    parsed = new URL(raw);
  } catch {
    return null;
  }
  if (parsed.protocol !== "https:") return null;
  if (parsed.username !== "" || parsed.password !== "") return null;
  if (parsed.search !== "" || parsed.hash !== "") return null;
  if (parsed.hostname.length === 0) return null;
  const canonical = parsed.pathname === "/" ? parsed.origin : parsed.href;
  if (raw !== canonical) return null;
  return raw;
}

/** The part after /v1/hooks/: the host's own paths keep every segment (id, then a URL token when there is one). */
function webhookHookId(path: string): string | null {
  const withoutSuffix = path.split("?")[0]?.split("#")[0] ?? "";
  if (/^\/v1\/hooks\/[^/]+\/[^/]+$/.test(withoutSuffix)) return withoutSuffix.slice("/v1/hooks/".length);
  const segments = withoutSuffix.split("/").filter((segment) => segment.length > 0);
  const last = segments[segments.length - 1];
  if (last === undefined || last.length === 0) return null;
  try {
    return encodeURIComponent(decodeURIComponent(last));
  } catch {
    return encodeURIComponent(last);
  }
}
export function webhookAddress(
  endpoint: ScheduledTaskWebhookEndpoint,
  httpBaseUrl: string | null,
  messages?: {
    readonly connect: string;
    readonly linkEnvironment: string;
    readonly comingSoon: (name: string) => string;
    readonly local: (hint: string) => string;
    readonly reachable: (hint: string) => string;
  },
  publicWebhookBaseUrl?: string | null,
): WebhookAddress {
  if (endpoint.url !== null) {
    return { address: endpoint.url, copyable: true, note: null };
  }
  const publicBase =
    typeof publicWebhookBaseUrl === "string"
      ? parsePublicWebhookBaseUrl(publicWebhookBaseUrl)
      : null;
  if (publicBase !== null) {
    const id = webhookHookId(endpoint.path);
    if (id !== null) {
      return { address: publicBase + "/v1/hooks/" + id, copyable: true, note: null };
    }
  }
  const publicUrlHint = isGoatConnectEnabled()
    ? (messages?.connect ?? "Link GOAT Connect for a public URL.")
    : (messages?.comingSoon(GOAT_CONNECT_COMING_SOON.title) ??
      `Public URLs require ${GOAT_CONNECT_COMING_SOON.title} (${GOAT_CONNECT_COMING_SOON.status.toLowerCase()}).`);
  if (httpBaseUrl === null) {
    return {
      address: endpoint.path,
      copyable: false,
      note: isGoatConnectEnabled()
        ? (messages?.linkEnvironment ?? "Link this environment to GOAT Connect for a public URL.")
        : publicUrlHint,
    };
  }
  const url = new URL(endpoint.path, httpBaseUrl);
  return {
    address: url.href,
    copyable: true,
    note: isLocalLoopbackHost(url.hostname)
      ? (messages?.local(publicUrlHint) ??
        `Only this computer can call this address. ${publicUrlHint}`)
      : (messages?.reachable(publicUrlHint) ??
        `Works wherever this environment's address is reachable, for example over Tailscale or your own proxy. ${publicUrlHint}`),
  };
}
