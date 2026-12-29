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
export const DESKTOP_OAUTH_CALLBACK_SCHEMES = ["goat2", "goat2-dev", "goat2-nightly", "goat2-preview"] as const;
export type OAuthCallbackScheme = (typeof DESKTOP_OAUTH_CALLBACK_SCHEMES)[number];
const STANDARD_NON_CUSTOM_PROTOCOLS = new Set(["http:", "https:", "file:", "about:", "data:"]);

export function ownCustomSchemeOf(applicationUrl: string): OAuthCallbackScheme | null {
  try {
    const parsed = new URL(applicationUrl);
    if (parsed.protocol === "http:" || parsed.protocol === "https:") return "goat2-dev";
    if (STANDARD_NON_CUSTOM_PROTOCOLS.has(parsed.protocol)) return null;
    const scheme = parsed.protocol.slice(0, -1).toLowerCase();
    return (DESKTOP_OAUTH_CALLBACK_SCHEMES as readonly string[]).includes(scheme)
      ? (scheme as OAuthCallbackScheme)
      : null;
  } catch {
    return null;
  }
}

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
  /** The machine (mesh node id) the thread lives on; absent for a thread on this machine. The renderer builds its cards key. */
  readonly machineId?: string;
  /** A right panel tab a popout handed over; never read from a link that came from outside. */
  readonly panelTab?: string;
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

/**
 * #5621: `<own scheme>://settings[/<page>...]`, or an app link to `/settings[/<page>...]` with no query or fragment.
 * Opens Settings in the running page at `path` (the renderer's resolveSettingsRoute maps `/settings` to General).
 */
export interface DesktopSettingsDeepLink {
  readonly kind: "settings";
  readonly path: string;
  readonly url: string;
}

export type ClassifiedIncomingLink =
  | DesktopThreadDeepLink
  | DesktopOAuthCallbackDeepLink
  | DesktopSettingsDeepLink
  | { readonly kind: "focus"; readonly url: string };

/** What main hands the renderer on goat2:deep-link, queued until the page says it listens (DEEP_LINK_READY). */
export type DesktopRendererDeepLink = DesktopThreadDeepLink | DesktopSettingsDeepLink;

/** The schemes GOAT 2 desktop apps serve their page from; a settings link must use the running app's own one. */
const DESKTOP_APP_SCHEMES: ReadonlySet<string> = new Set(DESKTOP_OAUTH_CALLBACK_SCHEMES);
const SETTINGS_PAGE_SEGMENT = /^[a-z0-9][a-z0-9-]{0,63}$/;
const MAX_SETTINGS_SEGMENTS = 3;

