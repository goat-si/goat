// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FleetMachine, FleetSnapshot, HostSample, HostSettings } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { OutboxEntry } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { MachinesSettingsMain, type MachinesSettingsMainProps } from "./MachinesSettingsPage.tsx";
import { SourceControlSettingsMain } from "./SourceControlSettingsPage.tsx";
import { prefetchAddMachineDialog } from "../fleet/useAddMachine";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(f: ClientFrame) {
    this.sent.push(f);
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frames.add(cb);
    return () => this.frames.delete(cb);
  }
  onState(cb: (s: ConnectionState) => void) {
    this.states.add(cb);
    return () => this.states.delete(cb);
  }
  close() {
    this.setState("closed");
  }
  open() {
    this.setState("open");
  }
  setState(next: ConnectionState) {
    this.state = next;
    for (const cb of this.states) cb(next);
  }
  emit(f: HostFrame) {
    for (const cb of this.frames) cb(f);
  }
}

const memoryOutbox = () => {
  let entries: OutboxEntry[] = [];
  return {
    load: () => entries,
    save: (next: OutboxEntry[]) => {
      entries = next;
    },
  };
};

const since = "2026-12-01T00:00:00.000Z";
const baseSample: HostSample = {
  cpuPercent: 22,
  memoryUsedBytes: 6 * 2 ** 30,
  memoryTotalBytes: 16 * 2 ** 30,
  loadPerCore: 0.4,
  disk: { level: "ok", since, availableBytes: 100 * 2 ** 30, totalBytes: 256 * 2 ** 30 },
  maxThreads: null,
  heavySlots: 0,
  pressure: { level: "ok", since, reasons: [], loadPerCore: 0.4, eventLoopDelayMs: null },
  admission: { running: 2, waiting: 0, waitingThreadIds: [], maxRuns: null },
};

const sampleWithRunning = (running: number): HostSample => ({
  ...baseSample,
  admission: { running, waiting: 0, waitingThreadIds: [], maxRuns: null },
});

type AdditiveSnapshot = FleetSnapshot & {
  readonly home?: {
    readonly nodeId: string;
    readonly name?: string;
    readonly voterCount: number;
    readonly voterNodeIds?: ReadonlyArray<string>;
    readonly healthy?: boolean;
  };
  readonly relay?: {
    readonly bytesToday: number;
    readonly capBytes?: number | null;
    readonly perMachineBytes?: Readonly<Record<string, number>>;
  };
};

function makeMachine(
  nodeId: string,
  name: string,
  overrides?: Partial<FleetMachine["status"]> & {
    readonly work?: FleetMachine["work"];
    readonly sample?: HostSample | null;
    readonly cached?: boolean | null;
  },
): FleetMachine {
  const { work, sample = baseSample, cached, ...statusOverrides } = overrides ?? {};
  return {
    status: {
      machine: { nodeId, name },
      state: "online",
      version: "2.1.0",
      ...statusOverrides,
    },
    sample,
    ...(cached !== undefined ? { cached } : {}),
    ...(work !== undefined ? { work } : {}),
  };
}

function makeHostSettings(overrides?: Partial<HostSettings>): HostSettings {
  return {
    goatBotAlerts: "needs_you",
    newWorktreesStartFromOrigin: true,
    textGenerationModelSelection: { instanceId: "codex", model: "default" },
    sourceControlWritingStyle: "repo_conventions",
    githubAccountChoices: {},
    sourceControlCustomInstructions: "",
    followChangeRequestTemplates: true,
    threadTitleInstructions: "",
    disabledGlobalSkills: [],
    agentToolListing: "core",
    enableAgentThemeWrites: false,
    mcpLazyStartServers: [],
    mcpEagerServers: [],
    disabledBuiltInSkills: [],
    mcpServers: {},
    storageCleanup: {
      worktreeKeepWhen: "always",
      worktreeAfterDays: 14,
      worktreeSettledAfterDays: 7,
      worktreeOnMerge: true,
      worktreeOnDelete: true,
      worktreeUnchanged: true,
      worktreeOnArchive: false,
      worktreeSnapshotChanges: false,
      worktreeKeepRecent: 5,
      worktreeCleanupPreview: true,
      worktreeSnapshotDays: 14,
    },
    snoozePresets: [],
    snoozeLimitedThreads: false,
    autoResumeLimitedThreads: false,
    sidebarAutoSettleOnMerge: true,
    sidebarAutoSettleKeepPullRequests: false,
    keepAwakeWhileAgentsWork: true,
    ...overrides,
  };
}

const cleanups: Array<() => void> = [];

beforeEach(() => {
  localStorage.clear();
});

afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.();
  localStorage.clear();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function mountMachines(
  snapshot: AdditiveSnapshot,
  extraProps: Omit<Partial<MachinesSettingsMainProps>, "machineId" | "onSelect"> & {
    readonly initialMachineId?: string | null;
  } = {},
) {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryOutbox(), cache: null, demo: null });
  cleanups.push(() => client.close());
  transport.open();

  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });

  const { initialMachineId = null, ...restProps } = extraProps;
  function Harness() {
    const [machineId, setMachineId] = useState<string | null>(initialMachineId);
    return (
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <MachinesSettingsMain machineId={machineId} onSelect={setMachineId} {...restProps} />
      </HostProvider>
    );
  }

  act(() => {
    root.render(<Harness />);
  });

  const emitFleet = (nextSnapshot: AdditiveSnapshot = snapshot) => {
    const sub = transport.sent
      .filter((f): f is Extract<ClientFrame, { type: "subscribe_fleet" }> => f.type === "subscribe_fleet")
      .at(-1);
    if (sub) {
      act(() => {
        transport.emit({ type: "fleet", subId: sub.subId, snapshot: nextSnapshot });
      });
    }
  };

  const emitSettings = (settings: HostSettings) => {
    const sub = transport.sent
      .filter((f): f is Extract<ClientFrame, { type: "subscribe_settings" }> => f.type === "subscribe_settings")
      .at(-1);
    if (sub) {
      act(() => {
        transport.emit({ type: "settings", subId: sub.subId, settings });
      });
    }
  };

  const emitHostStatusPhones = (max: number | null, extra: Record<string, unknown> = {}) => {
    const sub = transport.sent
      .filter((f): f is Extract<ClientFrame, { type: "subscribe_host_status" }> => f.type === "subscribe_host_status")
      .at(-1);
    if (sub) {
      act(() => {
        transport.emit({
          type: "host_status",
          subId: sub.subId,
          pressure: { level: "ok", since, reasons: [], loadPerCore: 0.2, eventLoopDelayMs: null },
          disk: { level: "ok", since, availableBytes: 50 * 2 ** 30, totalBytes: 100 * 2 ** 30 },
          admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
          ...(max !== null ? { phones: { max } } : {}),
          ...extra,
        } as HostFrame);
      });
    }
  };

  emitFleet(snapshot);

  return { transport, client, container, emitFleet, emitSettings, emitHostStatusPhones };
}

function findMachineRow(container: HTMLElement, name: string): HTMLButtonElement | undefined {
  const nav = container.querySelector('nav[aria-label="Machines"]');
  return [...(nav?.querySelectorAll("button") ?? [])].find((btn) => btn.textContent?.includes(name));
}

