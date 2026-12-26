// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { preloadHostedViews } from "../app/hostedGate.tsx";
import { DeferredCloudAuthGate } from "../auth/deferredCloudAuthGate.tsx";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { __resetHostedAuthStoreForTests } from "../hosted/hostedAuth.ts";
import { __resetHostedWorkspaceStoreForTests } from "../hosted/hostedRuntime.ts";
import { ThreadPopoutRoute } from "./ThreadPopoutRoute.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  hostedOrigin: true,
  startHostedProviderSignIn: vi.fn(),
}));

vi.mock("../hosted/hostedRuntime.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../hosted/hostedRuntime.ts")>();
  return {
    ...actual,
    isHostedBrowserOrigin: () => mocks.hostedOrigin,
  };
});

vi.mock("../hosted/hostedAuth.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../hosted/hostedAuth.ts")>();
  return {
    ...actual,
    startHostedProviderSignIn: mocks.startHostedProviderSignIn,
  };
});

let cleanup: (() => void) | null = null;

async function mountPopout(desktop = false): Promise<HTMLDivElement> {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root: Root = createRoot(host);
  const client = new HostClient(new OfflineTransport(), {
    outbox: memoryStorage(),
    cache: null,
    demo: null,
    storageScope: "hosted:test",
  });
  cleanup = () => {
    act(() => root.unmount());
    client.close();
    host.remove();
  };
  await act(async () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop, build: null }}>
        <ThreadPopoutRoute
          locationOverride={{ pathname: "/popout/thread/t-secret-1", search: "" }}
        />
      </HostProvider>,
    );
    await Promise.resolve();
  });
  return host;
}

beforeEach(async () => {
  mocks.hostedOrigin = true;
  mocks.startHostedProviderSignIn.mockReset();
  delete window.goat2Host;
  __resetHostedAuthStoreForTests();
  __resetHostedWorkspaceStoreForTests();
  await Promise.all([DeferredCloudAuthGate.preload(), preloadHostedViews()]);
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  delete window.goat2Host;
  __resetHostedAuthStoreForTests();
  __resetHostedWorkspaceStoreForTests();
  document.body.innerHTML = "";
});

const baseAuth = {
  status: "unauthenticated" as const,
  account: null,
  session: null,
  relayUrl: "https://relay.trygoat.ai",
  hosts: [],
  activeNodeId: null,
  error: null,
  signedOutReason: null,
};

describe("P0-1: /popout/thread/* hosted auth gate", () => {
  it("blocks unauthenticated hosted visitors behind the hosted sign-in gate without mounting ThreadPopout", async () => {
    __resetHostedAuthStoreForTests({ snapshot: { ...baseAuth, status: "unauthenticated" } });
    const host = await mountPopout(false);
    expect(host.querySelector("[data-thread-popout-state]")).toBeNull();
    expect(host.querySelector("[data-host-app]")).toBeNull();
    // Hosted sign-in gate is rendered and local-skip must be hidden.
    expect(host.textContent?.toLowerCase()).not.toContain("skip");
    expect(host.querySelector("button")).not.toBeNull();
  });

  it("blocks hosted visitors when hosted auth status is loading or idle", async () => {
    __resetHostedAuthStoreForTests({ snapshot: { ...baseAuth, status: "loading" } });
    const host = await mountPopout(false);
    expect(host.querySelector("[data-thread-popout-state]")).toBeNull();
    expect(host.querySelector("[data-host-app]")).toBeNull();
  });

  it("blocks hosted visitors when hosted auth is tier_gated or workspace session is revoked", async () => {
    __resetHostedAuthStoreForTests({
      snapshot: { ...baseAuth, status: "tier_gated", activeNodeId: "node-1" },
    });
    const host = await mountPopout(false);
    expect(host.querySelector("[data-thread-popout-state]")).toBeNull();
    expect(host.querySelector("[data-host-app]")).toBeNull();
    expect(host.querySelector("[data-hosted-overlay-scroll]")).not.toBeNull();
  });

  it("mounts ThreadPopoutRoute once hosted auth is authenticated and no hosted overlay blocks it", async () => {
    __resetHostedAuthStoreForTests({
      snapshot: { ...baseAuth, status: "authenticated", activeNodeId: "node-1" },
    });
    __resetHostedWorkspaceStoreForTests({
      active: true,
      gate: "ready",
      path: "relay_e2ee",
      relayHost: "relay.trygoat.ai",
      activeNodeId: "node-1",
      hosts: [],
      mobileView: "handoff",
      liteThreads: [],
      liteApprovals: [],
      retrying: false,
      fakeScene: null,
    });
    const host = await mountPopout(false);
    expect(host.querySelector("[data-host-app]")).not.toBeNull();
  });
});
