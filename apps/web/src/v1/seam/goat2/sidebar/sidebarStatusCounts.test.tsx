// @vitest-environment jsdom
// FLEET-WIRE-1 (#4495): the Web sidebar's status headers count a remote machine by its host's ThreadCounters, so
// attaching or detaching its link (its loaded cards) never moves them, and Web shows the same per-machine counts as
// Mobile at every (storeEpoch, counterSeq): both replay COUNTER_SCENARIO (apps/mobile useFleetMachines.test.ts).
import { applyFleetSummaryFrame, createFleetSummaryState, type MachineThreadCounts } from "@goat2/client";
import { COUNTER_SCENARIO, COUNTER_SCENARIO_LOCAL, COUNTER_SCENARIO_PEER } from "@goat2/client/testing/fleetCounters";
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { setup, tick } from "../../../../host/client.test-utils.ts";
import type { FleetFeed } from "../../../../host/client.ts";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { ThreadSidebarStatusView } from "./ThreadSidebarGroupedViews.tsx";
import { hostCountedMachinesOf, statusSectionCounts, useHostCountedMachines } from "./sidebarStatusCounts.ts";

const PEER = COUNTER_SCENARIO_PEER.nodeId;

function snapshotOf(machines: ReadonlyArray<FleetMachine>): FleetSnapshot {
  return { machines: [...machines], alerts: [] } as unknown as FleetSnapshot;
}

/** Replays the scenario through HostClient's fleet feed and returns the sidebar's host counts after each frame. */
async function webHostCountsPerStep(): Promise<ReadonlyArray<MachineThreadCounts | undefined>> {
  const { client, fake } = setup();
  await tick(5);
  let last: FleetFeed | null = null;
  const stop = client.watchFleet((feed) => {
    last = feed;
  });
  await tick(5);
  const hidden = fake as unknown as { fleetSubs: Set<string>; emit: (frame: unknown) => void };
  const [subId] = [...hidden.fleetSubs];
  const state = createFleetSummaryState();
  const perStep: Array<MachineThreadCounts | undefined> = [];
  for (const step of COUNTER_SCENARIO) {
    hidden.emit({ type: "fleet", subId, snapshot: snapshotOf(applyFleetSummaryFrame(state, step.frame)!.machines) });
    await tick(5);
    perStep.push(hostCountedMachinesOf((last as FleetFeed | null)?.snapshot ?? null).get(PEER));
  }
  stop();
  return perStep;
}

describe("sidebar host counts from the fleet feed", () => {
  it("holds the scenario's counters after every frame, out-of-order and retired-epoch frames included", async () => {
    const perStep = await webHostCountsPerStep();
    COUNTER_SCENARIO.forEach((step, n) => expect(perStep[n], step.label).toEqual(step.expected));
  });

  it("counts no machine when the local one is unknown or a peer sends no counters", () => {
    const state = createFleetSummaryState();
    const machines = applyFleetSummaryFrame(state, COUNTER_SCENARIO[0]!.frame)!.machines;
    expect(hostCountedMachinesOf(null).size).toBe(0);
    expect(hostCountedMachinesOf(snapshotOf(machines.filter((m) => m.status.machine.nodeId === PEER))).size).toBe(0);
    const legacy = applyFleetSummaryFrame(createFleetSummaryState(), {
      type: "fleet_summary",
      machines: [
        { machine: COUNTER_SCENARIO_LOCAL, state: "online" },
        { machine: COUNTER_SCENARIO_PEER, state: "online", running: 2, waiting: 1, lastSeenAt: "2026-12-08T00:00:00Z" },
      ],
    })!.machines;
    expect(hostCountedMachinesOf(snapshotOf(legacy)).size).toBe(0);
    const offline = machines.map((m) => (m.status.machine.nodeId === PEER ? { ...m, status: { ...m.status, state: "offline" as const } } : m));
    expect(hostCountedMachinesOf(snapshotOf(offline)).size).toBe(0);
  });
});

type Row = EnvironmentThreadShell;
const row = (environmentId: string, id: string) => ({ environmentId, id, pinnedAt: null, snoozedUntil: null }) as unknown as Row;
const keyOf = (thread: Pick<Row, "environmentId" | "id">) => String(thread.environmentId) + ":" + String(thread.id);
const card = (id: string, status: string, machine: string | null) =>
  ({ id, status, ...(machine ? { machine: { nodeId: machine, name: machine } } : {}) }) as unknown as Goat2SidebarCard;

/** Local rows: one running, one needing the person, one idle. Peer rows: three running and one needing the person. */
function sidebarRows(peerAttached: boolean) {
  const rows: Array<{ row: Row; card: Goat2SidebarCard }> = [
    { row: row("local", "l-run"), card: card("l-run", "running", null) },
    { row: row("local", "l-ask"), card: card("l-ask", "needs_you", null) },
    { row: row("local", "l-idle"), card: card("l-idle", "idle", null) },
  ];
  if (peerAttached) {
    for (const id of ["p-run-1", "p-run-2", "p-run-3"]) rows.push({ row: row(PEER, id), card: card(id, "running", PEER) });
    rows.push({ row: row(PEER, "p-ask"), card: card("p-ask", "needs_you", PEER) });
    rows.push({ row: row(PEER, "p-idle"), card: card("p-idle", "idle", PEER) });
  }
  return { roots: rows.map((r) => r.row), cardByKey: new Map(rows.map((r) => [keyOf(r.row), r.card])) };
}

