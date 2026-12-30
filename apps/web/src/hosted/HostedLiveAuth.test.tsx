// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fromBase64Url, toBase64Url } from "@goat2/pen-protocol/client/bytes";
import { generateEd25519, generateX25519, KEY_LENGTH } from "@goat2/pen-protocol/client/crypto";
import { encodePayloadLine, MAX_ASSERTION_PAYLOAD, MAX_PAYLOAD } from "@goat2/pen-protocol/client/noise";
import type { TunnelSocketLike } from "@goat2/pen-protocol/client/tunnel-client";
import { CloudAuthGate } from "../auth/CloudAuthGate.tsx";
import type { CloudAccountStoreSnapshot } from "../auth/cloudAccountClient.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import {
  __resetHostedAuthStoreForTests,
  bootstrapHostedAuthIfNeeded,
  buildHostedWebOAuthStartUrl,
  DEFAULT_HOSTED_AUTH_ORIGIN,
  exchangeHostedWebAuthCode,
  extractAndScrubWebAuthFragment,
  getHostedAuthSnapshot,
  selectHostedAuthNode,
  signOutHostedAuth,
  startHostedProviderSignIn,
  type HostedAuthSession,
} from "./hostedAuth.ts";
import { buildHostedNoiseSessionPayload, HostedPenTransport } from "./hostedPenTransport.ts";
import {
  clearHostedAssetBlobs,
  fetchHostedAssetBlobUrl,
  setHostedHttpSource,
} from "./hostedHttp.ts";
import { createHostedSessionController } from "./hostedSessionClient.ts";
import {
  __resetHostedWorkspaceStoreForTests,
  extractAndStripPairingFragment,
  getHostedWorkspaceSnapshot,
  syncHostedLiveWorkspace,
} from "./hostedRuntime.ts";
import {
  resetHostedVersionStore,
  checkHostedWebUpdate,
  fetchLiveHostedVersion,
  getHostedVersionSnapshot,
} from "./hostedVersion.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const MBP_HUB_NODE_ID = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const STUDIO_NODE_ID = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
const cleanups: Array<() => void> = [];

