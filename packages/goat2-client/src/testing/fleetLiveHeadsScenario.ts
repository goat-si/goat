import type { FleetLiveHead, FleetLiveHeads, FleetMachineSummary } from "@goat2/contracts-rs";
import type { FleetSummaryFrame } from "../fleet.ts";

/**
 * One wire scenario of an unlinked busy peer's live heads (FLEET-WIRE-2 #4502, `FleetMachineSummary.liveHeads`) that
 * every client replays: @goat2/client's projection, client-runtime's fleet session, Mobile's Home and Web's sidebar must
 * list `expected` after each step, so a peer's running and needs-you threads show with no card link open, a loaded card
 * always wins over its head (never two rows), and a host before #4502 lists none.
 */
export const LIVE_SCENARIO_LOCAL = { nodeId: "paired", name: "Paired" } as const;
export const LIVE_SCENARIO_PEER = { nodeId: "peer-busy", name: "Busy peer" } as const;
export const LIVE_SCENARIO_OFFLINE = { nodeId: "peer-gone", name: "Gone peer" } as const;

export interface LiveScenarioRow {
  readonly nodeId: string;
  readonly threadId: string;
  readonly title: string;
  readonly status: "needs_you" | "running";
}

export interface LiveScenarioStep {
  readonly label: string;
  readonly frame: FleetSummaryFrame;
  /** Peer threads whose full card the client holds (its link attached) when this step is read. */
  readonly hydrated: ReadonlyArray<string>;
  /** The live rows every client lists after this step, in order. */
  readonly expected: ReadonlyArray<LiveScenarioRow>;
}

function head(threadId: string, titleShort: string, status: FleetLiveHead["status"], activityBucket30s: number, extra: Partial<FleetLiveHead> = {}): FleetLiveHead {
  return { threadId, titleShort, status, providerInstanceId: "codex", activityBucket30s, ...extra };
}

function heads(digestSeq: number, list: ReadonlyArray<FleetLiveHead>, contentHash: string): FleetLiveHeads {
  return { storeEpoch: 7, digestSeq, heads: [...list].sort((a, b) => (a.threadId < b.threadId ? -1 : 1)), overflow: 0, contentHash: contentHash.repeat(64) };
}

/** The peer's summary as the host sends it after #4502; `liveHeads` omitted is an older host. */
export function liveScenarioPeer(liveHeads: FleetLiveHeads | undefined, lastSeenAt = "2026-12-08T00:00:00Z"): FleetMachineSummary {
  const running = liveHeads?.heads.filter((h) => h.status === "running").length ?? 0;
  const waiting = liveHeads?.heads.filter((h) => h.status === "needs_you").length ?? 0;
  return {
    machine: LIVE_SCENARIO_PEER,
    state: "online",
    running,
    waiting,
    lastSeenAt,
    ...(liveHeads !== undefined ? { liveHeads } : {}),
  };
}

const ask = head("t-ask", "Fix the login flow", "needs_you", 1000, { needsYouKind: "approval", requestHash: "a".repeat(16) });
const build = head("t-build", "Refactor the store", "running", 1001);
const child = head("t-child", "Subagent: run the tests", "running", 1002, { parentThreadId: "t-build" });
const fresh = head("t-new", "Write the release notes", "running", 1003);

const first = heads(1, [ask, build, child], "1");
const second = heads(2, [build, child, fresh], "2");

const ASK: LiveScenarioRow = { nodeId: LIVE_SCENARIO_PEER.nodeId, threadId: "t-ask", title: "Fix the login flow", status: "needs_you" };
const BUILD: LiveScenarioRow = { nodeId: LIVE_SCENARIO_PEER.nodeId, threadId: "t-build", title: "Refactor the store", status: "running" };
const NEW: LiveScenarioRow = { nodeId: LIVE_SCENARIO_PEER.nodeId, threadId: "t-new", title: "Write the release notes", status: "running" };

export const LIVE_SCENARIO: ReadonlyArray<LiveScenarioStep> = [
  {
    label: "unlinked busy peer: its heads list with no card, the child folds under its parent",
    frame: {
      type: "fleet_summary",
      machines: [
        { machine: LIVE_SCENARIO_LOCAL, state: "online" },
        liveScenarioPeer(first),
        { machine: LIVE_SCENARIO_OFFLINE, state: "offline", liveHeads: heads(3, [head("t-gone", "Left running", "running", 900)], "3") },
      ],
    },
    hydrated: [],
    expected: [ASK, BUILD],
  },
  {
    label: "a reading-only delta keeps the same rows",
    frame: { type: "fleet_delta", updated: [liveScenarioPeer(first, "2026-12-08T00:00:30Z")] },
    hydrated: [],
    expected: [ASK, BUILD],
  },
  {
    label: "link attached: the loaded card wins, its head is not listed twice",
    frame: { type: "fleet_delta", updated: [liveScenarioPeer(first, "2026-12-08T00:01:00Z")] },
    hydrated: ["t-build", "t-child"],
    expected: [ASK],
  },
  {
    label: "link detached, heads moved on: the request closed and a new run started",
    frame: { type: "fleet_delta", updated: [liveScenarioPeer(second)] },
    hydrated: [],
    expected: [NEW, BUILD],
  },
  {
    label: "the peer comes back as a host before #4502 (no liveHeads): nothing listed",
    frame: { type: "fleet_delta", updated: [liveScenarioPeer(undefined)] },
    hydrated: [],
    expected: [],
  },
];
