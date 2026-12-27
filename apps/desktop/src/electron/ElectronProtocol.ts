// Lifted from GOAT v1 apps/desktop/src/electron/ElectronProtocol.ts (adapted: Effect services
// removed, legacy T3 schemes, origin migration, Clerk and the dev-server proxy dropped).
// The renderer is served from <scheme>://app/ out of the packaged apps/web build.
import { readFile, stat } from "node:fs/promises";
import { extname, join, relative, resolve, sep } from "node:path";
import * as Electron from "electron";
import {
  DOC_VIEWER_HEADER_CSP,
  DOC_VIEWER_PERMISSIONS_POLICY,
  DOC_VIEWER_SHELL_PATH,
} from "@goat2/client/doc-viewer-sandbox";
import { untrustedSandboxShellPath } from "../window/rendererNavigation.ts";

export const DESKTOP_HOST = "app";
export const LIVE_VISUAL_SHELL_PATH = "/live-visual-shell.html";
// GOAT 2 (Dev) must share nothing with GOAT v1 ("goat" / "goat-dev"); release GOAT 2 gets "goat2" later.
const DESKTOP_PRODUCTION_SCHEME = "goat2";
const DESKTOP_DEVELOPMENT_SCHEME = "goat2-dev";
// GOAT 2 (Nightly) runs beside the Dev app with its own origin (apps/desktop/src/app/desktopChannel.ts).
const DESKTOP_NIGHTLY_SCHEME = "goat2-nightly";

export function getDesktopUrlForScheme(scheme: string): string {
  return `${scheme}://${DESKTOP_HOST}/`;
}

export function makeDesktopContentSecurityPolicy(scheme: string): string {
  const scriptSources = ["'self'", "'wasm-unsafe-eval'"];

  // User-configured environment origins are unknown here, so allow supported network schemes.
  // GLTFLoader fetches embedded textures through blob URLs.
  const connectSources = ["'self'", "blob:", "http:", "https:", "ws:", "wss:"];

  return [
    "default-src 'self'",
    `script-src ${scriptSources.join(" ")}`,
    `connect-src ${connectSources.join(" ")}`,
    `img-src 'self' ${scheme}: blob: data: http: https:`,
    `media-src 'self' ${scheme}: blob: http: https:`,
    // GOAT 2: the Paper UI loads Inter / Geist Mono from Google Fonts (apps/web/index.html).
    "style-src 'self' 'unsafe-inline' https://fonts.googleapis.com",
    `font-src 'self' ${scheme}: data: https://fonts.gstatic.com`,
    "worker-src 'self' blob:",
    "frame-src 'self' blob: http: https:",
    "object-src 'none'",
    "base-uri 'self'",
    "form-action 'self'",
    // Top-level shell: nothing may embed it (artifact frames name this origin, never the reverse).
    "frame-ancestors 'none'",
  ].join("; ");
}

export function makeLiveVisualShellContentSecurityPolicy(): string {
  return [
    "default-src 'none'",
    "script-src 'unsafe-inline'",
    "style-src 'unsafe-inline'",
    "img-src data: blob:",
    "font-src data:",
    "connect-src blob: data:",
    "worker-src 'none'",
    "frame-src 'none'",
    "object-src 'none'",
    "base-uri 'none'",
    "form-action 'none'",
    "webrtc 'block'",
    "frame-ancestors 'self'",
    "sandbox allow-scripts allow-forms",
  ].join("; ");
}

/** One policy per untrusted shell path: the document viewer's zero-exfil policy, the live visual policy, or the app's. */
export function contentSecurityPolicyForDesktopPath(scheme: string, pathname: string): string {
  const shell = untrustedSandboxShellPath(pathname);
  if (shell === DOC_VIEWER_SHELL_PATH) return DOC_VIEWER_HEADER_CSP;
  return shell !== null ? makeLiveVisualShellContentSecurityPolicy() : makeDesktopContentSecurityPolicy(scheme);
}

/** The security headers of an app-scheme response: its CSP, plus Permissions-Policy and Referrer-Policy on sandbox shells. */
export function securityHeadersForDesktopPath(scheme: string, pathname: string): Readonly<Record<string, string>> {
  const policy = contentSecurityPolicyForDesktopPath(scheme, pathname);
  return untrustedSandboxShellPath(pathname) !== null
    ? {
        "Content-Security-Policy": policy,
        "Permissions-Policy": DOC_VIEWER_PERMISSIONS_POLICY,
        "Referrer-Policy": "no-referrer",
      }
    : { "Content-Security-Policy": policy };
}

function withSecurityHeaders(response: Response, security: Readonly<Record<string, string>>): Response {
  const headers = new Headers(response.headers);
  for (const [name, value] of Object.entries(security)) headers.set(name, value);
  return new Response(response.body, {
    status: response.status,
    statusText: response.statusText,
    headers,
  });
}

export function desktopSchemePrivileges(
  extraSchemes: ReadonlyArray<Electron.CustomScheme> = [],
): Electron.CustomScheme[] {
  const privileges = {
    standard: true,
    secure: true,
    supportFetchAPI: true,
    corsEnabled: true,
    stream: true,
  };
  return [
    // Custom schemes skip Chromium's V8 code cache unless they opt in.
    // Packaged production and nightly builds serve content-hashed bundles; Dev stays off for Vite HMR.
    { scheme: DESKTOP_PRODUCTION_SCHEME, privileges: { ...privileges, codeCache: true } },
    { scheme: DESKTOP_DEVELOPMENT_SCHEME, privileges },
    { scheme: DESKTOP_NIGHTLY_SCHEME, privileges: { ...privileges, codeCache: true } },
    ...extraSchemes,
  ];
}