/** The settings link `rawUrl` names for the app served at `applicationUrl`; null when it is not one. */
export function parseSettingsDeepLink(rawUrl: string, applicationUrl: string): DesktopSettingsDeepLink | null {
  // Page names are plain: no encoded characters and no dot segments the URL parser would fold away.
  if (CONTROL_OR_WHITESPACE.test(rawUrl) || rawUrl.includes("%") || /\/\.{1,2}(?:[/?#]|$)/.test(rawUrl)) return null;
  let parsed: URL;
  let app: URL;
  try {
    parsed = new URL(rawUrl);
    app = new URL(applicationUrl);
  } catch {
    return null;
  }
  const scheme = parsed.protocol.slice(0, -1).toLowerCase();
  if (!DESKTOP_APP_SCHEMES.has(scheme) || scheme !== app.protocol.slice(0, -1).toLowerCase()) return null;
  if (parsed.username !== "" || parsed.password !== "" || parsed.port !== "" || parsed.search !== "" || parsed.hash !== "") {
    return null;
  }
  const host = parsed.hostname.toLowerCase();
  const pathname = parsed.pathname.toLowerCase();
  let rest: string;
  if (host === "settings") {
    rest = pathname;
  } else if (host === app.hostname.toLowerCase() && (pathname === "/settings" || pathname.startsWith("/settings/"))) {
    rest = pathname.slice("/settings".length);
  } else {
    return null;
  }
  const segments = rest.split("/").slice(1);
  if (segments.at(-1) === "") segments.pop();
  if (segments.length > MAX_SETTINGS_SEGMENTS || !segments.every((segment) => SETTINGS_PAGE_SEGMENT.test(segment))) {
    return null;
  }
  return { kind: "settings", path: ["/settings", ...segments].join("/"), url: rawUrl };
}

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

export function parseOAuthCallbackDeepLink(
  rawUrl: string,
  expectedScheme?: OAuthCallbackScheme | null,
): DesktopOAuthCallbackDeepLink | null {
  if (typeof rawUrl !== "string" || rawUrl.length === 0 || CONTROL_OR_WHITESPACE.test(rawUrl)) {
    return null;
  }
  // Canonicalize only a single bare trailing `#` (browser/Windows-shell OAuth redirect artifact).
  // Any non-empty fragment (`#frag`, `##`, `#?state=...`) fails closed immediately.
  const firstHashIndex = rawUrl.indexOf("#");
  if (firstHashIndex !== -1 && firstHashIndex !== rawUrl.length - 1) {
    return null;
  }
  const strippedUrl = firstHashIndex === rawUrl.length - 1 ? rawUrl.slice(0, -1) : rawUrl;
  // Validate exact raw `/callback` or `/callback/` before `new URL()` can fold dot segments
  // like `/callback/extra/..`, `/callback/%2e`, or `/x/../callback`.
  if (!/^[a-zA-Z0-9-]+:\/\/[oO][aA][uU][tT][hH]\/callback\/?\?/.test(strippedUrl)) {
    return null;
  }
  let parsed: URL;
  try {
    parsed = new URL(strippedUrl);
  } catch {
    return null;
  }
  const scheme = parsed.protocol.slice(0, -1).toLowerCase();
  if (!(DESKTOP_OAUTH_CALLBACK_SCHEMES as readonly string[]).includes(scheme)) {
    return null;
  }
  if (expectedScheme !== undefined && expectedScheme !== null && scheme !== expectedScheme) {
    return null;
  }
  // Canonicalize only an exact trailing slash `/callback/` -> `/callback`; reject `/callback/extra` and `/callback//`.
  if (
    parsed.username !== "" ||
    parsed.password !== "" ||
    parsed.port !== "" ||
    parsed.hash !== "" ||
    parsed.hostname.toLowerCase() !== "oauth" ||
    (parsed.pathname !== "/callback" && parsed.pathname !== "/callback/")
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
    url: `${scheme}://oauth/callback${parsed.search}`,
  };
}

export function buildOAuthCallbackAppUrl(
  link: DesktopOAuthCallbackDeepLink,
  applicationUrl: string,
): string | null {
  try {
    const ownScheme = ownCustomSchemeOf(applicationUrl);
    if (ownScheme !== null && link.scheme !== ownScheme) {
      return null;
    }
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

export interface AppThreadLink {
  readonly threadId: string;
  readonly machineId: string | null;
}

function decodedSegment(segment: string | undefined): string | null {
  if (segment === undefined) return null;
  let decoded: string;
  try {
    decoded = decodeURIComponent(segment);
  } catch {
    return null;
  }
  return isUnsafeThreadIdSegment(decoded) ? null : decoded;
}

/**
 * #5665: a thread link in this channel's own scheme, the one the OS hands this app (GOAT 2 never claims goat-thread):
 * `<scheme>://threads/<id>`, the mobile shape `<scheme>://threads/<environment>/<id>` (environment not used), or the
 * app-route form `<scheme>://app/threads/<id>`, each with an optional `?machine=<node id>`. Ids are percent-decoded and
 * held to the goat-thread segment rules; anything else (credentials, port, fragment, other parameters) is refused.
 */
export function parseAppThreadLink(rawUrl: string, applicationUrl: string): AppThreadLink | null {
  if (typeof rawUrl !== "string" || rawUrl.length === 0 || CONTROL_OR_WHITESPACE.test(rawUrl)) return null;
  let app: URL;
  let url: URL;
  try {
    app = new URL(applicationUrl);
    url = new URL(rawUrl);
  } catch {
    return null;
  }
  if (app.protocol === "http:" || app.protocol === "https:" || app.protocol === "file:" || url.protocol !== app.protocol) return null;
  if (url.username !== "" || url.password !== "" || url.port !== "" || url.hash !== "") return null;
  const segments = url.pathname.split("/").slice(1);
  if (segments.length > 1 && segments[segments.length - 1] === "") segments.pop();
  let idSegments: string[];
  if (url.hostname === "threads") {
    if (segments.length !== 1 && segments.length !== 2) return null;
    idSegments = segments;
  } else if (url.hostname === app.hostname && segments[0] === "threads" && segments.length === 2) {
    idSegments = segments.slice(1);
  } else {
    return null;
  }
  if (idSegments.length === 2 && decodedSegment(idSegments[0]) === null) return null;
  const threadId = decodedSegment(idSegments[idSegments.length - 1]);
  if (threadId === null) return null;
  for (const key of url.searchParams.keys()) if (key !== "machine") return null;
  const machines = url.searchParams.getAll("machine");
  if (machines.length > 1) return null;
  const machine = machines[0];
  if (machine === undefined) return { threadId, machineId: null };
  return isUnsafeThreadIdSegment(machine) ? null : { threadId, machineId: machine };
}

export function classifyIncomingDeepLink(
  rawUrl: string | undefined,
  applicationUrl: string,
): ClassifiedIncomingLink | null {
  if (rawUrl === undefined || rawUrl.length === 0) return null;
  // Account returns carry no payload. Structured channel callbacks below still finish in Settings.
  const focus = /^(goat2(?:-dev|-nightly|-preview)?):\/\/(?:open|app\/focus|oauth\/callback)\/?#?$/i.exec(rawUrl);
  if (focus?.[1] && !CONTROL_OR_WHITESPACE.test(rawUrl)) {
    return applicationUrl.toLowerCase().startsWith(focus[1].toLowerCase() + "://app/")
      ? { kind: "focus", url: rawUrl } : null;
  }
  if (/^[a-z0-9-]+:\/\/app\/focus(?:[/?#]|$)/i.test(rawUrl)) return null;
  const threadId = parseThreadLinkUrl(rawUrl);
  if (threadId !== null) {
    return { kind: "thread", threadId, url: rawUrl };
  }
  const appThread = parseAppThreadLink(rawUrl, applicationUrl);
  if (appThread !== null) {
    return { kind: "thread", threadId: appThread.threadId, ...(appThread.machineId !== null ? { machineId: appThread.machineId } : {}), url: rawUrl };
  }
  const ownScheme = ownCustomSchemeOf(applicationUrl);
  const oauthCallback = parseOAuthCallbackDeepLink(rawUrl, ownScheme);
  if (oauthCallback !== null) {
    return oauthCallback;
  }
  const settings = parseSettingsDeepLink(rawUrl, applicationUrl);
  if (settings !== null) {
    return settings;
  }
  return null;
}

const URL_SCHEME = /^([a-z][a-z0-9+.-]*):\/\//i;
const LOGGED_HOST = /^[a-z0-9.-]{1,64}$/;

/**
 * #5665: one line for desktop.log about a URL the app received (open-url, argv, a second launch) and what it did with
 * it. Only the scheme and, for this app's own schemes, the host are written: thread ids, OAuth state and handoff codes
 * live in the path and query. Values that are not URLs (the executable path, flags) give null.
 */
export function describeIncomingDeepLink(
  rawUrl: string | undefined,
  classified: ClassifiedIncomingLink | null,
  applicationUrl: string,
): string | null {
  if (typeof rawUrl !== "string") return null;
  const scheme = URL_SCHEME.exec(rawUrl)?.[1]?.toLowerCase();
  if (scheme === undefined) return null;
  let appScheme = "";
  try {
    appScheme = new URL(applicationUrl).protocol.slice(0, -1).toLowerCase();
  } catch {
    appScheme = "";
  }
  const ours = scheme === appScheme || scheme === GOAT_THREAD_LINK_PROTOCOL || (DESKTOP_OAUTH_CALLBACK_SCHEMES as readonly string[]).includes(scheme);
  if (!ours) return `deep link ${scheme}: ignored`;
  let host = "";
  try {
    host = new URL(rawUrl).hostname.toLowerCase();
  } catch {
    host = "";
  }
  const decision =
    classified === null
      ? "ignored"
      : classified.kind === "thread"
        ? classified.machineId !== undefined ? "thread on another machine" : "thread"
        : classified.kind === "oauth_callback"
          ? "oauth callback"
          : classified.kind === "settings"
            ? "settings"
            : "focus";
  return `deep link ${scheme}://${LOGGED_HOST.test(host) ? host : "?"}: ${decision}`;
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
      const args = options.defaultApp === true && options.argv[1] !== undefined ? [resolve(options.argv[1])] : [];
      if (options.platform === "win32") args.push("--");
      const ok = args.length > 0
        ? appLike.setAsDefaultProtocolClient(scheme, options.execPath, args)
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
