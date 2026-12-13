// Canonical OS & runtime platform contract (L2-kit pure leaf, zero app/L4 imports).
// Sets a single deterministic `data-platform="darwin" | "win32" | "linux" | "web"` attribute on
// document.documentElement and normalizes Electron, User-Agent Client Hints, and navigator.platform
// values without scattered ad-hoc navigator.userAgent checks.

export type HostOs = "darwin" | "win32" | "linux";
export type DocumentPlatform = HostOs | "web";

export interface PlatformEnv {
  /** Explicit document platform override (tests / simulators). */
  readonly platform?: DocumentPlatform;
  /** Desktop preload bridge platform (e.g. "darwin", "win32", "linux"). */
  readonly desktopPlatform?: string | null;
  /** navigator.userAgentData?.platform (e.g. "macOS", "Windows", "Linux"). */
  readonly userAgentDataPlatform?: string | null;
  /** navigator.platform fallback (e.g. "MacIntel", "Win32", "Linux x86_64"). */
  readonly navigatorPlatform?: string | null;
  /** Document to inspect for an existing data-platform attribute. */
  readonly document?: Document | null;
}

interface DesktopBridgePlatformLike {
  readonly platform?: string;
}

interface GlobalWindowPlatformLike {
  readonly goat2Desktop?: DesktopBridgePlatformLike;
  readonly desktopBridge?: DesktopBridgePlatformLike;
}

interface NavigatorPlatformLike {
  readonly platform?: string;
  readonly userAgentData?: { readonly platform?: string };
}

const PLATFORM_ATTRIBUTE = "data-platform";
const DESKTOP_CLIENT_ATTRIBUTE = "data-desktop-client";

function isDocumentPlatform(value: string | null | undefined): value is DocumentPlatform {
  return value === "darwin" || value === "win32" || value === "linux" || value === "web";
}

function isHostOs(value: string | null | undefined): value is HostOs {
  return value === "darwin" || value === "win32" || value === "linux";
}

/**
 * Normalizes Node/Electron (`darwin`, `win32`, `linux`), User-Agent Client Hints (`macOS`, `Windows`, `Linux`),
 * and browser `navigator.platform` (`MacIntel`, `Win32`, `Linux x86_64`) strings into a canonical `HostOs`.
 */
export function normalizePlatform(raw: string | null | undefined): HostOs | null {
  if (typeof raw !== "string") return null;
  const value = raw.trim().toLowerCase();
  if (value.length === 0 || value === "web") return null;
  if (value === "darwin" || value.includes("mac") || value === "iphone" || value === "ipad" || value === "ipod") {
    return "darwin";
  }
  if (value === "win32" || value === "win64" || value.startsWith("win")) {
    return "win32";
  }
  if (value === "linux" || value.includes("linux") || value.includes("x11") || value.includes("freebsd") || value.includes("openbsd")) {
    return "linux";
  }
  return null;
}

function readLiveDesktopPlatform(): string | null {
  if (typeof window === "undefined") return null;
  const win = window as unknown as GlobalWindowPlatformLike;
  return win.goat2Desktop?.platform ?? win.desktopBridge?.platform ?? null;
}

function readLiveNavigatorPlatforms(): { readonly uaData: string | null; readonly navPlatform: string | null } {
  if (typeof navigator === "undefined") return { uaData: null, navPlatform: null };
  const nav = navigator as unknown as NavigatorPlatformLike;
  return {
    uaData: typeof nav.userAgentData?.platform === "string" ? nav.userAgentData.platform : null,
    navPlatform: typeof nav.platform === "string" ? nav.platform : null,
  };
}

/**
 * Resolves the underlying OS (`"darwin" | "win32" | "linux"`) for shortcut keycaps and OS-specific
 * formatting. Precedence: explicit `env.platform` -> live `data-platform` attribute (when desktop OS) ->
 * Electron desktop bridge -> `navigator.userAgentData.platform` -> `navigator.platform` -> `"linux"`.
 */
export function resolveHostOs(env?: PlatformEnv): HostOs {
  if (env?.platform && isHostOs(env.platform)) return env.platform;
  const forceWeb = env?.platform === "web";

  if (!forceWeb) {
    if (env?.desktopPlatform !== undefined) {
      const normalized = normalizePlatform(env.desktopPlatform);
      if (normalized !== null) return normalized;
    }
    const doc = env?.document !== undefined ? env.document : typeof document !== "undefined" ? document : null;
    const rootAttr = doc?.documentElement?.getAttribute(PLATFORM_ATTRIBUTE);
    if (isHostOs(rootAttr)) return rootAttr;

    if (env?.desktopPlatform === undefined) {
      const liveDesktop = normalizePlatform(readLiveDesktopPlatform());
      if (liveDesktop !== null) return liveDesktop;
    }
  }

  const liveNav = readLiveNavigatorPlatforms();
  // When a caller provides navigatorPlatform without userAgentDataPlatform, honor that test override
  // instead of letting the host browser's live userAgentData shadow it.
  const uaData =
    env?.userAgentDataPlatform !== undefined
      ? env.userAgentDataPlatform
      : env?.navigatorPlatform !== undefined
        ? null
        : liveNav.uaData;
  const fromUaData = normalizePlatform(uaData);
  if (fromUaData !== null) return fromUaData;

  const navPlatform = env?.navigatorPlatform !== undefined ? env.navigatorPlatform : liveNav.navPlatform;
  const fromNav = normalizePlatform(navPlatform);
  if (fromNav !== null) return fromNav;

  return "linux";
}

function resolveDocumentPlatformInternal(env?: PlatformEnv): DocumentPlatform {
  if (env?.platform && isDocumentPlatform(env.platform)) return env.platform;
  const desktopRaw = env?.desktopPlatform !== undefined ? env.desktopPlatform : readLiveDesktopPlatform();
  const desktopOs = normalizePlatform(desktopRaw);
  return desktopOs ?? "web";
}

/**
 * Synchronizes `data-platform="darwin" | "win32" | "linux" | "web"` (and `data-desktop-client` on
 * Electron desktop platforms) on `document.documentElement`. Safe no-op in Node SSR.
 */
export function syncDocumentPlatformAttribute(
  doc: Document | null = typeof document !== "undefined" ? document : null,
  env?: PlatformEnv,
): DocumentPlatform {
  const resolved = resolveDocumentPlatformInternal(env);
  const root = doc?.documentElement;
  if (!root) return resolved;

  if (env !== undefined) {
    root.setAttribute(PLATFORM_ATTRIBUTE, resolved);
    if (resolved === "web") {
      root.removeAttribute(DESKTOP_CLIENT_ATTRIBUTE);
    } else {
      root.setAttribute(DESKTOP_CLIENT_ATTRIBUTE, "");
    }
    return resolved;
  }

  // Automatic boot/mount sync: an Electron bridge always wins; in a browser without a bridge,
  // stamp "web" only when a test or harness has not already set a valid data-platform attribute.
  if (resolved !== "web") {
    root.setAttribute(PLATFORM_ATTRIBUTE, resolved);
    root.setAttribute(DESKTOP_CLIENT_ATTRIBUTE, "");
    return resolved;
  }

  const existing = root.getAttribute(PLATFORM_ATTRIBUTE);
  if (isDocumentPlatform(existing)) {
    return existing;
  }
  root.setAttribute(PLATFORM_ATTRIBUTE, "web");
  root.removeAttribute(DESKTOP_CLIENT_ATTRIBUTE);
  return "web";
}
