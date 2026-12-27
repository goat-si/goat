// Host HTTP client and store for the MCP OAuth gateway (W4-5): /api/mcp/oauth/{status,login,revoke}.
// The host keeps every token; this client only ever sees connection metadata and the authorization URL
// it opens in the browser. It polls the status only while a sign-in is waiting for its browser step.
import { useSyncExternalStore } from "react";
import { closeReservedTab, hasDesktopOpener, openInDesktopBrowser, pointReservedTab, reserveBrowserTab } from "../../auth/browserTab.ts";
import { registerSignInReconciler, requestSignInReconcile } from "../../auth/signInReconcile.ts";
import type {
  McpOAuthConnection,
  McpOAuthErrorCode,
  McpOAuthLoginResponse,
  McpOAuthStatusResponse,
} from "@goat2/contracts-rs";
import { hostAuthToken, hostHttpBase } from "../../host/hostHttpBase.ts";

/** Host HTTP origin and UI bearer token. */
export interface McpOAuthHostConfig {
  readonly baseUrl: string;
  readonly token: string;
}

type FetchLike = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;

/** The host's answers about sending Google data to the AI in use (code in the error body, on any connector route). */
export type GoogleAiFailure =
  | "google_ai_transfer_fingerprint_stale"
  | "google_ai_transfer_blocked"
  | "google_ai_transfer_consent_required"
  | "google_ai_transfer_unavailable";
const GOOGLE_AI_FAILURES: ReadonlySet<string> = new Set<GoogleAiFailure>([
  "google_ai_transfer_fingerprint_stale",
  "google_ai_transfer_blocked",
  "google_ai_transfer_consent_required",
  "google_ai_transfer_unavailable",
]);
export const isGoogleAiFailure = (code: unknown): code is GoogleAiFailure => typeof code === "string" && GOOGLE_AI_FAILURES.has(code);

export type McpOAuthFailure = McpOAuthErrorCode | GoogleAiFailure | "network";

/** The authorization page of the sign-in this store started, while it waits; opened: the browser took it (#5572). */
export interface McpOAuthAuthorization {
  readonly server: string;
  readonly url: string;
  readonly opened: boolean;
}

export interface McpOAuthSnapshot {
  readonly phase: "idle" | "loading" | "ready" | "unavailable";
  readonly connections: Readonly<Record<string, McpOAuthConnection>>;
  /** The server whose sign-in or sign-out request is in flight. */
  readonly busy: string | null;
  readonly failure: { readonly server: string; readonly code: McpOAuthFailure } | null;
  readonly authorization: McpOAuthAuthorization | null;
}

export interface McpSignInSteps {
  readonly prepare?: () => Promise<McpOAuthFailure | null>;
  readonly wanted?: () => boolean;
}

export interface McpOAuthStore {
  subscribe(listener: () => void): () => void;
  getSnapshot(): McpOAuthSnapshot;
  refresh(): Promise<void>;
  /**
   * Starts a sign-in. accountId: the connector account to sign in, when the server has more than one.
   * `prepare` runs after the browser tab is reserved (a plain browser opens one only during the click) and before the login
   * request: App Connections installs the app there. A failure it returns ends the sign-in. `wanted` is asked once more
   * before the page opens: the person may have cancelled while the host prepared it.
   */
  signIn(server: string, clientId?: string, accountId?: string, steps?: McpSignInSteps): Promise<boolean>;
  signOut(server: string): Promise<boolean>;
}

/**
 * The browser for one sign-in, prepared in the click itself (before any await), since a plain browser opens a tab only
 * while the click is handled. open points it at the authorization page and says whether that page opened; cancel drops
 * it when the sign-in does not start.
 */
export interface McpOAuthBrowser {
  open(url: string): boolean | Promise<boolean>;
  cancel(): void;
}

export interface McpOAuthStoreDeps {
  readonly config: () => McpOAuthHostConfig | null;
  readonly fetch: FetchLike;
  /** Called synchronously at the start of a sign-in. */
  readonly browser: () => McpOAuthBrowser;
  readonly pollMs?: number;
  readonly now?: () => number;
  /** Another machine's servers (its node id): this host relays the sign-in, and that machine keeps the tokens. */
  readonly machine?: string;
}

const ERROR_CODES: ReadonlySet<string> = new Set<McpOAuthErrorCode>([
  "not_http_server",
  "oauth_unsupported",
  "discovery",
  "unsafe_endpoint",
  "pkce_unsupported",
  "registration_unavailable",
  "registration",
  "dcr_forbidden",
  "token_exchange",
  "refresh",
  "invalid_state",
  "issuer_mismatch",
  "access_denied",
  "store",
  "store_locked",
  "invalid_request",
  "too_many_sign_ins",
]);

function headers(token: string, json: boolean): Record<string, string> {
  const out: Record<string, string> = {};
  if (token) out.Authorization = `Bearer ${token}`;
  if (json) out["Content-Type"] = "application/json";
  return out;
}

