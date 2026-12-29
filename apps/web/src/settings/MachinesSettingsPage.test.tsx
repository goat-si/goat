// @vitest-environment jsdom
import { act, useState, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FleetMachine, FleetSnapshot, HostSample, HostSettings } from "@goat2/contracts-rs";
import { defaultFakeHostSettings } from "../host/fake-host/helpers.ts";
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
  send(f: ClientFrame) { this.sent.push(f); }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => this.frames.delete(cb); }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => this.states.delete(cb); }
  close() { this.setState("closed"); }
  open() { this.setState("open"); }
  setState(next: ConnectionState) { this.state = next; for (const cb of this.states) cb(next); }
  emit(f: HostFrame) { for (const cb of this.frames) cb(f); }
}

const memoryOutbox = () => {
  let entries: OutboxEntry[] = [];
  return { load: () => entries, save: (next: OutboxEntry[]) => { entries = next; } };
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
  readonly home?: { readonly nodeId: string; readonly name?: string; readonly voterCount: number; readonly voterNodeIds?: ReadonlyArray<string>; readonly healthy?: boolean };
  readonly relay?: { readonly bytesToday: number; readonly capBytes?: number | null; readonly deviceWarningBytes?: number | null; readonly perMachineBytes?: Readonly<Record<string, number>> };
};

function makeMachine(
  nodeId: string,
  name: string,
  overrides?: Omit<Partial<FleetMachine["status"]>, "version"> & { readonly version?: string | null | undefined; readonly work?: FleetMachine["work"]; readonly sample?: HostSample | null; readonly cached?: boolean | null },
): FleetMachine {
  const { work, sample = baseSample, cached, version, ...statusOverrides } = overrides ?? {};
  const hasExplicitVersion = overrides !== undefined && "version" in overrides;
  return {
    status: {
      machine: { nodeId, name },
      state: "online",
      ...(!hasExplicitVersion ? { version: "2.1.0" } : version !== undefined ? { version } : {}),
      ...statusOverrides,
    },
    sample,
    ...(cached !== undefined ? { cached } : {}),
    ...(work !== undefined ? { work } : {}),
  };
}

const cleanups: Array<() => void> = [];
beforeEach(() => localStorage.clear());
afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.();
  localStorage.clear();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function mountWithHost(element: ReactElement) {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryOutbox(), cache: null, demo: null });
  cleanups.push(() => client.close());
  transport.open();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanups.push(() => { act(() => root.unmount()); container.remove(); });
  act(() => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>{element}</HostProvider>));
  const framesOf = <T extends ClientFrame["type"]>(type: T) =>
    transport.sent.filter((f): f is Extract<ClientFrame, { type: T }> => f.type === type);
  return { transport, client, container, framesOf };
}

function mountMachines(
  snapshot: AdditiveSnapshot,
  extraProps: Omit<Partial<MachinesSettingsMainProps>, "machineId" | "onSelect"> & { readonly initialMachineId?: string | null } = {},
) {
  const { initialMachineId = null, ...restProps } = extraProps;
  function Harness() {
    const [machineId, setMachineId] = useState<string | null>(initialMachineId);
    return <MachinesSettingsMain machineId={machineId} onSelect={setMachineId} {...restProps} />;
  }
  const { transport, client, container, framesOf } = mountWithHost(<Harness />);
  const emitSub = <T extends "subscribe_fleet" | "subscribe_settings" | "subscribe_host_status">(
    subType: T,
    build: (subId: string) => HostFrame,
  ) => {
    const sub = framesOf(subType).at(-1);
    if (sub && "subId" in sub && typeof sub.subId === "string") act(() => transport.emit(build(sub.subId)));
  };
  const emitFleet = (nextSnapshot: AdditiveSnapshot = snapshot) =>
    emitSub("subscribe_fleet", (subId) => ({ type: "fleet", subId, snapshot: nextSnapshot }));
  const emitSettings = (settings: HostSettings) =>
    emitSub("subscribe_settings", (subId) => ({ type: "settings", subId, settings }));
  const emitHostStatusPhones = (max: number | null, extra: Record<string, unknown> = {}) =>
    emitSub(
      "subscribe_host_status",
      (subId) =>
        ({
          type: "host_status",
          subId,
          pressure: { level: "ok", since, reasons: [], loadPerCore: 0.2, eventLoopDelayMs: null },
          disk: { level: "ok", since, availableBytes: 50 * 2 ** 30, totalBytes: 100 * 2 ** 30 },
          admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
          ...(max !== null ? { phones: { max } } : {}),
          ...extra,
        }) as HostFrame,
    );
  emitFleet(snapshot);
  return { transport, client, container, framesOf, emitFleet, emitSettings, emitHostStatusPhones };
}

