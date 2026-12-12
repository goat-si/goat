import { readFileSync, writeFileSync } from "node:fs";
import { describe, expect, it } from "@effect/vitest";
import type { ThreadCard } from "@goat2/contracts-rs";

import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId } from "./remoteThreadIdentity.ts";
import {
  clearGoat2ThreadCards,
  getGoat2CardMap,
  getGoat2ChildCards,
  onGoat2ChildCardsChange,
  recordGoat2EnvironmentId,
  recordGoat2ThreadCards,
  removeGoat2ThreadCard,
  selectGoat2ChildCards,
} from "./threadRegistry.ts";

// Shared golden vectors with crates/goat2-client-core (P12-7): this file runs every vector through threadRegistry.ts
// and checks the result against crates/goat2-client-core/tests/fixtures/card-indexes.json, which
// crates/goat2-client-core/tests/indexes_parity.rs replays through the Rust indexes. Every step records which candidate
// child lists were told and what each candidate list holds, as the instance numbers of the recorded cards (every
// recorded card is a new object, so a number names one object). GOAT2_WRITE_GOLDEN=1 rewrites the fixture.

type Wire = Parameters<typeof recordGoat2ThreadCards>[0];
/** A card as the host sends it (a full wire ThreadCard; each empty field in its one wire form). */
type GoldenCard = { readonly id: string } & Readonly<Record<string, unknown>>;
type Op =
  | { readonly op: "record"; readonly cards: ReadonlyArray<GoldenCard> }
  | { readonly op: "remove"; readonly threadId: string; readonly nodeId: string | null }
  | { readonly op: "environment"; readonly environmentId: string | null }
  | { readonly op: "clear" };
interface Vector {
  readonly name: string;
  /**
   * Cards no host sends: a host writes a launcher's thread and machine ids trimmed and non-empty (ProjectText), so
   * these only check that both runtimes trim and test them alike. Every other vector holds wire cards exactly as a host
   * encodes them (indexes_parity.rs decodes them as ThreadCard and re-encodes them).
   */
  readonly offWire?: boolean;
  readonly hostNodeId: string | null;
  readonly candidates: ReadonlyArray<string>;
  readonly ops: ReadonlyArray<Op>;
}

const FIXTURE = new URL("../../../../crates/goat2-client-core/tests/fixtures/card-indexes.json", import.meta.url);

const remote = encodeRemoteMachineThreadId;
const machine = (nodeId: string) => ({ nodeId, name: nodeId });
const card = (id: string, fields: Readonly<Record<string, unknown>> = {}): GoldenCard => ({
  id,
  kind: "human",
  title: id,
  projectId: null,
  botId: null,
  parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "model" }, runtimeMode: "full-access", cwd: "/repo" },
  engineRef: null,
  status: "idle",
  needsYou: null,
  latestAnswerExcerpt: "",
  children: { running: 0, total: 0 },
  followUpMode: "steer",
  archivedAt: null,
  updatedAt: "2026-12-12T00:00:00Z",
  epoch: "epoch-1",
  appliedSeq: 1,
  cardSeq: 1,
  ...fields,
});
const engine = (providerInstanceId: string, model: string) => ({
  engine: { providerInstanceId, modelSelection: { instanceId: providerInstanceId, model }, runtimeMode: "full-access", cwd: "/repo" },
});
const running = (runId: string) => ({ status: "running", activeRunId: runId, activeRunStartedAt: "2026-12-12T00:00:00Z" });
const parentOf = (threadId: string) => ({ parent: { threadId, byItemId: "item-parent" } });
const launch = (threadId: string, environmentId: string | null, extra: Readonly<Record<string, unknown>> = {}) => ({
  launchedBy: { kind: "launch", threadId, environmentId, environmentLabel: null, threadTitle: null, via: "delegate_task", ...extra },
});
const record = (...cards: ReadonlyArray<GoldenCard>): Op => ({ op: "record", cards });
const remove = (threadId: string, nodeId: string | null = null): Op => ({ op: "remove", threadId, nodeId });
const environment = (environmentId: string | null): Op => ({ op: "environment", environmentId });

