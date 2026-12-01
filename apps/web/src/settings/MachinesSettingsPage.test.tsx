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
import { PLANNED } from "../planned/registry.ts";
import { MachinesSettingsMain, type MachinesSettingsMainProps } from "./MachinesSettingsPage.tsx";
import { SourceControlSettingsMain } from "./SourceControlSettingsPage.tsx";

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
    threadTitleInstructions: "",
    disabledGlobalSkills: [],
    agentToolListing: "core",
    enableAgentThemeWrites: false,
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

  const emitHostStatusPhones = (max: number | null) => {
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
        });
      });
    }
  };

  emitFleet(snapshot);

  return { transport, client, container, emitFleet, emitSettings, emitHostStatusPhones };
}

describe("Settings › Machines", () => {
  it("keeps genuinely live controls un-planned and gates unimplemented host controls honestly as Planned", () => {
    const keys = Object.keys(PLANNED);
    expect(keys).not.toContain("machines-phone-notifications");
    expect(keys).not.toContain("machines-details");
    expect(keys).toContain("machines-run-agents");
    expect(keys).toContain("machines-connect");
    expect(keys).toContain("machines-pairing");
    expect(keys).toContain("machines-add");

    const { container, emitHostStatusPhones } = mountMachines({
      machines: [makeMachine("local-0", "Studio Box")],
    });
    expect(container.querySelector('[data-planned="machines-run-agents"]')).not.toBeNull();
    expect(container.querySelector('[data-planned="machines-connect"]')).not.toBeNull();
    expect(container.querySelector('[data-planned="machines-add"]')).not.toBeNull();
    expect(container.querySelector('[data-planned-tag="machines-pairing"]')).not.toBeNull();
    expect(container.querySelector('[data-machine-control="phone-notifications"]')).not.toBeNull();
    expect(container.querySelector('[data-machine-details]')).not.toBeNull();

    // Once host_status.phones arrives, DevicesSection flips cleanly to live pairing.
    emitHostStatusPhones(8);
    expect(container.querySelector('[data-planned-tag="machines-pairing"]')).toBeNull();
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
        perMachineBytes: { "remote-1": 120 * 1024 ** 2 },
      },
    };
    const { container } = mountMachines(snapshot);

    const homeRow = container.querySelector<HTMLButtonElement>('[data-machines-summary-row="home"]');
    const relayRow = container.querySelector<HTMLButtonElement>('[data-machines-summary-row="relay"]');
    expect(homeRow?.id).toBe("machines-home");
    expect(homeRow?.textContent).toContain("Home: Studio Box · 2 voters · healthy");
    expect(relayRow?.id).toBe("machines-relay");
    expect(relayRow?.textContent).toContain("Relay: 120 MB today");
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

  it("hides voter controls on 1 device and hides relay cap detail below 80% while showing it at >= 80%", () => {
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

    // 79% relay usage: cap hidden.
    const capBytes = 10 * 1024 ** 3;
    const under = mountMachines({
      machines: [makeMachine("local-0", "Studio Box"), makeMachine("remote-1", "Cloud Box", { path: "relay" })],
      relay: { bytesToday: Math.floor(capBytes * 0.79), capBytes, perMachineBytes: { "remote-1": Math.floor(capBytes * 0.79) } },
    });
    const underSummary = under.container.querySelector('[data-machines-summary-row="relay"]')?.textContent ?? "";
    expect(underSummary).toContain("today");
    expect(underSummary).not.toContain("of 10 GB");
    act(() => {
      under.container.querySelector<HTMLButtonElement>('[data-machines-summary-row="relay"]')?.click();
    });
    expect(under.container.querySelector("[data-relay-cap-detail]")).toBeNull();
    expect(under.container.querySelector('[data-relay-machine-row="local-0"]')?.textContent).toContain("—");

    // 80% relay usage: cap shown.
    const atCap = mountMachines({
      machines: [makeMachine("local-0", "Studio Box"), makeMachine("remote-1", "Cloud Box", { path: "relay" })],
      relay: { bytesToday: Math.ceil(capBytes * 0.8), capBytes, perMachineBytes: { "remote-1": Math.ceil(capBytes * 0.8) } },
    });
    const atCapSummary = atCap.container.querySelector('[data-machines-summary-row="relay"]')?.textContent ?? "";
    expect(atCapSummary).toContain("of 10 GB");
    act(() => {
      atCap.container.querySelector<HTMLButtonElement>('[data-machines-summary-row="relay"]')?.click();
    });
    const capDetail = atCap.container.querySelector("[data-relay-cap-detail]");
    expect(capDetail).not.toBeNull();
    expect(capDetail?.textContent).toContain("80%");
    expect(capDetail?.textContent).toContain("10 GB");
  });

  it("preserves needs_you_and_results across phone notification toggle round-trip and scopes local endpoint in Details", async () => {
    const { transport, container, emitSettings } = mountMachines({
      machines: [
        makeMachine("local-0", "Studio Box"),
        makeMachine("remote-mesh", "Mesh Peer", { path: "direct", directRoute: "tailscale" }),
      ],
    });
    emitSettings(makeHostSettings({ goatBotAlerts: "needs_you_and_results" }));

    const phoneSwitch = container.querySelector<HTMLButtonElement>('[data-machine-control="phone-notifications"]')!;
    expect(phoneSwitch.getAttribute("aria-checked")).toBe("true");

    // Toggle off -> sends "off".
    transport.sent = [];
    act(() => {
      phoneSwitch.click();
    });
    const offFrame = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "update_settings" }> => f.type === "update_settings",
    );
    expect(offFrame?.goatBotAlerts).toBe("off");
    await act(async () => {
      transport.emit({ type: "command_result", reqId: offFrame!.reqId, ok: true });
      await Promise.resolve();
    });
    expect(phoneSwitch.getAttribute("aria-checked")).toBe("false");

    // Toggle back on -> restores "needs_you_and_results" (does NOT clobber to "needs_you").
    transport.sent = [];
    act(() => {
      phoneSwitch.click();
    });
    const onFrame = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "update_settings" }> => f.type === "update_settings",
    );
    expect(onFrame?.goatBotAlerts).toBe("needs_you_and_results");

    // Current machine Details shows local endpoint + MCP URL.
    const detailsBtn = container.querySelector<HTMLButtonElement>("[data-machine-details] button")!;
    act(() => {
      detailsBtn.click();
    });
    expect(container.querySelector("[data-machine-details-panel]")?.textContent).toContain("/mcp");

    // Switch to remote peer: Details hides local MCP URL and formats route as clean "Direct mesh".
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
              auth: { status: "authenticated", account: "octocat", host: "github.com", detail: null },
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
});
