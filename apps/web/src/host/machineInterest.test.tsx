// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot, HostSample, MachineInterest, MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "./client.ts";
import { blankCard } from "./fakeHost.ts";
import { HostProvider, useThread } from "./HostProvider.tsx";
import { MachineInterestCoordinator } from "./machineInterest.ts";
import type { OutboxEntry } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "./wire.ts";
import { FleetMode } from "../fleet/FleetMode.tsx";
import { MachinesSettingsMain } from "../settings/MachinesSettingsPage.tsx";
import { DEFAULT_UI, type UiState } from "../ui-state/uiState.ts";
import { V1I18n } from "@v1/surfaces";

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

    // 1. Overview / sidebar with 100 remote machines: 0 open_machine and 0 set_machine_interest frames.
    expect(machineFrames(transport.sent)).toEqual([]);

    const clickSidebarButton = (label: string) => {
      const nav = container.querySelector('nav[aria-label="Machines"]');
      const btn = [...(nav?.querySelectorAll("button") ?? [])].find((b) => b.textContent?.includes(label));
      expect(btn, `sidebar button for ${label}`).toBeDefined();
      act(() => {
        btn?.click();
      });
    };

    // 2. Selecting remote #42 sends exactly 1 open_machine + 1 set_machine_interest("focus") for remote-42.
    transport.sent = [];
    clickSidebarButton("Worker 042");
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
    clickSidebarButton("Worker 077");
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "interest:remote-42:summary",
      "open:remote-77",
      "interest:remote-77:focus",
    ]);

    // 4a. Selecting local machine (machines[0]) demotes #77 to summary and sends 0 frames for local-0.
    transport.sent = [];
    clickSidebarButton("This Mac");
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "interest:remote-77:summary",
    ]);
    expect(machineFrames(transport.sent).some((f) => f.machine.nodeId === "local-0")).toBe(false);

    // Select #77 again, then unmount FleetMode -> demotes #77 to summary.
    transport.sent = [];
    clickSidebarButton("Worker 077");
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

    const nav = container.querySelector('nav[aria-label="Machines"]');
    const worker42 = [...(nav?.querySelectorAll("button") ?? [])].find((b) => b.textContent?.includes("Worker 042"));
    expect(worker42).toBeDefined();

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
          <ThreadReader threadId="t-remote" />
        </HostProvider>,
      );
    });
    expect(summarizeFrames(machineFrames(transport.sent))).toEqual([
      "open:remote-42",
      "interest:remote-42:focus",
    ]);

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
});