function twelveChildren(): Vector {
  const kids = (fields: (i: number) => Readonly<Record<string, unknown>>) =>
    Array.from({ length: 12 }, (_, i) =>
      i < 8
        ? card("thr_kid_" + i, { ...parentOf("thr_coord"), ...running("run-" + i), ...fields(i) })
        : card("thr_kid_" + i, { machine: machine("uuid-cc05"), ...launch("thr_coord", "uuid-mbp"), ...running("run-" + i), ...fields(i) }),
    );
  const others = Array.from({ length: 5 }, (_, i) => card("thr_other_kid_" + i, { ...parentOf("thr_other"), ...running("o-" + i) }));
  return {
    name: "twelve-children-one-batch",
    hostNodeId: "uuid-mbp",
    candidates: ["thr_coord", "thr_other", remote("uuid-cc05", "thr_coord"), remote("uuid-mbp", "thr_coord"), "thr_absent"],
    ops: [
      record(card("thr_coord"), card("thr_other"), ...others, ...kids((i) => ({ title: "kid " + i + " round 0" }))),
      // Twelve row changes in one batch: one told list.
      record(...kids((i) => ({ title: "kid " + i + " round 1" }))),
      // Excerpt-only ticks of running children: silent, the lists hold the newest cards.
      record(...kids((i) => ({ title: "kid " + i + " round 1", latestAnswerExcerpt: "streaming " + i }))),
      record(...kids((i) => ({ title: "kid " + i + " round 1", status: "idle", activeRunId: undefined, activeRunStartedAt: undefined, latestRunOutcome: "completed", latestRunCompletedAt: "2026-12-12T00:01:00Z", latestAnswerExcerpt: "done " + i }))),
      // Excerpt changes of finished children are shown, so told.
      record(...kids((i) => ({ title: "kid " + i + " round 1", status: "idle", latestRunOutcome: "completed", latestRunCompletedAt: "2026-12-12T00:01:00Z", latestAnswerExcerpt: "final " + i }))),
      record(card("thr_other_kid_0", { ...parentOf("thr_other"), ...running("o-0"), latestAnswerExcerpt: "tick" })),
      // Each other view field the row shows tells the list.
      record(card("thr_kid_0", { ...parentOf("thr_coord"), title: "kid 0 round 1", status: "idle", latestRunOutcome: "completed", latestRunCompletedAt: "2026-12-12T00:01:00Z", latestAnswerExcerpt: "final 0", needsYou: { kind: "approval", summary: "s" } })),
      record(card("thr_kid_1", { ...parentOf("thr_coord"), title: "kid 1 round 1", status: "idle", latestRunOutcome: "completed", latestRunCompletedAt: "2026-12-12T00:01:00Z", latestAnswerExcerpt: "final 1", openAsks: 2 })),
      record(card("thr_kid_2", { ...parentOf("thr_coord"), title: "kid 2 round 1", status: "idle", latestRunOutcome: "completed", latestRunCompletedAt: "2026-12-12T00:01:00Z", latestAnswerExcerpt: "final 2", fenced: { at: "2026-12-12T00:02:00Z", reason: "log_write_failed" } })),
      record(card("thr_kid_3", { ...parentOf("thr_coord"), title: "kid 3 round 1", status: "idle", latestRunOutcome: "completed", latestRunCompletedAt: "2026-12-12T00:01:00Z", latestAnswerExcerpt: "final 3", archivedAt: "2026-12-12T00:03:00Z" })),
      record(card("thr_kid_4", { ...parentOf("thr_coord"), title: "kid 4 round 1", status: "idle", latestRunOutcome: "completed", latestRunCompletedAt: "2026-12-12T00:01:00Z", latestAnswerExcerpt: "final 4", ...engine("claude", "model") })),
      record(card("thr_kid_5", { ...parentOf("thr_coord"), title: "kid 5 round 1", status: "idle", latestRunOutcome: "completed", latestRunCompletedAt: "2026-12-12T00:01:00Z", latestAnswerExcerpt: "final 5", ...engine("codex", "other") })),
      // A running child that is fenced or archived is not running: its excerpt shows.
      record(card("thr_kid_6", { ...parentOf("thr_coord"), title: "kid 6 round 1", ...running("run-6"), archivedAt: "2026-12-12T00:03:00Z", latestAnswerExcerpt: "a" })),
      record(card("thr_kid_6", { ...parentOf("thr_coord"), title: "kid 6 round 1", ...running("run-6"), archivedAt: "2026-12-12T00:03:00Z", latestAnswerExcerpt: "b" })),
      record(card("thr_kid_7", { ...parentOf("thr_coord"), title: "kid 7 round 1", activeRunId: "run-7", latestAnswerExcerpt: "c" })),
      record(card("thr_kid_7", { ...parentOf("thr_coord"), title: "kid 7 round 1", activeRunId: "run-7", latestAnswerExcerpt: "d" })),
    ],
  };
}

