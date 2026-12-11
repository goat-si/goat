// @vitest-environment jsdom
// FLEET-WIRE-3 (#4502): the Web sidebar's status view lists an unlinked busy machine's running and needs-you threads
// from its live heads (no card link open), a loaded card always wins (one row per thread), and a click opens the remote
// thread through the sidebar's open path. Web replays the same LIVE_SCENARIO as @goat2/client, client-runtime and Mobile.
import { applyFleetSummaryFrame, createFleetSummaryState, threadKey, type FleetLiveHeadRow } from "@goat2/client";
import { LIVE_SCENARIO, LIVE_SCENARIO_LOCAL, LIVE_SCENARIO_PEER } from "@goat2/client/testing/fleetLiveHeads";
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setup, tick } from "../../../../host/client.test-utils.ts";
import type { FleetFeed } from "../../../../host/client.ts";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { ThreadSidebarStatusView } from "./ThreadSidebarGroupedViews.tsx";
import { liveHeadRowsOf, useLiveHeadRows } from "./sidebarLiveHeads.ts";

const PEER = LIVE_SCENARIO_PEER.nodeId;
const snapshotOf = (machines: ReadonlyArray<FleetMachine>) => ({ machines: [...machines], alerts: [] }) as unknown as FleetSnapshot;
const peerCard = (id: string, status: string) =>
  ({ id, status, machine: LIVE_SCENARIO_PEER, pinnedAt: null }) as unknown as Goat2SidebarCard;
const cardsOf = (hydrated: ReadonlyArray<string>) =>
  Object.fromEntries(hydrated.map((id) => [threadKey(id, LIVE_SCENARIO_PEER), peerCard(id, "running")]));
const shape = (rows: ReadonlyArray<FleetLiveHeadRow>) => rows.map(({ nodeId, threadId, title, status }) => ({ nodeId, threadId, title, status }));

describe("live heads from HostClient's fleet feed", () => {
  it("lists the scenario's rows after every frame, loaded cards left out", async () => {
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
    for (const step of LIVE_SCENARIO) {
      hidden.emit({ type: "fleet", subId, snapshot: snapshotOf(applyFleetSummaryFrame(state, step.frame)!.machines) });
      await tick(5);
      expect(shape(liveHeadRowsOf((last as FleetFeed | null)?.snapshot ?? null, cardsOf(step.hydrated))), step.label).toEqual(step.expected);
    }
    stop();
  });

  it("lists nothing when the snapshot does not say which machine is this one", () => {
    const machines = applyFleetSummaryFrame(createFleetSummaryState(), LIVE_SCENARIO[0]!.frame)!.machines;
    expect(liveHeadRowsOf(null, {})).toEqual([]);
    // Every machine marked not local (findLocalFleetMachine's explicit flag): none can be told apart as this one.
    const remoteOnly = machines.map((m) => ({ ...m, local: false }) as FleetMachine);
    expect(liveHeadRowsOf(snapshotOf(remoteOnly), {})).toEqual([]);
    expect(liveHeadRowsOf(snapshotOf(machines), {})).not.toEqual([]);
  });
});

type Row = EnvironmentThreadShell;
const keyOf = (thread: Pick<Row, "environmentId" | "id">) => String(thread.environmentId) + ":" + String(thread.id);

function rowsAt(step: number) {
  const machines = (() => {
    const state = createFleetSummaryState();
    let out: ReadonlyArray<FleetMachine> = [];
    for (let n = 0; n <= step; n++) out = applyFleetSummaryFrame(state, LIVE_SCENARIO[n]!.frame)!.machines;
    return out;
  })();
  const hydrated = LIVE_SCENARIO[step]!.hydrated.filter((id) => id === "t-build");
  const roots = hydrated.map((id) => ({ environmentId: PEER, id, pinnedAt: null, snoozedUntil: null }) as unknown as Row);
  const cardByKey = new Map(roots.map((root) => [keyOf(root), peerCard(String(root.id), "running")]));
  return { roots, cardByKey, live: liveHeadRowsOf(snapshotOf(machines), cardsOf(LIVE_SCENARIO[step]!.hydrated)) };
}