describe("Settings › Machines", () => {
  it.each([
    [null, "CPU", "CPU22%"],
    [0, "Load", "Load0%per core"],
    [1.25, "Load", "Load125%per core"],
  ] as const)("labels a machine with load %s using the measured quantity", (loadPerCore, label, expected) => {
    const sample = { ...baseSample, loadPerCore };
    const { container } = mountMachines(
      { machines: [makeMachine("peer", "Peer", { sample })] },
      { initialMachineId: "peer" },
    );
    const card = [...container.querySelectorAll("div")].find(
      (el) => el.firstElementChild?.textContent === label && el.childElementCount === 2,
    );
    expect(card?.textContent).toBe(expected);
  });

  it("shows a Mac's memory as Activity Monitor's available memory, cached files included", () => {
    // macmini-ts, 2026-12-05 (crates/goat2-fleet/src/memory/fixtures/macos-active-cache.txt): 32 GB, 22 GB of build
    // output cached on the active list. The host now reports Memory Used as app + wired + compressed (7.0 GiB), so
    // 25 GB shows as available; the old free + inactive reading showed 13 GB.
    const sample: HostSample = { ...baseSample, memoryUsedBytes: 7_538_950_144, memoryTotalBytes: 34_359_738_368 };
    const { container } = mountMachines(
      { machines: [makeMachine("mac-mini", "Mac mini", { sample })] },
      { initialMachineId: "mac-mini" },
    );
    const card = [...container.querySelectorAll("div")].find(
      (el) => el.firstElementChild?.textContent === "Memory available" && el.childElementCount === 2,
    );
    expect(card?.textContent).toBe("Memory available25 GBof 32 GB");
    expect(container.textContent).not.toContain("Memory free");
  });

  it("turns Add a machine on when the host can add machines over SSH and opens the dialog", async () => {
    await prefetchAddMachineDialog(); // the dialog is a deferred chunk (Perf-R6)
    const { container, emitHostStatusPhones } = mountMachines({ machines: [makeMachine("local-0", "Studio Box")] });
    // No disabled "Planned" shell while the host has not said it adds machines over SSH: the button is simply absent.
    expect(container.querySelector("[data-machines-add]")).toBeNull();
    expect(container.querySelector("[data-planned]")).toBeNull();
    emitHostStatusPhones(null, { sshConnect: true });
    const add = container.querySelector<HTMLButtonElement>("[data-machines-add]");
    expect(add?.textContent).toContain("Add a machine");
    act(() => add?.click());
    const dialog = document.querySelector('[data-add-machine-dialog]');
    expect(dialog?.textContent).toContain("Connect another machine over SSH.");
  });


  it("shows no Planned shells: only live controls, and Devices once the host serves a phone list", () => {
    const { container, emitHostStatusPhones } = mountMachines({
      machines: [makeMachine("local-0", "Studio Box")],
    });
    expect(container.querySelector("[data-planned], [data-planned-tag]")).toBeNull();
    expect(container.querySelector("[data-phones]")).toBeNull();
    expect(container.querySelector('[data-machine-details]')).not.toBeNull();

    // Once host_status.phones arrives, DevicesSection shows live pairing.
    emitHostStatusPhones(8);
    expect(container.querySelector('[data-phones]')).not.toBeNull();
    expect(container.querySelector('[data-devices-pair]')).not.toBeNull();
  });

  it("shows honest not-reported states when host omits Home and Relay metadata (zero fabricated numbers)", () => {
    const { container } = mountMachines({
      machines: [makeMachine("local-0", "Studio Box"), makeMachine("remote-1", "Worker", { path: "relay" })],
    });

    const homeRow = container.querySelector<HTMLButtonElement>('[data-machines-summary-row="home"]');
    const relayRow = container.querySelector<HTMLButtonElement>('[data-machines-summary-row="relay"]');
    expect(homeRow?.textContent).toContain("Home · Not reported by host");
    expect(relayRow?.textContent).toContain("Relay · Not reported by host");
    expect(relayRow?.textContent).not.toMatch(/\d+\s*MB/);

    act(() => {
      homeRow?.click();
    });
    expect(container.querySelector("[data-home-not-reported]")).not.toBeNull();
    expect(container.querySelector("[data-home-voter-controls]")).toBeNull();

    act(() => {
      container.querySelector<HTMLButtonElement>("[data-machines-breadcrumb-back]")?.click();
    });
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-machines-summary-row="relay"]')?.click();
    });
    expect(container.querySelector("[data-relay-not-reported]")).not.toBeNull();
    expect(container.querySelector("[data-relay-cap-detail]")).toBeNull();
  });

  it("shows host-reported Home & Relay summary rows, drills into breadcrumb subpages, and supports #home/#relay deep-links", () => {
    const snapshot: AdditiveSnapshot = {
      machines: [
        makeMachine("local-0", "Studio Box"),
        makeMachine("remote-1", "Linux Runner", { path: "relay" }),
        makeMachine("remote-2", "Observer"),
      ],
      home: {
        nodeId: "local-0",
        name: "Studio Box",
        voterCount: 2,
        voterNodeIds: ["local-0", "remote-1"],
        healthy: true,
      },
      relay: {
        bytesToday: 120 * 1024 ** 2,
        capBytes: 10 * 1024 ** 3,
        deviceWarningBytes: 5_000_000_000,
        perMachineBytes: { "remote-1": 120 * 1024 ** 2 },
      },
    };
    const { container } = mountMachines(snapshot);

    const homeRow = container.querySelector<HTMLButtonElement>('[data-machines-summary-row="home"]');
    const relayRow = container.querySelector<HTMLButtonElement>('[data-machines-summary-row="relay"]');
    expect(homeRow?.id).toBe("machines-home");
    expect(homeRow?.textContent).toContain("Home: Studio Box · 2 voters · healthy");
    expect(relayRow?.id).toBe("machines-relay");
    expect(relayRow?.textContent).toContain("Relay: 126 MB");
    expect(relayRow?.textContent).not.toContain("of 10 GB");

    // Drill into Machines › Home: renders ONLY host-reported voterNodeIds (2), not machines.length (3).
    act(() => {
      homeRow?.click();
    });
    const homeSubpage = container.querySelector('[data-machines-subpage="home"]');
    expect(homeSubpage?.id).toBe("machines-home");
    expect(homeSubpage?.querySelectorAll("[data-home-voter-row]").length).toBe(2);

    // Without host quorum callbacks, transfer buttons are honestly disabled.
    const setHomeBtn = [...(homeSubpage?.querySelectorAll("button") ?? [])].find(
      (b) => b.textContent === "Set as Home",
    );
    expect(setHomeBtn?.disabled).toBe(true);

    // Return via breadcrumb.
    act(() => {
      container.querySelector<HTMLButtonElement>("[data-machines-breadcrumb-back]")?.click();
    });
    expect(container.querySelector('[data-machines-subpage="home"]')).toBeNull();

    // Direct deep-links via hash="#home" and hash="#relay".
    const deepHome = mountMachines(snapshot, { hash: "#home" });
    expect(deepHome.container.querySelector('[data-machines-subpage="home"]')).not.toBeNull();
    const deepRelay = mountMachines(snapshot, { hash: "#relay" });
    expect(deepRelay.container.querySelector('[data-machines-subpage="relay"]')).not.toBeNull();
  });

  it("hides voter controls on 1 device and hides relay warning below the threshold and shows it at equality", () => {
    // 1 device: voter controls hidden even when host reports Home metadata.
    const single = mountMachines(
      {
        machines: [makeMachine("local-0", "Solo Box")],
        home: { nodeId: "local-0", name: "Solo Box", voterCount: 1, voterNodeIds: ["local-0"], healthy: true },
      },
      { subpage: "home" },
    );
    expect(single.container.querySelector("[data-home-voter-controls]")).toBeNull();
    expect(single.container.querySelector("[data-home-single-device-note]")).not.toBeNull();

    // 80% relay usage: warning hidden.
    const capBytes = 10 * 1024 ** 3;
    const under = mountMachines({
      machines: [makeMachine("local-0", "Studio Box"), makeMachine("remote-1", "Cloud Box", { path: "relay" })],
      relay: { bytesToday: Math.floor(capBytes * 0.8), capBytes, deviceWarningBytes: 5_000_000_000, perMachineBytes: { "remote-1": Math.floor(capBytes * 0.8) } },
    });
    const underSummary = under.container.querySelector('[data-machines-summary-row="relay"]')?.textContent ?? "";
    expect(underSummary).toContain("24 hours");
    expect(underSummary).not.toContain("of 10 GB");
    act(() => {
      under.container.querySelector<HTMLButtonElement>('[data-machines-summary-row="relay"]')?.click();
    });
    expect(under.container.querySelector("[data-relay-cap-detail]")).toBeNull();
    expect(under.container.querySelector('[data-relay-machine-row="local-0"]')?.textContent).toContain("—");

    // Equality: warning shown.
    const atCap = mountMachines({
      machines: [makeMachine("local-0", "Studio Box"), makeMachine("remote-1", "Cloud Box", { path: "relay" })],
      relay: { bytesToday: capBytes, capBytes, deviceWarningBytes: 5_000_000_000, perMachineBytes: { "remote-1": capBytes } },
    });
    const atCapSummary = atCap.container.querySelector('[data-machines-summary-row="relay"]')?.textContent ?? "";
    expect(atCapSummary).toContain("Fleet relay warning at 10.7 GB");
    act(() => {
      atCap.container.querySelector<HTMLButtonElement>('[data-machines-summary-row="relay"]')?.click();
    });
    const capDetail = atCap.container.querySelector("[data-relay-cap-detail]");
    expect(capDetail).not.toBeNull();
    expect(capDetail?.textContent).toContain("Nothing is stopped.");
    expect(capDetail?.textContent).toContain("10.7 GB");
  });

  it.each([4_999_999_999, 5_000_000_000, 5_000_000_001])("shows reported device and fleet warnings at equality: %i", (bytes) => {
    const relay = { bytesToday: bytes * 6, capBytes: 30_000_000_000, deviceWarningBytes: 5_000_000_000, perMachineBytes: { "remote-1": bytes, "remote-3": bytes * 5 } };
    const snapshot = { machines: [makeMachine("local-0", "Studio"), makeMachine("remote-1", "Away", { state: "offline", sample: null }), makeMachine("remote-2", "Unknown"), makeMachine("remote-3", "Other peer")], relay };
    const { container } = mountMachines(snapshot, { initialMachineId: "remote-1" });
    expect(container.querySelector("[data-machine-relay-warning]") !== null).toBe(bytes >= 5_000_000_000);
    expect(container.textContent?.includes("Fleet relay warning at 30 GB")).toBe(bytes >= 5_000_000_000);
    act(() => container.querySelector<HTMLButtonElement>('[data-machines-summary-row="relay"]')?.click());
    expect(container.querySelector('[data-relay-machine-row="remote-1"]')?.textContent?.includes("Device relay warning at 5 GB")).toBe(bytes >= 5_000_000_000);
    expect(container.querySelector('[data-relay-machine-row="remote-2"]')?.textContent).toContain("—");
  });

  it.each([0, undefined])("does not warn for disabled or missing thresholds: %s", (threshold) => {
    const snapshot = {
      machines: [makeMachine("local-0", "Studio"), { ...makeMachine("remote-1", "Away", { state: "offline", sample: null }), relayBytesToday: 100 }],
      ...(threshold === undefined ? {} : { relay: { bytesToday: 100, capBytes: 0, deviceWarningBytes: 0, perMachineBytes: { "remote-1": 100 } } }),
    };
    const { container } = mountMachines(snapshot, { initialMachineId: "remote-1" });
    expect(container.textContent).not.toContain("relay warning");
    expect(container.textContent?.toLowerCase()).not.toContain("quota");
  });

  it("scopes local endpoint in Details, avoids claiming Now on offline peers without lastSeenAt, and omits healthy when host omits it", () => {
    const { container } = mountMachines({
      machines: [
        makeMachine("local-0", "Studio Box"),
        makeMachine("remote-mesh", "Mesh Peer", { path: "direct", directRoute: "tailscale" }),
        makeMachine("remote-guess", "Guess Peer", { path: "direct" }),
        makeMachine("remote-offline", "Unreachable Box", { state: "offline", sample: null }),
      ],
      home: {
        nodeId: "local-0",
        name: "Studio Box",
        voterCount: 2,
        voterNodeIds: ["local-0", "remote-mesh"],
      },
    });

    // Missing home.healthy never fabricates "healthy".
    const homeRowText = container.querySelector('[data-machines-summary-row="home"]')?.textContent ?? "";
    expect(homeRowText).toContain("Home: Studio Box · 2 voters");
    expect(homeRowText).not.toContain("healthy");

    // Current machine Details shows local endpoint + MCP URL.
    const detailsBtn = container.querySelector<HTMLButtonElement>("[data-machine-details] button")!;
    act(() => {
      detailsBtn.click();
    });
    expect(container.querySelector("[data-machine-details-panel]")?.textContent).toContain("/mcp");

    // Switch to remote peer: Details hides local MCP URL, formats route as clean "Direct mesh", and does not show "Now".
    const peerBtn = [...(container.querySelector('nav[aria-label="Machines"]')?.querySelectorAll("button") ?? [])].find(
      (b) => b.textContent?.includes("Mesh Peer"),
    );
    act(() => {
      peerBtn?.click();
    });
    const remotePanel = container.querySelector("[data-machine-details-panel]")!;
    expect(remotePanel.textContent).not.toContain("/mcp");
    expect(remotePanel.textContent).toContain("Direct mesh");
    expect(remotePanel.textContent).not.toContain("tailscale");
    expect(remotePanel.textContent).not.toContain("Now");

    // A peer whose path the host only assumed (path "direct", no route) reads Connected, never Direct.
    const guessBtn = [...(container.querySelector('nav[aria-label="Machines"]')?.querySelectorAll("button") ?? [])].find(
      (b) => b.textContent?.includes("Guess Peer"),
    );
    act(() => {
      guessBtn?.click();
    });
    const guessPanel = container.querySelector("[data-machine-details-panel]")!;
    expect(guessPanel.textContent).toContain("Connected");
    expect(guessPanel.textContent).not.toContain("Direct");

    // Offline peer keeps distinct "Offline" copy (not collapsed into "Switched off").
    const offlineBtn = [...(container.querySelector('nav[aria-label="Machines"]')?.querySelectorAll("button") ?? [])].find(
      (b) => b.textContent?.includes("Unreachable Box"),
    );
    expect(offlineBtn?.textContent).toContain("Offline");
    expect(offlineBtn?.textContent).not.toContain("Switched off");
  });

  it("names no route for a connected peer whose route the host did not name (an older Pen), never Direct", () => {
    const { container } = mountMachines({
      machines: [
        makeMachine("local-0", "Studio Box"),
        makeMachine("remote-old-pen", "Old Pen Peer", { lastSeenAt: "2026-12-05T00:00:00Z" }),
      ],
      home: { nodeId: "local-0", name: "Studio Box", voterCount: 1, voterNodeIds: ["local-0"] },
    });
    const peerBtn = [...(container.querySelector('nav[aria-label="Machines"]')?.querySelectorAll("button") ?? [])].find(
      (b) => b.textContent?.includes("Old Pen Peer"),
    );
    act(() => {
      peerBtn?.click();
    });
    expect(container.querySelector("[data-machine-route-badge]")).toBeNull();
  });

  // TS-2: the detail header names the path the host reported (Tailnet direct, LAN direct, Relay); a route the host only
  // assumed (path direct, no directRoute) and this machine get no badge.
  it.each([
    ["remote-tailnet", { path: "direct", directRoute: "tailscale" }, "tailnet", "Tailnet direct"],
    ["remote-lan", { path: "direct", directRoute: "lan" }, "lan", "LAN direct"],
    ["remote-relay", { path: "relay" }, "relay", "Relay"],
    ["remote-guess", { path: "direct" }, null, null],
  ] as const)("shows the route badge for %s", (id, status, kind, label) => {
    const { container } = mountMachines(
      { machines: [makeMachine("local-0", "Studio Box"), makeMachine(id, "Peer", status)] },
      { initialMachineId: id },
    );
    const badge = container.querySelector("[data-machine-route-badge]");
    expect(badge?.getAttribute("data-machine-route-badge") ?? null).toBe(kind);
    expect(badge?.textContent ?? null).toBe(label);
  });

  it("shows no route badge for this machine", () => {
    const { container } = mountMachines({ machines: [makeMachine("local-0", "Studio Box", { path: "direct", directRoute: "lan" })] });
    expect(container.querySelector("[data-machine-route-badge]")).toBeNull();
  });

  it("names no route in Details for a connected peer whose route the host did not name (an older Pen), never Direct", () => {
    const { container } = mountMachines({
      machines: [
        makeMachine("local-0", "Studio Box"),
        makeMachine("remote-old-pen", "Old Pen Peer", { lastSeenAt: "2026-12-05T00:00:00Z" }),
      ],
      home: { nodeId: "local-0", name: "Studio Box", voterCount: 1, voterNodeIds: ["local-0"] },
    });
    const peerBtn = [...(container.querySelector('nav[aria-label="Machines"]')?.querySelectorAll("button") ?? [])].find(
      (b) => b.textContent?.includes("Old Pen Peer"),
    );
    act(() => {
      peerBtn?.click();
    });
    act(() => {
      container.querySelector<HTMLButtonElement>("[data-machine-details] button")?.click();
    });
    const panel = container.querySelector("[data-machine-details-panel]")?.textContent ?? "";
    expect(panel).not.toContain("Direct");
    expect(panel).not.toContain("Connected");
  });

  it("formats singular/plural peer counts, shows quiet Connect only for unlinked online peers via coordinator, and reserves Switched off for offline peers", () => {
    const machines = [
      makeMachine("local-0", "Studio Box"),
      makeMachine("remote-singular", "Single Worker", {
        state: "online",
        sample: null,
        work: {
          running: 1,
          attention: 0,
          agents: [{ instanceId: "codex", running: 1, attention: 0 }],
        },
      }),
      makeMachine("remote-plural", "Busy Worker", {
        state: "online",
        sample: baseSample,
        work: {
          running: 3,
          attention: 1,
          agents: [
            { instanceId: "codex", running: 2, attention: 1 },
            { instanceId: "claude", running: 1, attention: 0 },
          ],
        },
      }),
      makeMachine("remote-off", "Sleeping Box", { state: "goat_off" }),
    ];

    const { container } = mountMachines({ machines }, { initialMachineId: "remote-singular" });
    const navText = container.querySelector('nav[aria-label="Machines"]')?.textContent ?? "";
    expect(navText).toContain("Online · 1 thread · 1 agent");
    expect(navText).toContain("Online · 4 threads · 2 agents");
    expect(navText).toContain("Switched off");

    // Unlinked online peer (sample: null) shows quiet Connect button.
    const connectBtn = container.querySelector<HTMLButtonElement>('[data-peer-connect="remote-singular"]')!;
    expect(connectBtn).not.toBeNull();
    expect(connectBtn.textContent).toBe("Connect");
    act(() => {
      connectBtn.click();
    });
    expect(connectBtn.textContent).toBe("Connecting…");

    // Already-streaming online peer (non-cached sample) does not show redundant Connect button.
    const busyBtn = [...(container.querySelector('nav[aria-label="Machines"]')?.querySelectorAll("button") ?? [])].find(
      (b) => b.textContent?.includes("Busy Worker"),
    );
    act(() => {
      busyBtn?.click();
    });
    expect(container.querySelector('[role="status"]')?.textContent).toContain("Online · 4 threads · 2 agents");
    expect(container.querySelector('[data-peer-connect="remote-plural"]')).toBeNull();

    // Offline peer shows "Switched off" and no Connect button.
    const sleepingBtn = [...(container.querySelector('nav[aria-label="Machines"]')?.querySelectorAll("button") ?? [])].find(
      (b) => b.textContent?.includes("Sleeping Box"),
    );
    act(() => {
      sleepingBtn?.click();
    });
    expect(container.querySelector('[role="status"]')?.textContent).toContain("Switched off");
    expect(container.querySelector('[data-peer-connect="remote-off"]')).toBeNull();
  });

  it("reads a machine switched Off here as switched off, never online, though the host still reports it online (#4778)", () => {
    const off = makeMachine("remote-off", "Laptop", {
      state: "online", enabled: false, link: { phase: "idle" }, sample: { ...baseSample, loadPerCore: null },
    });
    const machines = [makeMachine("local-0", "Studio Box"), off, makeMachine("remote-on", "Mini", { state: "online", enabled: true, link: { phase: "connected" } })];
    const { container } = mountMachines({ machines }, { initialMachineId: "remote-off" });
    const rows = [...(container.querySelector('nav[aria-label="Machines"]')?.querySelectorAll("button") ?? [])].map((b) => b.textContent ?? "");
    expect(rows.find((row) => row.includes("Laptop"))).toBe("LaptopSwitched off");
    expect(rows.find((row) => row.includes("Mini"))).not.toContain("Switched off");
    const status = container.querySelector('[role="status"]')?.textContent ?? "";
    expect(status).toContain("Switched off");
    expect(status).not.toContain("Online");
    expect(container.textContent).toContain("Load\u2014");
    expect(container.textContent).not.toContain("CPU22%");
    expect(container.querySelector('[data-peer-connect="remote-off"]')).toBeNull();
  });

  it("wires SourceControlSettingsMain to live forge_providers and newWorktreesStartFromOrigin without fake local prefs", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryOutbox(), cache: null, demo: null });
    cleanups.push(() => client.close());
    transport.open();

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <SourceControlSettingsMain />
        </HostProvider>,
      );
    });

    const forgeFrame = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "forge_providers" }> => f.type === "forge_providers",
    );
    expect(forgeFrame).toBeDefined();
    const settingsSub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_settings" }> => f.type === "subscribe_settings",
    );

    await act(async () => {
      transport.emit({
        type: "command_result",
        reqId: forgeFrame!.reqId,
        ok: true,
        value: {
          forgeProviders: [
            {
              kind: "github",
              label: "GitHub",
              executable: "gh",
              status: "available",
              version: "2.60.0",
              installHint: "brew install gh",
              detail: null,
              auth: { status: "authenticated", account: "octocat", host: "github.com", detail: null, accounts: [
                { host: "github.com", account: "octocat", active: true, authenticated: true },
                { host: "github.com", account: "other", active: false, authenticated: true },
              ] },
            },
          ],
        },
      });
      if (settingsSub) {
        transport.emit({
          type: "settings",
          subId: settingsSub.subId,
          settings: makeHostSettings({ newWorktreesStartFromOrigin: true }),
        });
      }
      await Promise.resolve();
    });

    expect(container.querySelector('[data-forge-provider="github"]')?.textContent).toContain("octocat");
    expect(container.querySelector('[data-forge-provider="github"]')?.textContent).toContain("Authenticated");
    const accountPicker = container.querySelector<HTMLSelectElement>('[data-github-account-host="github.com"]')!;
    expect(Array.from(accountPicker.options).map((option) => option.value)).toEqual(["", "octocat", "other"]);
    transport.sent = [];
    act(() => { accountPicker.value = "other"; accountPicker.dispatchEvent(new Event("change", { bubbles: true })); });
    const accountUpdate = transport.sent.find((frame): frame is Extract<ClientFrame, { type: "update_settings" }> => frame.type === "update_settings");
    expect(accountUpdate?.githubAccountChoicePatch).toEqual({ "github.com": "other" });

    transport.sent = [];
    const originSwitch = container.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Start new worktrees from remote by default"]',
    )!;
    act(() => {
      originSwitch.click();
    });
    const updateFrame = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "update_settings" }> => f.type === "update_settings",
    );
    expect(updateFrame?.newWorktreesStartFromOrigin).toBe(false);
  });

  it("renders Online · N threads · M agents for reachable unlinked peers and preserves linked/offline copy", () => {
    const snapshot: FleetSnapshot = {
      machines: [
        {
          status: { machine: { nodeId: "local-0", name: "This Mac" }, state: "online", version: "2.0.0" },
          sample: sampleWithRunning(1),
        },
        {
          status: {
            machine: { nodeId: "peer-busy", name: "Build Studio" },
            state: "online",
            path: null,
            version: "2.0.0",
          },
          work: {
            running: 3,
            attention: 1,
            agents: [
              { instanceId: "codex", running: 2, attention: 0 },
              { instanceId: "claude", running: 1, attention: 1 },
            ],
          },
        },
        {
          status: {
            machine: { nodeId: "peer-measured-zero", name: "Quiet Box" },
            state: "online",
            path: null,
          },
          work: {
            running: 0,
            attention: 0,
            agents: [],
          },
        },
        {
          status: {
            machine: { nodeId: "peer-idle", name: "Mac Mini" },
            state: "online",
            path: null,
          },
        },
        {
          status: {
            machine: { nodeId: "peer-linked", name: "Linux Box" },
            state: "online",
            path: "direct",
            version: "2.0.0",
          },
          sample: sampleWithRunning(2),
        },
        {
          status: {
            machine: { nodeId: "peer-offline", name: "Sleepy Laptop" },
            state: "offline",
            path: null,
          },
        },
      ],
    };

    const { container } = mountMachines(snapshot);

    // Local machine keeps "This machine · 1 running".
    const localRow = findMachineRow(container, "This Mac");
    expect(localRow?.textContent).toContain("This machine · 1 running");

    // Unlinked online peer with work counts renders "Online · 4 threads · 2 agents" and NEVER "Switched off".
    const busyRow = findMachineRow(container, "Build Studio");
    expect(busyRow?.textContent).toContain("Online · 4 threads · 2 agents");
    expect(busyRow?.textContent).not.toContain("Switched off");

    // Unlinked online peer with explicit zero work renders "Online · 0 threads · 0 agents".
    const zeroRow = findMachineRow(container, "Quiet Box");
    expect(zeroRow?.textContent).toContain("Online · 0 threads · 0 agents");
    expect(zeroRow?.textContent).not.toContain("Switched off");

    // Unlinked online peer with unknown counts (no work) renders "Online" without fabricating 0s or "Switched off".
    const idleRow = findMachineRow(container, "Mac Mini");
    expect(idleRow?.textContent).toContain("Online");
    expect(idleRow?.textContent).not.toContain("0 threads");
    expect(idleRow?.textContent).not.toContain("Switched off");

    // Linked online peer without work summary keeps "2 running".
    const linkedRow = findMachineRow(container, "Linux Box");
    expect(linkedRow?.textContent).toContain("2 running");

    // Offline peer renders "Offline".
    const offlineRow = findMachineRow(container, "Sleepy Laptop");
    expect(offlineRow?.textContent).toContain("Offline");

    // Selecting unlinked online peers shows the summary in Detail's status line too (with version when present).
    act(() => {
      busyRow?.click();
    });
    expect(container.querySelector('[role="status"]')?.textContent).toBe("Online · 4 threads · 2 agents · GOAT 2.0.0");
    expect(container.textContent).not.toContain("Switched off");

    act(() => {
      zeroRow?.click();
    });
    expect(container.querySelector('[role="status"]')?.textContent).toBe("Online · 0 threads · 0 agents");
    expect(container.textContent).not.toContain("Switched off");

    act(() => {
      idleRow?.click();
    });
    expect(container.querySelector('[role="status"]')?.textContent).toBe("Online");
    expect(container.textContent).not.toContain("Switched off");

    // Selecting linked online peer shows standard "Online · GOAT 2.0.0".
    act(() => {
      linkedRow?.click();
    });
    expect(container.querySelector('[role="status"]')?.textContent).toBe("Online · GOAT 2.0.0");
  });

  it("sends open_machine on PeerConnectButton click even when focus interest is held, surfaces errors, and clears them on retry success", async () => {
    const machines = [
      makeMachine("local-0", "This Mac", { state: "online", sample: baseSample }),
      makeMachine("remote-unlinked", "Build Studio", {
        state: "online",
        sample: null,
        work: { running: 1, attention: 0, agents: [{ instanceId: "codex", running: 1, attention: 0 }] },
      }),
    ];

    const { container, transport } = mountMachines({ machines }, { initialMachineId: "remote-unlinked" });

    // Initial selection already sent open_machine via useMachineInterest.
    const initialOpens = transport.sent.filter(
      (f): f is Extract<ClientFrame, { type: "open_machine" }> => f.type === "open_machine",
    );
    expect(initialOpens).toHaveLength(1);
    expect(initialOpens[0]?.machine).toEqual({ nodeId: "remote-unlinked", name: "Build Studio" });

    // Clicking Connect must still explicitly invoke open_machine (nudging a backing-off link).
    transport.sent = [];
    const connectBtn = container.querySelector<HTMLButtonElement>('[data-peer-connect="remote-unlinked"]');
    expect(connectBtn).not.toBeNull();
    expect(connectBtn?.textContent).toBe("Connect");

    act(() => {
      connectBtn?.click();
    });
    expect(connectBtn?.textContent).toBe("Connecting…");
    expect(connectBtn?.disabled).toBe(true);

    const explicitOpen = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "open_machine" }> => f.type === "open_machine",
    );
    expect(explicitOpen).toBeDefined();
    expect(explicitOpen?.machine).toEqual({ nodeId: "remote-unlinked", name: "Build Studio" });

    // Host refuses open_machine -> button re-enables for retry and surfaces the refusal alert.
    await act(async () => {
      transport.emit({
        type: "command_result",
        reqId: explicitOpen!.reqId,
        ok: false,
        error: {
          code: "unavailable",
          reason: "not_available",
          message: "the remote machine could not be reached over Pen 2",
          retryable: true,
        },
      });
    });

    expect(connectBtn?.textContent).toBe("Connect");
    expect(connectBtn?.disabled).toBe(false);
    const errorAlert = container.querySelector('[data-peer-connect-error="remote-unlinked"]');
    expect(errorAlert).not.toBeNull();
    expect(errorAlert?.getAttribute("role")).toBe("alert");
    expect(errorAlert?.textContent).toContain("the remote machine could not be reached over Pen 2");

    // Clicking Connect again retries open_machine; ok response clears the alert.
    transport.sent = [];
    act(() => {
      connectBtn?.click();
    });
    const retryOpen = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "open_machine" }> => f.type === "open_machine",
    );
    expect(retryOpen).toBeDefined();

    await act(async () => {
      transport.emit({
        type: "command_result",
        reqId: retryOpen!.reqId,
        ok: true,
      });
    });

    expect(container.querySelector('[data-peer-connect-error="remote-unlinked"]')).toBeNull();
  });
  it("frees PeerConnectButton when an accepted open brings no live sample within the bounded wait, and after a refusal", async () => {
    const quiet = makeMachine("remote-quiet", "Quiet Box", { state: "online", sample: null });
    const local = makeMachine("local-0", "This Mac", { state: "online", sample: baseSample });
    const { container, transport, emitFleet } = mountMachines(
      { machines: [local, quiet] },
      { initialMachineId: "remote-quiet" },
    );
    const opens = () =>
      transport.sent.filter((f): f is Extract<ClientFrame, { type: "open_machine" }> => f.type === "open_machine");
    const button = () => container.querySelector<HTMLButtonElement>('[data-peer-connect="remote-quiet"]');

    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      // The host accepts the open, but no live sample follows: the button waits, bounded, then frees up as a retry.
      act(() => {
        button()?.click();
      });
      const accepted = opens().at(-1)!;
      await act(async () => {
        transport.emit({ type: "command_result", reqId: accepted.reqId, ok: true });
      });
      expect(button()?.textContent).toBe("Connecting…");
      expect(button()?.disabled).toBe(true);
      act(() => {
        vi.advanceTimersByTime(14_999);
      });
      expect(button()?.disabled).toBe(true);
      act(() => {
        vi.advanceTimersByTime(1);
      });
      expect(button()?.disabled).toBe(false);
      expect(button()?.textContent).toBe("Try again");

      // The retry is refused: the button frees up at once and the host's message shows on the page.
      act(() => {
        button()?.click();
      });
      expect(button()?.disabled).toBe(true);
      const refused = opens().at(-1)!;
      await act(async () => {
        transport.emit({
          type: "command_result",
          reqId: refused.reqId,
          ok: false,
          error: {
            code: "unavailable",
            reason: "not_available",
            message: "connected to the remote machine, but its status could not be read",
            retryable: true,
          },
        });
      });
      expect(button()?.disabled).toBe(false);
      expect(button()?.textContent).toBe("Connect");
      expect(container.querySelector('[data-peer-connect-error="remote-quiet"]')?.textContent).toContain(
        "its status could not be read",
      );

      // An accepted open whose live sample arrives in time removes the button; its pending wait never fires.
      act(() => {
        button()?.click();
      });
      const live = opens().at(-1)!;
      await act(async () => {
        transport.emit({ type: "command_result", reqId: live.reqId, ok: true });
      });
      emitFleet({ machines: [local, { ...quiet, sample: baseSample }] });
      expect(button()).toBeNull();
      act(() => {
        vi.advanceTimersByTime(15_000);
      });
      expect(button()).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
});