function environmentMove(): Vector {
  const task = (env: string | null) => card("thr_task", { machine: machine("uuid-cc05"), ...launch("thr_p", env), ...running("r") });
  return {
    name: "launcher-environment-move",
    hostNodeId: "uuid-mbp",
    candidates: ["thr_p", remote("uuid-lidge", "thr_p"), remote("uuid-cc05", "thr_p")],
    ops: [
      record(card("thr_p"), card("thr_p", { machine: machine("uuid-lidge") })),
      record(task("goat2-local")),
      // Only the launcher machine changes: both launchers are told.
      record(task("uuid-lidge")),
      // An unknown machine name with the launcher id held here and on lidge: listed nowhere.
      record(task("pen-unknown")),
      environment("pen-unknown"),
      environment(" pen-unknown "),
      environment(null),
      record(task(null)),
      record(task("uuid-cc05")),
      remove("thr_p", "uuid-lidge"),
      record(task("uuid-lidge")),
      record(card("thr_p", { machine: machine("uuid-lidge") })),
      remove("thr_task", "uuid-cc05"),
    ],
  };
}

function canonicalKeys(): Vector {
  const odd = "n \u00fc/%:x";
  return {
    name: "canonical-remote-keys",
    hostNodeId: null,
    candidates: [
      remote("uuid-lidge", "thr_lane"),
      "goat2-remote:uuid%2Dlidge:thr_lane",
      "goat2-remote:uuid%2dlidge:thr_lane",
      "goat2-remote:%E2%82:thr_lane",
      "goat2-remote:%:thr_lane",
      "goat2-remote::thr_lane",
      "goat2-remote:uuid-lidge:",
      "goat2-remote:%41:t",
      "goat2-remote:A:t",
      remote(odd, "t"),
      "goat2-remote:n%20\u00fc%2F%25%3Ax:t",
      "goat2-remote:uuid-a:t1",
      "goat2-remote:uuid-a:t1:extra",
      remote("host.local", "t"),
      "goat2-remote:host%2elocal:t",
      remote("a_b.c-9", "t"),
      "goat2-remote:a%5Fb%2Ec%2D9:t",
      "thr_lane",
      "",
    ],
    ops: [
      record(card("thr_task", { machine: machine("uuid-lidge"), ...parentOf("thr_lane") })),
      // A local parent id that does not decode is its own key; one that decodes as remote is never listed.
      record(card("thr_bad", parentOf("goat2-remote:%E2%82:thr_lane")), card("thr_dec", parentOf("goat2-remote:uuid-a:t1"))),
      // Host node ids are [A-Za-z0-9][A-Za-z0-9._-]* (MachineRef); readers may still write any encoding.
      record(card("thr_a", { machine: machine("A"), ...parentOf("t") })),
      // Thread ids with a colon stay whole after the machine part.
      record(card("thr_colon", { machine: machine("uuid-a"), ...parentOf("t1:extra") })),
      // An empty parent id: no remote key reads back as that pair.
      record(card("thr_empty_parent", { machine: machine("uuid-lidge"), ...parentOf("") })),
      record(card("thr_local_empty_parent", parentOf(""))),
      // encodeURIComponent leaves . and _ bare.
      record(card("thr_dot", { machine: machine("host.local"), ...parentOf("t") }), card("thr_marks", { machine: machine("a_b.c-9"), ...parentOf("t") })),
      remove("thr_task", "uuid-lidge"),
      // Removing an absent card, or one on another machine, changes nothing.
      remove("thr_task", "uuid-lidge"),
      remove("thr_dot", "uuid-lidge"),
    ],
  };
}

