import { afterEach, describe, expect, it, vi } from "vitest";
import { createMcpOAuthStore, safeAuthorizationUrl, systemBrowser } from "./mcpOAuthClient.ts";

type Call = { url: string; init: RequestInit | undefined };

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
}

function harness(
  routes: Record<string, (init?: RequestInit) => Response | Promise<Response>>,
  machine?: string,
  opens: () => boolean | Promise<boolean> = () => true,
) {
  const calls: Call[] = [];
  const opened: string[] = [];
  const events: string[] = [];
  const store = createMcpOAuthStore({
    config: () => ({ baseUrl: "http://127.0.0.1:4100", token: "ui-token" }),
    fetch: async (input, init) => {
      const url = String(input);
      calls.push({ url, init });
      const path = new URL(url).pathname;
      events.push(`fetch ${path}`);
      const route = routes[path];
      if (!route) return new Response("", { status: 404 });
      return route(init);
    },
    browser: () => {
      events.push("browser");
      return {
        open: (url) => {
          opened.push(url);
          events.push("open");
          return opens();
        },
        cancel: () => events.push("cancel"),
      };
    },
    pollMs: 5,
    ...(machine ? { machine } : {}),
  });
  return { store, calls, opened, events };
}

describe("MCP OAuth client store", () => {
  it("reads status with the ui token and starts a sign-in in the browser", async () => {
    let state = "signed_out";
    const h = harness({
      "/api/mcp/oauth/status": () =>
        jsonResponse(200, { connections: [{ server: "linear", state, scopes: [] }] }),
      "/api/mcp/oauth/login": () => {
        state = "pending";
        return jsonResponse(200, {
          server: "linear",
          authorizationUrl: "https://auth.example/authorize?state=s",
          expiresAtMs: Date.now() + 60_000,
        });
      },
    });
    const unsubscribe = h.store.subscribe(() => {});
    await h.store.refresh();
    expect(h.store.getSnapshot().connections.linear?.state).toBe("signed_out");
    expect(new Headers(h.calls[0]?.init?.headers).get("authorization")).toBe("Bearer ui-token");

    expect(await h.store.signIn("linear")).toBe(true);
    expect(h.opened).toEqual(["https://auth.example/authorize?state=s"]);
    const login = h.calls.find((c) => c.url.endsWith("/login"));
    expect(JSON.parse(String(login?.init?.body))).toEqual({ server: "linear" });
    expect(h.store.getSnapshot().connections.linear?.state).toBe("pending");

    // While pending the store polls until the callback lands.
    state = "connected";
    await vi.waitFor(() => expect(h.store.getSnapshot().connections.linear?.state).toBe("connected"));
    unsubscribe();
  });

  it("keeps polling a pending sign-in through a failed status read", async () => {
    let state = "signed_out";
    let failNext = 0;
    const h = harness({
      "/api/mcp/oauth/status": () => {
        if (failNext > 0) {
          failNext -= 1;
          return new Response("", { status: 503 });
        }
        return jsonResponse(200, { connections: [{ server: "linear", state, scopes: [] }] });
      },
      "/api/mcp/oauth/login": () => {
        state = "pending";
        return jsonResponse(200, {
          server: "linear",
          authorizationUrl: "https://auth.example/authorize?state=s",
          expiresAtMs: Date.now() + 60_000,
        });
      },
    });
    const unsubscribe = h.store.subscribe(() => {});
    await h.store.refresh();
    expect(await h.store.signIn("linear")).toBe(true);
    expect(h.store.getSnapshot().connections.linear?.state).toBe("pending");

    // The host is briefly unreachable, then the browser step finishes.
    failNext = 2;
    state = "connected";
    await vi.waitFor(() => {
      expect(failNext).toBe(0);
      expect(h.store.getSnapshot().phase).toBe("ready");
      expect(h.store.getSnapshot().connections.linear?.state).toBe("connected");
    });
    unsubscribe();
  });

  it("polls after a sign-in starts even when the first status read fails", async () => {
    let state = "signed_out";
    let failNext = 0;
    const h = harness({
      "/api/mcp/oauth/status": () => {
        if (failNext > 0) {
          failNext -= 1;
          return new Response("", { status: 503 });
        }
        return jsonResponse(200, { connections: [{ server: "linear", state, scopes: [] }] });
      },
      "/api/mcp/oauth/login": () => {
        state = "pending";
        failNext = 1;
        return jsonResponse(200, {
          server: "linear",
          authorizationUrl: "https://auth.example/authorize?state=s",
          expiresAtMs: Date.now() + 60_000,
        });
      },
    });
    const unsubscribe = h.store.subscribe(() => {});
    await h.store.refresh();
    expect(await h.store.signIn("linear")).toBe(true);
    expect(failNext).toBe(0);
    expect(h.store.getSnapshot().connections.linear?.state).toBe("signed_out");
    state = "connected";
    await vi.waitFor(() => expect(h.store.getSnapshot().connections.linear?.state).toBe("connected"));
    unsubscribe();
  });

  it("sends a static client id and reports the host's error code", async () => {
    const h = harness({
      "/api/mcp/oauth/status": () => jsonResponse(200, { connections: [] }),
      "/api/mcp/oauth/login": (init) => {
        const body = JSON.parse(String(init?.body)) as { clientId?: string };
        return body.clientId
          ? jsonResponse(502, { error: "pkce_unsupported", message: "x" })
          : jsonResponse(502, { error: "registration_unavailable", message: "x" });
      },
    });
    expect(await h.store.signIn("linear")).toBe(false);
    expect(h.store.getSnapshot().failure).toEqual({ server: "linear", code: "registration_unavailable" });
    expect(await h.store.signIn("linear", "  static-1  ")).toBe(false);
    const last = h.calls.at(-1);
    expect(JSON.parse(String(last?.init?.body))).toEqual({ server: "linear", clientId: "static-1" });
    await h.store.signIn("linear", undefined, "work");
    expect(JSON.parse(String(h.calls.at(-1)?.init?.body))).toEqual({ server: "linear", accountId: "work" });
    await h.store.signIn("linear", "static-1");
    expect(h.store.getSnapshot().failure?.code).toBe("pkce_unsupported");
    expect(h.opened).toEqual([]);
  });

  it("reports a sign-in the host refused because too many wait for the browser, and opens nothing", async () => {
    const h = harness({
      "/api/mcp/oauth/remote/status": () => jsonResponse(200, { connections: [] }),
      "/api/mcp/oauth/remote/login": () =>
        jsonResponse(429, { error: "too_many_sign_ins", message: "x" }),
    }, "node-2");
    expect(await h.store.signIn("linear")).toBe(false);
    expect(h.store.getSnapshot().failure).toEqual({ server: "linear", code: "too_many_sign_ins" });
    expect(h.opened).toEqual([]);
  });

  it("never opens a non-https authorization URL", async () => {
    const h = harness({
      "/api/mcp/oauth/status": () => jsonResponse(200, { connections: [] }),
      "/api/mcp/oauth/login": () =>
        jsonResponse(200, { server: "linear", authorizationUrl: "javascript:alert(1)", expiresAtMs: 1 }),
    });
    expect(await h.store.signIn("linear")).toBe(false);
    expect(h.opened).toEqual([]);
    expect(h.store.getSnapshot().failure?.code).toBe("unsafe_endpoint");
    expect(safeAuthorizationUrl("http://evil.example/a")).toBeNull();
    expect(safeAuthorizationUrl("http://127.0.0.1:9/authorize")).toBe("http://127.0.0.1:9/authorize");
  });

  it("signs out and takes the host's fresh status", async () => {
    const h = harness({
      "/api/mcp/oauth/revoke": () =>
        jsonResponse(200, { connections: [{ server: "linear", state: "signed_out", scopes: [] }] }),
    });
    expect(await h.store.signOut("linear")).toBe(true);
    expect(h.store.getSnapshot().connections.linear?.state).toBe("signed_out");
  });

  it("is unavailable when the host has no gateway", async () => {
    const h = harness({});
    await h.store.refresh();
    expect(h.store.getSnapshot().phase).toBe("unavailable");
  });
});

