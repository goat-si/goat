// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { parseTempWebQrUri, TEMP_WEB_SESSION_SCOPE } from "@goat2/shared/qrApproval";
import { setWebLocaleForTest } from "../i18n/index.ts";
import {
  __resetHostedAuthStoreForTests,
  getHostedAuthSnapshot,
  signOutHostedAuth,
  type TempWebGrantWire,
} from "./hostedAuth.ts";
import { buildHostedNoiseSessionPayload } from "./hostedPenTransport.ts";
import {
  buildFakeHostedQrSnapshot,
  getHostedQrLoginSnapshot,
  hostedQrAuthStore,
  isHostedQrLoginEnabled,
  startHostedQrLogin,
  wipeEphemeralKeys,
} from "./hostedQrAuth.ts";
import { HostedQrLoginPanel } from "./HostedQrLoginPanel.tsx";
import { HostedTempSessionBanner } from "./HostedTempSessionBanner.tsx";
import { __resetHostedWorkspaceStoreForTests } from "./hostedRuntime.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

function deterministicRandom(seed: number): (length: number) => Uint8Array {
  let state = seed & 0xff;
  return (length: number): Uint8Array => {
    const out = new Uint8Array(length);
    for (let i = 0; i < length; i += 1) {
      state = (state * 31 + 17) & 0xff;
      out[i] = state || 1;
    }
    return out;
  };
}