function silentRowFields(): Vector {
  const kid = (fields: Readonly<Record<string, unknown>> = {}) =>
    card("thr_kid", { ...parentOf("P"), status: "running", latestAnswerExcerpt: "a", needsYou: { kind: "approval", summary: "first" }, fenced: { at: "2026-12-12T00:00:00Z", reason: "log_write_failed" }, ...fields });
  const lane = (fields: Readonly<Record<string, unknown>> = {}) =>
    card("thr_lane_task", { machine: machine("uuid-cc05"), ...launch("thr_l", "uuid-lidge"), ...fields });
  return {
    name: "silent-row-fields",
    hostNodeId: "uuid-h",
    candidates: ["P", "Q", remote("uuid-lidge", "thr_l"), "thr_l", "thr_both"],
    ops: [
      record(kid(), card("anchor", { machine: machine("uuid-lidge") }), lane()),
      // What a row does not show: needs-you summary, fence details, parent item, machine name.
      record(kid({ needsYou: { kind: "approval", summary: "second" } })),
      record(kid({ needsYou: { kind: "approval", summary: "second" }, fenced: { at: "2026-12-12T00:09:00Z", reason: "other" } })),
      record(kid({ needsYou: { kind: "approval", summary: "second" }, parent: { threadId: "P", byItemId: "item-other" } })),
      record(lane({ machine: { nodeId: "uuid-cc05", name: "cc-05 renamed" } })),
      // Launch labels: same list, same row.
      record(lane({ machine: { nodeId: "uuid-cc05", name: "cc-05 renamed" }, ...launch("thr_l", "uuid-lidge", { environmentLabel: "lidge", threadTitle: "lane" }) })),
      // Fenced is not running, so its excerpt shows; running by status alone (no run id) hides the excerpt.
      record(kid({ needsYou: { kind: "approval", summary: "second" }, latestAnswerExcerpt: "b" })),
      record(card("thr_run", { ...parentOf("Q"), status: "running", latestAnswerExcerpt: "a" })),
      record(card("thr_run", { ...parentOf("Q"), status: "running", latestAnswerExcerpt: "b" })),
      record(card("thr_run", { ...parentOf("Q"), status: "running", latestAnswerExcerpt: "b", needsYou: { kind: "approval", summary: "s" } })),
      // A parent wins over a launch.
      record(card("thr_both_kid", { ...parentOf("thr_both"), ...launch("thr_l", "uuid-lidge") })),
      record(card("thr_both_kid", { ...launch("thr_l", "uuid-lidge") })),
    ],
  };
}

function ownHostAndEnvironmentSelfExclusion(): Vector {
  return {
    name: "own-host-cards-and-environment-self-exclusion",
    hostNodeId: "uuid-h",
    candidates: ["L", remote("uuid-h", "L"), "P", remote("uuid-h", "P"), "S", remote("uuid-b", "S")],
    ops: [
      // A card forwarded under this host's own node id is a remote card like any other.
      record(card("L"), card("L", { machine: machine("uuid-h") }), card("k1", { machine: machine("uuid-b"), ...launch("L", "uuid-h") })),
      record(card("k2", { machine: machine("uuid-h"), ...parentOf("P") })),
      // The only machine holding the launcher id is the card's own: it is that launcher, so listed nowhere...
      record(card("S", { machine: machine("uuid-b"), ...launch("S", "env-b") })),
      // ...until env-b names this host: then it is a child of this host's S.
      environment("env-b"),
      environment(null),
      record(card("S")),
      environment("env-b"),
      remove("S"),
      environment(null),
    ],
  };
}