describe("statusSectionCounts", () => {
  const peer: MachineThreadCounts = { running: 2, attention: 1 };
  const machineOf = (cardByKey: ReadonlyMap<string, Goat2SidebarCard>) => (thread: Row) => cardByKey.get(keyOf(thread))?.machine?.nodeId ?? null;

  it("adds the host's counts to the local rows, whatever peer rows are loaded", () => {
    for (const attached of [true, false]) {
      const { roots, cardByKey } = sidebarRows(attached);
      const bucket = (status: string) => roots.filter((r) => cardByKey.get(keyOf(r))?.status === status);
      expect(
        statusSectionCounts({ needsYou: bucket("needs_you"), running: bucket("running"), idle: bucket("idle") }, machineOf(cardByKey), new Map([[PEER, peer]])),
      ).toEqual({ needsYou: 2, running: 3, idle: null });
    }
  });

  it("counts loaded rows only when no machine is host-counted", () => {
    const { roots, cardByKey } = sidebarRows(true);
    const bucket = (status: string) => roots.filter((r) => cardByKey.get(keyOf(r))?.status === status);
    expect(statusSectionCounts({ needsYou: bucket("needs_you"), running: bucket("running"), idle: bucket("idle") }, machineOf(cardByKey), new Map())).toEqual({
      needsYou: 2,
      running: 4,
      idle: 2,
    });
  });
});

describe("ThreadSidebarStatusView headers", () => {
  afterEach(() => {
    setWebLocaleForTest(null);
    document.body.innerHTML = "";
  });

  function render(peerAttached: boolean, hostCountedMachines: ReadonlyMap<string, MachineThreadCounts>) {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    setWebLocaleForTest("en");
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const { roots, cardByKey } = sidebarRows(peerAttached);
    act(() => {
      root.render(
        <ThreadSidebarStatusView
          roots={roots}
          pinnedRows={[]}
          snoozedOpen={false}
          onSnoozedOpenChange={() => {}}
          rankOf={new Map()}
          cardByKey={cardByKey}
          activeRootKey={null}
          sidebarThreadSortOrder={"updated_at" as never}
          nowMs={Date.parse("2026-12-08T00:00:00Z")}
          keyOf={keyOf}
          sectionOf={() => "settled"}
          renderRow={(thread) => <li key={keyOf(thread)}>{String(thread.id)}</li>}
          hostCountedMachines={hostCountedMachines}
        />,
      );
    });
    const header = (group: string) =>
      container.querySelector('[data-status-group="' + group + '"] [data-status-count]')?.textContent ?? null;
    const counts = { needsYou: header("needs-you"), running: header("running"), idle: header("idle") };
    act(() => root.unmount());
    container.remove();
    return counts;
  }

  it("shows the same headers with the peer's link attached and detached", () => {
    const counted = new Map([[PEER, { running: 2, attention: 1 } satisfies MachineThreadCounts]]);
    const attached = render(true, counted);
    expect(attached).toEqual({ needsYou: "2", running: "3", idle: null });
    expect(render(false, counted)).toEqual(attached);
  });

  it("keeps counting loaded rows without host counters", () => {
    expect(render(true, new Map())).toEqual({ needsYou: "2", running: "4", idle: "2" });
    expect(render(false, new Map())).toEqual({ needsYou: "1", running: "1", idle: "1" });
  });
});

describe("useHostCountedMachines", () => {
  it("tells every subscriber, keeps one map while only readings change and counts nothing for no client", () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const watchers = new Set<(feed: FleetFeed) => void>();
    const client = {
      watchFleet: (cb: (feed: FleetFeed) => void) => {
        watchers.add(cb);
        return () => void watchers.delete(cb);
      },
    };
    const emit = (machines: ReadonlyArray<FleetMachine>) => act(() => watchers.forEach((cb) => cb({ snapshot: snapshotOf(machines), unavailable: null })));
    const seen: Array<Array<ReadonlyMap<string, MachineThreadCounts>>> = [[], [], []];
    function Probe(props: { readonly slot: number; readonly client: typeof client | null }) {
      seen[props.slot]!.push(useHostCountedMachines(props.client));
      return null;
    }
    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(<><Probe slot={0} client={client} /><Probe slot={1} client={client} /><Probe slot={2} client={null} /></>));
    const state = createFleetSummaryState();
    emit(applyFleetSummaryFrame(state, COUNTER_SCENARIO[0]!.frame)!.machines);
    const first = seen[0]!.at(-1)!;
    expect(first.get(PEER)).toEqual(COUNTER_SCENARIO[0]!.expected);
    expect(seen[1]!.at(-1)).toBe(first);
    const renders = seen[0]!.length;
    emit(applyFleetSummaryFrame(state, COUNTER_SCENARIO[0]!.frame)!.machines.map((m) => ({ ...m, status: { ...m.status, version: "readings-only" } })));
    expect(seen[0]!.length).toBe(renders);
    emit(applyFleetSummaryFrame(state, COUNTER_SCENARIO[1]!.frame)!.machines);
    expect(seen[0]!.at(-1)!.get(PEER)).toMatchObject({ running: COUNTER_SCENARIO[1]!.expected.running, attention: COUNTER_SCENARIO[1]!.expected.attention });
    expect(seen[1]!.at(-1)).toBe(seen[0]!.at(-1));
    expect(seen[2]!.every((counted) => counted.size === 0)).toBe(true);
    act(() => root.unmount());
    expect(watchers.size).toBe(0);
  });
});