function fakeSign(_priv: Uint8Array, _msg: Uint8Array): Promise<Uint8Array> {
  return Promise.resolve(new Uint8Array(64).fill(9));
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-12-12T00:00:00.000Z"));
  setWebLocaleForTest("en");
  __resetHostedAuthStoreForTests();
  __resetHostedWorkspaceStoreForTests();
  hostedQrAuthStore.__resetForTests({ enabled: true });
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  hostedQrAuthStore.__resetForTests();
  __resetHostedAuthStoreForTests();
  __resetHostedWorkspaceStoreForTests();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("hostedQrAuth (Scenario 2 ephemeral temporary web QR login)", () => {
  it("enforces strict HTTPS origin allowlist fail-closed with zero network calls", async () => {
    const fetchMock = vi.fn();
    for (const badOrigin of [
      "https://app.trygoat.ai.evil.com",
      "http://app.trygoat.ai",
      "javascript:alert(1)",
      "https://evil.example",
    ]) {
      const snap = await startHostedQrLogin({
        origin: badOrigin,
        fetchImpl: fetchMock as unknown as typeof fetch,
        random: deterministicRandom(7),
        signImpl: fakeSign,
      });
      expect(snap.phase).toBe("error");
      expect(snap.qrUri).toBeNull();
      expect(fetchMock).not.toHaveBeenCalled();
    }
  });

  it("maintains strict memory-only invariant (0 localStorage/sessionStorage/cookie writes), embeds zero numberMatch in QR, and emits tempWebGrant without assertion", async () => {
    const localSetSpy = vi.spyOn(Storage.prototype, "setItem");
    const cookieBefore = document.cookie;

    let capturedStartBody: Record<string, unknown> | null = null;
    let pollCount = 0;

    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      const body = typeof init?.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : {};
      if (url.endsWith("/v1/web/qr/start")) {
        capturedStartBody = body;
        return new Response(
          JSON.stringify({
            qrSessionId: "qrSessionDemo000000001",
            nonce: body.nonce,
            numberMatch: "73",
            expiresAtMs: Date.now() + 60_000,
            origin: "https://app.trygoat.ai",
          }),
          { status: 200 },
        );
      }
      if (url.endsWith("/v1/web/qr/poll")) {
        pollCount += 1;
        if (pollCount === 1) {
          return new Response(JSON.stringify({ status: "pending" }), { status: 428 });
        }
        const grant: TempWebGrantWire = {
          v: 1,
          grantId: "grt_temp_001",
          accountId: "acct_demo_001",
          meshId: "mmmmmmmmmmmmmmmmmmmmmmmmmm",
          targetNodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
          sessionId: "ses_temp_001",
          nonce: String(capturedStartBody?.nonce ?? ""),
          origin: "https://app.trygoat.ai",
          webSignPub: String(capturedStartBody?.webSignPub ?? ""),
          webNoisePub: String(capturedStartBody?.webNoisePub ?? ""),
          scope: TEMP_WEB_SESSION_SCOPE,
          issuedAtMs: Date.now(),
          expiresAtMs: Date.now() + 2 * 60 * 60 * 1000,
          idleTimeoutMs: 30 * 60 * 1000,
          approverPhoneId: "pppppppppppppppppppppppppp",
          approverSignPub: "DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD",
          browserLabel: "Chrome on macOS",
          sig: "EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE",
        };
        return new Response(
          JSON.stringify({
            status: "approved",
            grant,
            entitlement: "eyJhbGciOiJFZERTQSJ9.demo.sig",
            relayUrl: "https://158-180-76-7.sslip.io",
            hosts: [
              {
                nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                name: "mbp-hub",
                noisePub: "FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF",
                signPub: "",
                deviceKind: "host",
              },
            ],
          }),
          { status: 200 },
        );
      }
      return new Response("not found", { status: 404 });
    });

    const started = await startHostedQrLogin({
      origin: "https://app.trygoat.ai",
      fetchImpl: fetchMock as unknown as typeof fetch,
      random: deterministicRandom(11),
      signImpl: fakeSign,
    });

    expect(started.phase).toBe("pending");
    expect(started.numberMatch).toBe("73");
    expect(started.qrUri).not.toBeNull();
    // T1/T3: QR URI MUST NEVER contain numberMatch or secret parameters.
    const qrUri = started.qrUri ?? "";
    expect(qrUri.startsWith("goat2-approve:web/v1?")).toBe(true);
    expect(qrUri).not.toContain("73");
    expect(qrUri.toLowerCase()).not.toContain("numbermatch");

    const parsedQr = parseTempWebQrUri(qrUri, Date.now());
    expect(parsedQr.ok).toBe(true);

    // Advance to second poll -> approved.
    await vi.advanceTimersByTimeAsync(2_100);

    const authSnap = getHostedAuthSnapshot();
    expect(authSnap.status).toBe("authenticated");
    expect(authSnap.session?.mode).toBe("temporary_web_session");
    expect(authSnap.session?.assertion).toBeUndefined();
    expect(authSnap.session?.tempWebGrant?.grantId).toBe("grt_temp_001");

    // Noise_IK payload MUST carry tempWebGrant and NEVER an owner assertion.
    const session = authSnap.session;
    expect(session).not.toBeNull();
    if (session) {
      const noisePayload = buildHostedNoiseSessionPayload(session);
      expect(noisePayload).toEqual({
        v: 1,
        stream: "service",
        name: "goat2",
        tempWebGrant: session.tempWebGrant,
      });
      expect("assertion" in noisePayload).toBe(false);
    }

    // Memory-only invariant: zero browser storage or cookie writes.
    expect(localSetSpy).not.toHaveBeenCalled();
    expect(document.cookie).toBe(cookieBefore);

    // Sign-out zeroes ephemeral keys best-effort.
    const signPrivRef = authSnap.session?.localSign.privateKey;
    const noisePrivRef = authSnap.session?.localNoise.privateKey;
    signOutHostedAuth();
    expect(signPrivRef?.every((b) => b === 0)).toBe(true);
    expect(noisePrivRef?.every((b) => b === 0)).toBe(true);
  });

  it("wipes ephemeral private keys on 60s expiry, pagehide, and pageshow.persisted (bfcache)", async () => {
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      const body = typeof init?.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : {};
      if (url.endsWith("/v1/web/qr/start")) {
        return new Response(
          JSON.stringify({
            qrSessionId: "qrSessionExpire0000001",
            nonce: body.nonce,
            numberMatch: "19",
            expiresAtMs: Date.now() + 60_000,
            origin: "https://app.trygoat.ai",
          }),
          { status: 200 },
        );
      }
      return new Response(JSON.stringify({ status: "pending" }), { status: 428 });
    });

    await startHostedQrLogin({
      origin: "https://app.trygoat.ai",
      fetchImpl: fetchMock as unknown as typeof fetch,
      random: deterministicRandom(21),
      signImpl: fakeSign,
    });
    const keys1 = hostedQrAuthStore.__getPendingKeyPairsForTests();
    expect(keys1.localSign).not.toBeNull();
    expect(keys1.localNoise).not.toBeNull();
    const signPriv1 = keys1.localSign?.privateKey;
    const noisePriv1 = keys1.localNoise?.privateKey;
    expect(signPriv1?.some((b) => b !== 0)).toBe(true);

    // 60s expiry transitions to expired and zeroes private keys.
    await vi.advanceTimersByTimeAsync(61_000);
    expect(getHostedQrLoginSnapshot().phase).toBe("expired");
    expect(signPriv1?.every((b) => b === 0)).toBe(true);
    expect(noisePriv1?.every((b) => b === 0)).toBe(true);

    // Start again and fire pagehide -> private keys wiped immediately.
    await startHostedQrLogin({
      origin: "https://app.trygoat.ai",
      fetchImpl: fetchMock as unknown as typeof fetch,
      random: deterministicRandom(33),
      signImpl: fakeSign,
    });
    const keys2 = hostedQrAuthStore.__getPendingKeyPairsForTests();
    const signPriv2 = keys2.localSign?.privateKey;
    const noisePriv2 = keys2.localNoise?.privateKey;
    window.dispatchEvent(new Event("pagehide"));
    expect(signPriv2?.every((b) => b === 0)).toBe(true);
    expect(noisePriv2?.every((b) => b === 0)).toBe(true);
    expect(getHostedQrLoginSnapshot().phase).toBe("idle");

    // Start again and fire pageshow with persisted=true (bfcache restore) -> wiped immediately.
    await startHostedQrLogin({
      origin: "https://app.trygoat.ai",
      fetchImpl: fetchMock as unknown as typeof fetch,
      random: deterministicRandom(45),
      signImpl: fakeSign,
    });
    const keys3 = hostedQrAuthStore.__getPendingKeyPairsForTests();
    const signPriv3 = keys3.localSign?.privateKey;
    const bfcacheEvent = new Event("pageshow");
    Object.defineProperty(bfcacheEvent, "persisted", { value: true });
    window.dispatchEvent(bfcacheEvent);
    expect(signPriv3?.every((b) => b === 0)).toBe(true);
    expect(getHostedQrLoginSnapshot().phase).toBe("idle");
  });

  it("renders HostedQrLoginPanel and HostedTempSessionBanner cleanly and honors capability gate", () => {
    hostedQrAuthStore.__resetForTests({ enabled: false });
    expect(isHostedQrLoginEnabled()).toBe(false);

    const nowMs = Date.now();
    hostedQrAuthStore.__resetForTests({
      enabled: true,
      snapshot: buildFakeHostedQrSnapshot(nowMs),
    });
    expect(isHostedQrLoginEnabled()).toBe(true);

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    const onBack = vi.fn();
    const onEnd = vi.fn();
    act(() => {
      root.render(
        createElement(
          "div",
          null,
          createElement(HostedQrLoginPanel, { onBack }),
          createElement(HostedTempSessionBanner, {
            expiresAtMs: nowMs + 75 * 60 * 1000,
            nowMs,
            onEndSession: onEnd,
          }),
        ),
      );
    });

    expect(container.querySelector("[data-hosted-qr-number-match]")?.textContent).toBe("47");
    expect(container.querySelector("[data-hosted-qr-origin]")?.textContent).toContain("app.trygoat.ai");
    expect(container.querySelector("[data-hosted-qr-timer]")?.textContent).toContain("1:00");
    expect(container.querySelector("[data-hosted-temp-session-label]")?.textContent).toContain(
      "Temporary read-only session",
    );
    expect(container.querySelector("[data-hosted-temp-session-timer]")?.textContent).toContain("1h 15m");

    act(() => {
      container.querySelector<HTMLButtonElement>("[data-hosted-temp-session-end]")?.click();
      container.querySelector<HTMLButtonElement>("[data-hosted-qr-back]")?.click();
    });
    expect(onEnd).toHaveBeenCalledTimes(1);
    expect(onBack).toHaveBeenCalledTimes(1);
    wipeEphemeralKeys();
  });
});