function deterministicRandom(seed: number): (length: number) => Uint8Array {
  let state = seed & 0xff;
  return (length: number) => {
    const out = new Uint8Array(length);
    for (let i = 0; i < length; i += 1) {
      state = (state * 31 + 17 + i) & 0xff;
      out[i] = state;
    }
    return out;
  };
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

function authHost(nodeId: string, name: string) {
  const key = toBase64Url(generateX25519(deterministicRandom(77)).publicKey);
  return { nodeId, name, noisePub: key, signPub: key, deviceKind: "host" };
}

const hub = () => authHost(MBP_HUB_NODE_ID, "mbp-hub");
const studio = () => authHost(STUDIO_NODE_ID, "mac-studio");

function account(accountId: string, email: string, name: string): HostedAuthSession["account"] {
  return { accountId, email, name, tier: "ultra", browserWorkspace: true, relayAllowed: true, maxHosts: 100 };
}

function exchangeResponse({
  user = account("acct_owner_live", "o@example.com", "O"),
  hosts = [hub()],
  assertion = { body: "Ym9keQ", sig: "c2ln" },
  entitlement = "eyJhbGciOiJFZERTQSJ9.payload.sig",
  entitlementExpiresAt = Date.now() + 3600_000,
}: {
  user?: HostedAuthSession["account"];
  hosts?: HostedAuthSession["hosts"];
  assertion?: { body: string; sig: string; kid?: string };
  entitlement?: string;
  entitlementExpiresAt?: number;
} = {}) {
  return jsonResponse({
    account: user, entitlement, entitlementExpiresAt, assertion,
    relayUrl: "https://158-180-76-7.sslip.io",
    hosts,
  });
}

function bootstrapCode(code: string, replaceState: History["replaceState"] = () => undefined) {
  return bootstrapHostedAuthIfNeeded({
    hostedOrigin: true,
    loc: { hash: `#web_auth=${code}`, pathname: "/", search: "" },
    hist: { replaceState },
  });
}

beforeEach(() => {
  __resetHostedAuthStoreForTests();
  __resetHostedWorkspaceStoreForTests();
  window.localStorage.clear();
  window.sessionStorage.clear();
  setWebLocaleForTest("en");
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  __resetHostedAuthStoreForTests();
  __resetHostedWorkspaceStoreForTests();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("M6-LIVE hostedAuth (#web_auth fragment hygiene & exchange)", () => {
  it("extracts #web_auth= from fragment, scrubs history immediately, rejects query strings, and leaves pairing fragments intact", () => {
    const replaced: string[] = [];
    const hist: Pick<History, "replaceState"> = {
      replaceState: (_data, _unused, url) => replaced.push(String(url)),
    };

    const code = extractAndScrubWebAuthFragment(
      { hash: "#web_auth=g2w_AbCdEfGhIjKlMnOpQrStUvWx", pathname: "/", search: "" },
      hist,
    );
    expect(code).toBe("g2w_AbCdEfGhIjKlMnOpQrStUvWx");
    expect(replaced).toEqual(["/"]);

    // Query string must NEVER be accepted as a web_auth code.
    replaced.length = 0;
    expect(
      extractAndScrubWebAuthFragment(
        { hash: "", pathname: "/", search: "?web_auth=g2w_AbCdEfGhIjKlMnOpQrStUvWx" },
        hist,
      ),
    ).toBeNull();
    expect(replaced).toEqual([]);

    // Malformed #web_auth= is still scrubbed unconditionally.
    expect(
      extractAndScrubWebAuthFragment({ hash: "#web_auth=bad%20code", pathname: "/app", search: "" }, hist),
    ).toBeNull();
    expect(replaced).toEqual(["/app"]);

    // Non-web_auth pairing fragments are untouched by web_auth and handled by pairing extractor.
    replaced.length = 0;
    const pairLoc = { hash: `#node=${MBP_HUB_NODE_ID}&pair=secret123`, pathname: "/", search: "" };
    expect(extractAndScrubWebAuthFragment(pairLoc, hist)).toBeNull();
    expect(replaced).toEqual([]);
    expect(extractAndStripPairingFragment(pairLoc, hist)?.nodeId).toBe(MBP_HUB_NODE_ID);
  });

  it("exchanges webCode with ephemeral Ed25519 + X25519 keys, strips outer kid from assertion, and keeps session memory-only", async () => {
    const seenBodies: Array<Record<string, unknown>> = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input.toString();
      expect(url).toBe("https://auth.trygoat.ai/v1/web/session/exchange");
      expect(init?.method).toBe("POST");
      expect(init?.cache).toBe("no-store");
      seenBodies.push(JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>);
      return exchangeResponse({
        user: account("acct_owner_live", "jun@lidgeai.com", "Jun Kim"),
        hosts: [studio(), hub()],
        assertion: {
          body: "eyJ2IjoxLCJpc3MiOiJodHRwczovL2F1dGgudHJ5Z29hdC5haSJ9",
          sig: "c2lnbmF0dXJlLWJ5dGVzLWhlcmU",
          kid: "amuf2g3k", // must be stripped on client before sending to Go strictjson
        },
      });
    });

    const session = await exchangeHostedWebAuthCode({
      webCode: "g2w_0123456789abcdef01234567",
      fetchImpl: fetchMock,
      random: deterministicRandom(11),
      hostedOrigin: true,
    });

    expect(seenBodies).toHaveLength(1);
    const body = seenBodies[0];
    expect(body?.webCode).toBe("g2w_0123456789abcdef01234567");
    expect(fromBase64Url(String(body?.signPub ?? ""))?.length).toBe(KEY_LENGTH);
    expect(fromBase64Url(String(body?.noisePub ?? ""))?.length).toBe(KEY_LENGTH);
    expect(session.assertion).toEqual({
      body: "eyJ2IjoxLCJpc3MiOiJodHRwczovL2F1dGgudHJ5Z29hdC5haSJ9",
      sig: "c2lnbmF0dXJlLWJ5dGVzLWhlcmU",
    });
    expect("kid" in session.assertion).toBe(false);
    expect(window.localStorage.length).toBe(0);
    expect(window.sessionStorage.length).toBe(0);
  });

  it("bootstraps hosted store to authenticated (preferring mbp-hub) or tier_gated and supports Google web-start & signOut", async () => {
    const navigated: string[] = [];
    const fetchMock = vi.fn(async () => exchangeResponse({
      user: account("acct_owner_live", "jun@lidgeai.com", "Jun Kim"),
      hosts: [studio(), hub()],
    }));

    __resetHostedAuthStoreForTests({
      fetchImpl: fetchMock,
      random: deterministicRandom(19),
      navigate: (u) => navigated.push(u),
    });

    // The real flow: this tab starts sign-in, then the OAuth redirect lands back here with #web_auth.
    startHostedProviderSignIn("google");
    const promise = bootstrapCode("g2w_valid_exchange_code_1234");
    expect(getHostedAuthSnapshot().status).toBe("loading");
    await promise;

    const snap = getHostedAuthSnapshot();
    expect(snap.status).toBe("authenticated");
    expect(snap.activeNodeId).toBe(MBP_HUB_NODE_ID);
    expect(getHostedWorkspaceSnapshot().active).toBe(true);
    expect(getHostedWorkspaceSnapshot().activeNodeId).toBe(MBP_HUB_NODE_ID);

    expect(buildHostedWebOAuthStartUrl("google", "https://nightly.app.trygoat.ai")).toBe(
      "https://auth.trygoat.ai/v1/oauth/google/web-start?return_to=https%3A%2F%2Fnightly.app.trygoat.ai&prompt=select_account",
    );
    startHostedProviderSignIn("google");
    expect(navigated[1]).toContain("https://auth.trygoat.ai/v1/oauth/google/web-start?return_to=");

    signOutHostedAuth();
    expect(getHostedAuthSnapshot().status).toBe("unauthenticated");
    expect(getHostedAuthSnapshot().session).toBeNull();
    expect(getHostedWorkspaceSnapshot().active).toBe(false);
  });

  it("refuses a #web_auth code this tab never started, an expired start, and a replay (login CSRF)", async () => {
    const fetchMock = vi.fn(async () => exchangeResponse());
    const resetTab = () => __resetHostedAuthStoreForTests({
      fetchImpl: fetchMock, random: deterministicRandom(29), navigate: () => undefined,
    });
    const boot = (code: string) => {
      const replaceState = vi.fn();
      const result = bootstrapCode(code, replaceState);
      // The one-shot code is scrubbed from history whether it is accepted or refused.
      expect(replaceState).toHaveBeenCalledWith(null, "", "/");
      return result;
    };

    // 1. An attacker-crafted link: no sign-in was started in this tab.
    resetTab();
    await boot("g2w_attacker_code_1234567890");
    expect(fetchMock).not.toHaveBeenCalled();
    expect(getHostedAuthSnapshot().status).toBe("unauthenticated");
    expect(getHostedAuthSnapshot().session).toBeNull();
    expect(getHostedAuthSnapshot().error).not.toBeNull();
    expect(getHostedWorkspaceSnapshot().active).toBe(false);

    // 2. A start older than the sign-in window is refused and consumed.
    resetTab();
    const nowSpy = vi.spyOn(Date, "now").mockReturnValue(1_000_000);
    startHostedProviderSignIn("google");
    expect(window.sessionStorage.length).toBe(1);
    nowSpy.mockReturnValue(1_000_000 + 11 * 60_000);
    await boot("g2w_late_code_1234567890ab");
    nowSpy.mockRestore();
    expect(fetchMock).not.toHaveBeenCalled();
    expect(getHostedAuthSnapshot().status).toBe("unauthenticated");
    expect(window.sessionStorage.length).toBe(0);

    // 3. A start from this tab is accepted exactly once, and nothing stays in storage.
    resetTab();
    startHostedProviderSignIn("google");
    await boot("g2w_valid_exchange_code_1234");
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(getHostedAuthSnapshot().status).toBe("authenticated");
    expect(window.sessionStorage.length).toBe(0);
    expect(window.localStorage.length).toBe(0);

    // 4. Replaying another code in the same tab without a new start is refused.
    resetTab();
    await boot("g2w_replayed_code_123456789");
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(getHostedAuthSnapshot().status).toBe("unauthenticated");
  });

  it("drops an in-flight exchange when the user signs out first (no session resurrection)", async () => {
    let resolveFetch: (res: Response) => void = () => undefined;
    const fetchMock = vi.fn(() => new Promise<Response>((resolve) => { resolveFetch = resolve; }));
    __resetHostedAuthStoreForTests({ fetchImpl: fetchMock, random: deterministicRandom(31), navigate: () => undefined });
    startHostedProviderSignIn("google");
    const pending = bootstrapCode("g2w_inflight_code_123456789");
    expect(getHostedAuthSnapshot().status).toBe("loading");
    // The request follows the key crypto's chunk.
    await vi.waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(1));

    signOutHostedAuth();
    expect(getHostedAuthSnapshot().status).toBe("unauthenticated");

    resolveFetch(exchangeResponse());
    await expect(pending).resolves.toBeNull();
    expect(getHostedAuthSnapshot().status).toBe("unauthenticated");
    expect(getHostedAuthSnapshot().session).toBeNull();
    expect(getHostedAuthSnapshot().error).toBeNull();
    expect(getHostedWorkspaceSnapshot().active).toBe(false);
  });

  it("transitions to tier_gated when browserWorkspace is false", async () => {
    const fetchMock = vi.fn(async () =>
      exchangeResponse({
        user: { ...account("acct_pro_1", "pro@example.com", "Pro User"), tier: "pro", browserWorkspace: false, maxHosts: 15 },
        hosts: [],
      }),
    );

    __resetHostedAuthStoreForTests({ fetchImpl: fetchMock, random: deterministicRandom(23), navigate: () => undefined });
    startHostedProviderSignIn("google");
    await bootstrapCode("g2w_tier_gated_code_123456");
    expect(getHostedAuthSnapshot().status).toBe("tier_gated");
    expect(getHostedWorkspaceSnapshot().gate).toBe("tier_gated");
  });
});

