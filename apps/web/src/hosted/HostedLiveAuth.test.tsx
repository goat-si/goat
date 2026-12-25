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

function makeFakeHostNoisePub(): string {
  return toBase64Url(generateX25519(deterministicRandom(77)).publicKey);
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
    const hostNoisePub = makeFakeHostNoisePub();
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input.toString();
      expect(url).toBe("https://auth.trygoat.ai/v1/web/session/exchange");
      expect(init?.method).toBe("POST");
      expect(init?.cache).toBe("no-store");
      seenBodies.push(JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>);
      return jsonResponse({
        account: {
          accountId: "acct_owner_live",
          email: "jun@lidgeai.com",
          name: "Jun Kim",
          tier: "ultra",
          browserWorkspace: true,
          relayAllowed: true,
          maxHosts: 100,
        },
        entitlement: "eyJhbGciOiJFZERTQSJ9.payload.sig",
        entitlementExpiresAt: Date.now() + 3600_000,
        assertion: {
          body: "eyJ2IjoxLCJpc3MiOiJodHRwczovL2F1dGgudHJ5Z29hdC5haSJ9",
          sig: "c2lnbmF0dXJlLWJ5dGVzLWhlcmU",
          kid: "amuf2g3k", // must be stripped on client before sending to Go strictjson
        },
        relayUrl: "https://158-180-76-7.sslip.io",
        hosts: [
          { nodeId: STUDIO_NODE_ID, name: "mac-studio", noisePub: hostNoisePub, signPub: hostNoisePub, deviceKind: "host" },
          { nodeId: MBP_HUB_NODE_ID, name: "mbp-hub", noisePub: hostNoisePub, signPub: hostNoisePub, deviceKind: "host" },
        ],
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
    const hostNoisePub = makeFakeHostNoisePub();
    const fetchMock = vi.fn(async () =>
      jsonResponse({
        account: {
          accountId: "acct_owner_live",
          email: "jun@lidgeai.com",
          name: "Jun Kim",
          tier: "ultra",
          browserWorkspace: true,
          relayAllowed: true,
          maxHosts: 100,
        },
        entitlement: "eyJhbGciOiJFZERTQSJ9.payload.sig",
        entitlementExpiresAt: Date.now() + 3600_000,
        assertion: { body: "Ym9keQ", sig: "c2ln" },
        relayUrl: "https://158-180-76-7.sslip.io",
        hosts: [
          { nodeId: STUDIO_NODE_ID, name: "mac-studio", noisePub: hostNoisePub, signPub: hostNoisePub, deviceKind: "host" },
          { nodeId: MBP_HUB_NODE_ID, name: "mbp-hub", noisePub: hostNoisePub, signPub: hostNoisePub, deviceKind: "host" },
        ],
      }),
    );

    __resetHostedAuthStoreForTests({
      fetchImpl: fetchMock,
      random: deterministicRandom(19),
      navigate: (u) => navigated.push(u),
    });

    // The real flow: this tab starts sign-in, then the OAuth redirect lands back here with #web_auth.
    startHostedProviderSignIn("google");
    const promise = bootstrapHostedAuthIfNeeded({
      hostedOrigin: true,
      loc: { hash: "#web_auth=g2w_valid_exchange_code_1234", pathname: "/", search: "" },
      hist: { replaceState: () => undefined },
    });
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
    const hostNoisePub = makeFakeHostNoisePub();
    const fetchMock = vi.fn(async () =>
      jsonResponse({
        account: { accountId: "acct_owner_live", email: "o@example.com", name: "O", tier: "ultra", browserWorkspace: true, relayAllowed: true, maxHosts: 100 },
        entitlement: "eyJhbGciOiJFZERTQSJ9.payload.sig",
        entitlementExpiresAt: Date.now() + 3600_000,
        assertion: { body: "Ym9keQ", sig: "c2ln" },
        relayUrl: "https://158-180-76-7.sslip.io",
        hosts: [{ nodeId: MBP_HUB_NODE_ID, name: "mbp-hub", noisePub: hostNoisePub, signPub: hostNoisePub, deviceKind: "host" }],
      }),
    );
    const boot = (code: string) => {
      const replaceState = vi.fn();
      const result = bootstrapHostedAuthIfNeeded({
        hostedOrigin: true,
        loc: { hash: `#web_auth=${code}`, pathname: "/", search: "" },
        hist: { replaceState },
      });
      // The one-shot code is scrubbed from history whether it is accepted or refused.
      expect(replaceState).toHaveBeenCalledWith(null, "", "/");
      return result;
    };

    // 1. An attacker-crafted link: no sign-in was started in this tab.
    __resetHostedAuthStoreForTests({ fetchImpl: fetchMock, random: deterministicRandom(29), navigate: () => undefined });
    await boot("g2w_attacker_code_1234567890");
    expect(fetchMock).not.toHaveBeenCalled();
    expect(getHostedAuthSnapshot().status).toBe("unauthenticated");
    expect(getHostedAuthSnapshot().session).toBeNull();
    expect(getHostedAuthSnapshot().error).not.toBeNull();
    expect(getHostedWorkspaceSnapshot().active).toBe(false);

    // 2. A start older than the sign-in window is refused and consumed.
    __resetHostedAuthStoreForTests({ fetchImpl: fetchMock, random: deterministicRandom(29), navigate: () => undefined });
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
    __resetHostedAuthStoreForTests({ fetchImpl: fetchMock, random: deterministicRandom(29), navigate: () => undefined });
    startHostedProviderSignIn("google");
    await boot("g2w_valid_exchange_code_1234");
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(getHostedAuthSnapshot().status).toBe("authenticated");
    expect(window.sessionStorage.length).toBe(0);
    expect(window.localStorage.length).toBe(0);

    // 4. Replaying another code in the same tab without a new start is refused.
    __resetHostedAuthStoreForTests({ fetchImpl: fetchMock, random: deterministicRandom(29), navigate: () => undefined });
    await boot("g2w_replayed_code_123456789");
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(getHostedAuthSnapshot().status).toBe("unauthenticated");
  });

  it("drops an in-flight exchange when the user signs out first (no session resurrection)", async () => {
    const hostNoisePub = makeFakeHostNoisePub();
    let resolveFetch: (res: Response) => void = () => undefined;
    const fetchMock = vi.fn(
      () =>
        new Promise<Response>((resolve) => {
          resolveFetch = resolve;
        }),
    );
    __resetHostedAuthStoreForTests({ fetchImpl: fetchMock, random: deterministicRandom(31), navigate: () => undefined });
    startHostedProviderSignIn("google");
    const pending = bootstrapHostedAuthIfNeeded({
      hostedOrigin: true,
      loc: { hash: "#web_auth=g2w_inflight_code_123456789", pathname: "/", search: "" },
      hist: { replaceState: () => undefined },
    });
    expect(getHostedAuthSnapshot().status).toBe("loading");
    // The request follows the key crypto's chunk.
    await vi.waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(1));

    signOutHostedAuth();
    expect(getHostedAuthSnapshot().status).toBe("unauthenticated");

    resolveFetch(
      jsonResponse({
        account: { accountId: "acct_owner_live", email: "o@example.com", name: "O", tier: "ultra", browserWorkspace: true, relayAllowed: true, maxHosts: 100 },
        entitlement: "eyJhbGciOiJFZERTQSJ9.payload.sig",
        entitlementExpiresAt: Date.now() + 3600_000,
        assertion: { body: "Ym9keQ", sig: "c2ln" },
        relayUrl: "https://158-180-76-7.sslip.io",
        hosts: [{ nodeId: MBP_HUB_NODE_ID, name: "mbp-hub", noisePub: hostNoisePub, signPub: hostNoisePub, deviceKind: "host" }],
      }),
    );
    await expect(pending).resolves.toBeNull();
    expect(getHostedAuthSnapshot().status).toBe("unauthenticated");
    expect(getHostedAuthSnapshot().session).toBeNull();
    expect(getHostedAuthSnapshot().error).toBeNull();
    expect(getHostedWorkspaceSnapshot().active).toBe(false);
  });

  it("transitions to tier_gated when browserWorkspace is false", async () => {
    const fetchMock = vi.fn(async () =>
      jsonResponse({
        account: {
          accountId: "acct_pro_1",
          email: "pro@example.com",
          name: "Pro User",
          tier: "pro",
          browserWorkspace: false,
          relayAllowed: true,
          maxHosts: 15,
        },
        entitlement: "eyJhbGciOiJFZERTQSJ9.payload.sig",
        entitlementExpiresAt: Date.now() + 3600_000,
        assertion: { body: "Ym9keQ", sig: "c2ln" },
        relayUrl: "https://158-180-76-7.sslip.io",
        hosts: [],
      }),
    );

    __resetHostedAuthStoreForTests({ fetchImpl: fetchMock, random: deterministicRandom(23), navigate: () => undefined });
    startHostedProviderSignIn("google");
    await bootstrapHostedAuthIfNeeded({
      hostedOrigin: true,
      loc: { hash: "#web_auth=g2w_tier_gated_code_123456", pathname: "/", search: "" },
      hist: { replaceState: () => undefined },
    });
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
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    act(() => {
      root.render(
        <CloudAuthGate
          forceVisible
          hideLocalSkip
          snapshotOverride={hostedSnap}
          onHostedSignIn={onHostedSignIn}
        />,
      );
    });

    expect(container.querySelector("[data-goat-emblem]")).not.toBeNull();
    expect(container.querySelector("[data-auth-gate-skip-local]")).toBeNull();
    expect(container.querySelector("[data-auth-gate-skip-caption]")).toBeNull();
    const googleBtn = container.querySelector<HTMLButtonElement>("[data-auth-gate-google]");
    expect(googleBtn).not.toBeNull();
    act(() => {
      googleBtn?.click();
    });
    expect(onHostedSignIn).toHaveBeenCalledWith("google");
  });
});

