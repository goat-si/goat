// @vitest-environment jsdom
// The corner docks load on demand: a workspace nobody asks anything of mounts none of them, and a request that arrives brings its dock.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { useMachineIdentity } from "../identity/machineIdentity.ts";
import { AccountJoinDock } from "./deferredAccountJoinDock.tsx";
import { CodeJoinDock } from "./deferredCodeJoinDock.tsx";
import { CodeJoinGate } from "./deferredCodeJoinGate.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = "2026-12-10T02:00:00Z";
let unmount: (() => void) | null = null;
afterEach(() => {
  unmount?.();
  unmount = null;
});

async function mount(dock: ReactNode, prepare?: (fake: FakeHost) => void) {
  const fake = new FakeHost(demoWorld(), { now: () => NOW });
  prepare?.(fake);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  unmount = () => { act(() => root.unmount()); container.remove(); };
  await act(async () => root.render(<HostProvider value={{ client, rawTransport: fake, now: () => new Date(NOW), desktop: true, build: null }}>{dock}</HostProvider>));
  await settled(() => client.getSnapshot().connection === "open");
  return { fake, container };
}

/** React commits only between acts, so each look is after one. */
const settled = (ready: () => boolean) =>
  expect.poll(async () => { await act(async () => { await Promise.resolve(); }); return ready(); }, { timeout: 20_000 }).toBe(true);
const appears = (container: HTMLElement, selector: string) => settled(() => container.querySelector(selector) !== null);

it("mounts the account dock when a computer asks to join the account", async () => {
  const { fake, container } = await mount(<AccountJoinDock />);
  expect(container.innerHTML).toBe("");
  act(() => fake.serveAccountJoinApprovals([
    { id: "8D65 E213", fingerprint: "8D65 E213 933E", name: "MacBook Pro (Work)", nodeId: "node_1", email: "owner@trygoat.ai", requestedAt: NOW, expiresAt: "2026-12-11T02:00:00Z" },
  ]));
  await appears(container, "[data-account-join-dock]");
  expect(container.textContent).toContain("MacBook Pro (Work)");
}, 30_000);

it("mounts the code join dock when a machine waits with its code", async () => {
  const { fake, container } = await mount(<CodeJoinDock />, (host) => host.serveCodeJoin({ code: "042917", nodeId: "unused", outcome: "joined" }));
  expect(container.innerHTML).toBe("");
  act(() => fake.setCodeJoinWaiting([{ id: "AAAAAAAAAAAAAAAA", name: "office-mac", code: "042917", expiresAt: "2026-12-10T02:10:00Z", confirmed: false }]));
  await appears(container, "[data-code-join-dock]");
}, 30_000);

it("offers a machine on the tailnet to a computer alone in its fleet, and mounts nothing for one with an account", async () => {
  const serve = (account: "anonymous" | "account") => (host: FakeHost) => {
    host.serveMachineIdentity({ ownerName: "Jun Kim", machineName: "office-mac", account, tailscale: "running", machines: 1, needsConfirmation: false });
    host.serveTailnetPeers({ tailscale: "running", peers: [{ name: "studio", address: "100.64.0.20", goat: true }] });
    host.serveCodeJoin({ code: "042917", nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa", outcome: "joined" });
  };
  const alone = await mount(<CodeJoinGate />, serve("anonymous"));
  await appears(alone.container, "[data-code-join-overlay]");
  unmount?.();
  const Identity = () => <output>{useMachineIdentity().state.status}</output>;
  const { container } = await mount(<><CodeJoinGate /><Identity /></>, serve("account"));
  await settled(() => container.textContent === "ready");
  expect(container.innerHTML).toBe("<output>ready</output>");
}, 30_000);
