// @vitest-environment jsdom
import { act, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeAll, afterEach, describe, expect, it, vi } from "vitest";
import { loadDeferredSurfaces } from "../surfaces.ts";
import type { FleetSnapshot, HostSample, MachineInterest, MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "./client.ts";
import { blankCard } from "./fakeHost.ts";
import { HostProvider, useThread } from "./HostProvider.tsx";
import { MachineInterestCoordinator } from "@goat2/client";
import { threadKey } from "./threadIdentity.ts";
import type { OutboxEntry } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "./wire.ts";
import { FleetMode } from "../fleet/FleetMode.tsx";
import { MachinesSettingsMain } from "../settings/MachinesSettingsPage.tsx";
import { DEFAULT_UI, type UiState } from "../ui-state/uiState.ts";
import { V1I18n } from "../surfaces.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  private fleetSub: Extract<ClientFrame, { type: "subscribe_fleet" }> | undefined;
  send(f: ClientFrame) {
    this.sent.push(f);
    if (f.type === "subscribe_fleet") this.fleetSub = f;
    if (f.type === "unsubscribe" && f.subId === this.fleetSub?.subId) this.fleetSub = undefined;
  }
  publishFleet(snapshot: FleetSnapshot) {
    if (!this.fleetSub) throw new Error("Missing fleet subscription");
    this.emit({ type: "fleet", subId: this.fleetSub.subId, snapshot });
  }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => this.frames.delete(cb); }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => this.states.delete(cb); }
  close() { this.setState("closed"); }
  open() { this.setState("open"); }
  setState(next: ConnectionState) {
    this.state = next;
    for (const cb of this.states) cb(next);
  }
  machineFrames() {
    return this.sent.filter((f) => f.type === "open_machine" || f.type === "set_machine_interest");
  }
  capture(action: () => void) {
    this.sent = [];
    action();
    return this.machineFrames().map((f) =>
      f.type === "open_machine" ? `open:${f.machine.nodeId}` : `interest:${f.machine.nodeId}:${f.level}`,
    );
  }
  firstOpen() {
    return this.sent.find((f) => f.type === "open_machine");
  }
  failOpen(reqId: string, message = "the remote machine could not be reached over Pen 2") {
    this.emit({
      type: "command_result",
      reqId,
      ok: false,
      error: { code: "unavailable", reason: "not_available", message, retryable: true },
    });
  }
  emit(f: HostFrame) { for (const cb of this.frames) cb(f); }
}

const memoryStorage = () => {
  let entries: OutboxEntry[] = [];
  return { load: () => entries, save: (next: OutboxEntry[]) => { entries = next; } };
};

const since = "2026-12-01T00:00:00.000Z";
const sample: HostSample = {
  cpuPercent: 18,
  memoryUsedBytes: 8 * 2 ** 30,
  memoryTotalBytes: 16 * 2 ** 30,
  loadPerCore: 0.3,
  disk: { level: "ok", since, availableBytes: 50 * 2 ** 30, totalBytes: 100 * 2 ** 30 },
  maxThreads: null,
  heavySlots: 0,
  pressure: { level: "ok", since, reasons: [], loadPerCore: 0.3, eventLoopDelayMs: null },
  admission: { running: 2, waiting: 0, waitingThreadIds: [], maxRuns: null },
};

function makeFleetSnapshot(remoteCount: number): FleetSnapshot {
  const online = (nodeId: string, name: string) => ({
    status: { machine: { nodeId, name }, state: "online" as const, version: "2.0.0" },
    sample,
  });
  const workers = Array.from({ length: remoteCount }, (_, i) =>
    online(`remote-${i + 1}`, `Worker ${String(i + 1).padStart(3, "0")}`),
  );
  return { machines: [online("local-0", "This Mac"), ...workers] };
}

function setDocumentVisibility(state: DocumentVisibilityState): void {
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    value: state,
  });
  document.dispatchEvent(new Event("visibilitychange"));
}