function parseConnections(raw: unknown): Record<string, McpOAuthConnection> | null {
  if (raw === null || typeof raw !== "object") return null;
  const list = (raw as Partial<McpOAuthStatusResponse>).connections;
  if (!Array.isArray(list)) return null;
  const out: Record<string, McpOAuthConnection> = {};
  for (const item of list) {
    if (item && typeof item === "object" && typeof item.server === "string" && typeof item.state === "string") {
      out[item.server] = item;
    }
  }
  return out;
}

async function failureOf(resp: Response): Promise<McpOAuthFailure> {
  try {
    const body: unknown = await resp.json();
    const { error: code, code: policy } = (body && typeof body === "object" ? body : {}) as { error?: unknown; code?: unknown };
    if (isGoogleAiFailure(policy)) return policy;
    return typeof code === "string" && ERROR_CODES.has(code) ? (code as McpOAuthErrorCode) : "network";
  } catch {
    return "network";
  }
}

/** Accepts only https (or http to loopback) authorization URLs before opening them. */
export function safeAuthorizationUrl(raw: string): string | null {
  try {
    const url = new URL(raw);
    if (url.protocol === "https:") return url.toString();
    if (url.protocol === "http:" && ["127.0.0.1", "localhost", "[::1]"].includes(url.hostname)) {
      return url.toString();
    }
    return null;
  } catch {
    return null;
  }
}

export function createMcpOAuthStore(deps: McpOAuthStoreDeps): McpOAuthStore {
  const pollMs = deps.pollMs ?? 1_500;
  const now = deps.now ?? (() => Date.now());
  // This host's own servers at /api/mcp/oauth/<op>; another machine's at /api/mcp/oauth/remote/<op>?machine=<nodeId>
  // (an older host answers those 404, so the row stays hidden instead of acting on this machine).
  const route = (baseUrl: string, op: "status" | "login" | "revoke") =>
    deps.machine
      ? `${baseUrl}/api/mcp/oauth/remote/${op}?machine=${encodeURIComponent(deps.machine)}`
      : `${baseUrl}/api/mcp/oauth/${op}`;
  const listeners = new Set<() => void>();
  let snapshot: McpOAuthSnapshot = { phase: "idle", connections: {}, busy: null, failure: null, authorization: null };
  let unregisterReconciler: (() => void) | undefined;
  let refreshFlight: Promise<void> | undefined;
  let refreshAgain = false;
  let pollUntil = 0;
  // A sign-in this store started whose pending state no successful status read has shown yet: it keeps the poll alive
  // when the first read after the login request fails.
  let startedSignIn: string | null = null;
  // Status reads are numbered; the authorization page stays until a read that started after its login answered shows
  // that sign-in is no longer pending (an earlier read may predate the login).
  let reads = 0;
  let authorizationAfter = 0;
  let pollTimer: ReturnType<typeof setTimeout> | null = null;

  const set = (next: Partial<McpOAuthSnapshot>) => {
    snapshot = { ...snapshot, ...next };
    for (const l of listeners) l();
  };

  const schedulePoll = () => {
    if (pollTimer !== null || listeners.size === 0) return;
    const pending = startedSignIn !== null || Object.values(snapshot.connections).some((c) => c.state === "pending");
    if (!pending || now() > pollUntil) return;
    pollTimer = setTimeout(() => {
      pollTimer = null;
      void refresh();
    }, pollMs);
  };

  // One status read at a time. A request that arrives while a read runs (a host push, a focus) may describe a change the
  // running read started too early to see, so exactly one more read follows it.
  function refresh(): Promise<void> {
    if (refreshFlight) {
      refreshAgain = true;
      return refreshFlight;
    }
    refreshFlight = (async () => {
      do {
        refreshAgain = false;
        await refreshOnce();
      } while (refreshAgain);
    })().finally(() => { refreshFlight = undefined; });
    return refreshFlight;
  }

  async function refreshOnce(): Promise<void> {
    const config = deps.config();
    if (!config) {
      set({ phase: "unavailable" });
      return;
    }
    if (snapshot.phase === "idle") set({ phase: "loading" });
    const read = ++reads;
    try {
      const resp = await deps.fetch(route(config.baseUrl, "status"), {
        method: "GET",
        headers: headers(config.token, false),
      });
      const connections = resp.ok ? parseConnections(await resp.json()) : null;
      if (connections === null) {
        set({ phase: "unavailable" });
        // A sign-in still waiting for its browser step keeps polling, so it lands once the host answers again.
        schedulePoll();
        return;
      }
      startedSignIn = null;
      const page = snapshot.authorization;
      const ended = page !== null && read > authorizationAfter && connections[page.server]?.state !== "pending";
      set({ phase: "ready", connections, ...(ended ? { authorization: null } : {}) });
      schedulePoll();
    } catch {
      set({ phase: "unavailable" });
      schedulePoll();
    }
  }

  async function signIn(server: string, clientId?: string, accountId?: string, { prepare, wanted = () => true }: McpSignInSteps = {}): Promise<boolean> {
    const config = deps.config();
    if (!config || snapshot.busy) return false;
    // Before any await: a plain browser opens its tab only during the click.
    const browser = deps.browser();
    let handedOver = false;
    set({ busy: server, failure: null });
    try {
      const refused = prepare ? await prepare() : null;
      if (refused !== null) {
        browser.cancel();
        set({ busy: null, failure: { server, code: refused } });
        return false;
      }
      const body: { server: string; clientId?: string; accountId?: string } = { server };
      const trimmed = clientId?.trim();
      if (trimmed) body.clientId = trimmed;
      if (accountId) body.accountId = accountId;
      const resp = await deps.fetch(route(config.baseUrl, "login"), {
        method: "POST",
        headers: headers(config.token, true),
        body: JSON.stringify(body),
      });
      if (!resp.ok) {
        browser.cancel();
        set({ busy: null, failure: { server, code: await failureOf(resp) } });
        return false;
      }
      const started = (await resp.json()) as McpOAuthLoginResponse;
      const url = safeAuthorizationUrl(started.authorizationUrl);
      if (!url) {
        browser.cancel();
        set({ busy: null, failure: { server, code: "unsafe_endpoint" } });
        return false;
      }
      if (!wanted()) {
        browser.cancel();
        set({ busy: null });
        return false;
      }
      handedOver = true;
      const opened = await openAuthorizationPage(browser, url);
      pollUntil = Math.min(started.expiresAtMs, now() + 10 * 60_000);
      startedSignIn = server;
      authorizationAfter = reads;
      // Kept while the sign-in waits, so the row can offer the page again or its link when the browser did not open.
      set({ busy: null, authorization: { server, url, opened } });
      // An earlier status read may predate the login request.
      await refresh();
      return true;
    } catch {
      if (!handedOver) browser.cancel();
      set({ busy: null, failure: { server, code: "network" } });
      return false;
    }
  }

  async function signOut(server: string): Promise<boolean> {
    const config = deps.config();
    if (!config || snapshot.busy) return false;
    set({ busy: server, failure: null });
    try {
      const resp = await deps.fetch(route(config.baseUrl, "revoke"), {
        method: "POST",
        headers: headers(config.token, true),
        body: JSON.stringify({ server }),
      });
      if (!resp.ok) {
        set({ busy: null, failure: { server, code: await failureOf(resp) } });
        return false;
      }
      const connections = parseConnections(await resp.json());
      const authorization = snapshot.authorization?.server === server ? null : snapshot.authorization;
      set({ busy: null, authorization, ...(connections ? { connections } : {}) });
      if (!connections) requestSignInReconcile("mcpOAuth");
      return true;
    } catch {
      set({ busy: null, failure: { server, code: "network" } });
      return false;
    }
  }

  return {
    subscribe(listener) {
      listeners.add(listener);
      unregisterReconciler ??= registerSignInReconciler("mcpOAuth", refresh, () => Object.values(snapshot.connections).some((c) => c.state === "pending"));
      // The first listener (a Settings page opening again) reads the status afresh: a sign-in may have ended meanwhile.
      if (listeners.size === 1 || snapshot.phase === "idle") void refresh();
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) { unregisterReconciler?.(); unregisterReconciler = undefined; }
        if (listeners.size === 0 && pollTimer !== null) {
          clearTimeout(pollTimer);
          pollTimer = null;
        }
      };
    },
    getSnapshot: () => snapshot,
    refresh,
    signIn,
    signOut,
  };
}

