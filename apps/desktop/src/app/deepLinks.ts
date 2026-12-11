// Deep-link URL parsing, protocol client registration, and open-file validation lifted from GOAT v1:
// - packages/shared/src/threadLinks.ts (goat-thread://v1/<threadId>)
// - apps/desktop/src/electron/ElectronApp.ts:200-206 (setAsDefaultProtocolClient)
// - apps/desktop/src/app/DesktopClerk.ts:138-145,270-290 (open-url, second-instance, open-file)
import { resolve } from "node:path";
import { isSameOriginRendererNavigation } from "../window/rendererNavigation.ts";

export const GOAT_THREAD_LINK_PROTOCOL = "goat-thread";
export const GOAT_THREAD_LINK_PREFIX = `${GOAT_THREAD_LINK_PROTOCOL}://v1/`;
const DESKTOP_PRODUCTION_SCHEME = "goat2";
const DESKTOP_DEVELOPMENT_SCHEME = "goat2-dev";
const DESKTOP_OAUTH_CALLBACK_SCHEMES = ["goat2", "goat2-dev", "goat2-preview"] as const;
export type OAuthCallbackScheme = (typeof DESKTOP_OAUTH_CALLBACK_SCHEMES)[number];

const CONTROL_OR_WHITESPACE = /[\s\u0000-\u001f\u007f]/;
const CONTROL_CHAR_PATTERN = /[\u0000-\u001f\u007f]/;
const WINDOWS_DRIVE_ABSOLUTE_PATTERN = /^[A-Za-z]:[\\/]/;
const MAX_THREAD_ID_LENGTH = 256;

function isUnsafeThreadIdSegment(value: string): boolean {
  return (
    value.length === 0 ||
    value.length > MAX_THREAD_ID_LENGTH ||
    value === "." ||
    value === ".." ||
    value.includes("/") ||
    value.includes("\\") ||
    value.includes("?") ||
    value.includes("#") ||
    CONTROL_OR_WHITESPACE.test(value)
  );
}

export interface DesktopThreadDeepLink {
  readonly kind: "thread";
  readonly threadId: string;
  readonly url: string;
}

export interface DesktopOAuthCallbackDeepLink {
  readonly kind: "oauth_callback";
  readonly scheme: OAuthCallbackScheme;
  readonly state: string;
  readonly handoff?: string;
  readonly error?: string;
  readonly platform?: string;
  readonly url: string;
}

export interface DesktopAppDeepLink {
  readonly kind: "app";
  readonly url: string;
}

export type ClassifiedIncomingLink =
  | DesktopThreadDeepLink
  | DesktopOAuthCallbackDeepLink
  | DesktopAppDeepLink;

/**
 * Parses `goat-thread://v1/<threadId>`, preserving exact threadId as written (v1 threadLinks.ts:33-38).
 * Rejects empty ids, path traversal segments, slashes, query/fragment, whitespace, or control chars
 * in both raw and percent-decoded forms.
 */
export function parseThreadLinkUrl(rawUrl: string): string | null {
  if (typeof rawUrl !== "string") return null;
  if (rawUrl.length <= GOAT_THREAD_LINK_PREFIX.length) return null;
  if (rawUrl.slice(0, GOAT_THREAD_LINK_PREFIX.length).toLowerCase() !== GOAT_THREAD_LINK_PREFIX) {
    return null;
  }
  const threadId = rawUrl.slice(GOAT_THREAD_LINK_PREFIX.length);
  if (isUnsafeThreadIdSegment(threadId)) {
    return null;
  }
  if (threadId.includes("%")) {
    let decoded: string;
    try {
      decoded = decodeURIComponent(threadId);
    } catch {
      return null;
    }
    if (
      decoded.length === 0 ||
      decoded === "." ||
      decoded === ".." ||
      decoded.includes("/") ||
      decoded.includes("\\") ||
      CONTROL_CHAR_PATTERN.test(decoded)
    ) {
      return null;
    }
  }
  return threadId;
}

export function parseOAuthCallbackDeepLink(rawUrl: string): DesktopOAuthCallbackDeepLink | null {
  if (typeof rawUrl !== "string" || rawUrl.length === 0 || CONTROL_OR_WHITESPACE.test(rawUrl)) {
    return null;
  }
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return null;
  }
  const scheme = parsed.protocol.slice(0, -1).toLowerCase();
  if (!(DESKTOP_OAUTH_CALLBACK_SCHEMES as readonly string[]).includes(scheme)) {
    return null;
  }
  if (
    parsed.username !== "" ||
    parsed.password !== "" ||
    parsed.port !== "" ||
    parsed.hash !== "" ||
    parsed.hostname.toLowerCase() !== "oauth" ||
    parsed.pathname !== "/callback"
  ) {
    return null;
  }
  for (const key of ["state", "handoff", "code", "error", "platform"]) {
    if (parsed.searchParams.getAll(key).length > 1) {
      return null;
    }
  }
  const state = parsed.searchParams.get("state");
  if (state === null || state.length === 0 || CONTROL_OR_WHITESPACE.test(state)) {
    return null;
  }
  const handoff = parsed.searchParams.get("handoff") ?? undefined;
  const error = parsed.searchParams.get("error") ?? undefined;
  const platform = parsed.searchParams.get("platform") ?? undefined;
  if (handoff !== undefined && (handoff.length === 0 || CONTROL_OR_WHITESPACE.test(handoff))) {
    return null;
  }
  if (error !== undefined && (error.length === 0 || CONTROL_CHAR_PATTERN.test(error))) {
    return null;
  }
  if (platform !== undefined && (platform.length === 0 || CONTROL_OR_WHITESPACE.test(platform))) {
    return null;
  }
  if (handoff === undefined && error === undefined) {
    return null;
  }
  return {
    kind: "oauth_callback",
    scheme: scheme as OAuthCallbackScheme,
    state,
    ...(handoff !== undefined ? { handoff } : {}),
    ...(error !== undefined ? { error } : {}),
    ...(platform !== undefined ? { platform } : {}),
    url: rawUrl,
  };
}