function installFleetDomShims(): () => void {
  const originalResizeObserver = globalThis.ResizeObserver;
  const originalMatchMedia = window.matchMedia;
  const originalPointerEvent = globalThis.PointerEvent;
  const originalSetPointerCapture = Element.prototype.setPointerCapture;
  const svgProto = SVGSVGElement.prototype as SVGSVGElement & {
    pauseAnimations?: () => void;
    unpauseAnimations?: () => void;
  };
  const originalPause = svgProto.pauseAnimations;
  const originalUnpause = svgProto.unpauseAnimations;

  class MockResizeObserver implements ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  }

  Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: MockResizeObserver });
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: vi.fn().mockReturnValue({
      matches: false,
      media: "",
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }),
  });
  if (typeof globalThis.PointerEvent === "undefined") {
    Object.defineProperty(globalThis, "PointerEvent", { configurable: true, value: MouseEvent });
  }
  Element.prototype.setPointerCapture = vi.fn();
  svgProto.pauseAnimations = vi.fn();
  svgProto.unpauseAnimations = vi.fn();

  return () => {
    Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: originalResizeObserver });
    Object.defineProperty(window, "matchMedia", { configurable: true, value: originalMatchMedia });
    Object.defineProperty(globalThis, "PointerEvent", { configurable: true, value: originalPointerEvent });
    Element.prototype.setPointerCapture = originalSetPointerCapture;
    svgProto.pauseAnimations = originalPause;
    svgProto.unpauseAnimations = originalUnpause;
  };
}

const cleanups: Array<() => void> = [];