describe("M6-LIVE Noise_IK assertion framing, HostedPenTransport, and CSP allowlist", () => {
  it("enforces 256B cap without assertion and allows up to 2048B with same-account login.Assertion", () => {
    // Non-assertion payload keeps strict 256B cap.
    expect(() => encodePayloadLine({ v: 1, stream: "service", name: "a".repeat(MAX_PAYLOAD) })).toThrow(
      /256 bytes/,
    );

    // Same-account assertion payload (~760 bytes) succeeds cleanly and carries strictly { body, sig }.
    const session: HostedAuthSession = {
      account: {
        accountId: "acct_1",
        email: "jun@lidgeai.com",
        name: "Jun",
        tier: "ultra",
        browserWorkspace: true,
        relayAllowed: true,
        maxHosts: 100,
      },
      entitlement: "jwt-token",
      entitlementExpiresAt: Date.now() + 60_000,
      assertion: { body: "A".repeat(600), sig: "B".repeat(86) },
      relayUrl: "https://158-180-76-7.sslip.io",
      hosts: [],
      localSign: generateEd25519(deterministicRandom(3)),
      localNoise: generateX25519(deterministicRandom(5)),
    };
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

    // Over 2048 bytes is still rejected.
    expect(() =>
      encodePayloadLine({
        v: 1,
        stream: "service",
        name: "goat2",
        assertion: { body: "A".repeat(MAX_ASSERTION_PAYLOAD), sig: "B".repeat(86) },
      }),
    ).toThrow(/2048 bytes/);
  });

  it("dials POST /v2/ws-ticket and opens /v2/tunnel/<nodeId> with pen-ticket subprotocol when authenticated", async () => {
    const ticketCalls: Array<{ url: string; auth: string | null; body: string }> = [];
    const dialCalls: Array<{ url: string; protocols: ReadonlyArray<string> }> = [];
    const fetchMock = vi.fn(async (input: string, init?: RequestInit) => {
      const headers = new Headers(init?.headers);
      ticketCalls.push({
        url: input,
        auth: headers.get("Authorization"),
        body: String(init?.body ?? ""),
      });
      return jsonResponse({
        ticket: "tick_0123456789abcdef01234567",
        expiresAtMs: Date.now() + 30_000,
        tunnelPath: `/v2/tunnel/${MBP_HUB_NODE_ID}`,
      });
    });

    const fakeSocket: TunnelSocketLike = {
      readyState: 1,
      binaryType: "arraybuffer",
      bufferedAmount: 0,
      extensions: "",
      protocol: "pen-v2",
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      send: () => undefined,
      close: () => undefined,
    };

    const hostNoisePub = makeFakeHostNoisePub();
    const session: HostedAuthSession = {
      account: {
        accountId: "acct_1",
        email: "jun@lidgeai.com",
        name: "Jun",
        tier: "ultra",
        browserWorkspace: true,
        relayAllowed: true,
        maxHosts: 100,
      },
      entitlement: "ent_jwt_live_token",
      entitlementExpiresAt: Date.now() + 3600_000,
      assertion: { body: "Ym9keQ", sig: "c2ln" },
      relayUrl: "https://158-180-76-7.sslip.io",
      hosts: [
        { nodeId: MBP_HUB_NODE_ID, name: "mbp-hub", noisePub: hostNoisePub, signPub: hostNoisePub, deviceKind: "host" },
      ],
      localSign: generateEd25519(deterministicRandom(31)),
      localNoise: generateX25519(deterministicRandom(37)),
    };

    __resetHostedAuthStoreForTests({
      bootstrapped: true,
      snapshot: { status: "authenticated", session, activeNodeId: MBP_HUB_NODE_ID, error: null },
    });

    const transport = new HostedPenTransport({
      fetch: fetchMock,
      factory: (url, protocols) => {
        dialCalls.push({ url, protocols: [...protocols] });
        return fakeSocket;
      },
      random: deterministicRandom(41),
    });

    await new Promise((r) => setTimeout(r, 0));

    expect(ticketCalls).toEqual([
      {
        url: "https://158-180-76-7.sslip.io/v2/ws-ticket",
        auth: "Bearer ent_jwt_live_token",
        body: JSON.stringify({ nodeId: MBP_HUB_NODE_ID }),
      },
    ]);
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
    const hostNoisePub = makeFakeHostNoisePub();
    const now = 1_700_000_000_000;
    const makeSession = (expiresAt: number, hosts: HostedAuthSession["hosts"]): HostedAuthSession => ({
      account: {
        accountId: "acct_1",
        email: "owner@trygoat.ai",
        name: "Owner",
        tier: "ultra",
        browserWorkspace: true,
        relayAllowed: true,
        maxHosts: 100,
      },
      entitlement: "ent_jwt_live_token",
      entitlementExpiresAt: expiresAt,
      assertion: { body: "Ym9keQ", sig: "c2ln" },
      relayUrl: "https://158-180-76-7.sslip.io",
      hosts,
      localSign: generateEd25519(deterministicRandom(31)),
      localNoise: generateX25519(deterministicRandom(37)),
    });

    // 1. Expired entitlement -> immediate session_revoked without calling fetch.
    const expiredFetch = vi.fn();
    const refusals: string[] = [];
    const expiredSession = makeSession(now - 1_000, [
      { nodeId: MBP_HUB_NODE_ID, name: "mbp-hub", noisePub: hostNoisePub, signPub: hostNoisePub, deviceKind: "host" },
    ]);
    __resetHostedAuthStoreForTests({
      bootstrapped: true,
      snapshot: { status: "authenticated", session: expiredSession, activeNodeId: MBP_HUB_NODE_ID, error: null },
    });
    syncHostedLiveWorkspace({
      active: true,
      gate: "ready",
      path: "reconnecting",
      activeNodeId: MBP_HUB_NODE_ID,
      hosts: [
        { nodeId: MBP_HUB_NODE_ID, name: "mbp-hub", role: "home", os: "GOAT 2 Host", online: true, lastSeenLabel: "Now", runningThreads: 0, pendingApprovals: 0 },
      ],
    });
    const expiredTransport = new HostedPenTransport({
      fetch: expiredFetch,
      clock: { now: () => now, setTimer: () => ({ cancel: () => undefined }) },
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
    const twoHosts = [
      { nodeId: MBP_HUB_NODE_ID, name: "mbp-hub", noisePub: hostNoisePub, signPub: hostNoisePub, deviceKind: "host" },
      { nodeId: STUDIO_NODE_ID, name: "mac-studio", noisePub: hostNoisePub, signPub: hostNoisePub, deviceKind: "host" },
    ];
    const activeSession = makeSession(now + 3600_000, twoHosts);
    __resetHostedAuthStoreForTests({
      bootstrapped: true,
      snapshot: { status: "authenticated", session: activeSession, activeNodeId: MBP_HUB_NODE_ID, error: null },
    });
    syncHostedLiveWorkspace({
      active: true,
      gate: "ready",
      path: "reconnecting",
      activeNodeId: MBP_HUB_NODE_ID,
      hosts: [
        { nodeId: MBP_HUB_NODE_ID, name: "mbp-hub", role: "home", os: "GOAT 2 Host", online: true, lastSeenLabel: "Now", runningThreads: 0, pendingApprovals: 0 },
        { nodeId: STUDIO_NODE_ID, name: "mac-studio", role: "child", os: "GOAT 2 Host", online: true, lastSeenLabel: "Now", runningThreads: 0, pendingApprovals: 0 },
      ],
    });
    const fetchTicket = vi.fn(async (input: string) =>
      jsonResponse({
        ticket: "tick_0123456789abcdef01234567",
        expiresAtMs: now + 30_000,
        tunnelPath: input.includes("ws-ticket") ? `/v2/tunnel/${getHostedAuthSnapshot().activeNodeId}` : "/v2/tunnel/x",
      }),
    );
    const makeOffline4404Socket = (): TunnelSocketLike => {
      const listeners = new Map<string, Array<(ev: unknown) => void>>();
      const sock: TunnelSocketLike = {
        readyState: 0,
        binaryType: "arraybuffer",
        bufferedAmount: 0,
        extensions: "",
        protocol: "pen-v2",
        addEventListener: ((type: string, fn: (ev: unknown) => void) => {
          const arr = listeners.get(type) ?? [];
          arr.push(fn);
          listeners.set(type, arr);
        }) as TunnelSocketLike["addEventListener"],
        removeEventListener: () => undefined,
        send: () => undefined,
        close: () => undefined,
      };
      queueMicrotask(() => {
        for (const fn of listeners.get("close") ?? []) fn({ code: 4404 });
      });
      return sock;
    };

    const transport = new HostedPenTransport({
      fetch: fetchTicket,
      factory: () => makeOffline4404Socket(),
      clock: { now: () => now, setTimer: () => ({ cancel: () => undefined }) },
      random: deterministicRandom(43),
    });
    await vi.waitFor(() => {
      expect(getHostedWorkspaceSnapshot().path).toBe("offline");
    });

    let wsSnap = getHostedWorkspaceSnapshot();
    expect(wsSnap.gate).toBe("ready");
    expect(wsSnap.path).toBe("offline");
    expect(wsSnap.hosts.find((h) => h.nodeId === MBP_HUB_NODE_ID)?.online).toBe(false);
    expect(wsSnap.hosts.find((h) => h.nodeId === STUDIO_NODE_ID)?.online).toBe(true);

    // 3. Switching to second host which also fails with 4404 -> transitions to all_offline; forceReconnect resets all hosts to online: true.
    selectHostedAuthNode(STUDIO_NODE_ID);
    await vi.waitFor(() => {
      expect(getHostedWorkspaceSnapshot().gate).toBe("all_offline");
    });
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
    const hostNoisePub = makeFakeHostNoisePub();
    const now = 1_700_000_000_000;
    const revoked: string[] = [];
    vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:https://nightly.app.trygoat.ai/4404-blob");
    vi.spyOn(URL, "revokeObjectURL").mockImplementation((url: string) => {
      revoked.push(url);
    });
    setHostedHttpSource(
      () =>
        (async () =>
          new Response(new Uint8Array([1, 2, 3]), {
            status: 200,
            headers: { "Content-Type": "image/png" },
          })) as unknown as typeof fetch,
    );
    expect(await fetchHostedAssetBlobUrl("/api/assets/t1/icon.png")).toBe("blob:https://nightly.app.trygoat.ai/4404-blob");

    const closeSpy = vi.fn();
    let attempt = 0;
    const session: HostedAuthSession = {
      account: {
        accountId: "acct_1",
        email: "owner@trygoat.ai",
        name: "Owner",
        tier: "ultra",
        browserWorkspace: true,
        relayAllowed: true,
        maxHosts: 100,
      },
      entitlement: "ent_jwt_live_token",
      entitlementExpiresAt: now + 3600_000,
      assertion: { body: "Ym9keQ", sig: "c2ln" },
      relayUrl: "https://158-180-76-7.sslip.io",
      hosts: [
        { nodeId: MBP_HUB_NODE_ID, name: "mbp-hub", noisePub: hostNoisePub, signPub: hostNoisePub, deviceKind: "host" },
      ],
      localSign: generateEd25519(deterministicRandom(71)),
      localNoise: generateX25519(deterministicRandom(73)),
    };
    __resetHostedAuthStoreForTests({
      bootstrapped: true,
      snapshot: { status: "authenticated", session, activeNodeId: MBP_HUB_NODE_ID, error: null },
    });
    syncHostedLiveWorkspace({
      active: true,
      gate: "ready",
      path: "reconnecting",
      activeNodeId: MBP_HUB_NODE_ID,
      hosts: [
        { nodeId: MBP_HUB_NODE_ID, name: "mbp-hub", role: "home", os: "GOAT 2 Host", online: true, lastSeenLabel: "Now", runningThreads: 0, pendingApprovals: 0 },
      ],
    });
    const transport = new HostedPenTransport({
      fetch: vi.fn(async () =>
        jsonResponse({
          ticket: "tick_0123456789abcdef01234567",
          expiresAtMs: now + 30_000,
          tunnelPath: `/v2/tunnel/${MBP_HUB_NODE_ID}`,
        }),
      ),
      factory: () => {
        attempt += 1;
        const listeners = new Map<string, Array<(ev: unknown) => void>>();
        const sock: TunnelSocketLike = {
          readyState: 1,
          binaryType: "arraybuffer",
          bufferedAmount: 0,
          extensions: "",
          protocol: "pen-v2",
          addEventListener: ((type: string, fn: (ev: unknown) => void) => {
            const arr = listeners.get(type) ?? [];
            arr.push(fn);
            listeners.set(type, arr);
          }) as TunnelSocketLike["addEventListener"],
          removeEventListener: () => undefined,
          send: () => undefined,
          close: closeSpy,
        };
        queueMicrotask(() => {
          // Open tunnel socket, then fail Noise handshake while socket is still open so teardownActiveDial
          // must actively close the open tunnel socket and revoke hosted asset blobs.
          for (const fn of listeners.get("open") ?? []) fn({});
          queueMicrotask(() => {
            for (const fn of listeners.get("message") ?? []) fn({ data: new Uint8Array([0xff, 0xff, 0xff]).buffer });
          });
        });
        return sock;
      },
      clock: { now: () => now, setTimer: () => ({ cancel: () => undefined }) },
      random: deterministicRandom(79),
    });

    // Wait for first openSession failure: open tunnel socket must be closed and blob revoked.
    await vi.waitFor(() => {
      expect(closeSpy).toHaveBeenCalledTimes(1);
    });
    expect(attempt).toBe(1);
    expect(revoked).toContain("blob:https://nightly.app.trygoat.ai/4404-blob");

    // Second openSession failure closes socket #2 as well.
    transport.forceReconnect();
    await vi.waitFor(() => {
      expect(closeSpy).toHaveBeenCalledTimes(2);
    });
    expect(attempt).toBe(2);
    transport.close();
    setHostedHttpSource(null);
    clearHostedAssetBlobs();
  });

  it("preserves synchronous session_revoked when bootstrapHostedAuthIfNeeded exchanges an already-expired entitlement", async () => {
    const hostNoisePub = makeFakeHostNoisePub();
    const expiredMs = Date.now() - 60_000;
    const replaceState = vi.fn();
    const fetchMock = vi.fn(async () =>
      jsonResponse({
        account: {
          accountId: "acct_expired",
          email: "owner@trygoat.ai",
          name: "Owner",
          tier: "ultra",
          browserWorkspace: true,
          relayAllowed: true,
          maxHosts: 100,
        },
        entitlement: "ent_jwt_expired",
        entitlementExpiresAt: expiredMs,
        assertion: { body: "Ym9keQ", sig: "c2ln" },
        relayUrl: "https://158-180-76-7.sslip.io",
        hosts: [
          { nodeId: MBP_HUB_NODE_ID, name: "mbp-hub", noisePub: hostNoisePub, signPub: hostNoisePub, deviceKind: "host" },
        ],
      }),
    );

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

    await bootstrapHostedAuthIfNeeded({
      hostedOrigin: true,
      loc: {
        pathname: "/",
        search: "",
        hash: "#web_auth=wa_expired_1234567890",
      },
      hist: { replaceState },
    });

    expect(getHostedWorkspaceSnapshot().gate).toBe("session_revoked");
    expect(getHostedWorkspaceSnapshot().path).toBe("offline");
    controller.dispose();
  });

  it("isolates HostClient instances across hosted host switches via createHostedSessionController", () => {
    const hostNoisePub = makeFakeHostNoisePub();
    const session: HostedAuthSession = {
      account: {
        accountId: "acct_1",
        email: "owner@trygoat.ai",
        name: "Owner",
        tier: "ultra",
        browserWorkspace: true,
        relayAllowed: true,
        maxHosts: 100,
      },
      entitlement: "ent_jwt",
      entitlementExpiresAt: Date.now() + 3600_000,
      assertion: { body: "Ym9keQ", sig: "c2ln" },
      relayUrl: "https://158-180-76-7.sslip.io",
      hosts: [
        { nodeId: MBP_HUB_NODE_ID, name: "mbp-hub", noisePub: hostNoisePub, signPub: hostNoisePub, deviceKind: "host" },
        { nodeId: STUDIO_NODE_ID, name: "mac-studio", noisePub: hostNoisePub, signPub: hostNoisePub, deviceKind: "host" },
      ],
      localSign: generateEd25519(deterministicRandom(51)),
      localNoise: generateX25519(deterministicRandom(53)),
    };
    __resetHostedAuthStoreForTests({
      bootstrapped: true,
      snapshot: { status: "authenticated", session, activeNodeId: MBP_HUB_NODE_ID, error: null },
    });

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
