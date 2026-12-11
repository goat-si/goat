// @vitest-environment jsdom
import { act, useState } from "react";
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
  send(f: ClientFrame) { this.sent.push(f); }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => this.frames.delete(cb); }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => this.states.delete(cb); }
  close() { this.setState("closed"); }
  open() { this.setState("open"); }
  setState(next: ConnectionState) {
    this.state = next;
    for (const cb of this.states) cb(next);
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
  return {
    machines: [
      {
        status: { machine: { nodeId: "local-0", name: "This Mac" }, state: "online", version: "2.0.0" },
        sample,
      },
      ...Array.from({ length: remoteCount }, (_, i) => ({
        status: {
          machine: { nodeId: `remote-${i + 1}`, name: `Worker ${String(i + 1).padStart(3, "0")}` },
          state: "online" as const,
          version: "2.0.0",
        },
        sample,
      })),
    ],
  };
}

type MachineFrame = Extract<ClientFrame, { type: "open_machine" | "set_machine_interest" }>;

function machineFrames(sent: readonly ClientFrame[]): MachineFrame[] {
  return sent.filter(
    (f): f is MachineFrame => f.type === "open_machine" || f.type === "set_machine_interest",
  );
}

function summarizeFrames(frames: readonly MachineFrame[]): string[] {
  return frames.map((f) =>
    f.type === "open_machine" ? `open:${f.machine.nodeId}` : `interest:${f.machine.nodeId}:${f.level}`,
  );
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

function createClientWithFleet(remoteCount: number) {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  transport.open();
  const snapshot = makeFleetSnapshot(remoteCount);
  const emitFleet = () => {
    const fleetSub = transport.sent
      .filter((f): f is Extract<ClientFrame, { type: "subscribe_fleet" }> => f.type === "subscribe_fleet")
      .at(-1);
    if (fleetSub) {
      transport.emit({ type: "fleet", subId: fleetSub.subId, snapshot });
    }
  };
  cleanups.push(() => client.close());
  return { transport, client, snapshot, emitFleet };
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
    expect(events).toEqual([
      "interest:remote-42:visible",
      "open:remote-42",
      "interest:remote-42:focus",
    ]);

    // Second focus + open is deduplicated (0 frames).
    const rFocus2 = coord.hold(m42, "focus", { open: true });
    expect(events).toHaveLength(3);

    // Releasing one focus hold keeps focus (0 frames).
    rFocus2();
    rFocus2(); // double release is a no-op
    expect(events).toHaveLength(3);

    // Releasing the last focus hold steps down to visible (without re-opening).
    rFocus();
    expect(events).toEqual([
      "interest:remote-42:visible",
      "open:remote-42",
      "interest:remote-42:focus",
      "interest:remote-42:visible",
    ]);

    // Releasing the final visible hold demotes to summary.
    rVisible();
    rVisible();
    expect(events).toEqual([
      "interest:remote-42:visible",
      "open:remote-42",
      "interest:remote-42:focus",
      "interest:remote-42:visible",
      "interest:remote-42:summary",
    ]);
  });
});