describe("M6-LIVE hosted CloudAuthGate (no local skip, direct Google web-start)", () => {
  it("hides Continue without signing in and routes Google click straight to onHostedSignIn", () => {
    const hostedSnap: CloudAccountStoreSnapshot = {
      phase: "ready",
      data: {
        authenticated: false,
        authGateRequired: true,
        status: "anonymous",
        loginUrl: DEFAULT_HOSTED_AUTH_ORIGIN,
        providers: { google: "enabled", github: "disabled" },
        account: null,
        earlyAccess: null,
      },
      error: null,
      pendingLogin: null,
      loginExpired: false,
      loginError: null,
      busyAction: null,
      nowMs: Date.now(),
      fakeMode: null,
      skippedLocal: false,
    };
    const onHostedSignIn = vi.fn();
    const container = document.body.appendChild(document.createElement("div"));
    const root: Root = createRoot(container);
    cleanups.push(() => act(() => root.unmount()));
    act(() => root.render(<CloudAuthGate forceVisible hideLocalSkip snapshotOverride={hostedSnap} onHostedSignIn={onHostedSignIn} />));

    expect(container.querySelector("[data-goat-emblem]")).not.toBeNull();
    expect(container.querySelector("[data-auth-gate-skip-local]")).toBeNull();
    expect(container.querySelector("[data-auth-gate-skip-caption]")).toBeNull();
    const googleBtn = container.querySelector<HTMLButtonElement>("[data-auth-gate-google]");
    expect(googleBtn).not.toBeNull();
    act(() => googleBtn?.click());
    expect(onHostedSignIn).toHaveBeenCalledWith("google");
  });
});

