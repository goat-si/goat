// @vitest-environment jsdom
// Track C-2: Settings › Machines takes a machine out of scheduling and back with the host's live cordon and drain
// (machine.cordon / uncordon / drain / complete_drain over POST /api/fleet/*), showing the host's state and reasons.
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import type { ConnectionState, Transport } from "../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../host/wire.ts";
import { MachinesSettingsMain } from "../MachinesSettingsPage.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(f: ClientFrame) { this.sent.push(f); }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => this.frames.delete(cb); }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => this.states.delete(cb); }
  close() { this.setState("closed"); }
  open() { this.setState("open"); }
  setState(next: ConnectionState) { this.state = next; for (const cb of this.states) cb(next); }
  emit(f: HostFrame) { for (const cb of this.frames) cb(f); }
}

const SNAPSHOT: FleetSnapshot = {
  machines: [
    { status: { machine: { nodeId: "local-0", name: "Studio Box" }, state: "online", version: "2.1.0" } },
    { status: { machine: { nodeId: "mac-b", name: "Mac B" }, state: "online", version: "2.1.0", path: "direct" } },
  ],
} as FleetSnapshot;

/** The host's /api/fleet surface as goat2-host answers it: drain state per node, and each change's answer. */
function fakeFleetHttp(refuse: Partial<Record<string, string>> = {}, opts: { readonly failRead?: boolean; readonly idle?: boolean } = {}) {
  const states: Record<string, string> = {};
  const posts: Array<{ action: string; nodeId: string }> = [];
  const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
  const fetchImpl = vi.fn(async (url: string, init?: RequestInit) => {
    const path = new URL(url).pathname;
    if (path === "/api/fleet/drain-state") return opts.failRead ? json({ error: { message: "unauthorized" } }, 401) : json({ drainStates: { ...states } });
    const action = path.startsWith("/api/fleet/") ? path.slice("/api/fleet/".length) : null;
    if (init?.method === "POST" && action !== null && ["cordon", "uncordon", "drain", "complete-drain"].includes(action)) {
      const { nodeId } = JSON.parse(String(init.body)) as { nodeId: string };
      posts.push({ action, nodeId });
      const reason = refuse[action];
      if (reason !== undefined) return json({ status: "error", error: { message: reason } }, 409);
      const next = action === "cordon" ? "cordoned" : action === "uncordon" ? "active" : action === "drain" ? (opts.idle ? "drained" : "draining") : "drained";
      if (next === "active") delete states[nodeId];
      else states[nodeId] = next;
      return json({ status: "ok", value: { nodeId, drainState: next, fleetWide: true } });
    }
    return json({}, 404);
  });
  return { fetchImpl, posts, states };
}

const cleanups: Array<() => void> = [];
beforeEach(() => {
  window.history.replaceState(null, "", "/?host=ws://127.0.0.1:9");
});
afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.();
  document.body.innerHTML = "";
  window.history.replaceState(null, "", "/");
  vi.unstubAllGlobals();
});

async function settle() {
  for (let i = 0; i < 6; i += 1) await act(async () => { await Promise.resolve(); });
}

async function mount(machineId: string) {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: { load: () => [], save: () => {} }, cache: null, demo: null });
  cleanups.push(() => client.close());
  transport.open();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanups.push(() => { act(() => root.unmount()); container.remove(); });
  function Harness() {
    const [picked, setPicked] = useState<string | null>(machineId);
    return (
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <MachinesSettingsMain machineId={picked} onSelect={setPicked} />
      </HostProvider>
    );
  }
  act(() => root.render(<Harness />));
  const sub = transport.sent.filter((f): f is Extract<ClientFrame, { type: "subscribe_fleet" }> => f.type === "subscribe_fleet").at(-1);
  act(() => transport.emit({ type: "fleet", subId: sub!.subId, snapshot: SNAPSHOT }));
  await settle();
  return container;
}