const findMachineRow = (container: HTMLElement, name: string): HTMLButtonElement | undefined =>
  [...(container.querySelector('nav[aria-label="Machines"]')?.querySelectorAll("button") ?? [])].find((btn) =>
    btn.textContent?.includes(name),
  );

const clickRow = (container: HTMLElement, name: string) => act(() => findMachineRow(container, name)?.click());

describe("Settings › Machines", () => {
  it.each([
    [null, "CPU", "CPU22%"],
    [0, "Load", "Load0%per core"],
    [1.25, "Load", "Load125%per core"],
  ] as const)("labels a machine with load %s using the measured quantity", (loadPerCore, label, expected) => {
    const { container } = mountMachines(
      { machines: [makeMachine("peer", "Peer", { sample: { ...baseSample, loadPerCore } })] },
      { initialMachineId: "peer" },
    );
    const card = [...container.querySelectorAll("div")].find((el) => el.firstElementChild?.textContent === label && el.childElementCount === 2);
    expect(card?.textContent).toBe(expected);
  });

  it("shows a Mac's memory as Activity Monitor's available memory, cached files included", () => {
    const sample: HostSample = { ...baseSample, memoryUsedBytes: 7_538_950_144, memoryTotalBytes: 34_359_738_368 };
    const { container } = mountMachines({ machines: [makeMachine("mac-mini", "Mac mini", { sample })] }, { initialMachineId: "mac-mini" });
    const card = [...container.querySelectorAll("div")].find((el) => el.firstElementChild?.textContent === "Memory available" && el.childElementCount === 2);
    expect(card?.textContent).toBe("Memory available25 GBof 32 GB");
    expect(container.textContent).not.toContain("Memory free");
  });

  it("turns Add a machine on when the host can add machines over SSH and opens the dialog", async () => {
    await prefetchAddMachineDialog();
    const { container, emitHostStatusPhones } = mountMachines({ machines: [makeMachine("local-0", "Studio Box")] });
    expect(container.querySelector("[data-machines-add]")).toBeNull();
    expect(container.querySelector("[data-planned]")).toBeNull();
    emitHostStatusPhones(null, { sshConnect: true });
    const add = container.querySelector<HTMLButtonElement>("[data-machines-add]");
    expect(add?.textContent).toContain("Add a machine");
    act(() => add?.click());
    expect(document.querySelector("[data-add-machine-dialog]")?.textContent).toContain("Connect another machine over SSH.");
  });

  it("shows no Planned shells: only live controls, and Devices once the host serves a phone list", () => {
    const { container, emitHostStatusPhones } = mountMachines({ machines: [makeMachine("local-0", "Studio Box")] });
    expect(container.querySelector("[data-planned], [data-planned-tag]")).toBeNull();
    expect(container.querySelector("[data-phones]")).toBeNull();
    expect(container.querySelector("[data-machine-details]")).not.toBeNull();
    emitHostStatusPhones(8);
    expect(container.querySelector("[data-phones]")).not.toBeNull();
    expect(container.querySelector("[data-devices-pair]")).not.toBeNull();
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

    act(() => homeRow?.click());
    expect(container.querySelector("[data-home-not-reported]")).not.toBeNull();
    expect(container.querySelector("[data-home-voter-controls]")).toBeNull();

    act(() => container.querySelector<HTMLButtonElement>("[data-machines-breadcrumb-back]")?.click());
    act(() => container.querySelector<HTMLButtonElement>('[data-machines-summary-row="relay"]')?.click());
    expect(container.querySelector("[data-relay-not-reported]")).not.toBeNull();
    expect(container.querySelector("[data-relay-cap-detail]")).toBeNull();
  });

  it("shows host-reported Home & Relay summary rows, drills into breadcrumb subpages, and supports #home/#relay deep-links", () => {
    const snapshot: AdditiveSnapshot = {
      machines: [makeMachine("local-0", "Studio Box"), makeMachine("remote-1", "Linux Runner", { path: "relay" }), makeMachine("remote-2", "Observer")],
      home: { nodeId: "local-0", name: "Studio Box", voterCount: 2, voterNodeIds: ["local-0", "remote-1"], healthy: true },
      relay: { bytesToday: 120 * 1024 ** 2, capBytes: 10 * 1024 ** 3, deviceWarningBytes: 5_000_000_000, perMachineBytes: { "remote-1": 120 * 1024 ** 2 } },
    };
    const { container } = mountMachines(snapshot);
    const homeRow = container.querySelector<HTMLButtonElement>('[data-machines-summary-row="home"]');
    const relayRow = container.querySelector<HTMLButtonElement>('[data-machines-summary-row="relay"]');
    expect(homeRow?.id).toBe("machines-home");
    expect(homeRow?.textContent).toContain("Home: Studio Box · 2 voters · healthy");
    expect(relayRow?.id).toBe("machines-relay");
    expect(relayRow?.textContent).toContain("Relay: 126 MB");
    expect(relayRow?.textContent).not.toContain("of 10 GB");

    act(() => homeRow?.click());
    const homeSubpage = container.querySelector('[data-machines-subpage="home"]');
    expect(homeSubpage?.id).toBe("machines-home");
    expect(homeSubpage?.querySelectorAll("[data-home-voter-row]").length).toBe(2);
    expect([...(homeSubpage?.querySelectorAll("button") ?? [])].find((b) => b.textContent === "Set as Home")?.disabled).toBe(true);

    act(() => container.querySelector<HTMLButtonElement>("[data-machines-breadcrumb-back]")?.click());
    expect(container.querySelector('[data-machines-subpage="home"]')).toBeNull();

    expect(mountMachines(snapshot, { hash: "#home" }).container.querySelector('[data-machines-subpage="home"]')).not.toBeNull();
    expect(mountMachines(snapshot, { hash: "#relay" }).container.querySelector('[data-machines-subpage="relay"]')).not.toBeNull();
  });

  it("hides voter controls on 1 device and hides relay warning below the threshold and shows it at equality", () => {
    const single = mountMachines(
      { machines: [makeMachine("local-0", "Solo Box")], home: { nodeId: "local-0", name: "Solo Box", voterCount: 1, voterNodeIds: ["local-0"], healthy: true } },
      { subpage: "home" },
    );
    expect(single.container.querySelector("[data-home-voter-controls]")).toBeNull();
    expect(single.container.querySelector("[data-home-single-device-note]")).not.toBeNull();

    const capBytes = 10 * 1024 ** 3;
    const fleet = [makeMachine("local-0", "Studio Box"), makeMachine("remote-1", "Cloud Box", { path: "relay" })];
    const under = mountMachines({
      machines: fleet,
      relay: { bytesToday: Math.floor(capBytes * 0.8), capBytes, deviceWarningBytes: 5_000_000_000, perMachineBytes: { "remote-1": Math.floor(capBytes * 0.8) } },
    });
    const underSummary = under.container.querySelector('[data-machines-summary-row="relay"]')?.textContent ?? "";
    expect(underSummary).toContain("24 hours");
    expect(underSummary).not.toContain("of 10 GB");
    act(() => under.container.querySelector<HTMLButtonElement>('[data-machines-summary-row="relay"]')?.click());
    expect(under.container.querySelector("[data-relay-cap-detail]")).toBeNull();
    expect(under.container.querySelector('[data-relay-machine-row="local-0"]')?.textContent).toContain("—");

    const atCap = mountMachines({
      machines: fleet,
      relay: { bytesToday: capBytes, capBytes, deviceWarningBytes: 5_000_000_000, perMachineBytes: { "remote-1": capBytes } },
    });
    expect(atCap.container.querySelector('[data-machines-summary-row="relay"]')?.textContent).toContain("Fleet relay warning at 10.7 GB");
    act(() => atCap.container.querySelector<HTMLButtonElement>('[data-machines-summary-row="relay"]')?.click());
    const capDetail = atCap.container.querySelector("[data-relay-cap-detail]");
    expect(capDetail).not.toBeNull();
    expect(capDetail?.textContent).toContain("Nothing is stopped.");
    expect(capDetail?.textContent).toContain("10.7 GB");
  });

  it.each([4_999_999_999, 5_000_000_000, 5_000_000_001])("shows reported device and fleet warnings at equality: %i", (bytes) => {
    const relay = { bytesToday: bytes * 6, capBytes: 30_000_000_000, deviceWarningBytes: 5_000_000_000, perMachineBytes: { "remote-1": bytes, "remote-3": bytes * 5 } };
    const { container } = mountMachines(
      { machines: [makeMachine("local-0", "Studio"), makeMachine("remote-1", "Away", { state: "offline", sample: null }), makeMachine("remote-2", "Unknown"), makeMachine("remote-3", "Other peer")], relay },
      { initialMachineId: "remote-1" },
    );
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
      home: { nodeId: "local-0", name: "Studio Box", voterCount: 2, voterNodeIds: ["local-0", "remote-mesh"] },
    });

    const homeRowText = container.querySelector('[data-machines-summary-row="home"]')?.textContent ?? "";
    expect(homeRowText).toContain("Home: Studio Box · 2 voters");
    expect(homeRowText).not.toContain("healthy");

    act(() => container.querySelector<HTMLButtonElement>("[data-machine-details] button")!.click());
    expect(container.querySelector("[data-machine-details-panel]")?.textContent).toContain("/mcp");

    clickRow(container, "Mesh Peer");
    const remotePanel = container.querySelector("[data-machine-details-panel]")!;
    expect(remotePanel.textContent).not.toContain("/mcp");
    expect(remotePanel.textContent).toContain("Direct mesh");
    expect(remotePanel.textContent).not.toContain("tailscale");
    expect(remotePanel.textContent).not.toContain("Now");

    clickRow(container, "Guess Peer");
    const guessPanel = container.querySelector("[data-machine-details-panel]")!;
    expect(guessPanel.textContent).toContain("Connected");
    expect(guessPanel.textContent).not.toContain("Direct");

    const offlineBtn = findMachineRow(container, "Unreachable Box");
    expect(offlineBtn?.textContent).toContain("Offline");
    expect(offlineBtn?.textContent).not.toContain("Switched off");
  });

  it("names no route badge or Details route for a connected peer whose route the host did not name (an older Pen), never Direct", () => {
    const { container } = mountMachines({
      machines: [makeMachine("local-0", "Studio Box"), makeMachine("remote-old-pen", "Old Pen Peer", { lastSeenAt: "2026-12-05T00:00:00Z" })],
      home: { nodeId: "local-0", name: "Studio Box", voterCount: 1, voterNodeIds: ["local-0"] },
    });
    clickRow(container, "Old Pen Peer");
    expect(container.querySelector("[data-machine-route-badge]")).toBeNull();
    act(() => container.querySelector<HTMLButtonElement>("[data-machine-details] button")?.click());
    const panel = container.querySelector("[data-machine-details-panel]")?.textContent ?? "";
    expect(panel).not.toContain("Direct");
    expect(panel).not.toContain("Connected");
  });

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

  it("formats singular/plural peer counts, shows quiet Connect only for unlinked online peers via coordinator, and reserves Switched off for offline peers", () => {
    const machines = [
      makeMachine("local-0", "Studio Box"),
      makeMachine("remote-singular", "Single Worker", {
        sample: null,
        work: { running: 1, attention: 0, agents: [{ instanceId: "codex", running: 1, attention: 0 }] },
      }),
      makeMachine("remote-plural", "Busy Worker", {
        work: { running: 3, attention: 1, agents: [{ instanceId: "codex", running: 2, attention: 1 }, { instanceId: "claude", running: 1, attention: 0 }] },
      }),
      makeMachine("remote-off", "Sleeping Box", { state: "goat_off" }),
    ];

    const { container } = mountMachines({ machines }, { initialMachineId: "remote-singular" });
    const navText = container.querySelector('nav[aria-label="Machines"]')?.textContent ?? "";
    expect(navText).toContain("Online · 1 thread · 1 agent");
    expect(navText).toContain("Online · 4 threads · 2 agents");
    expect(navText).toContain("Switched off");

    const connectBtn = container.querySelector<HTMLButtonElement>('[data-peer-connect="remote-singular"]')!;
    expect(connectBtn).not.toBeNull();
    expect(connectBtn.textContent).toBe("Connect");
    act(() => connectBtn.click());
    expect(connectBtn.textContent).toBe("Connecting…");

    clickRow(container, "Busy Worker");
    expect(container.querySelector('[role="status"]')?.textContent).toContain("Online · 4 threads · 2 agents");
    expect(container.querySelector('[data-peer-connect="remote-plural"]')).toBeNull();

    clickRow(container, "Sleeping Box");
    expect(container.querySelector('[role="status"]')?.textContent).toContain("Switched off");
    expect(container.querySelector('[data-peer-connect="remote-off"]')).toBeNull();
  });

  it("reads a machine switched Off here as switched off, never online, though the host still reports it online (#4778)", () => {
    const off = makeMachine("remote-off", "Laptop", { enabled: false, link: { phase: "idle" }, sample: { ...baseSample, loadPerCore: null } });
    const machines = [makeMachine("local-0", "Studio Box"), off, makeMachine("remote-on", "Mini", { enabled: true, link: { phase: "connected" } })];
    const { container } = mountMachines({ machines }, { initialMachineId: "remote-off" });
    expect(findMachineRow(container, "Laptop")?.textContent).toBe("LaptopSwitched off");
    expect(findMachineRow(container, "Mini")?.textContent).not.toContain("Switched off");
    const status = container.querySelector('[role="status"]')?.textContent ?? "";
    expect(status).toContain("Switched off");
    expect(status).not.toContain("Online");
    expect(container.textContent).toContain("Load\u2014");
    expect(container.textContent).not.toContain("CPU22%");
    expect(container.querySelector('[data-peer-connect="remote-off"]')).toBeNull();
  });

  it("wires SourceControlSettingsMain to live forge_providers and newWorktreesStartFromOrigin without fake local prefs", async () => {
    const { transport, container, framesOf } = mountWithHost(<SourceControlSettingsMain />);
    const forgeFrame = framesOf("forge_providers")[0];
    expect(forgeFrame).toBeDefined();
    const settingsSub = framesOf("subscribe_settings")[0];

    await act(async () => {
      transport.emit({
        type: "command_result",
        reqId: forgeFrame!.reqId,
        ok: true,
        value: {
          forgeProviders: [{
            kind: "github", label: "GitHub", executable: "gh", status: "available", version: "2.60.0", installHint: "brew install gh", detail: null,
            auth: {
              status: "authenticated", account: "octocat", host: "github.com", detail: null,
              accounts: [
                { host: "github.com", account: "octocat", active: true, authenticated: true },
                { host: "github.com", account: "other", active: false, authenticated: true },
              ],
            },
          }],
        },
      });
      if (settingsSub) transport.emit({ type: "settings", subId: settingsSub.subId, settings: defaultFakeHostSettings({ newWorktreesStartFromOrigin: true }) });
      await Promise.resolve();
    });

    const ghText = container.querySelector('[data-forge-provider="github"]')?.textContent;
    expect(ghText).toContain("octocat");
    expect(ghText).toContain("Authenticated");
    const accountPicker = container.querySelector<HTMLSelectElement>('[data-github-account-host="github.com"]')!;
    expect(Array.from(accountPicker.options).map((o) => o.value)).toEqual(["", "octocat", "other"]);
    transport.sent = [];
    act(() => { accountPicker.value = "other"; accountPicker.dispatchEvent(new Event("change", { bubbles: true })); });
    expect(framesOf("update_settings")[0]?.githubAccountChoicePatch).toEqual({ "github.com": "other" });

    transport.sent = [];
    act(() => container.querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Start new worktrees from remote by default"]')!.click());
    expect(framesOf("update_settings")[0]?.newWorktreesStartFromOrigin).toBe(false);
  });

  it("renders Online · N threads · M agents for reachable unlinked peers and preserves linked/offline copy", () => {
    const snapshot: FleetSnapshot = {
      machines: [
        makeMachine("local-0", "This Mac", { version: "2.0.0", sample: sampleWithRunning(1) }),
        makeMachine("peer-busy", "Build Studio", {
          path: null, version: "2.0.0", sample: null,
          work: { running: 3, attention: 1, agents: [{ instanceId: "codex", running: 2, attention: 0 }, { instanceId: "claude", running: 1, attention: 1 }] },
        }),
        makeMachine("peer-measured-zero", "Quiet Box", { path: null, version: undefined, sample: null, work: { running: 0, attention: 0, agents: [] } }),
        makeMachine("peer-idle", "Mac Mini", { path: null, version: undefined, sample: null }),
        makeMachine("peer-linked", "Linux Box", { path: "direct", version: "2.0.0", sample: sampleWithRunning(2) }),
        makeMachine("peer-offline", "Sleepy Laptop", { state: "offline", path: null, version: undefined, sample: null }),
      ],
    };
    const { container } = mountMachines(snapshot);

    expect(findMachineRow(container, "This Mac")?.textContent).toContain("This machine · 1 running");
    expect(findMachineRow(container, "Linux Box")?.textContent).toContain("2 running");
    expect(findMachineRow(container, "Sleepy Laptop")?.textContent).toContain("Offline");

    for (const [name, rowContains, detailStatus, notContains] of [
      ["Build Studio", "Online · 4 threads · 2 agents", "Online · 4 threads · 2 agents · GOAT 2.0.0", ["Switched off"]],
      ["Quiet Box", "Online · 0 threads · 0 agents", "Online · 0 threads · 0 agents", ["Switched off"]],
      ["Mac Mini", "Online", "Online", ["0 threads", "Switched off"]],
    ] as const) {
      const row = findMachineRow(container, name);
      expect(row?.textContent).toContain(rowContains);
      for (const forbidden of notContains) expect(row?.textContent).not.toContain(forbidden);
      act(() => row?.click());
      expect(container.querySelector('[role="status"]')?.textContent).toBe(detailStatus);
      expect(container.textContent).not.toContain("Switched off");
    }

    clickRow(container, "Linux Box");
    expect(container.querySelector('[role="status"]')?.textContent).toBe("Online · GOAT 2.0.0");
  });

  it("sends open_machine on PeerConnectButton click even when focus interest is held, surfaces errors, and clears them on retry success", async () => {
    const machines = [
      makeMachine("local-0", "This Mac"),
      makeMachine("remote-unlinked", "Build Studio", {
        sample: null,
        work: { running: 1, attention: 0, agents: [{ instanceId: "codex", running: 1, attention: 0 }] },
      }),
    ];
    const { container, transport, framesOf } = mountMachines({ machines }, { initialMachineId: "remote-unlinked" });

    const initialOpens = framesOf("open_machine");
    expect(initialOpens).toHaveLength(1);
    expect(initialOpens[0]?.machine).toEqual({ nodeId: "remote-unlinked", name: "Build Studio" });

    transport.sent = [];
    const connectBtn = container.querySelector<HTMLButtonElement>('[data-peer-connect="remote-unlinked"]');
    expect(connectBtn?.textContent).toBe("Connect");
    act(() => connectBtn?.click());
    expect(connectBtn?.textContent).toBe("Connecting…");
    expect(connectBtn?.disabled).toBe(true);

    const explicitOpen = framesOf("open_machine")[0];
    expect(explicitOpen?.machine).toEqual({ nodeId: "remote-unlinked", name: "Build Studio" });

    await act(async () => {
      transport.emit({
        type: "command_result",
        reqId: explicitOpen!.reqId,
        ok: false,
        error: { code: "unavailable", reason: "not_available", message: "the remote machine could not be reached over Pen 2", retryable: true },
      });
    });
    expect(connectBtn?.textContent).toBe("Connect");
    expect(connectBtn?.disabled).toBe(false);
    const errorAlert = container.querySelector('[data-peer-connect-error="remote-unlinked"]');
    expect(errorAlert?.getAttribute("role")).toBe("alert");
    expect(errorAlert?.textContent).toContain("the remote machine could not be reached over Pen 2");

    transport.sent = [];
    act(() => connectBtn?.click());
    const retryOpen = framesOf("open_machine")[0];
    expect(retryOpen).toBeDefined();
    await act(async () => transport.emit({ type: "command_result", reqId: retryOpen!.reqId, ok: true }));
    expect(container.querySelector('[data-peer-connect-error="remote-unlinked"]')).toBeNull();
  });

  it("frees PeerConnectButton when an accepted open brings no live sample within the bounded wait, and after a refusal", async () => {
    const quiet = makeMachine("remote-quiet", "Quiet Box", { sample: null });
    const local = makeMachine("local-0", "This Mac");
    const { container, transport, framesOf, emitFleet } = mountMachines({ machines: [local, quiet] }, { initialMachineId: "remote-quiet" });
    const button = () => container.querySelector<HTMLButtonElement>('[data-peer-connect="remote-quiet"]');
    const replyLast = async (ok: boolean, message?: string) => {
      const reqId = framesOf("open_machine").at(-1)!.reqId;
      await act(async () =>
        transport.emit(
          ok
            ? { type: "command_result", reqId, ok: true }
            : { type: "command_result", reqId, ok: false, error: { code: "unavailable", reason: "not_available", message: message!, retryable: true } },
        ),
      );
    };

    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      act(() => button()?.click());
      await replyLast(true);
      expect(button()?.textContent).toBe("Connecting…");
      expect(button()?.disabled).toBe(true);
      act(() => vi.advanceTimersByTime(14_999));
      expect(button()?.disabled).toBe(true);
      act(() => vi.advanceTimersByTime(1));
      expect(button()?.disabled).toBe(false);
      expect(button()?.textContent).toBe("Try again");

      act(() => button()?.click());
      expect(button()?.disabled).toBe(true);
      await replyLast(false, "connected to the remote machine, but its status could not be read");
      expect(button()?.disabled).toBe(false);
      expect(button()?.textContent).toBe("Connect");
      expect(container.querySelector('[data-peer-connect-error="remote-quiet"]')?.textContent).toContain("its status could not be read");

      act(() => button()?.click());
      await replyLast(true);
      emitFleet({ machines: [local, { ...quiet, sample: baseSample }] });
      expect(button()).toBeNull();
      act(() => vi.advanceTimersByTime(15_000));
      expect(button()).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
});
