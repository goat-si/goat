// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { __resetCloudAccountStoreForTests } from "../auth/cloudAccountClient.ts";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { AccountJoinDock } from "./AccountJoinDock.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = "2026-12-10T02:00:00Z";

let unmount: (() => void) | null = null;
afterEach(() => {
  unmount?.();
  unmount = null;
  __resetCloudAccountStoreForTests();
  document.body.innerHTML = "";
});

async function settle() {
  for (let i = 0; i < 8; i += 1) {
    await act(async () => {
      // discipline-allow: test-fixed-sleep microtask/macrotask drain for FakeHost watch callbacks
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}

function mountDock() {
  const fake = new FakeHost(demoWorld(), { now: () => NOW });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  unmount = () => {
    act(() => root.unmount());
    container.remove();
  };
  act(() => {
    root.render(
      <HostProvider value={{ client, rawTransport: fake, now: () => new Date(NOW), desktop: true, build: null }}>
        <AccountJoinDock />
      </HostProvider>,
    );
  });
  return { fake, client, container };
}

describe("AccountJoinDock", () => {
  it("stays hidden until host_status publishes a pending account-join request, then approves on 1-click Allow", async () => {
    const { fake, container } = mountDock();
    await settle();
    expect(container.querySelector("[data-account-join-dock]")).toBeNull();

    act(() => {
      fake.serveAccountJoinApprovals([
        {
          id: "8D65 E213",
          fingerprint: "8D65 E213 933E 02A1 9FE0 DB66 27B6 B56F D00D 487D",
          name: "MacBook Pro (Work)",
          nodeId: "node_demo_macbook_pro_001",
          email: "owner@trygoat.ai",
          requestedAt: NOW,
          expiresAt: "2026-12-11T02:00:00Z",
        },
      ]);
    });
    await settle();

    expect(container.querySelector("[data-account-join-dock]")).not.toBeNull();
    expect(container.textContent).toContain("MacBook Pro (Work)");
    expect(container.textContent).toContain("owner@trygoat.ai");
    expect(container.textContent).toContain("8D65 E213");
    expect(container.textContent).toContain("8D65 E213 933E 02A1 9FE0 DB66 27B6 B56F D00D 487D");

    const allowBtn = container.querySelector('[data-admission-action="allow"]') as HTMLButtonElement;
    expect(allowBtn).not.toBeNull();
    act(() => {
      allowBtn.click();
    });
    await settle();

    expect(fake.accountJoinCalls).toHaveLength(1);
    expect(fake.accountJoinCalls[0]).toMatchObject({
      type: "account_join_answer",
      id: "8D65 E213",
      accept: true,
    });
    expect(container.querySelector("[data-account-join-dock]")).toBeNull();
  });

  it("sends accept=false when clicking Deny", async () => {
    const { fake, container } = mountDock();
    await settle();
    act(() => {
      fake.serveAccountJoinApprovals([
        {
          id: "1569 57A1",
          fingerprint: "1569 57A1 661D B6F1 46AF 3061 ECD3 973B 8767 BC35",
          name: "Unknown Laptop",
          nodeId: "node_demo_unknown_002",
          email: "owner@trygoat.ai",
          requestedAt: NOW,
          expiresAt: "2026-12-11T02:00:00Z",
        },
      ]);
    });
    await settle();

    const denyBtn = container.querySelector('[data-admission-action="deny"]') as HTMLButtonElement;
    expect(denyBtn).not.toBeNull();
    act(() => {
      denyBtn.click();
    });
    await settle();

    expect(fake.accountJoinCalls).toHaveLength(1);
    expect(fake.accountJoinCalls[0]).toMatchObject({
      type: "account_join_answer",
      id: "1569 57A1",
      accept: false,
    });
  });

  it("routes phoneAccountApprovals exclusively to /api/account/phone-pending/* and never calls account_join_answer", async () => {
    const fetchMock = vi.fn<typeof fetch>().mockResolvedValue(
      new Response(JSON.stringify({ requestId: "pa_0123456789abcdef0123456789abcdef", state: "approved" }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      }),
    );
    __resetCloudAccountStoreForTests({
      config: { baseUrl: "http://127.0.0.1:41234", token: "local-ui-token" },
      fetchImpl: fetchMock,
    });

    const { fake, container } = mountDock();
    await settle();

    act(() => {
      fake.servePhoneAccountApprovals([
        {
          requestId: "pa_0123456789abcdef0123456789abcdef",
          sasCode: "482910",
          fingerprint: "8D65 E213 933E 02A1 9FE0 DB66 27B6 B56F",
          name: "Jun's iPhone",
          platform: "ios",
          email: "owner@trygoat.ai",
          requestedAt: NOW,
          expiresAt: "2026-12-10T02:02:00Z",
        },
      ]);
    });
    await settle();

    expect(container.querySelector("[data-account-join-dock]")).not.toBeNull();
    expect(container.textContent).toContain("Jun's iPhone");
    expect(container.textContent).toContain("482910");
    expect(container.textContent).toContain("ios");

    const allowBtn = container.querySelector('[data-admission-action="allow"]') as HTMLButtonElement;
    expect(allowBtn).not.toBeNull();
    act(() => {
      allowBtn.click();
    });
    await settle();

    // Critical C4 invariant: phone approval NEVER enters machine account_join_answer.
    expect(fake.accountJoinCalls).toHaveLength(0);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, init] = fetchMock.mock.calls[0]!;
    expect(url).toBe("http://127.0.0.1:41234/api/account/phone-pending/approve");
    expect(init?.method).toBe("POST");
    expect(JSON.parse(String(init?.body))).toEqual({
      requestId: "pa_0123456789abcdef0123456789abcdef",
    });
    expect(container.querySelector("[data-account-join-dock]")).toBeNull();
  });
});