function selfExclusion(): Vector {
  return {
    name: "self-exclusion-and-same-id",
    hostNodeId: "uuid-mbp",
    candidates: ["thr_same", remote("uuid-cc05", "thr_same"), "thr_self", "thr_x", remote("uuid-lidge", "thr_x"), remote("uuid-cc05", "thr_x")],
    ops: [
      record(card("thr_same"), card("thr_same", { machine: machine("uuid-cc05"), ...launch("thr_same", "goat2-local") })),
      record(card("thr_self", launch("thr_self", "goat2-local"))),
      record(card("thr_x", { machine: machine("uuid-lidge"), ...launch("thr_x", "uuid-lidge") })),
      record(card("thr_x", { machine: machine("uuid-cc05"), ...launch("thr_x", "uuid-lidge") })),
      // A delegated launch that names no launcher machine is this host's (older hosts leave it out for their own).
      record(card("thr_y", { machine: machine("uuid-cc05"), ...launch("thr_x", null) })),
      record(card("thr_x", { machine: machine("uuid-cc05"), ...launch("thr_x", "uuid-cc05") })),
    ],
  };
}

function joinAndLeave(): Vector {
  return {
    name: "join-and-leave-in-one-batch",
    hostNodeId: null,
    candidates: ["P", "Q"],
    ops: [
      record(card("a", parentOf("P"))),
      // Leaves and comes back as a new object with the same row: the list holds another object, so told.
      record(card("a", parentOf("Q")), card("a", parentOf("P"))),
      // Joins and leaves: P ends with the same objects, so only Q is told.
      record(card("b", parentOf("P")), card("b", parentOf("Q"))),
      // Two row changes that end on the first row: the object changed, so told.
      record(card("a", { ...parentOf("P"), title: "renamed" }), card("a", parentOf("P"))),
      // A new key that arrives and moves in one batch.
      record(card("c", parentOf("P")), card("c", parentOf("Q")), card("c", parentOf("Q"))),
      // Removed and recorded again, a card goes to the end of the list.
      remove("a"),
      record(card("a", parentOf("Q"))),
      // A move to a list whose cards arrived later keeps arrival order.
      record(card("b", parentOf("P"))),
      record(card("b", parentOf("Q"))),
    ],
  };
}

function launcherArrival(): Vector {
  const task = (id: string, env: string | null) => card(id, { machine: machine("uuid-cc05"), ...launch("thr_lane", env) });
  return {
    name: "launcher-arrival-and-node-flip",
    hostNodeId: "uuid-h",
    candidates: ["thr_lane", remote("uuid-lidge", "thr_lane"), remote("uuid-cc04", "thr_lane"), remote("uuid-cc05", "thr_lane")],
    ops: [
      record(task("thr_t1", "uuid-lidge"), task("thr_t2", "lidge-pen-id")),
      // lidge's first card makes it the owner of launches naming it.
      record(card("thr_misc", { machine: machine("uuid-lidge") })),
      record(card("thr_misc2", { machine: machine("uuid-lidge") })),
      // An update is not an arrival: removing the machine's two cards still flips it.
      record(card("thr_misc", { machine: machine("uuid-lidge"), title: "again" })),
      remove("thr_misc", "uuid-lidge"),
      remove("thr_misc2", "uuid-lidge"),
      // The one machine holding the launcher id owns launches naming an unknown machine.
      record(card("thr_lane", { machine: machine("uuid-cc04") })),
      // Held here too: ambiguous, listed nowhere.
      record(card("thr_lane")),
      remove("thr_lane", "uuid-cc04"),
      remove("thr_lane"),
      record(card("thr_lane", { machine: machine("uuid-lidge") })),
      // A delegated launch that is not a launch (kind or via) is never a child.
      record(card("thr_t3", { machine: machine("uuid-cc05"), ...launch("thr_lane", "uuid-lidge", { kind: "promotion" }) })),
      record(card("thr_t4", { machine: machine("uuid-cc05"), ...launch("thr_lane", "uuid-lidge", { via: "thread_launch" }) })),
      record(card("thr_t6", { machine: machine("uuid-cc05"), launchedBy: { kind: "launch", threadId: "thr_lane", environmentId: "uuid-lidge", environmentLabel: null, threadTitle: null } })),
    ],
  };
}