function makeSession(
  entitlementExpiresAt: number,
  { hosts = [hub()], signSeed = 31, noiseSeed = 37, ...overrides }: Partial<
    Required<Pick<HostedAuthSession, "hosts" | "account" | "entitlement" | "assertion">>
  > & {
    signSeed?: number;
    noiseSeed?: number;
  } = {},
): HostedAuthSession {
  return {
    account: account("acct_1", "owner@trygoat.ai", "Owner"),
    entitlement: "ent_jwt_live_token",
    entitlementExpiresAt,
    assertion: { body: "Ym9keQ", sig: "c2ln" },
    relayUrl: "https://158-180-76-7.sslip.io",
    hosts,
    localSign: generateEd25519(deterministicRandom(signSeed)),
    localNoise: generateX25519(deterministicRandom(noiseSeed)),
    ...overrides,
  };
}

function authenticate(session: HostedAuthSession) {
  __resetHostedAuthStoreForTests({
    bootstrapped: true,
    snapshot: { status: "authenticated", session, activeNodeId: MBP_HUB_NODE_ID, error: null },
  });
}

function reconnectWorkspace(session: HostedAuthSession) {
  authenticate(session);
  syncHostedLiveWorkspace({
    active: true,
    gate: "ready",
    path: "reconnecting",
    activeNodeId: MBP_HUB_NODE_ID,
    hosts: session.hosts.map(({ nodeId, name }) => ({
      nodeId, name, role: nodeId === MBP_HUB_NODE_ID ? "home" : "child",
      os: "GOAT 2 Host", online: true, lastSeenLabel: "Now", runningThreads: 0, pendingApprovals: 0,
    })),
  });
}

