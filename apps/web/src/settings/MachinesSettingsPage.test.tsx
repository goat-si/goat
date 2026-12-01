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
import { machinesPrefs } from "./machines/machinePrefs.ts";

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

function makeMachine(
  nodeId: string,
  name: string,
  overrides?: Partial<FleetMachine["status"]> & { readonly work?: FleetMachine["work"] },
): FleetMachine {
  const { work, ...statusOverrides } = overrides ?? {};
  return {
    status: {
      machine: { nodeId, name },
      state: "online",
      version: "2.1.0",
      ...statusOverrides,
    },
    sample: baseSample,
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
  machinesPrefs.resetForTest();
});

afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.();
  localStorage.clear();
  machinesPrefs.resetForTest();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function mountMachines(
  machines: FleetMachine[],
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

  const emitFleet = (nextMachines: FleetMachine[] = machines) => {
    const sub = transport.sent
      .filter((f): f is Extract<ClientFrame, { type: "subscribe_fleet" }> => f.type === "subscribe_fleet")
      .at(-1);
    const snapshot: FleetSnapshot = { machines: nextMachines };
    if (sub) {
      act(() => {
        transport.emit({ type: "fleet", subId: sub.subId, snapshot });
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

  emitFleet(machines);

  return { transport, client, container, emitFleet, emitSettings };
}

function setInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("Settings › Machines", () => {
  it("removes all 6 machines-* keys from planned registry and renders zero Planned badges", () => {
    const keys = Object.keys(PLANNED);
    expect(keys).not.toContain("machines-run-agents");
    expect(keys).not.toContain("machines-connect");
    expect(keys).not.toContain("machines-phone-notifications");
    expect(keys).not.toContain("machines-pairing");
    expect(keys).not.toContain("machines-add");
    expect(keys).not.toContain("machines-details");

    const { container } = mountMachines([makeMachine("local-0", "Studio Box")]);
    expect(container.querySelectorAll("[data-planned]").length).toBe(0);
    expect(container.textContent).not.toContain("Planned");
  });

  it("shows Home & Relay summary rows, drills into breadcrumb subpages, and supports deep-link anchors", () => {
    const machines = [
      makeMachine("local-0", "Studio Box"),
      makeMachine("remote-1", "Linux Runner", { path: "relay" }),
    ];
    const { container } = mountMachines(machines, {
      relayUsage: { usedBytes: 120 * 1024 * 1024, capBytes: 10 * 1024 ** 3 },
    });

    const homeRow = container.querySelector<HTMLButtonElement>('[data-machines-summary-row="home"]');
    const relayRow = container.querySelector<HTMLButtonElement>('[data-machines-summary-row="relay"]');
    expect(homeRow?.id).toBe("machines-home");
    expect(homeRow?.textContent).toContain("Home: Studio Box · 2 voters · healthy");
    expect(relayRow?.id).toBe("machines-relay");
    expect(relayRow?.textContent).toContain("Relay: 120 MB today");
    expect(relayRow?.textContent).not.toContain("of 10 GB");

    // Drill into Machines › Home.
    act(() => {
      homeRow?.click();
    });
    const homeSubpage = container.querySelector('[data-machines-subpage="home"]');
    expect(homeSubpage?.id).toBe("machines-home");
    expect(container.textContent).toContain("Machines");
    expect(container.textContent).toContain("Fleet voters");

    // Return via breadcrumb.
    const backBtn = container.querySelector<HTMLButtonElement>("[data-machines-breadcrumb-back]");
    act(() => {
      backBtn?.click();
    });
    expect(container.querySelector('[data-machines-subpage="home"]')).toBeNull();

    // Drill into Machines › Relay.
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-machines-summary-row="relay"]')?.click();
    });
    const relaySubpage = container.querySelector('[data-machines-subpage="relay"]');
    expect(relaySubpage?.id).toBe("machines-relay");
    expect(relaySubpage?.querySelector("[data-relay-cap-detail]")).toBeNull();

    // Direct deep-link via hash="#home" and hash="#relay".
    const deepHome = mountMachines(machines, { hash: "#home" });
    expect(deepHome.container.querySelector('[data-machines-subpage="home"]')).not.toBeNull();
    const deepRelay = mountMachines(machines, { hash: "#relay" });
    expect(deepRelay.container.querySelector('[data-machines-subpage="relay"]')).not.toBeNull();
  });

  it("hides voter controls completely when there is 1 device and shows voter designation/step-down on 2+ devices", () => {
    const single = mountMachines([makeMachine("local-0", "Solo Workstation")], { subpage: "home" });
    expect(single.container.querySelector("[data-home-voter-controls]")).toBeNull();
    expect(single.container.querySelector("[data-home-single-device-note]")).not.toBeNull();

    const multi = mountMachines(
      [makeMachine("local-0", "Studio Box"), makeMachine("remote-1", "Build Server")],
      { subpage: "home" },
    );
    expect(multi.container.querySelector("[data-home-voter-controls]")).not.toBeNull();
    expect(multi.container.querySelectorAll("[data-home-voter-row]").length).toBe(2);

    const setAsHomeBtn = [...multi.container.querySelectorAll("button")].find(
      (b) => b.textContent === "Set as Home",
    );
    expect(setAsHomeBtn).toBeDefined();
    act(() => {
      setAsHomeBtn?.click();
    });
    expect(multi.container.textContent).toContain("Home role transferred to Build Server.");
    expect(machinesPrefs.get().designatedHomeNodeId).toBe("remote-1");

    const stepDownBtn = [...multi.container.querySelectorAll("button")].find(
      (b) => b.textContent === "Step down",
    );
    expect(stepDownBtn).toBeDefined();
    act(() => {
      stepDownBtn?.click();
    });
    expect(machinesPrefs.get().designatedHomeNodeId).toBe("local-0");
  });

  it("hides relay cap detail below 80% and displays it at >= 80%", () => {
    const machines = [makeMachine("local-0", "Studio Box"), makeMachine("remote-1", "Cloud Box", { path: "relay" })];
    const capBytes = 10 * 1024 ** 3;

    // 79%: cap hidden.
    const under = mountMachines(machines, {
      relayUsage: { usedBytes: Math.floor(capBytes * 0.79), capBytes },
    });
    const underSummary = under.container.querySelector('[data-machines-summary-row="relay"]')?.textContent ?? "";
    expect(underSummary).toContain("today");
    expect(underSummary).not.toContain("of 10 GB");

    act(() => {
      under.container.querySelector<HTMLButtonElement>('[data-machines-summary-row="relay"]')?.click();
    });
    expect(under.container.querySelector("[data-relay-cap-detail]")).toBeNull();

    // 80%: cap shown.
    const atCap = mountMachines(machines, {
      relayUsage: { usedBytes: Math.ceil(capBytes * 0.8), capBytes },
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

  it("wires all 6 unstubbed machine controls interactively (run agents, connect, phone notifications, pairing, add machine, details)", async () => {
    const { transport, container, emitSettings } = mountMachines([makeMachine("local-0", "Studio Box")]);
    emitSettings(makeHostSettings({ goatBotAlerts: "needs_you" }));

    // 1. Run agents switch persists in localStorage.
    const runAgentsSwitch = container.querySelector<HTMLButtonElement>('[data-machine-control="run-agents"]')!;
    expect(runAgentsSwitch.getAttribute("aria-checked")).toBe("true");
    act(() => {
      runAgentsSwitch.click();
    });
    expect(runAgentsSwitch.getAttribute("aria-checked")).toBe("false");
    expect(machinesPrefs.prefsFor("local-0").runAgents).toBe(false);

    // 2. Let other devices connect switch toggles cleanly with live reachability chips.
    const connectSwitch = container.querySelector<HTMLButtonElement>('[data-machine-control="allow-connections"]')!;
    expect(connectSwitch.getAttribute("aria-checked")).toBe("true");
    expect(container.textContent).toContain("Same network");
    expect(container.textContent).toContain("Tailnet");
    expect(container.textContent).toContain("Direct");
    act(() => {
      connectSwitch.click();
    });
    expect(connectSwitch.getAttribute("aria-checked")).toBe("false");

    // 3. Phone notifications switch sends update_settings { goatBotAlerts }.
    const phoneSwitch = container.querySelector<HTMLButtonElement>('[data-machine-control="phone-notifications"]')!;
    expect(phoneSwitch.getAttribute("aria-checked")).toBe("true");
    transport.sent = [];
    act(() => {
      phoneSwitch.click();
    });
    const updateFrame = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "update_settings" }> => f.type === "update_settings",
    );
    expect(updateFrame).toBeDefined();
    expect(updateFrame?.goatBotAlerts).toBe("off");
    await act(async () => {
      transport.emit({ type: "command_result", reqId: updateFrame!.reqId, ok: true });
      await Promise.resolve();
    });
    expect(phoneSwitch.getAttribute("aria-checked")).toBe("false");

    // 4. Pairing section works even before host_status.phones capacity arrives (no Planned badge).
    const pairBtn = container.querySelector<HTMLButtonElement>("[data-devices-pair]")!;
    expect(pairBtn).not.toBeNull();
    expect(pairBtn.disabled).toBe(false);
    transport.sent = [];
    act(() => {
      pairBtn.click();
    });
    const inviteFrame = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "create_phone_invite" }> => f.type === "create_phone_invite",
    );
    expect(inviteFrame).toBeDefined();
    await act(async () => {
      transport.emit({
        type: "command_result",
        reqId: inviteFrame!.reqId,
        ok: true,
        value: {
          phoneInvite: {
            inviteId: "inv-1",
            qr: "goat://pair/test-secret",
            expiresAt: new Date(Date.now() + 300_000).toISOString(),
          },
        },
      });
      await Promise.resolve();
    });
    expect(container.querySelector("[data-phone-invite]")).not.toBeNull();

    // 5. Add a machine button opens inline drawer and calls open_machine.
    const addBtn = container.querySelector<HTMLButtonElement>("[data-machines-add-button]")!;
    act(() => {
      addBtn.click();
    });
    const drawer = container.querySelector("[data-add-machine-drawer]")!;
    expect(drawer).not.toBeNull();
    const nodeInput = drawer.querySelector<HTMLInputElement>('input[aria-label="Peer node ID"]')!;
    const nameInput = drawer.querySelector<HTMLInputElement>('input[aria-label="Display name (optional)"]')!;
    act(() => {
      setInputValue(nodeInput, "node-gpu-01");
      setInputValue(nameInput, "GPU Box");
    });
    transport.sent = [];
    const connectMachineBtn = [...drawer.querySelectorAll("button")].find(
      (b) => b.textContent === "Connect machine",
    )!;
    act(() => {
      connectMachineBtn.click();
    });
    const openFrame = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "open_machine" }> => f.type === "open_machine",
    );
    expect(openFrame?.machine).toEqual({ nodeId: "node-gpu-01", name: "GPU Box" });
    await act(async () => {
      transport.emit({ type: "command_result", reqId: openFrame!.reqId, ok: true });
      await Promise.resolve();
    });
    expect(drawer.textContent).toContain("Connection request sent to GPU Box.");

    // 6. Details disclosure expands and shows real diagnostics.
    const detailsSection = container.querySelector("[data-machine-details]")!;
    const detailsBtn = detailsSection.querySelector<HTMLButtonElement>("button")!;
    expect(detailsBtn.getAttribute("aria-expanded")).toBe("false");
    act(() => {
      detailsBtn.click();
    });
    expect(detailsBtn.getAttribute("aria-expanded")).toBe("true");
    const panel = detailsSection.querySelector("[data-machine-details-panel]")!;
    expect(panel.textContent).toContain("local-0");
    expect(panel.textContent).toContain("GOAT 2.1.0");
    expect(panel.textContent).toContain("/mcp");
  });

  it("shows online peer thread/agent counts with quiet Connect button and reserves Switched off for offline peers", async () => {
    const machines = [
      makeMachine("local-0", "Studio Box"),
      makeMachine("remote-online", "Compute Node", {
        state: "online",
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

    const { transport, container } = mountMachines(machines, { initialMachineId: "remote-online" });
    const navText = container.querySelector('nav[aria-label="Machines"]')?.textContent ?? "";
    expect(navText).toContain("Online · 4 threads · 2 agents");
    expect(navText).toContain("Switched off");

    const status = container.querySelector('[role="status"]')?.textContent ?? "";
    expect(status).toContain("Online · 4 threads · 2 agents");
    expect(status).not.toContain("Switched off");

    const connectBtn = container.querySelector<HTMLButtonElement>('[data-peer-connect="remote-online"]')!;
    expect(connectBtn).not.toBeNull();
    expect(connectBtn.textContent).toBe("Connect");

    transport.sent = [];
    act(() => {
      connectBtn.click();
    });
    const openFrame = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "open_machine" }> => f.type === "open_machine",
    );
    const interestFrame = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "set_machine_interest" }> => f.type === "set_machine_interest",
    );
    expect(openFrame?.machine.nodeId).toBe("remote-online");
    expect(interestFrame?.machine.nodeId).toBe("remote-online");
    expect(interestFrame?.level).toBe("focus");

    await act(async () => {
      transport.emit({ type: "command_result", reqId: openFrame!.reqId, ok: true });
      transport.emit({ type: "command_result", reqId: interestFrame!.reqId, ok: true });
      await Promise.resolve();
    });
    expect(connectBtn.textContent).toBe("Connected");

    // Select offline peer -> shows "Switched off" and no Connect button.
    const sleepingBtn = [...(container.querySelector('nav[aria-label="Machines"]')?.querySelectorAll("button") ?? [])].find(
      (b) => b.textContent?.includes("Sleeping Box"),
    );
    act(() => {
      sleepingBtn?.click();
    });
    expect(container.querySelector('[role="status"]')?.textContent).toContain("Switched off");
    expect(container.querySelector('[data-peer-connect="remote-off"]')).toBeNull();
  });
});