const section = (c: HTMLElement) => c.querySelector<HTMLElement>("[data-machine-scheduling]");
const actions = (c: HTMLElement) => [...c.querySelectorAll<HTMLButtonElement>("[data-machine-scheduling-action]")].map((b) => b.textContent);
async function click(c: HTMLElement, action: string) {
  const button = c.querySelector<HTMLButtonElement>(`[data-machine-scheduling-action="${action}"]`);
  expect(button, action).not.toBeNull();
  await act(async () => { button!.click(); });
  await settle();
}

describe("Settings › Machines scheduling (cordon and drain)", () => {
  it("cordons and uncordons a remote machine, then drains, finishes and resumes it, always showing the host's state", async () => {
    const http = fakeFleetHttp();
    vi.stubGlobal("fetch", http.fetchImpl);
    const c = await mount("mac-b");
    expect(section(c)?.dataset.machineScheduling).toBe("active");
    expect(section(c)?.textContent).toContain("Accepting new runs");
    expect(actions(c)).toEqual(["Cordon", "Drain"]);

    await click(c, "cordon");
    expect(http.posts.at(-1)).toEqual({ action: "cordon", nodeId: "mac-b" });
    expect(section(c)?.dataset.machineScheduling).toBe("cordoned");
    expect(actions(c)).toEqual(["Uncordon", "Drain"]);

    await click(c, "uncordon");
    expect(http.posts.at(-1)).toEqual({ action: "uncordon", nodeId: "mac-b" });
    expect(section(c)?.dataset.machineScheduling).toBe("active");

    await click(c, "drain");
    expect(section(c)?.dataset.machineScheduling).toBe("draining");
    expect(actions(c)).toEqual(["Finish drain", "Cancel drain"]);
    await click(c, "finish");
    expect(http.posts.at(-1)).toEqual({ action: "complete-drain", nodeId: "mac-b" });
    expect(section(c)?.dataset.machineScheduling).toBe("drained");
    expect(actions(c)).toEqual(["Resume scheduling"]);
    await click(c, "uncordon");
    expect(section(c)?.dataset.machineScheduling).toBe("active");
  });

  it("shows the host's reason when it refuses, and keeps the host's state", async () => {
    const http = fakeFleetHttp({ "complete-drain": "2 runs are still active" });
    http.states["local-0"] = "draining";
    vi.stubGlobal("fetch", http.fetchImpl);
    const c = await mount("local-0");
    expect(section(c)?.dataset.machineScheduling).toBe("draining");
    await click(c, "finish");
    expect(c.querySelector('[data-machine-scheduling-notes] [role="alert"]')?.textContent).toBe(
      "Could not finish draining Studio Box: 2 runs are still active",
    );
    expect(section(c)?.dataset.machineScheduling).toBe("draining");
  });

  it("offers no action until the host has answered with its drain states", async () => {
    vi.stubGlobal("fetch", fakeFleetHttp({}, { failRead: true }).fetchImpl);
    const c = await mount("mac-b");
    expect(section(c)?.dataset.machineScheduling).toBe("reading");
    expect(actions(c)).toEqual([]);
  });

  it("sends one change for a double click, and a drain with nothing running lands on Drained", async () => {
    const http = fakeFleetHttp({}, { idle: true });
    vi.stubGlobal("fetch", http.fetchImpl);
    const c = await mount("mac-b");
    const drain = c.querySelector<HTMLButtonElement>('[data-machine-scheduling-action="drain"]')!;
    await act(async () => { drain.click(); drain.click(); });
    await settle();
    expect(http.posts).toEqual([{ action: "drain", nodeId: "mac-b" }]);
    expect(section(c)?.dataset.machineScheduling).toBe("drained");
    expect(actions(c)).toEqual(["Resume scheduling"]);
  });

  it("is absent on a host without the control surface (no host HTTP address)", async () => {
    window.history.replaceState(null, "", "/");
    const c = await mount("mac-b");
    expect(section(c)).toBeNull();
  });
});