function clearing(): Vector {
  return {
    name: "clear",
    hostNodeId: "uuid-h",
    candidates: ["P", "Q", remote("uuid-a", "L"), "L"],
    ops: [
      record(card("x", parentOf("P")), card("y", parentOf("Q")), card("L", { machine: machine("uuid-a") }), card("z", { machine: machine("uuid-b"), ...launch("L", "uuid-a") })),
      { op: "clear" },
      { op: "clear" },
      environment("env-h"),
      record(card("z", { machine: machine("uuid-b"), ...launch("L", "env-h") })),
      { op: "clear" },
      record(card("z", { machine: machine("uuid-b"), ...launch("L", "env-h") })),
    ],
  };
}

function trimmedEnvironments(): Vector {
  const task = (id: string, env: string | null) => card(id, { machine: machine("uuid-b"), ...launch("L", env) });
  return {
    name: "launcher-machine-trim",
    offWire: true,
    hostNodeId: "uuid-h",
    candidates: ["L", remote("uuid-a", "L"), remote("uuid-b", "L")],
    ops: [
      record(card("anchor", { machine: machine("uuid-a") })),
      // ECMAScript trim: NBSP, BOM, ideographic space and line separators are white space; NEL, U+180E and ZWSP are not.
      record(task("t_nbsp", "\u00a0uuid-a\ufeff"), task("t_ideo", "\u3000uuid-a\u2028"), task("t_tab", "\t\v\fuuid-a\r\n\u2029")),
      record(task("t_nel", "\u0085uuid-a"), task("t_mvs", "\u180euuid-a"), task("t_zwsp", "\u200buuid-a"), task("t_blank", " \u00a0 ")),
      record(task("t_host", " uuid-h "), task("t_local", "goat2-local")),
      // A launch without a launcher id is never a child.
      record(card("t_no_launcher", { machine: machine("uuid-b"), ...launch("", "uuid-a") })),
      environment("\u00a0env-h\u3000"),
      record(task("t_env", "env-h")),
      environment("\u0085env-h"),
      record(task("t_nel_env", "\u0085env-h")),
    ],
  };
}

