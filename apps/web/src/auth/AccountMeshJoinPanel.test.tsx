// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { CloudAuthGate, shouldShowCloudAuthGate, type CloudAuthGateProps } from "./CloudAuthGate.tsx";
import {
  __resetCloudAccountStoreForTests,
  buildFakeAccountSnapshot,
  cancelCloudMeshJoin,
  parseCloudAccountStatus,
} from "./cloudAccountClient.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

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
    const cancelBtn = container.querySelector("[data-mesh-join-cancel]") as HTMLButtonElement;
    expect(cancelBtn).not.toBeNull();
    act(() => {
      cancelBtn.click();
    });
  });
});