describe("ThreadSidebarStatusView live head rows", () => {
  afterEach(() => {
    setWebLocaleForTest(null);
    document.body.innerHTML = "";
  });

  function render(step: number, hostCounted: ReadonlyMap<string, { running: number; attention: number }>, onOpen = vi.fn()) {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    setWebLocaleForTest("en");
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const { roots, cardByKey, live } = rowsAt(step);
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
          renderRow={(thread) => <li key={keyOf(thread)} data-card-row={String(thread.id)}>{String(thread.id)}</li>}
          hostCountedMachines={hostCounted}
          liveHeadRows={live}
          onOpenLiveHead={onOpen}
        />,
      );
    });
    const group = (id: string) => container.querySelector('[data-status-group="' + id + '"]');
    const listed = (id: string) =>
      [...(group(id)?.querySelectorAll("[data-live-head-row], [data-card-row]") ?? [])].map(
        (el) => el.getAttribute("data-card-row") ?? (el.textContent ?? ""),
      );
    const count = (id: string) => group(id)?.querySelector("[data-status-count]")?.textContent ?? null;
    return { container, root, listed, count };
  }

  it("shows an unlinked peer's needs-you and running threads with 0 cards loaded", () => {
    const view = render(0, new Map([[PEER, { running: 1, attention: 1 }]]));
    expect(view.listed("needs-you")).toEqual(["Fix the login flowBusy peer"]);
    expect(view.listed("running")).toEqual(["Refactor the storeBusy peer"]);
    expect(view.count("needs-you")).toBe("1");
    expect(view.count("running")).toBe("1");
    act(() => view.root.unmount());
  });

  it("lists a thread once when its card has arrived: the card's row, never the head's", () => {
    const view = render(2, new Map([[PEER, { running: 1, attention: 1 }]]));
    expect(view.listed("running")).toEqual(["t-build"]);
    expect(view.listed("needs-you")).toEqual(["Fix the login flowBusy peer"]);
    expect(view.container.querySelectorAll("[data-live-head-row]")).toHaveLength(1);
    act(() => view.root.unmount());
  });

  it("counts a peer without host counters by its listed heads", () => {
    const view = render(0, new Map());
    expect(view.count("needs-you")).toBe("1");
    expect(view.count("running")).toBe("1");
    act(() => view.root.unmount());
  });

  it("keeps the open thread's live row listed when it falls past the section's first page", () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    setWebLocaleForTest("en");
    const heads = Array.from({ length: 80 }, (_, n) => ({
      threadId: "t" + String(n).padStart(2, "0"),
      titleShort: "Run " + n,
      status: "running" as const,
      providerInstanceId: "codex",
      activityBucket30s: 1000 - n,
    }));
    const machines = applyFleetSummaryFrame(createFleetSummaryState(), {
      type: "fleet_summary",
      machines: [
        { machine: LIVE_SCENARIO_LOCAL, state: "online" },
        { machine: LIVE_SCENARIO_PEER, state: "online", lastSeenAt: "2026-12-08T00:00:00Z", liveHeads: { storeEpoch: 1, digestSeq: 1, heads, overflow: 0, contentHash: "d".repeat(64) } },
      ],
    })!.machines;
    const live = liveHeadRowsOf(snapshotOf(machines), {});
    const openKey = threadKey("t79", { nodeId: PEER });
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        <ThreadSidebarStatusView roots={[]} pinnedRows={[]} snoozedOpen={false} onSnoozedOpenChange={() => {}} rankOf={new Map()} cardByKey={new Map()}
          activeRootKey={null} sidebarThreadSortOrder={"updated_at" as never} nowMs={0} keyOf={keyOf} sectionOf={() => "settled"}
          renderRow={() => null} liveHeadRows={live} onOpenLiveHead={() => {}} activeThreadKey={openKey} />,
      );
    });
    const shown = [...container.querySelectorAll("[data-live-head-row]")].map((el) => el.getAttribute("data-live-head-row"));
    expect(shown.length).toBeLessThan(80);
    expect(shown).toContain(openKey);
    act(() => root.unmount());
  });

  it("says how many rows Show more reveals when the open row is already listed past the page (review r2 P2)", () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    setWebLocaleForTest("en");
    const heads = Array.from({ length: 130 }, (_, n) => ({
      threadId: "t" + String(n).padStart(3, "0"),
      titleShort: "Run " + n,
      status: "running" as const,
      providerInstanceId: "codex",
      activityBucket30s: 1000 - n,
    }));
    const machines = applyFleetSummaryFrame(createFleetSummaryState(), {
      type: "fleet_summary",
      machines: [
        { machine: LIVE_SCENARIO_LOCAL, state: "online" },
        { machine: LIVE_SCENARIO_PEER, state: "online", lastSeenAt: "2026-12-08T00:00:00Z", liveHeads: { storeEpoch: 1, digestSeq: 1, heads, overflow: 0, contentHash: "e".repeat(64) } },
      ],
    })!.machines;
    const live = liveHeadRowsOf(snapshotOf(machines), {});
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        <ThreadSidebarStatusView roots={[]} pinnedRows={[]} snoozedOpen={false} onSnoozedOpenChange={() => {}} rankOf={new Map()} cardByKey={new Map()}
          activeRootKey={null} sidebarThreadSortOrder={"updated_at" as never} nowMs={0} keyOf={keyOf} sectionOf={() => "settled"}
          renderRow={() => null} liveHeadRows={live} onOpenLiveHead={() => {}} activeThreadKey={threadKey("t075", { nodeId: PEER })} />,
      );
    });
    const listed = () => container.querySelectorAll("[data-live-head-row]").length;
    const more = () => container.querySelector<HTMLButtonElement>('[data-sidebar-row="status:running:more"]');
    expect(listed()).toBe(51);
    const promised = Number(/\d+/.exec(more()!.textContent ?? "")?.[0]);
    act(() => more()!.click());
    expect(listed() - 51).toBe(promised);
    act(() => root.unmount());
  });

  it("opens the remote thread's machine-scoped key on click", () => {
    const onOpen = vi.fn();
    const view = render(0, new Map(), onOpen);
    act(() => view.container.querySelector<HTMLButtonElement>('[data-live-head-row] button, button[data-live-head-row]')!.click());
    expect(onOpen).toHaveBeenCalledWith(threadKey("t-ask", { nodeId: PEER }));
    act(() => view.root.unmount());
  });
});