const shared = new Map<string, McpOAuthStore>();

async function openAuthorizationPage(browser: McpOAuthBrowser, url: string): Promise<boolean> {
  try {
    return (await browser.open(url)) === true;
  } catch {
    return false;
  }
}

/**
 * The system browser: in the desktop app its bridge (the OS browser, at any time; a refusal is reported and never
 * retried through window.open, which lands on the same opener); in a plain browser a tab reserved during the click,
 * pointed at the page without an opener. (window.open with noopener answers null even when it opened, so it cannot
 * say whether the page opened.)
 */
export function systemBrowser(): McpOAuthBrowser {
  if (hasDesktopOpener()) return { open: (url) => openInDesktopBrowser(url), cancel: () => {} };
  const tab = reserveBrowserTab();
  return { open: (url) => pointReservedTab(tab, url), cancel: () => closeReservedTab(tab) };
}

/** The page-wide store of this window's host's servers, or of another machine's (`machine`, its node id). */
export function sharedMcpOAuthStore(browser: () => McpOAuthBrowser = systemBrowser, machine?: string): McpOAuthStore {
  const key = machine ?? "";
  const existing = shared.get(key);
  if (existing) return existing;
  const store = createMcpOAuthStore({
    config: () => {
      const baseUrl = hostHttpBase();
      return baseUrl === null ? null : { baseUrl, token: hostAuthToken() ?? "" };
    },
    fetch: (input, init) => globalThis.fetch(input, init),
    browser: () => browser(),
    ...(machine ? { machine } : {}),
  });
  shared.set(key, store);
  return store;
}

export function useMcpOAuth(store: McpOAuthStore): McpOAuthSnapshot {
  return useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
}