/**
 * Must run synchronously during process bootstrap, before Electron emits `ready`.
 */
export function registerDesktopSchemePrivilegesSync(
  extraSchemes: ReadonlyArray<Electron.CustomScheme> = [],
): void {
  Electron.protocol.registerSchemesAsPrivileged(desktopSchemePrivileges(extraSchemes));
}

// v1 resolves content types with effect/http/Mime; GOAT 2 lists what the vite build emits.
const CONTENT_TYPES: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".jpeg": "image/jpeg",
  ".gif": "image/gif",
  ".webp": "image/webp",
  ".ico": "image/x-icon",
  ".woff": "font/woff",
  ".woff2": "font/woff2",
  ".ttf": "font/ttf",
  ".wasm": "application/wasm",
  ".glb": "model/gltf-binary",
  ".map": "application/json",
  ".txt": "text/plain; charset=utf-8",
};

/**
 * The packaged renderer is built with `--base=./` (scripts/build-dev-app.sh, goat2-release.yml), so a page at a nested
 * route (`/threads/<id>` from a thread link, `/popout/thread/<id>`) asks for `./assets/...`, `./theme-boot.js` under that
 * route (#5665: the window stayed white). Under those two routes a missing non-HTML file is served from the shortest
 * existing suffix of its path inside the web root (`/threads/assets/x.js` -> `/assets/x.js`). Every module of one page
 * resolves against that page's base, so no module loads under two URLs; HTML is never resolved this way, so a shell page
 * keeps its own path and CSP; any other missing file stays missing.
 */
const NESTED_APP_ROUTES = [["threads"], ["popout", "thread"]] as const;

async function nestedRouteAsset(root: string, assetPath: string): Promise<string | null> {
  const ext = extname(assetPath).toLowerCase();
  if (ext === "" || ext === ".html" || ext === ".htm") return null;
  const parts = relative(root, assetPath).split(sep);
  if (!NESTED_APP_ROUTES.some((route) => route.every((segment, index) => parts[index] === segment))) return null;
  for (let start = 1; start < parts.length; start++) {
    const candidate = join(root, ...parts.slice(start));
    if ((await stat(candidate).catch(() => null))?.isFile()) return candidate;
  }
  return null;
}

export async function serveDesktopAsset(request: Request, assetDirectory: string): Promise<Response> {
  const url = new URL(request.url);
  if (url.host !== DESKTOP_HOST) return new Response(null, { status: 404 });
  if (request.method !== "GET" && request.method !== "HEAD") {
    return new Response(null, { status: 405 });
  }
  let pathname: string | null;
  try {
    pathname = decodeURIComponent(url.pathname);
  } catch {
    pathname = null;
  }
  if (pathname === null || pathname.includes("\0") || pathname.includes("\\")) return new Response(null, { status: 400 });
  const root = resolve(assetDirectory);
  const assetPath = resolve(root, `.${pathname}`);
  if (assetPath !== root && !assetPath.startsWith(root + sep)) {
    return new Response(null, { status: 404 });
  }
  const info = await stat(assetPath).catch(() => null);
  let filePath = assetPath;
  if (!info?.isFile()) {
    const nested = await nestedRouteAsset(root, assetPath);
    const wantsHtml = request.headers.get("accept")?.includes("text/html") ?? false;
    if (nested !== null) {
      filePath = nested;
    } else if (extname(assetPath) !== "" && !wantsHtml) {
      return new Response(null, { status: 404 });
    } else {
      filePath = join(root, "index.html");
    }
  }
  const contents = await readFile(filePath).catch(() => null);
  if (contents === null) return new Response(null, { status: 404 });
  return new Response(request.method === "HEAD" ? null : new Uint8Array(contents), {
    headers: {
      "content-type": CONTENT_TYPES[extname(filePath).toLowerCase()] ?? "application/octet-stream",
    },
  });
}

/** Serves the packaged renderer from `assetDirectory` with v1's content security policy. */
export function registerDesktopProtocol(scheme: string, assetDirectory: string, isDevChannel: boolean): void {
  Electron.protocol.handle(scheme, async (request) => {
    const { host, pathname } = new URL(request.url);
    if (host === DESKTOP_HOST && pathname.startsWith("/office-packs/")) {
      // Loaded on first use: only an Office or Hangul document needs it.
      const { officePackBaseUrl, serveOfficePackAsset } = await import("./officePackRelay.ts");
      const response = await serveOfficePackAsset(request, {
        assetDirectory,
        baseUrl: officePackBaseUrl(isDevChannel, process.env.GOAT2_OFFICE_PACK_BASE_URL),
        // No cookies or stored credentials: this is the app's own request, never the person's session.
        fetch: (url, init) => Electron.net.fetch(url, { ...init, credentials: "omit", cache: "no-store" }),
      });
      return withSecurityHeaders(response, securityHeadersForDesktopPath(scheme, pathname));
    }
    return withSecurityHeaders(await serveDesktopAsset(request, assetDirectory), securityHeadersForDesktopPath(scheme, pathname));
  });
}