function ticketResponse(now: number, tunnelPath = `/v2/tunnel/${MBP_HUB_NODE_ID}`) {
  return jsonResponse({ ticket: "tick_0123456789abcdef01234567", expiresAtMs: now + 30_000, tunnelPath });
}

const frozenClock = (now: () => number) => ({ now, setTimer: () => ({ cancel: () => undefined }) });

function tunnelSocket(readyState: number, close: TunnelSocketLike["close"] = () => undefined) {
  type Listener = Parameters<TunnelSocketLike["addEventListener"]>[1];
  const listeners = new Map<string, Listener[]>();
  const socket: TunnelSocketLike = {
    readyState,
    binaryType: "arraybuffer",
    bufferedAmount: 0,
    extensions: "",
    protocol: "pen-v2",
    addEventListener(type, fn) {
      const arr = listeners.get(type) ?? [];
      arr.push(fn);
      listeners.set(type, arr);
    },
    removeEventListener: () => undefined,
    send: () => undefined,
    close,
  };
  function emit(type: string, event: Parameters<Listener>[0]) {
    for (const fn of listeners.get(type) ?? []) fn(event);
  }
  return { socket, emit };
}

describe("M6-LIVE Noise_IK assertion framing, HostedPenTransport, and CSP allowlist", () => {
  it("enforces 256B cap without assertion and allows up to 2048B with same-account login.Assertion", () => {
    expect(() => encodePayloadLine({ v: 1, stream: "service", name: "a".repeat(MAX_PAYLOAD) })).toThrow(
      /256 bytes/,
    );

    // Same-account assertion payload (~760 bytes) succeeds cleanly and carries strictly { body, sig }.
    const session = makeSession(Date.now() + 60_000, {
      account: account("acct_1", "jun@lidgeai.com", "Jun"),
      entitlement: "jwt-token",
      assertion: { body: "A".repeat(600), sig: "B".repeat(86) },
      hosts: [],
      signSeed: 3,
      noiseSeed: 5,
    });
    const payload = buildHostedNoiseSessionPayload(session);
    expect(payload).toEqual({
      v: 1,
      stream: "service",
      name: "goat2",
      assertion: { body: "A".repeat(600), sig: "B".repeat(86) },
    });
    const encoded = encodePayloadLine(payload);
    expect(encoded.length).toBeGreaterThan(MAX_PAYLOAD);
    expect(encoded.length).toBeLessThanOrEqual(MAX_ASSERTION_PAYLOAD);

    expect(() => encodePayloadLine({ ...payload, assertion: { body: "A".repeat(MAX_ASSERTION_PAYLOAD), sig: "B".repeat(86) } })).toThrow(/2048 bytes/);
  });

  it("dials POST /v2/ws-ticket and opens /v2/tunnel/<nodeId> with pen-ticket subprotocol when authenticated", async () => {
    const ticketCalls: Array<{ url: string; auth: string | null; body: string }> = [];
    const dialCalls: Array<{ url: string; protocols: ReadonlyArray<string> }> = [];
    const fetchMock = vi.fn(async (input: string, init?: RequestInit) => {
      const headers = new Headers(init?.headers);
      ticketCalls.push({ url: input, auth: headers.get("Authorization"), body: String(init?.body ?? "") });
      return ticketResponse(Date.now());
    });

    const { socket: fakeSocket } = tunnelSocket(1);
    fakeSocket.addEventListener = () => undefined;
    authenticate(makeSession(Date.now() + 3600_000, {
      account: account("acct_1", "jun@lidgeai.com", "Jun"),
    }));

    const transport = new HostedPenTransport({
      fetch: fetchMock,
      factory: (url, protocols) => {
        dialCalls.push({ url, protocols: [...protocols] });
        return fakeSocket;
      },
      random: deterministicRandom(41),
    });

    await new Promise((r) => setTimeout(r, 0));

    expect(ticketCalls).toEqual([{
      url: "https://158-180-76-7.sslip.io/v2/ws-ticket",
      auth: "Bearer ent_jwt_live_token",
      body: JSON.stringify({ nodeId: MBP_HUB_NODE_ID }),
    }]);
    expect(dialCalls).toEqual([
      {
        url: `wss://158-180-76-7.sslip.io/v2/tunnel/${MBP_HUB_NODE_ID}`,
        protocols: ["pen-v2", "pen-ticket.tick_0123456789abcdef01234567"],
      },
    ]);

    transport.close();
    expect(transport.state).toBe("closed");
  });

  it("allows auth.trygoat.ai, 158-180-76-7.sslip.io, and relay.trygoat.ai in both hosted meta CSP and _headers", () => {
    const buildHostedPath = path.resolve(process.cwd(), "scripts/build-hosted.mjs");
    const buildHostedSrc = fs.readFileSync(buildHostedPath, "utf8");
    const headersPath = path.resolve(process.cwd(), "public/_headers");
    const headersBody = fs.readFileSync(headersPath, "utf8");
    for (const origin of [
      "https://auth.trygoat.ai",
      "https://158-180-76-7.sslip.io",
      "wss://158-180-76-7.sslip.io",
      "https://relay.trygoat.ai",
      "wss://relay.trygoat.ai",
    ]) {
      expect(buildHostedSrc).toContain(origin);
      expect(headersBody).toContain(origin);
    }
  });

  it("handles expired entitlement before dialing, marks 4404 hosts offline for failover/all-offline, and recovers on forceReconnect", async () => {
    const now = 1_700_000_000_000;

    // 1. Expired entitlement -> immediate session_revoked without calling fetch.
    const expiredFetch = vi.fn();
    const refusals: string[] = [];
    reconnectWorkspace(makeSession(now - 1_000));
    const expiredTransport = new HostedPenTransport({
      fetch: expiredFetch,
      clock: frozenClock(() => now),
      random: deterministicRandom(41),
    });
    expiredTransport.onRefusal((r) => refusals.push(r));
    expiredTransport.forceReconnect();
    await vi.waitFor(() => {
      expect(getHostedWorkspaceSnapshot().gate).toBe("session_revoked");
      expect(refusals).toContain("authentication");
    });
    expect(expiredFetch).not.toHaveBeenCalled();
    expiredTransport.close();

    // 2. Active host closes with 4404 while secondary host is online -> failover banner state (gate: ready, path: offline).
    reconnectWorkspace(makeSession(now + 3600_000, { hosts: [hub(), studio()] }));
    const fetchTicket = vi.fn(async (input: string) => ticketResponse(
      now,
      input.includes("ws-ticket") ? `/v2/tunnel/${getHostedAuthSnapshot().activeNodeId}` : "/v2/tunnel/x",
    ));

    const transport = new HostedPenTransport({
      fetch: fetchTicket,
      factory: () => {
        const { socket, emit } = tunnelSocket(0);
        queueMicrotask(() => emit("close", { code: 4404 }));
        return socket;
      },
      clock: frozenClock(() => now),
      random: deterministicRandom(43),
    });
    await vi.waitFor(() => expect(getHostedWorkspaceSnapshot().path).toBe("offline"));

    let wsSnap = getHostedWorkspaceSnapshot();
    expect(wsSnap.gate).toBe("ready");
    expect(wsSnap.path).toBe("offline");
    expect(wsSnap.hosts.find((h) => h.nodeId === MBP_HUB_NODE_ID)?.online).toBe(false);
    expect(wsSnap.hosts.find((h) => h.nodeId === STUDIO_NODE_ID)?.online).toBe(true);

    // 3. Switching to second host which also fails with 4404 -> transitions to all_offline; forceReconnect resets all hosts to online: true.
    selectHostedAuthNode(STUDIO_NODE_ID);
    await vi.waitFor(() => expect(getHostedWorkspaceSnapshot().gate).toBe("all_offline"));
    wsSnap = getHostedWorkspaceSnapshot();
    expect(wsSnap.gate).toBe("all_offline");
    expect(wsSnap.path).toBe("offline");
    expect(wsSnap.hosts.every((h) => !h.online)).toBe(true);

    transport.forceReconnect();
    wsSnap = getHostedWorkspaceSnapshot();
    expect(wsSnap.gate).toBe("ready");
    expect(wsSnap.path).toBe("reconnecting");
    expect(wsSnap.hosts.every((h) => h.online)).toBe(true);
    transport.close();
  });

  it("tears down active dial (closing open tunnel socket and revoking asset blobs) on openSession failure and 4404 offline transition", async () => {
    const now = 1_700_000_000_000;
    const revoked: string[] = [];
    vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:https://nightly.app.trygoat.ai/4404-blob");
    vi.spyOn(URL, "revokeObjectURL").mockImplementation((url) => void revoked.push(url));
    const png = async () => new Response(new Uint8Array([1, 2, 3]), { headers: { "Content-Type": "image/png" } });
    setHostedHttpSource(() => png as unknown as typeof fetch);
    expect(await fetchHostedAssetBlobUrl("/api/assets/t1/icon.png")).toBe("blob:https://nightly.app.trygoat.ai/4404-blob");

    const closeSpy = vi.fn();
    let attempt = 0;
    reconnectWorkspace(makeSession(now + 3600_000, { signSeed: 71, noiseSeed: 73 }));
    const transport = new HostedPenTransport({
      fetch: vi.fn(async () => ticketResponse(now)),
      factory: () => {
        attempt += 1;
        const { socket, emit } = tunnelSocket(1, closeSpy);
        queueMicrotask(() => {
          // Open tunnel socket, then fail Noise handshake while socket is still open so teardownActiveDial
          // must actively close the open tunnel socket and revoke hosted asset blobs.
          emit("open", {});
          queueMicrotask(() => emit("message", { data: new Uint8Array([0xff, 0xff, 0xff]).buffer }));
        });
        return socket;
      },
      clock: frozenClock(() => now),
      random: deterministicRandom(79),
    });

    // Wait for first openSession failure: open tunnel socket must be closed and blob revoked.
    await vi.waitFor(() => expect(closeSpy).toHaveBeenCalledTimes(1));
    expect(attempt).toBe(1);
    expect(revoked).toContain("blob:https://nightly.app.trygoat.ai/4404-blob");

    transport.forceReconnect();
    await vi.waitFor(() => expect(closeSpy).toHaveBeenCalledTimes(2));
    expect(attempt).toBe(2);
    transport.close();
    setHostedHttpSource(null);
    clearHostedAssetBlobs();
  });

  it("preserves synchronous session_revoked when bootstrapHostedAuthIfNeeded exchanges an already-expired entitlement", async () => {
    const expiredMs = Date.now() - 60_000;
    const replaceState = vi.fn();
    const fetchMock = vi.fn(async () => exchangeResponse({
      user: account("acct_expired", "owner@trygoat.ai", "Owner"),
      entitlement: "ent_jwt_expired",
      entitlementExpiresAt: expiredMs,
    }));

    __resetHostedAuthStoreForTests({
      fetchImpl: fetchMock,
      random: deterministicRandom(83),
      navigate: () => undefined,
    });
    startHostedProviderSignIn("google");
    const controller = createHostedSessionController({
      fetch: vi.fn(async () => {
        throw new Error("expired session must not dial relay");
      }),
    });

    await bootstrapCode("wa_expired_1234567890", replaceState);

    expect(getHostedWorkspaceSnapshot().gate).toBe("session_revoked");
    expect(getHostedWorkspaceSnapshot().path).toBe("offline");
    controller.dispose();
  });

  it("backs off and dials again when a ticket takes 15 s", async () => {
    vi.useFakeTimers();
    vi.spyOn(Math, "random").mockReturnValue(0);
    const signals: AbortSignal[] = [];
    reconnectWorkspace(makeSession(Date.now() + 3600_000));
    const controller = createHostedSessionController({
      fetch: (_url, init) => new Promise((_resolve, reject) => {
        signals.push(init!.signal!);
        init!.signal!.addEventListener("abort", () => reject(new Error("aborted")));
      }),
    });
    const { rawTransport } = controller.getSnapshot();
    await vi.advanceTimersByTimeAsync(14_999);
    expect(rawTransport.state).toBe("connecting");
    await vi.advanceTimersByTimeAsync(1);
    expect(rawTransport.state).toBe("closed");
    expect(getHostedWorkspaceSnapshot().path).toBe("reconnecting");
    await vi.advanceTimersByTimeAsync(499);
    expect(signals).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(signals.map((signal) => signal.aborted)).toEqual([true, false]);
    controller.dispose();
    expect(signals[1]!.aborted).toBe(true);
  });

  it("the banner's Reconnect dials at once, but not over an open tunnel, an expired session or a retired host", async () => {
    const expiresAt = 1_700_000_000_000;
    let now = expiresAt - 1;
    const fetchMock = vi.fn(async () => Promise.reject(new Error("offline")));
    reconnectWorkspace(makeSession(expiresAt));
    const controller = createHostedSessionController({ fetch: fetchMock, clock: frozenClock(() => now) });
    const { client, rawTransport } = controller.getSnapshot();
    await vi.waitFor(() => expect(rawTransport.state).toBe("closed"));
    client.reconnectNow();
    expect(fetchMock).toHaveBeenCalledTimes(2);
    rawTransport.state = "open";
    client.reconnectNow();
    expect(rawTransport.state).toBe("open");
    rawTransport.state = "closed";
    now = expiresAt;
    client.reconnectNow();
    expect(getHostedWorkspaceSnapshot().gate).toBe("session_revoked");
    now = expiresAt - 1;
    controller.dispose();
    rawTransport.reconnectNow();
    expect(fetchMock).toHaveBeenCalledTimes(2);
  });

  it("isolates HostClient instances across hosted host switches via createHostedSessionController", () => {
    authenticate(makeSession(Date.now() + 3600_000, {
      entitlement: "ent_jwt",
      hosts: [hub(), studio()],
      signSeed: 51,
      noiseSeed: 53,
    }));

    const controller = createHostedSessionController({
      fetch: vi.fn(async () => new Promise<Response>(() => undefined)),
    });
    const first = controller.getSnapshot();
    const notifications = vi.fn();
    const unsub = controller.subscribe(notifications);

    selectHostedAuthNode(STUDIO_NODE_ID);
    const second = controller.getSnapshot();
    expect(notifications).toHaveBeenCalledTimes(1);
    expect(second.client).not.toBe(first.client);
    expect(second.rawTransport).not.toBe(first.rawTransport);
    expect(first.rawTransport.state).toBe("closed");

    unsub();
    controller.dispose();
  });

  it("detects live hosted /version.json updates and ignores SPA HTML fallback responses", async () => {
    const htmlFallback = await fetchLiveHostedVersion(
      async () => new Response("<!doctype html><html></html>", { status: 200, headers: { "Content-Type": "text/html" } }),
    );
    expect(htmlFallback).toEqual({ kind: "ignored" });

    resetHostedVersionStore({
      running: {
        commit: "8e553ac400000000000000000000000000000000",
        shortCommit: "8e553ac",
        channel: "nightly",
        builtAt: "2026-12-07T03:19:00Z",
      },
      fetchImpl: async () =>
        jsonResponse({
          commit: "3aaaf1a367ffbcca143b21259acb17186612971a",
          shortCommit: "3aaaf1a",
          channel: "nightly",
          builtAt: "2026-12-10T15:00:00Z",
        }),
    });

    await checkHostedWebUpdate();
    const snap = getHostedVersionSnapshot();
    expect(snap.updateAvailable).toBe(true);
    expect(snap.latest?.shortCommit).toBe("3aaaf1a");
    resetHostedVersionStore();
  });
});