afterEach(() => {
  while (cleanups.length > 0) {
    cleanups.pop()?.();
  }
  Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function connectedClient() {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  cleanups.push(() => client.close());
  transport.open();
  return { transport, client };
}

function withHost(client: HostClient, node: ReactNode) {
  return (
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      {node}
    </HostProvider>
  );
}

function hostRoot() {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const unmount = () => {
    act(() => root.unmount());
    container.remove();
  };
  cleanups.push(() => { if (container.isConnected) unmount(); });
  const render = (node: ReactNode) => act(() => root.render(node));
  return { container, render, unmount };
}

function createClientWithFleet(remoteCount: number) {
  const { transport, client } = connectedClient();
  const snapshot = makeFleetSnapshot(remoteCount);
  const root = hostRoot();
  const emitFleet = () => act(() => transport.publishFleet(snapshot));
  return { ...root, client, transport, emitFleet };
}

function mountFleetTable(remoteCount: number) {
  cleanups.push(installFleetDomShims());
  const app = createClientWithFleet(remoteCount);
  const ui: UiState = { ...DEFAULT_UI, mode: "fleet", fleetTab: "table", sidebarOpen: true };
  app.render(withHost(app.client,
    <V1I18n>
      <FleetMode ui={ui} setUi={vi.fn()} top={null} rail={null} />
    </V1I18n>,
  ));
  app.emitFleet();
  const findRow = (nodeId: string, searchLabel: string) => {
    const search = app.container.querySelector<HTMLInputElement>("input[data-fleet-host-search]");
    expect(search, "fleet host search input").not.toBeNull();
    const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    act(() => {
      setValue?.call(search, searchLabel);
      search?.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const row = app.container.querySelector<HTMLElement>(`[data-fleet-machine-row="${nodeId}"]`);
    expect(row, `fleet table row for ${nodeId}`).not.toBeNull();
    return row;
  };
  const select = (nodeId: string, label: string) => app.transport.capture(() => {
    const row = findRow(nodeId, label);
    act(() => row?.click());
  });
  return { ...app, findRow, select };
}

// The surfaces these tests render are deferred chunks (P4-C); production preloads them after the first frame.
beforeAll(loadDeferredSurfaces);

describe("MachineInterestCoordinator unit behavior", () => {
  it("folds overlapping holds, deduplicates frames, and handles double-release safely", () => {
    const events: string[] = [];
    const coord = new MachineInterestCoordinator({
      openMachine: (m) => events.push(`open:${m.nodeId}`),
      setMachineInterest: (m, l: MachineInterest) => events.push(`interest:${m.nodeId}:${l}`),
    });
    const m42: MachineRef = { nodeId: "remote-42", name: "Worker 042" };

    // Hold before connect sends nothing until onOpen().
    const rVisible = coord.hold(m42, "visible");
    expect(events).toEqual([]);

    coord.onOpen();
    expect(events).toEqual(["interest:remote-42:visible"]);

    // Overlapping focus + open elevates and opens once.
    const rFocus = coord.hold(m42, "focus", { open: true });
    const focused = ["interest:remote-42:visible", "open:remote-42", "interest:remote-42:focus"];
    expect(events).toEqual(focused);

    // Second focus + open is deduplicated (0 frames).
    const rFocus2 = coord.hold(m42, "focus", { open: true });
    expect(events).toHaveLength(3);

    // Releasing one focus hold keeps focus (0 frames).
    rFocus2();
    rFocus2(); // double release is a no-op
    expect(events).toHaveLength(3);

    // Releasing the last focus hold steps down to visible (without re-opening).
    rFocus();
    const visibleAgain = [...focused, "interest:remote-42:visible"];
    expect(events).toEqual(visibleAgain);

    // Releasing the final visible hold demotes to summary.
    rVisible();
    rVisible();
    expect(events).toEqual([...visibleAgain, "interest:remote-42:summary"]);
  });
});

describe("3-tier machine interest across FleetMode, Settings, visibility, reconnect, and useThread", () => {
  it("keeps 100 remote machines at summary in FleetMode overview, opens+focuses selected remote, switches cleanly, and demotes on local/unmount", () => {
    const { transport, emitFleet, select, unmount } = mountFleetTable(100);
    expect(transport.machineFrames()).toEqual([]);
    expect(select("remote-42", "Worker 042")).toEqual(["open:remote-42", "interest:remote-42:focus"]);

    // Subsequent FleetSnapshot ticks with identical selection send 0 duplicate frames.
    transport.sent = [];
    emitFleet();
    expect(transport.machineFrames()).toEqual([]);

    expect(select("remote-77", "Worker 077")).toEqual([
      "interest:remote-42:summary",
      "open:remote-77",
      "interest:remote-77:focus",
    ]);
    expect(select("local-0", "This Mac")).toEqual(["interest:remote-77:summary"]);
    expect(transport.machineFrames().some((f) => f.machine.nodeId === "local-0")).toBe(false);
    expect(select("remote-77", "Worker 077")).toEqual(["open:remote-77", "interest:remote-77:focus"]);
    expect(transport.capture(unmount)).toEqual(["interest:remote-77:summary"]);
  }, 15_000);

  it("handles visibilitychange hidden/visible and WebSocket reconnect for only the 1 active remote machine (never 100)", () => {
    const { transport, findRow, unmount } = mountFleetTable(100);
    const worker42 = findRow("remote-42", "Worker 042");
    const framesAfter = (change: () => void) => transport.capture(() => act(change));
    const focused = ["open:remote-42", "interest:remote-42:focus"];
    expect(framesAfter(() => worker42?.click())).toEqual(focused);
    expect(framesAfter(() => setDocumentVisibility("hidden"))).toEqual(["interest:remote-42:summary"]);
    expect(framesAfter(() => setDocumentVisibility("visible"))).toEqual(focused);
    expect(framesAfter(() => transport.setState("closed"))).toEqual([]);
    expect(framesAfter(() => transport.open())).toEqual(focused);
    unmount();
  }, 15_000);

  it("opens+focuses a picked remote machine in MachinesSettingsMain and demotes on switching to This Mac or unmount", () => {
    const { client, container, transport, render, emitFleet, unmount } = createClientWithFleet(100);
    function Harness() {
      const [machineId, setMachineId] = useState<string | null>(null);
      return withHost(client, <MachinesSettingsMain machineId={machineId} onSelect={setMachineId} />);
    }
    render(<Harness />);
    emitFleet();
    // Defaults to This Mac (machines[0]): 0 machine frames.
    expect(transport.machineFrames()).toEqual([]);
    const clickMachine = (label: string) => transport.capture(() => {
      const nav = container.querySelector('nav[aria-label="Machines"]');
      const btn = [...(nav?.querySelectorAll("button") ?? [])].find((b) => b.textContent?.includes(label));
      expect(btn, `settings button for ${label}`).toBeDefined();
      act(() => btn?.click());
    });

    expect(clickMachine("Worker 019")).toEqual(["open:remote-19", "interest:remote-19:focus"]);
    expect(clickMachine("This Mac")).toEqual(["interest:remote-19:summary"]);
    expect(clickMachine("Worker 088")).toEqual(["open:remote-88", "interest:remote-88:focus"]);
    expect(transport.capture(unmount)).toEqual(["interest:remote-88:summary"]);
  });

  it("opens+focuses the remote machine in useThread for a remote card, releases on unmount, and sends 0 frames for a local card", () => {
    const { transport, client } = connectedClient();

    const cardsSub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards",
    );
    expect(cardsSub).toBeDefined();

    const card = (id: string, title: string, at: string, cardSeq: number): ThreadCard => ({
      ...blankCard(id, "thread", title, at, { botId: null, parent: null, model: "m", cwd: "/tmp" }),
      cardSeq,
    });
    const localCard = card("t-local", "Local thread", "2026-12-01T00:00:01Z", 1);
    const remoteMachine: MachineRef = { nodeId: "remote-42", name: "Worker 042" };
    const remoteCard = { ...card("t-remote", "Remote thread", "2026-12-01T00:00:02Z", 2), machine: remoteMachine };
    for (const change of [localCard, { ...localCard, id: remoteCard.id }, remoteCard]) {
      transport.emit({ type: "card_changed", subId: cardsSub!.subId, card: change });
    }
    transport.emit({ type: "cards_caught_up", subId: cardsSub!.subId, cursor: { epoch: "e", cardSeq: 2 } });

    function ThreadReader({ threadId }: { readonly threadId: string | null }) {
      useThread(threadId);
      return null;
    }

    const { render, unmount } = hostRoot();
    const read = (threadId: string) => transport.capture(() =>
      render(withHost(client, <ThreadReader threadId={threadId} />)),
    );
    expect(read("t-local")).toEqual([]);
    expect(read(threadKey(remoteCard.id, remoteMachine))).toEqual(["open:remote-42", "interest:remote-42:focus"]);
    expect(transport.sent).toContainEqual(expect.objectContaining({ type: "subscribe_thread", threadId: remoteCard.id, machine: remoteMachine }));

    expect(transport.capture(unmount)).toEqual(["interest:remote-42:summary"]);
  });

  it("tracks HostClient.openMachine lifecycle, ignores stale responses, and resets on disconnect", async () => {
    const { transport, client } = connectedClient();

    const remote42: MachineRef = { nodeId: "remote-42", name: "Worker 042" };
    const state = () => client.getMachineOpenState(remote42.nodeId);
    const notifications: string[] = [];
    const unsub = client.watchMachineOpenState(remote42.nodeId, () => {
      notifications.push(state().status);
    });
    cleanups.push(unsub);

    expect(state()).toEqual({ status: "idle" });

    // 1. First open_machine fails -> error state recorded with exact CommandError.
    transport.sent = [];
    const firstPromise = client.openMachine(remote42, "open-req-1");
    expect(state()).toEqual({ status: "opening", machine: remote42 });
    const firstFrame = transport.firstOpen();
    expect(firstFrame).toMatchObject({
      type: "open_machine",
      clientRequestId: "open-req-1",
      machine: remote42,
    });

    transport.failOpen(firstFrame!.reqId);
    const firstResult = await firstPromise;
    expect(firstResult.ok).toBe(false);
    expect(state()).toEqual({
      status: "error",
      machine: remote42,
      error: {
        code: "unavailable",
        reason: "not_available",
        message: "the remote machine could not be reached over Pen 2",
        retryable: true,
      },
    });

    // 2. Stale out-of-order failure from dial #2 must not clobber newer dial #3.
    transport.sent = [];
    const dial2 = client.openMachine(remote42, "open-req-2");
    const dial3 = client.openMachine(remote42, "open-req-3");
    const openFrames = transport.sent.filter(
      (f): f is Extract<ClientFrame, { type: "open_machine" }> => f.type === "open_machine",
    );
    expect(openFrames).toHaveLength(2);

    transport.failOpen(openFrames[0]!.reqId, "stale failure");
    await dial2;
    expect(state()).toEqual({ status: "opening", machine: remote42 });

    transport.emit({
      type: "command_result",
      reqId: openFrames[1]!.reqId,
      ok: true,
    });
    const thirdResult = await dial3;
    expect(thirdResult.ok).toBe(true);
    expect(state()).toEqual({ status: "open", machine: remote42 });

    // 3. Transport close resets tracked open states back to idle.
    transport.setState("closed");
    expect(state()).toEqual({ status: "idle" });
    expect(notifications).toEqual(["opening", "error", "opening", "opening", "open", "idle"]);
  });

  it("surfaces open_machine errors in FleetMode on remote table row selection and clears them on Retry success", async () => {
    const { transport, container, unmount } = mountFleetTable(3);

    const clickToOpen = (selector: string) => {
      transport.sent = [];
      const button = container.querySelector<HTMLElement>(selector);
      expect(button).not.toBeNull();
      act(() => button?.click());
      const open = transport.firstOpen();
      expect(open).toBeDefined();
      expect(open?.machine).toEqual({ nodeId: "remote-2", name: "Worker 002" });
      return open!.reqId;
    };
    const first = clickToOpen('[data-fleet-machine-row="remote-2"]');
    // Host refuses open_machine -> FleetMode renders accessible alert + Retry button.
    await act(async () => {
      transport.failOpen(first);
    });

    const errorBanner = container.querySelector('[data-fleet-open-error="remote-2"]');
    expect(errorBanner).not.toBeNull();
    expect(errorBanner?.getAttribute("role")).toBe("alert");
    expect(errorBanner?.textContent).toContain("Worker 002");
    expect(errorBanner?.textContent).toContain("the remote machine could not be reached over Pen 2");

    // Clicking Retry re-invokes open_machine; host ok clears the alert cleanly.
    const retry = clickToOpen('[data-fleet-open-retry="remote-2"]');
    await act(async () => {
      transport.emit({ type: "command_result", reqId: retry, ok: true });
    });
    expect(container.querySelector('[data-fleet-open-error="remote-2"]')).toBeNull();

    unmount();
  }, 15_000);
});
