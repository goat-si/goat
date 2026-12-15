// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { parseMeshJoinQrUri } from "@goat2/shared/qrApproval";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { CloudAuthGate, prefetchAccountMeshJoinPanel, shouldShowCloudAuthGate, type CloudAuthGateProps } from "./CloudAuthGate.tsx";
import {
  __resetCloudAccountStoreForTests,
  buildFakeAccountSnapshot,
  cancelCloudMeshJoin,
  parseCloudAccountStatus,
  refreshCloudMeshJoinQr,
  useCloudAccountStore,
} from "./cloudAccountClient.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

// The gate loads the mesh join panel as its own chunk; with it fetched, a gate mounted mid-join shows it in its first render.
beforeAll(() => prefetchAccountMeshJoinPanel(), 30_000);

beforeEach(() => {
  __resetCloudAccountStoreForTests();
  setWebLocaleForTest("en");
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  __resetCloudAccountStoreForTests();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function mountGate(props: CloudAuthGateProps = {}): {
  readonly container: HTMLDivElement;
  readonly rerender: (next: CloudAuthGateProps) => void;
} {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  act(() => {
    root.render(<CloudAuthGate {...props} />);
  });
  return {
    container,
    rerender: (next) => {
      act(() => {
        root.render(<CloudAuthGate {...next} />);
      });
    },
  };
}

describe("AccountMeshJoinPanel & CloudAuthGate mesh-join states", () => {
  it("parses meshJoin on anonymous account status and keeps auth gate visible", () => {
    const parsed = parseCloudAccountStatus({
      authenticated: false,
      authGateRequired: true,
      status: "anonymous",
      loginUrl: "https://auth.trygoat.ai",
      providers: { google: "enabled", github: "disabled" },
      account: null,
      earlyAccess: null,
      meshJoin: {
        state: "pending_approval",
        targetMeshId: "mesh_a",
        requestId: "8D65 E213",
        queuedBy: "Mac Studio",
        fingerprint: "8D65 E213 933E 02A1",
      },
    });
    expect(parsed?.meshJoin?.state).toBe("pending_approval");
    expect(parsed?.meshJoin?.queuedBy).toBe("Mac Studio");

    const pendingSnap = buildFakeAccountSnapshot("auth-gate-mesh-pending");
    expect(shouldShowCloudAuthGate(pendingSnap, false)).toBe(true);
  });

  it("renders pending_approval verification code and queuedBy machine in CloudAuthGate", () => {
    const snap = buildFakeAccountSnapshot("auth-gate-mesh-pending");
    const { container } = mountGate({ snapshotOverride: snap });
    expect(container.querySelector('[data-auth-gate-mesh-join="pending_approval"]')).not.toBeNull();
    expect(container.textContent).toContain("Mac Studio");
    expect(container.querySelector("[data-mesh-join-request-id]")?.textContent).toBe("8D65 E213");
    expect(container.querySelector("[data-mesh-join-fingerprint]")?.textContent).toContain("8D65 E213");
  });

  it("draws the approval QR from a pending join in Pen's own shape, which carries no account id", () => {
    // P15-9: Pen's meshJoin (AccountMeshJoinStatus) never holds an account id; the joining account is saved only once
    // the machine is admitted. The URI does not carry it and the phone does not check it.
    const snap = buildFakeAccountSnapshot("auth-gate-mesh-pending-qr");
    expect(snap.data?.meshJoin?.accountId).toBeUndefined();
    const { container } = mountGate({ snapshotOverride: snap });
    const qrUri = container.querySelector("[data-mesh-join-qr-value]")?.getAttribute("data-mesh-join-qr-value") ?? "";
    const parsedQr = parseMeshJoinQrUri(qrUri, snap.nowMs);
    expect(parsedQr.ok).toBe(true);
    expect(container.querySelector("[data-mesh-join-verify-code]")?.textContent).toBe("482 913");
  });

  it("opens locally during a status retry and keeps hosted sign-in gated", () => {
    const snapshotOverride = { ...buildFakeAccountSnapshot("auth-gate-mesh-waiting"), busyAction: "retry" as const };
    const onUnlocked = vi.fn();
    const { container, rerender } = mountGate({ snapshotOverride, onUnlocked });
    const button = container.querySelector<HTMLButtonElement>("[data-mesh-join-use-local]");
    act(() => button?.click());
    expect(onUnlocked).toHaveBeenCalledOnce();
    expect(container.textContent).toContain("Browser sign-in complete");
    rerender({ snapshotOverride, hideLocalSkip: true });
    expect(container.querySelector("[data-mesh-join-use-local]")).toBeNull();
  });

  it("offers a fresh login when Pen has no eligible members to retry in the background", () => {
    const snap = buildFakeAccountSnapshot("auth-gate-mesh-waiting");
    const snapshotOverride = { ...snap, lastLoginProvider: "github" as const, data: { ...snap.data!,
      providers: { ...snap.data!.providers, github: "enabled" as const },
      meshJoin: { ...snap.data!.meshJoin!, requiresSignIn: true } } };
    const onHostedSignIn = vi.fn();
    const { container } = mountGate({ snapshotOverride, onHostedSignIn });
    expect(container.querySelector("[data-mesh-join-retry-signin]")?.textContent).toContain("Sign in again");
    expect(container.querySelector("[data-mesh-join-use-local]")).not.toBeNull();
    expect(container.textContent).not.toContain("continues in the background");
    act(() => container.querySelector<HTMLButtonElement>("[data-mesh-join-retry-signin]")?.click());
    expect(onHostedSignIn).toHaveBeenCalledWith("github");
  });

  it("renders waiting_for_online_member and conflict_non_solo states cleanly", () => {
    const waitingSnap = buildFakeAccountSnapshot("auth-gate-mesh-waiting");
    const { container, rerender } = mountGate({ snapshotOverride: waitingSnap });
    expect(container.querySelector('[data-auth-gate-mesh-join="waiting_for_online_member"]')).not.toBeNull();

    const conflictSnap = buildFakeAccountSnapshot("auth-gate-mesh-conflict");
    rerender({ snapshotOverride: conflictSnap });
    expect(container.querySelector('[data-auth-gate-mesh-join="conflict_non_solo"]')).not.toBeNull();
    expect(container.textContent).toMatch(/paired devices/i);
  });

  it("posts /api/account/join/cancel when cancelCloudMeshJoin is called", async () => {
    const calls: string[] = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      calls.push(url);
      if (url.endsWith("/api/account/join/cancel")) {
        return new Response(JSON.stringify({ cancelled: true }), { status: 200 });
      }
      return new Response(
        JSON.stringify({
          authenticated: false,
          authGateRequired: true,
          status: "anonymous",
          loginUrl: "https://auth.trygoat.ai",
          providers: { google: "enabled", github: "disabled" },
          account: null,
          earlyAccess: null,
        }),
        { status: 200 },
      );
    });

    __resetCloudAccountStoreForTests({
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: fetchMock as unknown as typeof fetch,
    });

    await cancelCloudMeshJoin();
    expect(calls.some((u) => u.endsWith("/api/account/join/cancel"))).toBe(true);
    expect(calls.some((u) => u.endsWith("/api/account/status"))).toBe(true);

    const snap = buildFakeAccountSnapshot("auth-gate-mesh-waiting");
    const { container } = mountGate({ snapshotOverride: snap });
    const cancelBtn = container.querySelector<HTMLButtonElement>("[data-mesh-join-cancel]");
    expect(cancelBtn).not.toBeNull();
    act(() => {
      cancelBtn?.click();
    });
  });

  it("renders Scenario 1 QR URI with zero secrets/verifyCode, separate 6-digit verifyCode plate, and refreshes QR via POST /api/account/join/qr-refresh", async () => {
    const nowMs = 1_797_000_000_000;
    const qrExpiresAt = nowMs + 90_000;
    const challenge1 = "AAAAAAAAAAAAAAAAAAAAAA";
    const challenge2 = "BBBBBBBBBBBBBBBBBBBBBB";
    const pubHash = "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC";
    const qrRequestId = "RRRRRRRRRRRRRRRRRRRRRR";
    const approverNodeId = "approver_node_001";

    const parsed = parseCloudAccountStatus({
      authenticated: false,
      authGateRequired: true,
      status: "anonymous",
      loginUrl: "https://auth.trygoat.ai",
      providers: { google: "enabled", github: "disabled" },
      account: null,
      earlyAccess: null,
      meshJoin: {
        state: "pending_approval",
        targetMeshId: "mesh_demo_001",
        requestId: "8D65 E213",
        qrRequestId,
        qrApproverNodeId: approverNodeId,
        queuedBy: "Mac Studio",
        fingerprint: "8D65 E213 933E 02A1",
        qrChallenge: challenge1,
        qrExpiresAt,
        qrVerifyCode: "482 913",
        devicePubKeyHash: pubHash,
        accountId: "acct_demo_001",
      },
    });
    expect(parsed?.meshJoin?.qrChallenge).toBe(challenge1);
    expect(parsed?.meshJoin?.qrRequestId).toBe(qrRequestId);
    expect(parsed?.meshJoin?.qrApproverNodeId).toBe(approverNodeId);
    expect(parsed?.meshJoin?.qrVerifyCode).toBe("482 913");

    const snap = {
      phase: "ready" as const,
      data: parsed,
      error: null,
      pendingLogin: null,
      loginExpired: false,
      loginError: null,
      busyAction: null,
      nowMs,
      fakeMode: null,
      skippedLocal: false,
    };

    const { container, rerender } = mountGate({ snapshotOverride: snap });
    const qrWrap = container.querySelector<HTMLElement>("[data-mesh-join-qr-value]");
    expect(qrWrap).not.toBeNull();
    const qrUri = qrWrap?.getAttribute("data-mesh-join-qr-value") ?? "";
    expect(qrUri.startsWith("goat2-approve:mesh/v1?")).toBe(true);
    // T1: QR must never embed verifyCode or any secret parameter.
    expect(qrUri).not.toContain("482913");
    expect(qrUri).not.toContain("482");
    expect(qrUri).not.toContain("913");
    expect(qrUri.toLowerCase()).not.toContain("verify");
    expect(qrUri.toLowerCase()).not.toContain("token");
    expect(qrUri.toLowerCase()).not.toContain("assertion");

    const parsedQr = parseMeshJoinQrUri(qrUri, nowMs);
    expect(parsedQr.ok).toBe(true);
    if (parsedQr.ok) {
      expect(parsedQr.payload.joinChallenge).toBe(challenge1);
      expect(parsedQr.payload.requestId).toBe(qrRequestId);
      expect(parsedQr.payload.approverNodeId).toBe(approverNodeId);
      expect(parsedQr.payload.newDevicePubKeyHash).toBe(pubHash);
      expect(parsedQr.payload.targetMeshId).toBe("mesh_demo_001");
    }

    // Independent 6-digit verifyCode plate displayed separately alongside desktop fallback.
    expect(container.querySelector("[data-mesh-join-verify-code]")?.textContent).toBe("482 913");
    expect(container.querySelector("[data-mesh-join-request-id]")?.textContent).toBe("8D65 E213");
    expect(container.querySelector("[data-mesh-join-qr-timer]")?.textContent).toContain("1:30");

    // Expired QR hides the SVG and the expired 6-digit verify code plate, showing expired notice + Refresh QR CTA (P2-PAIR-04).
    rerender({ snapshotOverride: { ...snap, nowMs: qrExpiresAt + 1000 } });
    expect(container.querySelector("[data-mesh-join-qr-value]")).toBeNull();
    expect(container.querySelector("[data-mesh-join-qr-expired]")).not.toBeNull();
    expect(container.querySelector("[data-mesh-join-verify-code-plate]")).toBeNull();
    expect(container.querySelector("[data-mesh-join-verify-code]")).toBeNull();

    // Refresh QR posts to /api/account/join/qr-refresh and rotates qrRequestId without clobbering desktop requestId (P1-PAIR-01).
    const rotatedQrRequestId1 = "QrReqRotated_00000000002";
    const rotatedQrRequestId2 = "QrReqRotated_00000000003";
    const challenge3 = "c".repeat(64);
    const calls: string[] = [];
    let refreshCount = 0;
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      calls.push(url);
      if (url.endsWith("/api/account/join/qr-refresh")) {
        refreshCount += 1;
        // 1st call tests current host payload shape (both desktop requestId + rotated qrRequestId);
        // 2nd call tests legacy host payload shape (only requestId carrying rotated QR request ID).
        const body =
          refreshCount === 1
            ? {
                requestId: "8D65 E213",
                qrRequestId: rotatedQrRequestId1,
                targetMeshId: "mesh_demo_001",
                accountId: "acct_demo_001",
                devicePubKeyHash: pubHash,
                qrApproverNodeId: approverNodeId,
                qrChallenge: challenge2,
                qrExpiresAt: nowMs + 180_000,
                qrVerifyCode: "719 204",
              }
            : {
                requestId: rotatedQrRequestId2,
                targetMeshId: "mesh_demo_001",
                accountId: "acct_demo_001",
                devicePubKeyHash: pubHash,
                qrApproverNodeId: approverNodeId,
                qrChallenge: challenge3,
                qrExpiresAt: nowMs + 240_000,
                qrVerifyCode: "412 889",
              };
        return new Response(JSON.stringify(body), { status: 200 });
      }
      return new Response(JSON.stringify(parsed), { status: 200 });
    });

    __resetCloudAccountStoreForTests({
      snapshot: snap,
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: fetchMock as unknown as typeof fetch,
    });

    let latestChallenge: string | null | undefined;
    let latestVerifyCode: string | null | undefined;
    let latestRequestId: string | null | undefined;
    let latestQrRequestId: string | null | undefined;
    function Probe() {
      const live = useCloudAccountStore(false);
      latestChallenge = live.data?.meshJoin?.qrChallenge;
      latestVerifyCode = live.data?.meshJoin?.qrVerifyCode;
      latestRequestId = live.data?.meshJoin?.requestId;
      latestQrRequestId = live.data?.meshJoin?.qrRequestId;
      return null;
    }
    const probeDiv = document.createElement("div");
    document.body.appendChild(probeDiv);
    const probeRoot = createRoot(probeDiv);
    cleanups.push(() => {
      act(() => probeRoot.unmount());
      probeDiv.remove();
    });
    act(() => {
      probeRoot.render(<Probe />);
    });

    await act(async () => {
      await refreshCloudMeshJoinQr();
    });
    act(() => {
      probeRoot.render(<Probe />);
    });

    expect(calls.some((u) => u.endsWith("/api/account/join/qr-refresh"))).toBe(true);
    expect(latestChallenge).toBe(challenge2);
    expect(latestVerifyCode).toBe("719 204");
    expect(latestRequestId).toBe("8D65 E213");
    expect(latestQrRequestId).toBe(rotatedQrRequestId1);

    await act(async () => {
      await refreshCloudMeshJoinQr();
    });
    act(() => {
      probeRoot.render(<Probe />);
    });
    expect(latestChallenge).toBe(challenge3);
    expect(latestVerifyCode).toBe("412 889");
    expect(latestRequestId).toBe("8D65 E213");
    expect(latestQrRequestId).toBe(rotatedQrRequestId2);
  });

  it("shows 3-step ConnectProgressRail, copies displayed shortCode, offers non-blocking local start while waiting, and shows Ready confirmation when join completes", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });

    // Step 2: pending_approval -> rail at step 2, footer says "Use this computer while waiting", copy copies shortCode.
    const pendingSnap = buildFakeAccountSnapshot("auth-gate-mesh-pending");
    const { container, rerender } = mountGate({ snapshotOverride: pendingSnap });
    expect(container.querySelector('[data-connect-progress-rail="2"]')).not.toBeNull();
    expect(container.querySelector("[data-auth-gate-skip-local]")?.textContent).toBe("Use this computer while waiting");
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-mesh-join-copy]")?.click();
    });
    expect(writeText).toHaveBeenCalledWith("8D65 E213");

    // Step 2: waiting_for_online_member -> non-blocking "Start on this computer" primary button.
    const waitingSnap = buildFakeAccountSnapshot("auth-gate-mesh-waiting");
    rerender({ snapshotOverride: waitingSnap });
    expect(container.querySelector("[data-mesh-join-use-local]")?.textContent).toBe("Start on this computer");

    // Step 3: meshJoinCompleted -> keeps gate visible with Ready confirmation instead of vanishing silently (P1-1).
    const readySnap = {
      ...pendingSnap,
      data: pendingSnap.data
        ? { ...pendingSnap.data, authenticated: true, status: "signed_in" as const, authGateRequired: false, meshJoin: null }
        : null,
      meshJoinCompleted: true,
    };
    expect(shouldShowCloudAuthGate(readySnap, false)).toBe(true);
    rerender({ snapshotOverride: readySnap });
    expect(container.querySelector('[data-connect-progress-rail="3"]')).not.toBeNull();
    expect(container.querySelector("[data-auth-gate-mesh-ready]")).not.toBeNull();
    expect(container.querySelector("[data-auth-gate-continue]")?.textContent).toBe("Start first thread");
  });
});