describe("useLiveHeadRows", () => {
  it("keeps one row list while only readings change, and lists none for no client", () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const watchers = new Set<(feed: FleetFeed) => void>();
    const client = {
      watchFleet: (cb: (feed: FleetFeed) => void) => {
        watchers.add(cb);
        return () => void watchers.delete(cb);
      },
    };
    const emit = (machines: ReadonlyArray<FleetMachine>) =>
      act(() => watchers.forEach((cb) => cb({ snapshot: snapshotOf(machines), unavailable: null })));
    const seen: Array<Array<ReadonlyArray<FleetLiveHeadRow>>> = [[], []];
    const cards = {};
    function Probe(props: { readonly slot: number; readonly client: typeof client | null }) {
      seen[props.slot]!.push(useLiveHeadRows(props.client, cards));
      return null;
    }
    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(<><Probe slot={0} client={client} /><Probe slot={1} client={null} /></>));
    const state = createFleetSummaryState();
    emit(applyFleetSummaryFrame(state, LIVE_SCENARIO[0]!.frame)!.machines);
    const first = seen[0]!.at(-1)!;
    expect(shape(first)).toEqual(LIVE_SCENARIO[0]!.expected);
    const renders = seen[0]!.length;
    emit(applyFleetSummaryFrame(state, LIVE_SCENARIO[1]!.frame)!.machines);
    expect(seen[0]!.length).toBe(renders);
    emit(applyFleetSummaryFrame(state, LIVE_SCENARIO[3]!.frame)!.machines);
    expect(shape(seen[0]!.at(-1)!)).toEqual(LIVE_SCENARIO[3]!.expected);
    expect(seen[1]!.every((rows) => rows.length === 0)).toBe(true);
    act(() => root.unmount());
    expect(watchers.size).toBe(0);
  });
});