describe("3-tier machine interest across FleetMode, Settings, visibility, reconnect, and useThread", () => {
  it("keeps 100 remote machines at summary in FleetMode overview, opens+focuses selected remote, switches cleanly, and demotes on local/unmount", () => {
    cleanups.push(installFleetDomShims());
    const { transport, client, emitFleet } = createClientWithFleet(100);
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => {
        root.unmount();
      });
      container.remove();
    });
    const ui: UiState = { ...DEFAULT_UI, mode: "fleet", fleetTab: "table", sidebarOpen: true };

    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1I18n>
            <FleetMode ui={ui} setUi={vi.fn()} top={null} rail={null} />
          </V1I18n>
        </HostProvider>,
      );
    });
    act(() => {
      emitFleet();
    });

    // 1. Overview / table with 100 remote machines: 0 open_machine and 0 set_machine_interest frames.
    expect(machineFrames(transport.sent)).toEqual([]);

    const clickMachineRow = (nodeId: string, searchLabel: string) => {
      const searchInput = container.querySelector<HTMLInputElement>("input[data-fleet-host-search]");
      expect(searchInput, "fleet host search input").not.toBeNull();
      const setNativeValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      act(() => {
        setNativeValue?.call(searchInput, searchLabel);
        searchInput?.dispatchEvent(new Event("input", { bubbles: true }));
      });
      const row = container.querySelector<HTMLElement>(`[data-fleet-machine-row="${nodeId}"]`);
      expect(row, `fleet table row for ${nodeId}`).not.toBeNull();
      act(() => {
        row?.click();
      });
    };

    // 2. Selecting remote #42 sends exactly 1 open_machine + 1 set_machine_interest("focus") for remote-42.
    transport.sent = [];
    clickMachineRow("remote-42", "Worker 042");
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "open:remote-42",
      "interest:remote-42:focus",
    ]);

    // Subsequent FleetSnapshot ticks with identical selection send 0 duplicate frames.
    transport.sent = [];
    act(() => {
      emitFleet();
    });
    expect(machineFrames(transport.sent)).toEqual([]);

    // 3. Switching to remote #77 demotes #42 to summary and opens+focuses #77.
    transport.sent = [];
    clickMachineRow("remote-77", "Worker 077");
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "interest:remote-42:summary",
      "open:remote-77",
      "interest:remote-77:focus",
    ]);

    // 4a. Selecting local machine (machines[0]) demotes #77 to summary and sends 0 frames for local-0.
    transport.sent = [];
    clickMachineRow("local-0", "This Mac");
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "interest:remote-77:summary",
    ]);
    expect(machineFrames(transport.sent).some((f) => f.machine.nodeId === "local-0")).toBe(false);

    // Select #77 again, then unmount FleetMode -> demotes #77 to summary.
    transport.sent = [];
    clickMachineRow("remote-77", "Worker 077");
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "open:remote-77",
      "interest:remote-77:focus",
    ]);

    transport.sent = [];
    act(() => {
      root.unmount();
    });
    container.remove();
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "interest:remote-77:summary",
    ]);
  }, 15_000);

  it("handles visibilitychange hidden/visible and WebSocket reconnect for only the 1 active remote machine (never 100)", () => {
    cleanups.push(installFleetDomShims());
    const { transport, client, emitFleet } = createClientWithFleet(100);
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => {
        root.unmount();
      });
      container.remove();
    });
    const ui: UiState = { ...DEFAULT_UI, mode: "fleet", fleetTab: "table", sidebarOpen: true };

    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1I18n>
            <FleetMode ui={ui} setUi={vi.fn()} top={null} rail={null} />
          </V1I18n>
        </HostProvider>,
      );
    });
    act(() => {
      emitFleet();
    });

    const searchInput = container.querySelector<HTMLInputElement>("input[data-fleet-host-search]");
    expect(searchInput).not.toBeNull();
    const setNativeValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    act(() => {
      setNativeValue?.call(searchInput, "Worker 042");
      searchInput?.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const worker42 = container.querySelector<HTMLElement>('[data-fleet-machine-row="remote-42"]');
    expect(worker42).not.toBeNull();

    transport.sent = [];
    act(() => {
      worker42?.click();
    });
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "open:remote-42",
      "interest:remote-42:focus",
    ]);

    // 6. Document hidden -> demotes ONLY remote-42 to summary (never floods 100 machines).
    transport.sent = [];
    act(() => {
      setDocumentVisibility("hidden");
    });
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "interest:remote-42:summary",
    ]);

    // Returning to visible -> restores ONLY remote-42 (never all 100).
    transport.sent = [];
    act(() => {
      setDocumentVisibility("visible");
    });
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "open:remote-42",
      "interest:remote-42:focus",
    ]);

    // 7. Disconnect (closed) sends 0 machine frames; reconnect (open) re-applies ONLY remote-42.
    transport.sent = [];
    act(() => {
      transport.setState("closed");
    });
    expect(machineFrames(transport.sent)).toEqual([]);

    transport.sent = [];
    act(() => {
      transport.open();
    });
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "open:remote-42",
      "interest:remote-42:focus",
    ]);

    act(() => {
      root.unmount();
    });
    container.remove();
  }, 15_000);

  it("opens+focuses a picked remote machine in MachinesSettingsMain and demotes on switching to This Mac or unmount", () => {
    const { transport, client, emitFleet } = createClientWithFleet(100);
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    function Harness() {
      const [machineId, setMachineId] = useState<string | null>(null);
      return (
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <MachinesSettingsMain machineId={machineId} onSelect={setMachineId} />
        </HostProvider>
      );
    }

    act(() => {
      root.render(<Harness />);
    });
    act(() => {
      emitFleet();
    });

    // Defaults to This Mac (machines[0]): 0 machine frames.
    expect(machineFrames(transport.sent)).toEqual([]);

    const clickMachine = (label: string) => {
      const nav = container.querySelector('nav[aria-label="Machines"]');
      const btn = [...(nav?.querySelectorAll("button") ?? [])].find((b) => b.textContent?.includes(label));
      expect(btn, `settings button for ${label}`).toBeDefined();
      act(() => {
        btn?.click();
      });
    };

    // Picking remote-19 opens & focuses only remote-19.
    transport.sent = [];
    clickMachine("Worker 019");
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "open:remote-19",
      "interest:remote-19:focus",
    ]);

    // Switching back to This Mac demotes remote-19 to summary and sends 0 frames for local-0.
    transport.sent = [];
    clickMachine("This Mac");
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "interest:remote-19:summary",
    ]);

    // Picking remote-88 then unmounting demotes remote-88 to summary.
    transport.sent = [];
    clickMachine("Worker 088");
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "open:remote-88",
      "interest:remote-88:focus",
    ]);

    transport.sent = [];
    act(() => {
      root.unmount();
    });
    container.remove();
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "interest:remote-88:summary",
    ]);
  });

  it("opens+focuses the remote machine in useThread for a remote card, releases on unmount, and sends 0 frames for a local card", () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    cleanups.push(() => client.close());
    transport.open();

    const cardsSub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards",
    );
    expect(cardsSub).toBeDefined();

    const localCard: ThreadCard = {
      ...blankCard("t-local", "thread", "Local thread", "2026-12-01T00:00:01Z", {
        botId: null,
        parent: null,
        model: "m",
        cwd: "/tmp",
      }),
      cardSeq: 1,
    };
    const remoteMachine: MachineRef = { nodeId: "remote-42", name: "Worker 042" };
    const remoteCard: ThreadCard = {
      ...blankCard("t-remote", "thread", "Remote thread", "2026-12-01T00:00:02Z", {
        botId: null,
        parent: null,
        model: "m",
        cwd: "/tmp",
      }),
      cardSeq: 2,
      machine: remoteMachine,
    };

    transport.emit({ type: "card_changed", subId: cardsSub!.subId, card: localCard });
    transport.emit({ type: "card_changed", subId: cardsSub!.subId, card: { ...localCard, id: remoteCard.id } });
    transport.emit({ type: "card_changed", subId: cardsSub!.subId, card: remoteCard });
    transport.emit({ type: "cards_caught_up", subId: cardsSub!.subId, cursor: { epoch: "e", cardSeq: 2 } });

    function ThreadReader({ threadId }: { readonly threadId: string | null }) {
      useThread(threadId);
      return null;
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    // Local card: 0 machine frames.
    transport.sent = [];
    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <ThreadReader threadId="t-local" />
        </HostProvider>,
      );
    });
    expect(machineFrames(transport.sent)).toEqual([]);

    // Remote card: opens + focuses remote-42.
    transport.sent = [];
    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <ThreadReader threadId={threadKey(remoteCard.id, remoteMachine)} />
        </HostProvider>,
      );
    });
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "open:remote-42",
      "interest:remote-42:focus",
    ]);
    expect(transport.sent).toContainEqual(expect.objectContaining({ type: "subscribe_thread", threadId: remoteCard.id, machine: remoteMachine }));

    // Unmount: releases remote-42 back to summary.
    transport.sent = [];
    act(() => {
      root.unmount();
    });
    container.remove();
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "interest:remote-42:summary",
    ]);
  });

  it("tracks HostClient.openMachine lifecycle, ignores stale responses, and resets on disconnect", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    cleanups.push(() => client.close());
    transport.open();

    const remote42: MachineRef = { nodeId: "remote-42", name: "Worker 042" };
    const notifications: string[] = [];
    const unsub = client.watchMachineOpenState(remote42.nodeId, () => {
      notifications.push(client.getMachineOpenState(remote42.nodeId).status);
    });
    cleanups.push(unsub);

    expect(client.getMachineOpenState(remote42.nodeId)).toEqual({ status: "idle" });

    // 1. First open_machine fails -> error state recorded with exact CommandError.
    transport.sent = [];
    const firstPromise = client.openMachine(remote42, "open-req-1");
    expect(client.getMachineOpenState(remote42.nodeId)).toEqual({
      status: "opening",
      machine: remote42,
    });
    const firstFrame = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "open_machine" }> => f.type === "open_machine",
    );
    expect(firstFrame).toMatchObject({
      type: "open_machine",
      clientRequestId: "open-req-1",
      machine: remote42,
    });

    transport.emit({
      type: "command_result",
      reqId: firstFrame!.reqId,
      ok: false,
      error: {
        code: "unavailable",
        reason: "not_available",
        message: "the remote machine could not be reached over Pen 2",
        retryable: true,
      },
    });
    const firstResult = await firstPromise;
    expect(firstResult.ok).toBe(false);
    expect(client.getMachineOpenState(remote42.nodeId)).toEqual({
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

    transport.emit({
      type: "command_result",
      reqId: openFrames[0]!.reqId,
      ok: false,
      error: {
        code: "unavailable",
        reason: "not_available",
        message: "stale failure",
        retryable: true,
      },
    });
    await dial2;
    expect(client.getMachineOpenState(remote42.nodeId)).toEqual({
      status: "opening",
      machine: remote42,
    });

    transport.emit({
      type: "command_result",
      reqId: openFrames[1]!.reqId,
      ok: true,
    });
    const thirdResult = await dial3;
    expect(thirdResult.ok).toBe(true);
    expect(client.getMachineOpenState(remote42.nodeId)).toEqual({
      status: "open",
      machine: remote42,
    });

    // 3. Transport close resets tracked open states back to idle.
    transport.setState("closed");
    expect(client.getMachineOpenState(remote42.nodeId)).toEqual({ status: "idle" });
    expect(notifications).toEqual(["opening", "error", "opening", "opening", "open", "idle"]);
  });

  it("surfaces open_machine errors in FleetMode on remote table row selection and clears them on Retry success", async () => {
    cleanups.push(installFleetDomShims());
    const { transport, client, emitFleet } = createClientWithFleet(3);
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const ui: UiState = { ...DEFAULT_UI, mode: "fleet", fleetTab: "table", sidebarOpen: true };

    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1I18n>
            <FleetMode ui={ui} setUi={vi.fn()} top={null} rail={null} />
          </V1I18n>
        </HostProvider>,
      );
    });
    act(() => {
      emitFleet();
    });

    // Click remote-2 row in FleetMachinesTable -> invokes open_machine + focus interest.
    transport.sent = [];
    const remoteRow = container.querySelector<HTMLElement>('[data-fleet-machine-row="remote-2"]');
    expect(remoteRow).not.toBeNull();
    act(() => {
      remoteRow?.click();
    });

    const firstOpen = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "open_machine" }> => f.type === "open_machine",
    );
    expect(firstOpen).toBeDefined();
    expect(firstOpen?.machine).toEqual({ nodeId: "remote-2", name: "Worker 002" });

    // Host refuses open_machine -> FleetMode renders accessible alert + Retry button.
    await act(async () => {
      transport.emit({
        type: "command_result",
        reqId: firstOpen!.reqId,
        ok: false,
        error: {
          code: "unavailable",
          reason: "not_available",
          message: "the remote machine could not be reached over Pen 2",
          retryable: true,
        },
      });
    });

    const errorBanner = container.querySelector('[data-fleet-open-error="remote-2"]');
    expect(errorBanner).not.toBeNull();
    expect(errorBanner?.getAttribute("role")).toBe("alert");
    expect(errorBanner?.textContent).toContain("Worker 002");
    expect(errorBanner?.textContent).toContain("the remote machine could not be reached over Pen 2");

    // Clicking Retry re-invokes open_machine; host ok clears the alert cleanly.
    transport.sent = [];
    const retryBtn = container.querySelector<HTMLButtonElement>('[data-fleet-open-retry="remote-2"]');
    expect(retryBtn).not.toBeNull();
    act(() => {
      retryBtn?.click();
    });

    const retryOpen = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "open_machine" }> => f.type === "open_machine",
    );
    expect(retryOpen).toBeDefined();
    expect(retryOpen?.machine).toEqual({ nodeId: "remote-2", name: "Worker 002" });

    await act(async () => {
      transport.emit({
        type: "command_result",
        reqId: retryOpen!.reqId,
        ok: true,
      });
    });

    expect(container.querySelector('[data-fleet-open-error="remote-2"]')).toBeNull();

    act(() => {
      root.unmount();
    });
    container.remove();
  }, 15_000);
});
