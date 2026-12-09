// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fromBase64Url, toBase64Url } from "@goat/pen-protocol/client/bytes";
import { generateEd25519, generateX25519, KEY_LENGTH } from "@goat/pen-protocol/client/crypto";
import { encodePayloadLine, MAX_ASSERTION_PAYLOAD, MAX_PAYLOAD } from "@goat/pen-protocol/client/noise";
import type { TunnelSocketLike } from "@goat/pen-protocol/client/tunnel-client";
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
  signOutHostedAuth,
  startHostedProviderSignIn,
  type HostedAuthSession,
} from "./hostedAuth.ts";
import { buildHostedNoiseSessionPayload, HostedPenTransport } from "./hostedPenTransport.ts";
import {
  __resetHostedWorkspaceStoreForTests,
  extractAndStripPairingFragment,
  getHostedWorkspaceSnapshot,
} from "./hostedRuntime.ts";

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
    expect(navigated[0]).toContain("https://auth.trygoat.ai/v1/oauth/google/web-start?return_to=");

    signOutHostedAuth();
    expect(getHostedAuthSnapshot().status).toBe("unauthenticated");
    expect(getHostedAuthSnapshot().session).toBeNull();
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

    __resetHostedAuthStoreForTests({ fetchImpl: fetchMock, random: deterministicRandom(23) });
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
});
