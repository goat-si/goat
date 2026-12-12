// Host HTTP client and store for the MCP OAuth gateway (W4-5): /api/mcp/oauth/{status,login,revoke}.
// The host keeps every token; this client only ever sees connection metadata and the authorization URL
// it opens in the browser. It polls the status only while a sign-in is waiting for its browser step.
import { useSyncExternalStore } from "react";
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

export type McpOAuthFailure = McpOAuthErrorCode | "network";

export interface McpOAuthSnapshot {
  readonly phase: "idle" | "loading" | "ready" | "unavailable";
  readonly connections: Readonly<Record<string, McpOAuthConnection>>;
  /** The server whose sign-in or sign-out request is in flight. */
  readonly busy: string | null;
  readonly failure: { readonly server: string; readonly code: McpOAuthFailure } | null;
}

export interface McpOAuthStore {
  subscribe(listener: () => void): () => void;
  getSnapshot(): McpOAuthSnapshot;
  refresh(): Promise<void>;
  signIn(server: string, clientId?: string): Promise<boolean>;
  signOut(server: string): Promise<boolean>;
}

export interface McpOAuthStoreDeps {
  readonly config: () => McpOAuthHostConfig | null;
  readonly fetch: FetchLike;
  readonly openUrl: (url: string) => void;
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
  "token_exchange",
  "refresh",
  "invalid_state",
  "issuer_mismatch",
  "access_denied",
  "store",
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
    const code = body && typeof body === "object" ? (body as { error?: unknown }).error : undefined;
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
  let snapshot: McpOAuthSnapshot = { phase: "idle", connections: {}, busy: null, failure: null };
  let unregisterReconciler: (() => void) | undefined;
  let refreshFlight: Promise<void> | undefined;
  let refreshAgain = false;
  let pollUntil = 0;
  // A sign-in this store started whose pending state no successful status read has shown yet: it keeps the poll alive
  // when the first read after the login request fails.
  let startedSignIn: string | null = null;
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
      set({ phase: "ready", connections });
      schedulePoll();
    } catch {
      set({ phase: "unavailable" });
      schedulePoll();
    }
  }

  async function signIn(server: string, clientId?: string): Promise<boolean> {
    const config = deps.config();
    if (!config || snapshot.busy) return false;
    set({ busy: server, failure: null });
    try {
      const body: { server: string; clientId?: string } = { server };
      const trimmed = clientId?.trim();
      if (trimmed) body.clientId = trimmed;
      const resp = await deps.fetch(route(config.baseUrl, "login"), {
        method: "POST",
        headers: headers(config.token, true),
        body: JSON.stringify(body),
      });
      if (!resp.ok) {
        set({ busy: null, failure: { server, code: await failureOf(resp) } });
        return false;
      }
      const started = (await resp.json()) as McpOAuthLoginResponse;
      const url = safeAuthorizationUrl(started.authorizationUrl);
      if (!url) {
        set({ busy: null, failure: { server, code: "unsafe_endpoint" } });
        return false;
      }
      deps.openUrl(url);
      pollUntil = Math.min(started.expiresAtMs, now() + 10 * 60_000);
      startedSignIn = server;
      set({ busy: null });
      // An earlier status read may predate the login request.
      await refresh();
      return true;
    } catch {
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
      set({ busy: null, ...(connections ? { connections } : {}) });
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

function openInBrowser(url: string): void {
  if (typeof window !== "undefined") window.open(url, "_blank", "noopener,noreferrer");
}

/** The page-wide store of this window's host's servers, or of another machine's (`machine`, its node id). */
export function sharedMcpOAuthStore(openUrl: (url: string) => void = openInBrowser, machine?: string): McpOAuthStore {
  const key = machine ?? "";
  const existing = shared.get(key);
  if (existing) return existing;
  const store = createMcpOAuthStore({
    config: () => {
      const baseUrl = hostHttpBase();
      return baseUrl === null ? null : { baseUrl, token: hostAuthToken() ?? "" };
    },
    fetch: (input, init) => globalThis.fetch(input, init),
    openUrl: (url) => openUrl(url),
    ...(machine ? { machine } : {}),
  });
  shared.set(key, store);
  return store;
}

export function useMcpOAuth(store: McpOAuthStore): McpOAuthSnapshot {
  return useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
}