export function buildOAuthCallbackAppUrl(
  link: DesktopOAuthCallbackDeepLink,
  applicationUrl: string,
): string | null {
  try {
    const target = new URL("/settings/channels", applicationUrl);
    if (!isSameOriginRendererNavigation({ applicationUrl, navigationUrl: target.toString() })) {
      return null;
    }
    const fragment = new URLSearchParams();
    fragment.set("state", link.state);
    if (link.handoff !== undefined) {
      fragment.set("channel_oauth", link.handoff);
    }
    if (link.error !== undefined) {
      fragment.set("channel_oauth_error", link.error);
    }
    if (link.platform !== undefined) {
      fragment.set("platform", link.platform);
    }
    target.hash = fragment.toString();
    return target.toString();
  } catch {
    return null;
  }
}

export function classifyIncomingDeepLink(
  rawUrl: string | undefined,
  applicationUrl: string,
): ClassifiedIncomingLink | null {
  if (rawUrl === undefined || rawUrl.length === 0) return null;
  const threadId = parseThreadLinkUrl(rawUrl);
  if (threadId !== null) {
    return { kind: "thread", threadId, url: rawUrl };
  }
  const oauthCallback = parseOAuthCallbackDeepLink(rawUrl);
  if (oauthCallback !== null) {
    return oauthCallback;
  }
  if (isSameOriginRendererNavigation({ applicationUrl, navigationUrl: rawUrl })) {
    return { kind: "app", url: rawUrl };
  }
  return null;
}

/**
 * Decides which URL schemes this build should register with the OS via `setAsDefaultProtocolClient`.
 * - The app's own scheme (`goat2-dev` in Dev, `goat2` in Stable) is registered when packaged or on Windows.
 * - `goat-thread` is registered automatically only in packaged Stable builds, or when explicitly requested
 *   via `GOAT2_REGISTER_THREAD_PROTOCOL=1`, so Dev builds never unexpectedly hijack GOAT 1's protocol handler.
 */
export function resolveProtocolRegistrationSchemes(options: {
  readonly isDevelopment: boolean;
  readonly isPackaged: boolean;
  readonly platform: NodeJS.Platform;
  readonly env: NodeJS.ProcessEnv;
  readonly desktopScheme?: string;
  /**
   * False for GOAT 2 (Nightly): it never registers goat-thread, even with GOAT2_REGISTER_THREAD_PROTOCOL=1
   * inherited from the environment, so GOAT 1 keeps its thread links. Defaults to true (Dev and Stable unchanged).
   */
  readonly allowThreadProtocol?: boolean;
}): readonly string[] {
  const schemes: string[] = [];
  const desktopScheme =
    options.desktopScheme ?? (options.isDevelopment ? DESKTOP_DEVELOPMENT_SCHEME : DESKTOP_PRODUCTION_SCHEME);
  if (options.isPackaged || options.platform === "win32") {
    schemes.push(desktopScheme);
  }
  const registerThreadProtocol =
    options.allowThreadProtocol !== false &&
    ((!options.isDevelopment && options.isPackaged) || options.env.GOAT2_REGISTER_THREAD_PROTOCOL === "1");
  if (registerThreadProtocol && !schemes.includes(GOAT_THREAD_LINK_PROTOCOL)) {
    schemes.push(GOAT_THREAD_LINK_PROTOCOL);
  }
  return schemes;
}

export interface ProtocolClientAppLike {
  setAsDefaultProtocolClient(protocol: string, path?: string, args?: string[]): boolean;
}

export function registerDefaultProtocolClients(
  appLike: ProtocolClientAppLike,
  options: {
    readonly isDevelopment: boolean;
    readonly isPackaged: boolean;
    readonly platform: NodeJS.Platform;
    readonly env: NodeJS.ProcessEnv;
    readonly desktopScheme?: string;
    readonly allowThreadProtocol?: boolean;
    readonly execPath: string;
    readonly argv: readonly string[];
    readonly defaultApp?: boolean;
    readonly log?: (line: string) => void;
  },
): readonly string[] {
  const schemes = resolveProtocolRegistrationSchemes(options);
  const registered: string[] = [];
  for (const scheme of schemes) {
    try {
      const ok =
        options.defaultApp === true && options.argv[1] !== undefined
          ? appLike.setAsDefaultProtocolClient(scheme, options.execPath, [resolve(options.argv[1])])
          : appLike.setAsDefaultProtocolClient(scheme);
      if (ok) registered.push(scheme);
      options.log?.(`protocol client ${scheme}: ${ok ? "registered" : "not registered"}`);
    } catch (error) {
      options.log?.(`protocol client ${scheme} registration failed: ${String(error)}`);
    }
  }
  return registered;
}

export function validateOpenFilePath(rawPath: unknown, platform: NodeJS.Platform = process.platform): string | null {
  if (typeof rawPath !== "string") return null;
  const trimmed = rawPath.trim();
  if (trimmed.length === 0 || CONTROL_CHAR_PATTERN.test(trimmed) || trimmed.startsWith("-")) return null;
  if (platform === "win32") {
    return WINDOWS_DRIVE_ABSOLUTE_PATTERN.test(trimmed) ? trimmed : null;
  }
  if (!trimmed.startsWith("/") || trimmed.startsWith("//")) return null;
  return trimmed;
}