function prng(seed: number): () => number {
  let s = seed >>> 0;
  return () => {
    s = (s + 0x6d2b79f5) >>> 0;
    let t = s;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** Random card traffic over a few ids and machines (the threadRegistryChildIndex.test.ts generator, more row fields). */
function seeded(seed: number, steps: number, hostNodeId: string | null = "uuid-h"): Vector {
  const rand = prng(seed);
  const pick = <T,>(values: ReadonlyArray<T>): T => values[Math.floor(rand() * values.length)]!;
  const threadIds = ["t0", "t1", "t2", "t3", "t4", "goat2-remote:uuid-a:t1"];
  const nodes = [null, "uuid-a", "uuid-b", "uuid-c"] as const;
  const envs = [null, "uuid-a", "uuid-b", "uuid-c", "goat2-local", "uuid-h", "env-h", "pen-x"];
  const candidates = [
    ...threadIds,
    ...threadIds.flatMap((id) => nodes.flatMap((node) => (node ? [remote(node, id)] : []))),
    ...threadIds.map((id) => remote("uuid-h", id)),
    "goat2-remote:uuid%2Da:t1",
    "t-absent",
  ];
  const randomCard = (): GoldenCard => {
    const node = pick(nodes);
    const isRunning = rand() < 0.5;
    const shape = rand();
    const launcher =
      shape >= 0.3 && shape < 0.9
        ? launch(pick(threadIds), pick(envs), {
            ...(rand() < 0.1 ? { via: "thread_launch" } : {}),
            ...(rand() < 0.1 ? { kind: "promotion" } : {}),
          })
        : {};
    return card(pick(threadIds), {
      ...(node ? { machine: machine(node) } : {}),
      ...(isRunning ? running("run") : {}),
      title: pick(["a", "b"]),
      latestAnswerExcerpt: pick(["x", "y"]),
      ...(rand() < 0.1 ? { needsYou: { kind: "approval", summary: "s" } } : {}),
      ...(rand() < 0.05 ? { archivedAt: "2026-12-12T00:00:00Z" } : {}),
      ...(rand() < 0.05 ? { fenced: { at: "2026-12-12T00:00:00Z", reason: "log_write_failed" } } : {}),
      ...(shape < 0.3 ? parentOf(pick(threadIds)) : {}),
      ...(shape < 0.05 ? launch(pick(threadIds), pick(envs)) : {}),
      ...launcher,
    });
  };
  const held = new Map<string, { readonly id: string; readonly nodeId: string | null }>();
  const ops: Array<Op> = [];
  for (let step = 0; step < steps; step++) {
    const op = rand();
    if (op < 0.6) {
      const cards = Array.from({ length: 1 + Math.floor(rand() * 4) }, randomCard);
      for (const c of cards) {
        const nodeId = (c.machine as { nodeId: string } | undefined)?.nodeId ?? null;
        held.set((nodeId ?? "") + "\0" + c.id, { id: c.id, nodeId });
      }
      ops.push(record(...cards));
    } else if (op < 0.88) {
      const keys = [...held.keys()];
      if (keys.length > 0) {
        const key = pick(keys);
        const gone = held.get(key)!;
        held.delete(key);
        ops.push(remove(gone.id, gone.nodeId));
      }
    } else if (op < 0.98) {
      ops.push(environment(pick([null, "env-h", "uuid-a", "pen-x"])));
    } else {
      held.clear();
      ops.push({ op: "clear" });
    }
  }
  return { name: "seeded-" + seed + (hostNodeId === null ? "-no-host-node" : ""), hostNodeId, candidates, ops };
}

function vectors(): ReadonlyArray<Vector> {
  return [
    twelveChildren(),
    environmentMove(),
    canonicalKeys(),
    silentRowFields(),
    ownHostAndEnvironmentSelfExclusion(),
    selfExclusion(),
    joinAndLeave(),
    launcherArrival(),
    clearing(),
    trimmedEnvironments(),
    seeded(1, 120),
    seeded(7, 120),
    seeded(2026, 120),
    seeded(5, 80, null),
  ];
}

/** The one encoding of a list key (threadRegistry.ts childListKey). */
function canonical(key: string): string {
  const decoded = decodeRemoteMachineThreadId(key);
  return decoded ? remote(decoded.nodeId, decoded.threadId) : key;
}

/**
 * Every list key a card of the vector could be listed under: each parent or launcher id, on this host and on every machine
 * or launcher machine any card names. A list a registry tells is always one of these, so the told set observed over them
 * is the whole told set.
 */
function observedKeys(vector: Vector): ReadonlyArray<string> {
  const ids = new Set<string>();
  const machines = new Set<string>(vector.hostNodeId === null ? [] : [vector.hostNodeId]);
  for (const op of vector.ops) {
    if (op.op !== "record") continue;
    for (const c of op.cards) {
      const parent = c.parent as { threadId: string } | null;
      const launcher = c.launchedBy as { threadId: string; environmentId: string | null } | undefined;
      if (parent) ids.add(parent.threadId);
      if (launcher) ids.add(launcher.threadId);
      const node = (c.machine as { nodeId: string } | undefined)?.nodeId;
      if (node !== undefined) machines.add(node);
      if (launcher?.environmentId) machines.add(launcher.environmentId.trim());
    }
  }
  const keys = new Set<string>();
  for (const id of ids) {
    keys.add(id);
    for (const node of machines) keys.add(remote(node, id));
  }
  return [...keys];
}

/**
 * Runs one vector through threadRegistry.ts. Each step gets the told candidates, every told list key (canonical, observed
 * over every key the vector's cards could be listed under) and every non-empty candidate list.
 */
function run(vector: Vector): ReadonlyArray<Record<string, unknown>> {
  const wire = (vector.hostNodeId === null ? {} : { hostNodeId: vector.hostNodeId }) as Wire;
  const instance = new Map<object, number>();
  let environmentId: string | undefined;
  const told = new Set<string>();
  const offs = vector.candidates.map((key) => onGoat2ChildCardsChange(wire, key, () => void told.add(key)));
  const toldLists = new Set<string>();
  const observed = observedKeys(vector).map((key) => onGoat2ChildCardsChange(wire, key, () => void toldLists.add(canonical(key))));
  const steps: Array<Record<string, unknown>> = [];
  for (const op of vector.ops) {
    told.clear();
    toldLists.clear();
    let step: Record<string, unknown>;
    switch (op.op) {
      case "record": {
        const cards = op.cards.map((c) => {
          instance.set(c, instance.size + 1);
          return { n: instance.size, card: c };
        });
        recordGoat2ThreadCards(wire, op.cards as unknown as ReadonlyArray<ThreadCard>);
        step = { op: "record", cards };
        break;
      }
      case "remove":
        removeGoat2ThreadCard(wire, op.threadId, op.nodeId === null ? null : machine(op.nodeId));
        step = { ...op };
        break;
      case "environment":
        recordGoat2EnvironmentId(wire, op.environmentId ?? undefined);
        environmentId = op.environmentId?.trim() || undefined;
        // The id the registry now holds (recordGoat2EnvironmentId trims it).
        step = { ...op, normalized: environmentId ?? null };
        break;
      case "clear":
        clearGoat2ThreadCards(wire);
        step = { op: "clear" };
        break;
    }
    const lists: Record<string, ReadonlyArray<number>> = {};
    for (const key of vector.candidates) {
      const list = getGoat2ChildCards(wire, key);
      // The registry answers what a full scan of its card map answers.
      expect(list).toEqual(selectGoat2ChildCards(getGoat2CardMap(wire), key, vector.hostNodeId ?? undefined, environmentId));
      if (list.length > 0) lists[key] = list.map((c) => instance.get(c)!);
    }
    steps.push({ ...step, told: vector.candidates.filter((key) => told.has(key)), toldLists: [...toldLists].sort(), lists });
  }
  for (const off of [...offs, ...observed]) off();
  return steps;
}

/** One step per line, so the fixture diffs by step. */
function render(): string {
  const parts = vectors().map((vector) => {
    const steps = run(vector).map((step) => "    " + JSON.stringify(step)).join(",\n");
    const head = JSON.stringify({ name: vector.name, ...(vector.offWire ? { offWire: true } : {}), hostNodeId: vector.hostNodeId, candidates: vector.candidates });
    return "  " + head.slice(0, -1) + ',"steps": [\n' + steps + "\n  ]}";
  });
  const description =
    "Child-card index steps (threadRegistry.ts recordGoat2ThreadCards / removeGoat2ThreadCard / clearGoat2ThreadCards / " +
    "recordGoat2EnvironmentId / getGoat2ChildCards) written and checked by " +
    "packages/client-runtime/src/goat2/threadRegistryGolden.test.ts and replayed by " +
    "crates/goat2-client-core/tests/indexes_parity.rs. A record step's cards are numbered in order across the vector " +
    "(every card is a new object); told lists the candidate child-list keys whose listeners were called; toldLists every " +
    "told list key in its canonical encoding (observed over every key the vector's cards could be listed under); lists " +
    "holds every non-empty candidate list as card numbers.";
  return (
    '{\n "schema": "goat2-golden/1",\n "domain": "card-indexes",\n "description": ' +
    JSON.stringify(description) +
    ',\n "vectors": [\n' +
    parts.join(",\n") +
    "\n ]\n}\n"
  );
}

describe("GOAT 2 child-card index golden vectors (shared with crates/goat2-client-core)", () => {
  it("threadRegistry.ts produces the committed card-indexes.json", () => {
    const text = render();
    const env = (globalThis as { process?: { env?: Record<string, string | undefined> } }).process?.env;
    if (env?.GOAT2_WRITE_GOLDEN === "1") writeFileSync(FIXTURE, text);
    expect(text).toBe(readFileSync(FIXTURE, "utf8"));
  });
});
