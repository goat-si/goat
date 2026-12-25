// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { AccountJoinDock } from "./AccountJoinDock.tsx";
import { phoneSignKeyBindsStore } from "./phoneSignKeyBindsStore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = "2026-12-10T02:00:00Z";

let unmount: (() => void) | null = null;
afterEach(() => {
  unmount?.();
  unmount = null;
  phoneSignKeyBindsStore.__resetForTests();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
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

  it("can be put aside without an answer, says what waits, and opens again for a new request", async () => {
    const { fake, container } = mountDock();
    await settle();
    const request = (id: string) => ({ id, fingerprint: id + " 933E", name: "Mac " + id, nodeId: "node_" + id, email: "owner@trygoat.ai", requestedAt: NOW, expiresAt: "2026-12-11T02:00:00Z" });
    act(() => fake.serveAccountJoinApprovals([request("8D65 E213")]));
    await settle();
    act(() => container.querySelector<HTMLButtonElement>("[data-join-later]")!.click());
    expect(container.querySelector('[data-admission-action="allow"]')).toBeNull();
    expect(fake.accountJoinCalls).toHaveLength(0);
    const line = container.querySelector<HTMLButtonElement>("[data-join-aside]")!;
    expect(line.getAttribute("aria-label")).toBe("1 join request waiting");
    act(() => line.click());
    expect(container.querySelector('[data-admission-action="allow"]')).not.toBeNull();

    act(() => container.querySelector<HTMLButtonElement>("[data-join-later]")!.click());
    act(() => fake.serveAccountJoinApprovals([request("8D65 E213"), request("11AA 22BB")]));
    await settle();
    expect(container.querySelectorAll('[data-admission-action="allow"]')).toHaveLength(2);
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

  it("renders LocalUiOnly phone approval signing-key confirmation card and posts approve/deny", async () => {
    const calls: Array<{ url: string; body: string }> = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      calls.push({ url, body: typeof init?.body === "string" ? init.body : "" });
      if (url.endsWith("/api/account/phone/bind-sign-key/pending")) {
        return new Response(
          JSON.stringify({
            requests: [
              {
                bindId: "bind_001",
                phoneId: "phone_demo_001",
                phoneName: "Jun's iPhone",
                noisePub: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                signPub: "BBBBBBBB111111111111111111111111111ZZZZZZZZ",
                pairingGen: 42,
                createdAtMs: 1_797_000_000_000,
                expiresAtMs: 1_797_000_300_000,
              },
            ],
          }),
          { status: 200 },
        );
      }
      return new Response(JSON.stringify({ bindId: "bind_001", state: "bound" }), { status: 200 });
    });

    phoneSignKeyBindsStore.__resetForTests({
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: fetchMock as unknown as typeof fetch,
    });

    const { container } = mountDock();
    await settle();

    const card = container.querySelector('[data-phone-sign-key-bind-card="bind_001"]');
    expect(card).not.toBeNull();
    expect(card?.textContent).toContain("Jun's iPhone");
    expect(card?.querySelector("[data-phone-sign-key-fingerprint]")?.textContent).toBe("BBBBBBBB…ZZZZZZZZ");

    const approveBtn = container.querySelector<HTMLButtonElement>('[data-phone-sign-key-approve="bind_001"]');
    expect(approveBtn).not.toBeNull();
    act(() => {
      approveBtn?.click();
    });
    await settle();

    expect(calls.some((c) => c.url.endsWith("/api/account/phone/bind-sign-key/approve"))).toBe(true);
    expect(container.querySelector('[data-phone-sign-key-bind-card="bind_001"]')).toBeNull();
  });
});