describe("MCP OAuth client store for another machine", () => {
  it("reads, signs in and signs out through this host's remote routes for that machine only", async () => {
    let state = "signed_out";
    const h = harness({
      "/api/mcp/oauth/remote/status": () => jsonResponse(200, { connections: [{ server: "linear", state, scopes: [] }] }),
      "/api/mcp/oauth/remote/login": () => {
        state = "pending";
        return jsonResponse(200, {
          server: "linear",
          authorizationUrl: "https://auth.example/authorize?state=s",
          expiresAtMs: Date.now() + 60_000,
        });
      },
      "/api/mcp/oauth/remote/revoke": () => jsonResponse(200, { connections: [{ server: "linear", state: "signed_out", scopes: [] }] }),
    }, "node-2");
    await h.store.refresh();
    expect(h.store.getSnapshot().connections.linear?.state).toBe("signed_out");
    expect(await h.store.signIn("linear")).toBe(true);
    expect(h.opened).toEqual(["https://auth.example/authorize?state=s"]);
    expect(await h.store.signOut("linear")).toBe(true);
    expect(h.calls.length).toBeGreaterThanOrEqual(3);
    for (const call of h.calls) {
      const url = new URL(call.url);
      expect(url.pathname.startsWith("/api/mcp/oauth/remote/")).toBe(true);
      expect(url.searchParams.getAll("machine")).toEqual(["node-2"]);
    }
  });

  it("shows nothing when this host has no remote routes (an older host never acts on itself)", async () => {
    const h = harness({
      "/api/mcp/oauth/status": () => jsonResponse(200, { connections: [{ server: "linear", state: "connected", scopes: [] }] }),
    }, "node-2");
    await h.store.refresh();
    expect(h.store.getSnapshot().phase).toBe("unavailable");
  });
});


