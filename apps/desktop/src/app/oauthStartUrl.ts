// Strict verified OAuth-start URL classifier for arming the desktop OAuth callback activation gate.
// Kept in the lazy mainSubsystems chunk so the desktop boot chunk stays within its byte budget.
const CONTROL_OR_WHITESPACE = /[\s\u0000-\u001f\u007f]/;
const MAX_OAUTH_START_URL_LEN = 4096;
const DEFAULT_BRIDGE_ORIGINS: readonly string[] = ["https://channels.trygoat.ai"];

const VERIFIED_ACCOUNT_OAUTH_PATHS: ReadonlySet<string> = new Set([
  "/v1/oauth/google/start",
  "/v1/oauth/github/start",
  "/channels/slack/authorize",
  "/channels/discord/authorize",
]);

const VERIFIED_BRIDGE_OAUTH_PATHS: ReadonlySet<string> = new Set([
  "/v1/channels/slack/oauth/init",
  "/v1/channels/slack/oauth/authorize",
  "/v1/channels/slack/oauth/start",
  "/v1/channels/discord/oauth/init",
  "/v1/channels/discord/oauth/authorize",
  "/v1/channels/discord/oauth/start",
]);

function extractRawPathname(urlText: string): string | null {
  const schemeEnd = urlText.indexOf("://");
  if (schemeEnd < 0) return null;
  const pathStart = urlText.indexOf("/", schemeEnd + 3);
  if (pathStart < 0) return "";
  const queryStart = urlText.indexOf("?", pathStart);
  const hashStart = urlText.indexOf("#", pathStart);
  const end =
    queryStart >= 0 && hashStart >= 0
      ? Math.min(queryStart, hashStart)
      : queryStart >= 0
        ? queryStart
        : hashStart >= 0
          ? hashStart
          : urlText.length;
  return urlText.slice(pathStart, end);
}

function isCanonicalCleanPathname(urlText: string, parsedPathname: string): boolean {
  const rawPath = extractRawPathname(urlText);
  if (rawPath === null || rawPath.length === 0 || rawPath !== parsedPathname) return false;
  return !rawPath.includes("%") && !rawPath.includes("..") && !rawPath.includes("//") && !rawPath.includes("\\");
}

function hasSingleCleanParam(params: URLSearchParams, key: string): boolean {
  const values = params.getAll(key);
  if (values.length !== 1) return false;
  const value = values[0];
  return value !== undefined && value.length > 0 && !CONTROL_OR_WHITESPACE.test(value);
}

function normalizeAllowedBridgeOrigins(origins?: readonly string[]): ReadonlySet<string> {
  const normalized = new Set<string>();
  for (const candidate of origins ?? DEFAULT_BRIDGE_ORIGINS) {
    if (typeof candidate !== "string") continue;
    const trimmed = candidate.trim();
    if (trimmed.length === 0 || CONTROL_OR_WHITESPACE.test(trimmed)) continue;
    try {
      const parsed = new URL(trimmed);
      if (
        parsed.protocol === "https:" &&
        parsed.username.length === 0 &&
        parsed.password.length === 0 &&
        parsed.port === "" &&
        (parsed.pathname === "" || parsed.pathname === "/") &&
        parsed.search === "" &&
        parsed.hash === ""
      ) {
        normalized.add(parsed.origin);
      }
    } catch {
      // Ignore malformed custom bridge origin entries.
    }
  }
  return normalized;
}

function isVerifiedBridgeCallbackRedirectUri(
  params: URLSearchParams,
  platform: "slack" | "discord",
  bridgeOrigins: ReadonlySet<string>,
): boolean {
  const values = params.getAll("redirect_uri");
  if (values.length !== 1) return false;
  const rawRedirect = values[0];
  if (rawRedirect === undefined || rawRedirect.length === 0 || CONTROL_OR_WHITESPACE.test(rawRedirect)) return false;
  let parsed: URL;
  try {
    parsed = new URL(rawRedirect);
  } catch {
    return false;
  }
  if (!isCanonicalCleanPathname(rawRedirect, parsed.pathname)) return false;
  return (
    parsed.protocol === "https:" &&
    parsed.username.length === 0 &&
    parsed.password.length === 0 &&
    parsed.port === "" &&
    parsed.search === "" &&
    parsed.hash === "" &&
    bridgeOrigins.has(parsed.origin) &&
    parsed.pathname === `/v1/channels/${platform}/oauth/callback`
  );
}

/**
 * True only when `rawUrl` is a verified HTTPS OAuth-start endpoint used by GOAT's own sign-in or channel OAuth flows.
 * Arbitrary external links (GitHub PRs, docs, device links, or OAuth links targeting non-GOAT redirect URIs) return
 * false so clicking them never arms the desktop OAuth callback activation gate.
 */
export function isVerifiedOAuthStartUrl(
  rawUrl: unknown,
  options?: { readonly allowedBridgeOrigins?: readonly string[] },
): boolean {
  if (typeof rawUrl !== "string") return false;
  const trimmed = rawUrl.trim();
  if (trimmed.length === 0 || trimmed.length > MAX_OAUTH_START_URL_LEN || CONTROL_OR_WHITESPACE.test(trimmed)) {
    return false;
  }
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return false;
  }
  if (!isCanonicalCleanPathname(trimmed, parsed.pathname)) return false;
  if (
    parsed.protocol !== "https:" ||
    parsed.username.length > 0 ||
    parsed.password.length > 0 ||
    parsed.port !== "" ||
    parsed.hash !== ""
  ) {
    return false;
  }
  if (!hasSingleCleanParam(parsed.searchParams, "state")) return false;

  const host = parsed.hostname.toLowerCase();
  if (host === "auth.trygoat.ai") {
    return VERIFIED_ACCOUNT_OAUTH_PATHS.has(parsed.pathname);
  }

  const bridgeOrigins = normalizeAllowedBridgeOrigins(options?.allowedBridgeOrigins);
  if (bridgeOrigins.has(parsed.origin)) {
    return VERIFIED_BRIDGE_OAUTH_PATHS.has(parsed.pathname);
  }

  if (host === "slack.com" && parsed.pathname === "/oauth/v2/authorize") {
    return isVerifiedBridgeCallbackRedirectUri(parsed.searchParams, "slack", bridgeOrigins);
  }

  if (host === "discord.com" && (parsed.pathname === "/oauth2/authorize" || parsed.pathname === "/api/oauth2/authorize")) {
    return isVerifiedBridgeCallbackRedirectUri(parsed.searchParams, "discord", bridgeOrigins);
  }

  return false;
}