// #5572: a sign-in whose authorization page did not open keeps that page, so the row can say so and offer its link.
describe("MCP OAuth sign-in when the browser does not open the page", () => {
  const AUTH = "https://auth.example/authorize?state=s";

  function signInRoutes(state: { value: string }) {
    return {
      "/api/mcp/oauth/status": () => jsonResponse(200, { connections: [{ server: "linear", state: state.value, scopes: [] }] }),
      "/api/mcp/oauth/login": () => {
        state.value = "pending";
        return jsonResponse(200, { server: "linear", authorizationUrl: AUTH, expiresAtMs: Date.now() + 60_000 });
      },
    };
  }

  it("keeps the page and says it did not open", async () => {
    const h = harness(signInRoutes({ value: "signed_out" }), undefined, () => false);
    const unsubscribe = h.store.subscribe(() => {});
    expect(await h.store.signIn("linear")).toBe(true);
    expect(h.store.getSnapshot().authorization).toEqual({ server: "linear", url: AUTH, opened: false });
    expect(h.store.getSnapshot().connections.linear?.state).toBe("pending");
    expect(h.store.getSnapshot().failure).toBeNull();
    unsubscribe();
  });

  it("an opener that throws counts as not opened; one that opened says so", async () => {
    const thrown = harness(signInRoutes({ value: "signed_out" }), undefined, () => {
      throw new Error("no browser");
    });
    expect(await thrown.store.signIn("linear")).toBe(true);
    expect(thrown.store.getSnapshot().authorization?.opened).toBe(false);
    const opened = harness(signInRoutes({ value: "signed_out" }), undefined, async () => true);
    expect(await opened.store.signIn("linear")).toBe(true);
    expect(opened.store.getSnapshot().authorization).toEqual({ server: "linear", url: AUTH, opened: true });
  });

  it("prepares the browser before the login request and drops it when the sign-in does not start", async () => {
    const ok = harness(signInRoutes({ value: "signed_out" }));
    await ok.store.signIn("linear");
    expect(ok.events.slice(0, 3)).toEqual(["browser", "fetch /api/mcp/oauth/login", "open"]);
    const refused = harness({ "/api/mcp/oauth/login": () => jsonResponse(500, { error: "discovery" }) });
    expect(await refused.store.signIn("linear")).toBe(false);
    expect(refused.events).toEqual(["browser", "fetch /api/mcp/oauth/login", "cancel"]);
    expect(refused.store.getSnapshot().authorization).toBeNull();
  });

  it("keeps the page until a status read made after the login shows the sign-in ended", async () => {
    const state = { value: "signed_out" };
    let release: (() => void) | null = null;
    const routes = signInRoutes(state);
    const h = harness({
      ...routes,
      "/api/mcp/oauth/status": async () => {
        const body = { connections: [{ server: "linear", state: state.value, scopes: [] }] };
        if (release === null) {
          await new Promise<void>((resolve) => {
            release = resolve;
          });
        }
        return jsonResponse(200, body);
      },
    }, undefined, () => false);
    const unsubscribe = h.store.subscribe(() => {});
    // A read from before the login (it saw "signed_out") answers only after the login.
    await vi.waitFor(() => expect(release).not.toBeNull());
    const signIn = h.store.signIn("linear");
    await vi.waitFor(() => expect(h.store.getSnapshot().authorization).not.toBeNull());
    (release as unknown as () => void)();
    expect(await signIn).toBe(true);
    expect(h.store.getSnapshot().connections.linear?.state).toBe("pending");
    expect(h.store.getSnapshot().authorization?.url).toBe(AUTH);
    state.value = "connected";
    await h.store.refresh();
    expect(h.store.getSnapshot().authorization).toBeNull();
    unsubscribe();
  });
});

describe("systemBrowser", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("a plain browser reserves its tab in the click and points it at the page without an opener", () => {
    const tab = { closed: false, opener: {} as unknown, location: { replace: vi.fn() }, close: vi.fn() };
    const open = vi.fn(() => tab);
    vi.stubGlobal("window", { open });
    const browser = systemBrowser();
    expect(open).toHaveBeenCalledWith("", "_blank");
    expect(browser.open("https://auth.example/authorize")).toBe(true);
    expect(tab.opener).toBeNull();
    expect(tab.location.replace).toHaveBeenCalledWith("https://auth.example/authorize");
  });

  it("a blocked tab reports not opened, and an unused one is closed", () => {
    vi.stubGlobal("window", { open: vi.fn(() => null) });
    expect(systemBrowser().open("https://auth.example/authorize")).toBe(false);
    const tab = { closed: false, opener: null, location: { replace: vi.fn() }, close: vi.fn() };
    vi.stubGlobal("window", { open: vi.fn(() => tab) });
    systemBrowser().cancel();
    expect(tab.close).toHaveBeenCalled();
  });

  it("the desktop app asks the OS browser and reports its refusal without a scripted tab", async () => {
    const open = vi.fn();
    const openExternal = vi.fn(async () => false);
    vi.stubGlobal("window", { open, goat2Desktop: { openExternal } });
    const browser = systemBrowser();
    expect(await browser.open("https://auth.example/authorize")).toBe(false);
    expect(openExternal).toHaveBeenCalledWith("https://auth.example/authorize");
    expect(open).not.toHaveBeenCalled();
  });
});
