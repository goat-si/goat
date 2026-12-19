import {
  type DecisionItem as DurableDecision,
  EnvironmentId,
  RuntimeRequestId,
  ThreadId,
} from "@goat2/contracts";
import * as Option from "effect/Option";
import { Atom } from "effect/reactivity";
import { describe, expect, it } from "vite-plus/test";
import { Goat2PenConnectionTarget } from "../connection/model.ts";
import type { EnvironmentConnectionPhase } from "../connection/presentation.ts";
import {
  createDecisionInboxAtoms,
  durableDecisionAnswer,
  isDecisionItemRemoved,
  orderDecisionQueue,
  skipDecisionItem,
} from "./decisionInbox.ts";
import { threadKey } from "./entities.ts";
import { v2Now, v2ShellSnapshot, v2ThreadShell } from "./orchestrationV2TestFixtures.ts";
import { createEnvironmentThreadShellAtoms } from "./threadShell.ts";

import {
  a,
  b,
  ref,
  shell,
  request,
  harness,
  requestOf,
  item,
  questionItem,
} from "./decisionInbox.testkit.ts";

const nonconnectedPhases: ReadonlyArray<EnvironmentConnectionPhase | null> = [
  "available",
  "offline",
  "connecting",
  "reconnecting",
  "error",
  "unsupported",
  null,
];

describe("decision inbox", () => {
  it("does not walk the threads again when a presentation changes without connecting or disconnecting anything", () => {
    const h = harness();
    let environmentReads = 0;
    const counted = <T extends object>(value: T): T =>
      new Proxy(value, {
        get(target, key, receiver) {
          if (key === "environmentId") environmentReads += 1;
          return Reflect.get(target, key, receiver);
        },
      });
    h.registry.set(h.shells, [counted(shell(ref(a))), counted(shell(ref(b))), counted(shell(ref(b, "second")))]);
    const stop = h.registry.mount(h.inbox.summaryAtom);
    try {
      const before = h.registry.get(h.inbox.summaryAtom);
      expect(before.refs).toEqual([ref(a), ref(b, "second"), ref(b)]);
      const walked = environmentReads;
      expect(walked).toBeGreaterThan(0);
      // Still connected: only a detail of the connection changed.
      const connected = h.registry.get(h.presentations(b))!;
      h.registry.set(h.presentations(b), { ...connected, connection: { ...connected.connection, traceId: "trace-2" } });
      expect(h.registry.get(h.inbox.summaryAtom)).toBe(before);
      expect(environmentReads).toBe(walked);
      // A disconnect still reaches the summary: b's threads leave it.
      h.registry.set(h.presentations(b), { ...connected, connection: { ...connected.connection, phase: "reconnecting" } });
      expect(h.registry.get(h.inbox.summaryAtom).refs).toEqual([ref(a)]);
      expect(environmentReads).toBeGreaterThan(walked);
      expect(h.registry.get(h.inbox.feedAwayAtom(b))).toBe(true);
      expect(h.registry.get(h.inbox.feedAwayAtom(a))).toBe(true);
      h.registry.set(h.feeds(a), { items: [] });
      expect(h.registry.get(h.inbox.feedAwayAtom(a))).toBe(false);
    } finally {
      stop();
      h.registry.dispose();
    }
  });
  it("loads the oldest 200 Pen threads and leaves overflow available by its scoped ref", () => {
    const h = harness();
    const remote = Array.from({ length: 201 }, (_, index) => ref(a, "goat2-remote:peer:thread-" + index));
    const shells = remote.map((scope, index) => ({
      ...shell(scope, { remoteMachine: { nodeId: "peer", name: "Studio" }, remoteNeedsYou: true }),
      updatedAt: new Date(2_000_000 - index * 1_000).toISOString(),
    }));
    h.registry.set(h.shells, [shell(ref(b)), ...shells]);
    const stop = h.registry.mount(h.inbox.itemsAtom);
    try {
      const state = h.registry.get(h.inbox.itemsAtom);
      expect(h.registry.get(h.inbox.summaryAtom).refs).toHaveLength(202);
      expect(state.overflowRefs).toEqual([remote[0]]);
      expect(h.activeSources.has(threadKey(remote[0]!))).toBe(false);
      expect(h.activeSources.has(threadKey(ref(b)))).toBe(true);
      h.registry.set(h.shells, [shell(ref(b)), ...shells.slice(0, -1)]);
      expect(h.registry.get(h.inbox.itemsAtom).overflowRefs).toBeUndefined();
      expect(h.activeSources.has(threadKey(remote[0]!))).toBe(true);
    } finally {
      stop();
      h.registry.dispose();
    }
  });
  it("counts each open ask on a remote waiting card", () => {
    const h = harness();
    const remote = ref(a, "goat2-remote:peer-1:thread");
    h.registry.set(h.shells, [shell(remote, {
      pendingRuntimeRequest: null,
      remoteMachine: { nodeId: "peer-1", name: "Mac Studio" },
      remoteNeedsYou: true,
      remoteOpenAsks: 3,
    })]);
    h.registry.set(h.feeds(a), { items: [] });
    h.set(remote, [request("r-1", "2026-10-13T01:00:00Z"), request("r-2", "2026-10-13T01:01:00Z"), request("r-3", "2026-10-13T01:02:00Z")]);
    const stop = h.registry.mount(h.inbox.itemsAtom);
    try {
      expect(h.registry.get(h.inbox.summaryAtom)).toMatchObject({ count: 3, total: 3, refs: [remote] });
      expect(h.registry.get(h.inbox.itemsAtom).items).toHaveLength(3);
    } finally { stop(); h.registry.dispose(); }
  });
  it("discovers a remote waiting card even when the paired host's inbox is loaded and empty", () => {
    const h = harness();
    const remote = ref(a, "goat2-remote:peer-1:thread");
    h.registry.set(h.shells, [shell(remote, {
      pendingRuntimeRequest: null,
      remoteMachine: { nodeId: "peer-1", name: "Mac Studio" },
      remoteNeedsYou: true,
    })]);
    h.registry.set(h.feeds(a), { items: [] });
    h.set(remote, [request("r-1", "2026-10-13T01:00:00Z")]);
    const stop = h.registry.mount(h.inbox.itemsAtom);
    try {
      expect(h.registry.get(h.inbox.summaryAtom)).toMatchObject({ count: 1, refs: [remote] });
      expect(h.registry.get(h.inbox.itemsAtom).items).toMatchObject([{ kind: "approval", ref: remote, request: { requestId: "r-1" } }]);
      h.registry.set(h.shells, [shell(remote, { pendingRuntimeRequest: null, remoteMachine: { nodeId: "peer-1", name: "Mac Studio" } })]);
      expect(h.registry.get(h.inbox.summaryAtom)).toMatchObject({ count: 0, refs: [] });
      expect(h.registry.get(h.inbox.itemsAtom).items).toEqual([]);
    } finally { stop(); h.registry.dispose(); }
  });
  it("counts a forwarded pending request once when its remote card is also present", () => {
    const h = harness();
    const remote = ref(a, "goat2-remote:peer-1:thread");
    h.registry.set(h.shells, [shell(remote, {
      pendingRuntimeRequest: null, remoteMachine: { nodeId: "peer-1", name: "Mac Studio" },
      remoteNeedsYou: true, remoteOpenAsks: 3,
    })]);
    h.registry.set(h.feeds(a), { items: [{
      id: "pending:thread:r-1", source: "pending_request", from: { environmentId: a, host: "peer-1", threadId: ThreadId.make("thread") },
      title: "Approve", context: "", options: [], recommended: null, requiredProfile: "person",
      expiresAt: null, status: "open", answer: null, answeredBy: null,
      createdAt: "2026-10-13T01:00:00Z", updatedAt: "2026-10-13T01:00:00Z", humanRequired: true,
      pending: { threadId: ThreadId.make("thread"), requestId: RuntimeRequestId.make("r-1"), questions: [], approval: { kind: "command" } },
    }] });
    h.set(remote, [request("r-1", "2026-10-13T01:00:00Z")]);
    const stop = h.registry.mount(h.inbox.itemsAtom);
    try {
      expect(h.registry.get(h.inbox.summaryAtom)).toMatchObject({ count: 3, total: 3, refs: [remote] });
      expect(h.registry.get(h.inbox.itemsAtom).items).toMatchObject([{ kind: "approval", ref: remote }]);
    } finally { stop(); h.registry.dispose(); }
  });
  it("orders oldest first with a deterministic id tie-break and never mutates input", () => {
    const items = [
      item("z", "2026-10-13T02:00:00.000Z"),
      item("b", "2026-10-13T01:00:00.000Z"),
      item("a", "2026-10-13T01:00:00.000Z"),
    ];
    expect(orderDecisionQueue(items, []).map((entry) => entry.id)).toEqual(["a", "b", "z"]);
    expect(items.map((entry) => entry.id)).toEqual(["z", "b", "a"]);
  });
  it("moves skips behind new work, preserves skip sequence, and prunes departed ids", () => {
    const items = [item("a", "1"), item("b", "2"), item("c", "3")];
    let skips = skipDecisionItem(items, [], "a");
    skips = skipDecisionItem(items, skips, "b");
    expect(orderDecisionQueue(items, skips).map((entry) => entry.id)).toEqual(["c", "a", "b"]);
    expect(skipDecisionItem(items, ["gone", "a", "a", "b"], "a")).toEqual(["b", "a"]);
    expect(skipDecisionItem([], skips, "a")).toEqual([]);
    expect(skipDecisionItem(items, skips, "unknown")).toEqual(["a", "b"]);
    expect(orderDecisionQueue([items[0]!], ["a"]).map((entry) => entry.id)).toEqual(["a"]);
  });
  it("keeps summary cheap and corrects stale flags after live detail loads", () => {
    const h = harness();
    const stopSummary = h.registry.mount(h.inbox.summaryAtom);
    const before = h.registry.get(h.inbox.summaryAtom);
    expect(before.count).toBe(2);
    expect(h.detailReads()).toBe(0);
    const stopItems = h.registry.mount(h.inbox.itemsAtom);
    try {
      expect(h.registry.get(h.inbox.itemsAtom).isLoading).toBe(true);
      h.set(ref(a), []);
      h.set(ref(b), []);
      expect(h.registry.get(h.inbox.itemsAtom)).toEqual({
        items: [],
        authoritativeRefs: [ref(a), ref(b)],
        feedEnvironments: [],
        catalogEnvironments: [a, b],
        unlistedApprovals: 0,
        loadingRefs: [],
        errors: [],
        isLoading: false,
      });
      expect(h.registry.get(h.inbox.summaryAtom)).toBe(before);
    } finally {
      stopItems();
      stopSummary();
      h.registry.dispose();
    }
  });
  it("scopes identical thread/request ids by enabled connected environment", () => {
    const h = harness();
    const stop = h.registry.mount(h.inbox.itemsAtom);
    try {
      h.set(ref(a), [request("same", "2026-10-13T01:00:00Z")]);
      h.set(ref(b), [request("same", "2026-10-13T00:00:00Z")]);
      expect(h.registry.get(h.inbox.itemsAtom).items.map((entry) => entry.id)).toEqual([
        JSON.stringify(["b", "thread", "same"]),
        JSON.stringify(["a", "thread", "same"]),
      ]);
      const previous = h.registry.get(h.presentations(b))!;
      h.registry.set(h.presentations(b), {
        ...previous,
        connection: { phase: "reconnecting", error: null, traceId: null },
      });
      expect(h.registry.get(h.inbox.summaryAtom).count).toBe(1);
      expect(
        h.registry.get(h.inbox.itemsAtom).items.map((entry) => entry.ref.environmentId),
      ).toEqual([a]);
      h.registry.set(h.presentations(b), previous);
      const current = h.registry.get(h.catalog);
      h.registry.set(h.catalog, {
        ...current,
        entries: new Map(
          [...current.entries].map(([id, entry]) => [
            id,
            id === b ? { ...entry, enabled: false } : entry,
          ]),
        ),
      });
      expect(h.registry.get(h.inbox.summaryAtom).count).toBe(1);
    } finally {
      stop();
      h.registry.dispose();
    }
  });
  it("requires connected live detail before removing retained decision state", () => {
    const h = harness();
    const stop = h.registry.mount(h.inbox.itemsAtom);
    const id = JSON.stringify([a, ref(a).threadId, "retained"]);
    try {
      h.set(ref(a), [request("retained", "2026-10-13T00:00:00Z")]);
      h.set(ref(b), []);
      expect(isDecisionItemRemoved(h.registry.get(h.inbox.itemsAtom), id)).toBe(false);
      const connected = h.registry.get(h.presentations(a))!;
      h.registry.set(h.presentations(a), {
        ...connected,
        connection: { phase: "reconnecting", error: null, traceId: null },
      });
      let snapshot = h.registry.get(h.inbox.itemsAtom);
      expect(snapshot.items).toEqual([]);
      expect(snapshot.authoritativeRefs).toEqual([ref(b)]);
      expect(isDecisionItemRemoved(snapshot, id)).toBe(false);
      h.set(ref(a), [], "cached");
      h.registry.set(h.presentations(a), connected);
      snapshot = h.registry.get(h.inbox.itemsAtom);
      expect(snapshot.isLoading).toBe(true);
      expect(isDecisionItemRemoved(snapshot, id)).toBe(false);
      h.set(ref(a), [], "synchronizing");
      expect(isDecisionItemRemoved(h.registry.get(h.inbox.itemsAtom), id)).toBe(false);
      h.set(ref(a), [], "live", "Could not synchronize.");
      expect(isDecisionItemRemoved(h.registry.get(h.inbox.itemsAtom), id)).toBe(false);
      h.set(ref(a), [request("retained", "2026-10-13T00:00:00Z")]);
      expect(isDecisionItemRemoved(h.registry.get(h.inbox.itemsAtom), id)).toBe(false);
      // Another environment still loading does not prevent authoritative removal here.
      h.set(ref(b), [], "synchronizing");
      h.set(ref(a), []);
      snapshot = h.registry.get(h.inbox.itemsAtom);
      expect(snapshot.authoritativeRefs).toEqual([ref(a)]);
      expect(isDecisionItemRemoved(snapshot, id)).toBe(true);
    } finally {
      stop();
      h.registry.dispose();
    }
  });
  it("aggregates partial loading and errors without dropping healthy or nonresumable items", () => {
    const h = harness();
    const stop = h.registry.mount(h.inbox.itemsAtom);
    try {
      h.set(ref(a), [request("retained", "2026-10-13T00:00:00Z")]);
      let value = h.registry.get(h.inbox.itemsAtom);
      expect(value.isLoading).toBe(true);
      expect(value.items).toHaveLength(1);
      expect(requestOf(value.items[0]!).responseCapability).toBe("not_resumable");
      h.set(ref(b), [], "synchronizing", "Could not load thread.");
      value = h.registry.get(h.inbox.itemsAtom);
      expect(value.isLoading).toBe(false);
      expect(value.errors).toEqual([{ ref: ref(b), message: "Could not load thread." }]);
      expect(value.items).toHaveLength(1);
      h.set(ref(b), [], "deleted");
      expect(h.registry.get(h.inbox.itemsAtom).errors).toEqual([]);
      h.set(ref(a), []);
      expect(h.registry.get(h.inbox.itemsAtom).items).toEqual([]);
    } finally {
      stop();
      h.registry.dispose();
    }
  });
  it("includes active subagent shells and excludes disconnected or disabled environments", () => {
    const h = harness();
    const stop = h.registry.mount(h.inbox.itemsAtom);
    try {
      h.registry.set(h.shells, [
        shell(ref(a), {
          creationSource: "provider",
          lineage: {
            rootThreadId: ThreadId.make("root"),
            parentThreadId: ThreadId.make("root"),
            relationshipToParent: "subagent",
          },
        }),
        shell(ref(b)),
      ]);
      h.set(ref(a), [request("subagent", "2026-10-13T00:00:00Z")]);
      h.set(ref(b), [request("other", "2026-10-13T00:01:00Z")]);
      expect(h.registry.get(h.inbox.summaryAtom).count).toBe(2);
      expect(h.registry.get(h.inbox.itemsAtom).items.map((item) => item.ref)).toEqual([
        ref(a),
        ref(b),
      ]);
      const connected = h.registry.get(h.presentations(b))!;
      h.registry.set(h.presentations(b), {
        ...connected,
        connection: { phase: "offline", error: null, traceId: null },
      });
      expect(h.registry.get(h.inbox.summaryAtom).refs).toEqual([ref(a)]);
      expect(h.registry.get(h.inbox.itemsAtom).items.map((item) => item.ref)).toEqual([ref(a)]);
      h.registry.set(h.presentations(b), connected);
      const catalog = h.registry.get(h.catalog);
      h.registry.set(h.catalog, {
        ...catalog,
        entries: new Map(
          [...catalog.entries].map(([id, entry]) => [
            id,
            id === b ? { ...entry, enabled: false } : entry,
          ]),
        ),
      });
      expect(h.registry.get(h.inbox.summaryAtom).refs).toEqual([ref(a)]);
      expect(h.registry.get(h.inbox.itemsAtom).items.map((item) => item.ref)).toEqual([ref(a)]);
    } finally {
      stop();
      h.registry.dispose();
    }
  });

  it("derives eligible request bodies while counting flagged threads provisionally", () => {
    const h = harness();
    const stop = h.registry.mount(h.inbox.itemsAtom);
    try {
      h.set(
        ref(a),
        [
          request("approval-one", "2026-10-13T00:00:00Z"),
          request("approval-two", "2026-10-13T00:01:00Z"),
          {
            ...request("question", "2026-10-13T00:02:00Z"),
            kind: "user_input",
            responseCapability: { type: "message" },
          },
          { ...request("auth", "2026-10-13T00:03:00Z"), kind: "auth_refresh" },
          { ...request("tool", "2026-10-13T00:04:00Z"), kind: "dynamic_tool_call" },
        ],
        "live",
        null,
        [questionItem],
      );
      h.set(ref(b), []);
      const value = h.registry.get(h.inbox.itemsAtom);
      expect(h.registry.get(h.inbox.summaryAtom).count).toBe(2);
      expect(value.items.map((entry) => [entry.kind, requestOf(entry).requestId])).toEqual([
        ["approval", "approval-one"],
        ["approval", "approval-two"],
        ["user_input", "question"],
        ["approval", "auth"],
      ]);
      expect(requestOf(value.items[2]!)).toEqual({
        requestId: "question",
        createdAt: "2026-10-13T00:02:00.000Z",
        responseCapability: "message",
        responseMode: "message",
        dismissible: true,
        questions: [
          {
            id: "next",
            header: "Next",
            question: "What should happen next?",
            required: true,
            allowCustomAnswer: false,
            multiSelect: false,
            options: [{ label: "Continue", value: "  continue  ", description: "Resume work" }],
          },
        ],
      });
      expect(requestOf(value.items[2]!)).toBe(
        h.registry.get(h.details.pendingRequestsAtom(ref(a)))?.userInputs[0],
      );
      h.set(ref(a), [
        { ...request("tool", "2026-10-13T00:04:00Z"), kind: "dynamic_tool_call" },
      ]);
      expect(h.registry.get(h.inbox.itemsAtom)).toEqual({
        items: [],
        authoritativeRefs: [ref(a), ref(b)],
        feedEnvironments: [],
        catalogEnvironments: [a, b],
        unlistedApprovals: 0,
        loadingRefs: [],
        errors: [],
        isLoading: false,
      });
    } finally {
      stop();
      h.registry.dispose();
    }
  });

  it("reuses summary references across shell churn, deduplicates refs, and releases unflagged details", () => {
    const h = harness();
    const stop = h.registry.mount(h.inbox.itemsAtom);
    try {
      const before = h.registry.get(h.inbox.summaryAtom);
      h.registry.set(h.shells, [
        shell(ref(b)),
        shell(ref(a), { title: "Changed", status: "running" }),
        shell(ref(a)),
      ]);
      expect(h.registry.get(h.inbox.summaryAtom)).toBe(before);
      expect(before.count).toBe(2);
      h.registry.set(h.shells, [
        shell(ref(a), { pendingRuntimeRequest: null }),
        shell(ref(b), { pendingRuntimeRequest: null }),
      ]);
      expect(h.registry.get(h.inbox.summaryAtom)).toEqual({ count: 0, total: 0, refs: [] });
      const reads = h.detailReads();
      expect(h.registry.get(h.inbox.itemsAtom)).toEqual({
        items: [],
        authoritativeRefs: [],
        feedEnvironments: [],
        catalogEnvironments: [a, b],
        unlistedApprovals: 0,
        loadingRefs: [],
        errors: [],
        isLoading: false,
      });
      expect(h.detailReads()).toBe(reads);
      h.flush();
      expect([...h.activeSources]).toEqual([]);
    } finally {
      stop();
      h.registry.dispose();
    }
  });

  it.each(nonconnectedPhases)(
    "excludes cached decisions for a %s presentation and restores enabled connections",
    (phase) => {
      const h = harness();
      const stop = h.registry.mount(h.inbox.itemsAtom);
      try {
        h.set(ref(a), []);
        h.set(ref(b), [request("cached", "2026-10-13T00:00:00Z")], "cached");
        const connected = h.registry.get(h.presentations(b))!;
        h.registry.set(
          h.presentations(b),
          phase === null
            ? null
            : {
                ...connected,
                connection: { phase, error: null, traceId: null },
              },
        );
        expect(h.registry.get(h.inbox.summaryAtom).refs).toEqual([ref(a)]);
        expect(h.registry.get(h.inbox.itemsAtom).items).toEqual([]);
        h.flush();
        expect([...h.activeSources]).toEqual([threadKey(ref(a))]);
        h.registry.set(h.presentations(b), connected);
        expect(
          h.registry.get(h.inbox.itemsAtom).items.map((entry) => requestOf(entry).requestId),
        ).toEqual(["cached"]);
        const catalog = h.registry.get(h.catalog);
        h.registry.set(h.catalog, {
          ...catalog,
          entries: new Map(
            [...catalog.entries].map(([id, entry]) => [
              id,
              id === b ? { ...entry, enabled: false } : entry,
            ]),
          ),
        });
        expect(h.registry.get(h.inbox.itemsAtom).items).toEqual([]);
        h.registry.set(h.presentations(b), connected);
        expect(h.registry.get(h.inbox.itemsAtom).items).toEqual([]);
      } finally {
        stop();
        h.registry.dispose();
      }
    },
  );

  it("retains cached and synchronizing decisions until live, with errors taking precedence over loading", () => {
    const h = harness();
    const stop = h.registry.mount(h.inbox.itemsAtom);
    try {
      h.set(ref(b), []);
      const pending = [request("retained", "2026-10-13T00:00:00Z")];
      for (const status of ["cached", "synchronizing"] as const) {
        h.set(ref(a), pending, status);
        const value = h.registry.get(h.inbox.itemsAtom);
        expect(value.items.map((entry) => requestOf(entry).requestId)).toEqual(["retained"]);
        expect(value.loadingRefs).toEqual([ref(a)]);
        expect(value.isLoading).toBe(true);
      }
      h.set(ref(a), pending, "cached", "Could not synchronize.");
      expect(h.registry.get(h.inbox.itemsAtom).loadingRefs).toEqual([]);
      expect(h.registry.get(h.inbox.itemsAtom).errors).toEqual([
        { ref: ref(a), message: "Could not synchronize." },
      ]);
      expect(h.registry.get(h.inbox.itemsAtom).items).toHaveLength(1);
      h.set(ref(a), pending);
      expect(h.registry.get(h.inbox.itemsAtom).loadingRefs).toEqual([]);
      expect(h.registry.get(h.inbox.itemsAtom).errors).toEqual([]);
      h.set(ref(a), pending, "deleted", "Deleted thread.");
      expect(h.registry.get(h.inbox.itemsAtom)).toEqual({
        items: [],
        authoritativeRefs: [ref(b)],
        feedEnvironments: [],
        catalogEnvironments: [a, b],
        unlistedApprovals: 0,
        loadingRefs: [],
        errors: [],
        isLoading: false,
      });
    } finally {
      stop();
      h.registry.dispose();
    }
  });

  it("acquires details only for flagged connected refs and releases them when the screen closes", () => {
    const h = harness();
    const stopSummary = h.registry.mount(h.inbox.summaryAtom);
    let stopItems = () => {};
    try {
      h.flush();
      expect(h.sourceReads.size).toBe(0);
      stopItems = h.registry.mount(h.inbox.itemsAtom);
      h.registry.get(h.inbox.itemsAtom);
      h.flush();
      expect([...h.activeSources].toSorted()).toEqual(
        [threadKey(ref(a)), threadKey(ref(b))].toSorted(),
      );
      const catalog = h.registry.get(h.catalog);
      h.registry.set(h.catalog, {
        ...catalog,
        entries: new Map(
          [...catalog.entries].map(([id, entry]) => [
            id,
            id === b ? { ...entry, enabled: false } : entry,
          ]),
        ),
      });
      h.registry.get(h.inbox.itemsAtom);
      h.flush();
      expect([...h.activeSources]).toEqual([threadKey(ref(a))]);
      h.registry.set(h.catalog, catalog);
      h.registry.get(h.inbox.itemsAtom);
      h.flush();
      const connected = h.registry.get(h.presentations(b))!;
      h.registry.set(h.presentations(b), {
        ...connected,
        connection: { phase: "offline", error: null, traceId: null },
      });
      h.registry.get(h.inbox.itemsAtom);
      h.flush();
      expect([...h.activeSources]).toEqual([threadKey(ref(a))]);
      h.registry.set(h.presentations(b), connected);
      h.registry.set(h.shells, [shell(ref(a), { pendingRuntimeRequest: null }), shell(ref(b))]);
      h.registry.get(h.inbox.itemsAtom);
      h.flush();
      expect([...h.activeSources]).toEqual([threadKey(ref(b))]);
      stopItems();
      h.flush();
      expect([...h.activeSources]).toEqual([]);
      expect(h.registry.get(h.inbox.summaryAtom).refs).toEqual([ref(b)]);
    } finally {
      stopItems();
      stopSummary();
      h.registry.dispose();
    }
  });

  it("advances only after a live resolution and prunes skips after replies and arrivals", () => {
    const h = harness();
    const stop = h.registry.mount(h.inbox.itemsAtom);
    try {
      const first = request("a", "2026-10-13T00:01:00Z");
      const second = request("b", "2026-10-13T00:02:00Z");
      h.set(ref(a), [first, second]);
      h.set(ref(b), []);
      let items = h.registry.get(h.inbox.itemsAtom).items;
      expect(items.map((entry) => requestOf(entry).requestId)).toEqual(["a", "b"]);
      // Transport success without a projection update leaves the same pending request visible.
      h.set(ref(a), [first, second]);
      expect(
        h.registry.get(h.inbox.itemsAtom).items.map((entry) => requestOf(entry).requestId),
      ).toEqual(["a", "b"]);
      let skips = skipDecisionItem(items, [], items[0]!.id);
      skips = skipDecisionItem(items, skips, items[1]!.id);
      h.set(ref(a), [
        { ...first, status: "resolved", resolvedAt: v2Now },
        second,
        request("c-old", "2026-10-13T00:00:00Z"),
        request("c-new", "2026-10-13T00:03:00Z"),
      ]);
      items = h.registry.get(h.inbox.itemsAtom).items;
      expect(items.map((entry) => requestOf(entry).requestId)).toEqual(["c-old", "b", "c-new"]);
      skips = skipDecisionItem(items, skips, "departed");
      expect(skips).toEqual([JSON.stringify(["a", "thread", "b"])]);
      expect(orderDecisionQueue(items, skips).map((entry) => requestOf(entry).requestId)).toEqual([
        "c-old",
        "c-new",
        "b",
      ]);
      skips = skipDecisionItem(items, skips, items[0]!.id);
      skips = skipDecisionItem(items, skips, items[1]!.id);
      expect(orderDecisionQueue(items, skips).map((entry) => requestOf(entry).requestId)).toEqual([
        "c-new",
        "c-old",
        "b",
      ]);
      h.set(ref(a), [
        { ...second, status: "resolved", resolvedAt: v2Now },
        request("last", "2026-10-13T00:04:00Z"),
      ]);
      items = h.registry.get(h.inbox.itemsAtom).items;
      skips = skipDecisionItem(items, skips, items[0]!.id);
      expect(orderDecisionQueue(items, skips).map((entry) => requestOf(entry).requestId)).toEqual([
        "last",
      ]);
    } finally {
      stop();
      h.registry.dispose();
    }
  });

  it("uses the normal shell factory as the discovery source across environments", () => {
    const h = harness();
    const snapshots = Atom.family((_id: EnvironmentId) =>
      Atom.make({
        ...v2ShellSnapshot,
        threads: [
          {
            ...v2ThreadShell,
            id: ref().threadId,
            pendingRuntimeRequest: {
              id: RuntimeRequestId.make("flag"),
              kind: "command" as const,
              createdAt: v2Now,
            },
          },
        ],
      }),
    );
    const shells = createEnvironmentThreadShellAtoms({
      catalogValueAtom: h.catalog,
      snapshotAtom: snapshots,
    });
    const inbox = createDecisionInboxAtoms({
      catalogValueAtom: h.catalog,
      threadShellsAtom: shells.threadShellsAtom,
      presentationAtom: h.presentations,
      details: h.details,
    });
    const stopSummary = h.registry.mount(inbox.summaryAtom);
    let stopItems = () => {};
    try {
      expect(h.registry.get(inbox.summaryAtom).refs).toEqual([ref(a), ref(b)]);
      expect(h.sourceReads.size).toBe(0);
      h.set(ref(a), [request("one", "2026-10-13T00:00:00Z")]);
      h.set(ref(b), []);
      stopItems = h.registry.mount(inbox.itemsAtom);
      expect(
        h.registry.get(inbox.itemsAtom).items.map((entry) => requestOf(entry).requestId),
      ).toEqual(["one"]);
    } finally {
      stopItems();
      stopSummary();
      h.registry.dispose();
    }
  });
  it("lists a child's durable decision with its parent and holds, without counting, a question its parent is handling", () => {
    const h = harness();
    const stopSummary = h.registry.mount(h.inbox.summaryAtom);
    const stopItems = h.registry.mount(h.inbox.itemsAtom);
    try {
      const open = {
        options: [],
        recommended: null,
        requiredProfile: "worker",
        expiresAt: null,
        status: "open",
        answer: null,
        answeredBy: null,
        updatedAt: "2026-10-13T00:00:00.000Z",
        humanRequired: false,
      } as const;
      const decision: DurableDecision = {
        ...open,
        id: "decision:child",
        source: "decision",
        from: {
          environmentId: a,
          threadId: ThreadId.make("child"),
          threadTitle: "Child",
          parentThreadId: ThreadId.make("parent"),
          parentThreadTitle: "Parent",
        },
        title: "Pick a database",
        context: "Both pass the tests.",
        options: [{ id: "sqlite", label: "SQLite", consequence: "One file." }],
        createdAt: "2026-10-13T00:05:00.000Z",
        routedTo: "person",
      };
      const question: DurableDecision = {
        ...open,
        id: "pending:thread:question",
        source: "pending_request",
        from: {
          environmentId: a,
          threadId: ref(a).threadId,
          parentThreadId: ThreadId.make("parent"),
          parentThreadTitle: "Parent",
        },
        title: "Next",
        context: "What should happen next?",
        createdAt: "2026-10-13T00:02:00.000Z",
        routedTo: "parent",
        pending: {
          threadId: ref(a).threadId,
          requestId: RuntimeRequestId.make("question"),
          questions: [],
        },
      };
      h.registry.set(h.feeds(a), { items: [decision, question] });
      h.registry.set(h.feeds(b), { items: [] });
      h.set(
        ref(a),
        [
          {
            ...request("question", "2026-10-13T00:02:00Z"),
            kind: "user_input",
            responseCapability: { type: "message" },
          },
        ],
        "live",
        null,
        [questionItem],
      );
      h.set(ref(b), []);
      // Only the decision waits on the person; the question is listed while its parent works.
      expect(h.registry.get(h.inbox.summaryAtom)).toMatchObject({ count: 1, total: 2 });
      const value = h.registry.get(h.inbox.itemsAtom);
      expect(
        value.items.map((entry) => [entry.kind, entry.routing.routedTo, entry.routing.parentTitle]),
      ).toEqual([
        ["decision", "person", "Parent"],
        ["user_input", "parent", "Parent"],
      ]);
      const decisionId = value.items[0]!.id;
      expect(isDecisionItemRemoved(value, decisionId)).toBe(false);
      h.registry.set(h.feeds(a), { items: [question] });
      expect(isDecisionItemRemoved(h.registry.get(h.inbox.itemsAtom), decisionId)).toBe(true);
    } finally {
      stopItems();
      stopSummary();
      h.registry.dispose();
    }
  });

  it("keeps local and remote decisions with matching ids distinct and preserves host on durableDecisionAnswer", () => {
    const h = harness();
    const stopSummary = h.registry.mount(h.inbox.summaryAtom);
    const stopItems = h.registry.mount(h.inbox.itemsAtom);
    try {
      const base = {
        id: "shared-decision",
        source: "decision",
        title: "Choose deploy target",
        context: "Pick one.",
        options: [{ id: "prod", label: "Production", consequence: "Live rollout" }],
        recommended: "prod",
        requiredProfile: "person",
        expiresAt: null,
        status: "open",
        answer: null,
        answeredBy: null,
        createdAt: "2026-10-13T00:05:00.000Z",
        updatedAt: "2026-10-13T00:05:00.000Z",
        humanRequired: true,
        routedTo: "person",
      } as const;
      const localDecision: DurableDecision = {
        ...base,
        from: { environmentId: a, threadId: ThreadId.make("t-local"), threadTitle: "Local" },
      };
      const remoteDecision: DurableDecision = {
        ...base,
        from: {
          environmentId: a,
          host: "node-mac-studio",
          threadId: ThreadId.make("t-remote"),
          threadTitle: "Mac Studio",
        },
      };
      h.registry.set(h.feeds(a), { items: [localDecision, remoteDecision] });
      h.registry.set(h.feeds(b), { items: [] });

      const value = h.registry.get(h.inbox.itemsAtom);
      expect(h.registry.get(h.inbox.summaryAtom)).toMatchObject({ count: 2, total: 2 });
      expect(value.items).toHaveLength(2);
      expect(new Set(value.items.map((entry) => entry.id)).size).toBe(2);
      expect(durableDecisionAnswer(localDecision, "prod")).toEqual({
        id: "shared-decision",
        optionId: "prod",
        reason: "Chose Production.",
      });
      expect(durableDecisionAnswer(remoteDecision, "prod")).toEqual({
        id: "shared-decision",
        optionId: "prod",
        reason: "Chose Production.",
        host: "node-mac-studio",
      });
    } finally {
      stopItems();
      stopSummary();
      h.registry.dispose();
    }
  });

  it("never subscribes Home to forwarded remote pending threads (CORE-P9-REMOTE-DECISIONS-FIX)", () => {
    const h = harness();
    // Clear provisional thread shells so only feed-driven refs are subscribed.
    h.registry.set(h.shells, []);
    const stopSummary = h.registry.mount(h.inbox.summaryAtom);
    const stopItems = h.registry.mount(h.inbox.itemsAtom);
    try {
      const localThreadId = ThreadId.make("t-local-pending");
      const remoteThreadId = ThreadId.make("t-remote-pending");
      const base = {
        source: "pending_request",
        options: [],
        recommended: null,
        requiredProfile: "person",
        expiresAt: null,
        status: "open",
        answer: null,
        answeredBy: null,
        createdAt: "2026-10-13T00:05:00.000Z",
        updatedAt: "2026-10-13T00:05:00.000Z",
        humanRequired: true,
        routedTo: "person",
      } as const;
      const localPending: DurableDecision = {
        ...base,
        id: "pending:t-local-pending:req-local",
        from: { environmentId: a, threadId: localThreadId, threadTitle: "Local Thread" },
        title: "Approve local command",
        context: "Run tests locally",
        pending: {
          threadId: localThreadId,
          requestId: RuntimeRequestId.make("req-local"),
          questions: [],
          approval: { kind: "command", prompt: "pnpm test" },
        },
      };
      const forwardedRemotePending: DurableDecision = {
        ...base,
        id: "pending:t-remote-pending:req-remote",
        from: {
          environmentId: a,
          host: "node-unconnected-peer",
          threadId: remoteThreadId,
          threadTitle: "Remote Peer Thread",
        },
        title: "Approve remote command",
        context: "Run deploy on peer",
        pending: {
          threadId: remoteThreadId,
          requestId: RuntimeRequestId.make("req-remote"),
          questions: [],
          approval: { kind: "command", prompt: "deploy.sh" },
        },
      };

      // Simulate Home returning not_found if anything ever tried to subscribe to remoteThreadId on Home.
      h.set(ref(a, localThreadId), [request("req-local", "2026-10-13T00:05:00Z")]);
      h.set(ref(a, remoteThreadId), [], "live", "not_found");
      const scopedRemote = ref(a, "goat2-remote:node-unconnected-peer:t-remote-pending");
      h.set(scopedRemote, [request("req-remote", "2026-10-13T00:05:00Z")]);
      h.registry.set(h.feeds(a), { items: [localPending, forwardedRemotePending] });
      h.registry.set(h.feeds(b), { items: [] });

      const summary = h.registry.get(h.inbox.summaryAtom);
      expect(summary.count).toBe(2);
      expect(summary.total).toBe(2);
      // The forwarded subscription uses its machine-scoped identity, never the raw local ID.
      expect(summary.refs).toEqual([scopedRemote, ref(a, localThreadId)]);

      const snapshot = h.registry.get(h.inbox.itemsAtom);
      expect(snapshot.errors).toEqual([]);
      expect(snapshot.loadingRefs).toEqual([]);
      expect(h.sourceReads.has(threadKey(ref(a, remoteThreadId)))).toBe(false);
      expect(h.activeSources.has(threadKey(ref(a, remoteThreadId)))).toBe(false);
      expect(snapshot.items.map((entry) => [entry.kind, entry.ref.threadId])).toEqual([
        ["approval", scopedRemote.threadId],
        ["approval", localThreadId],
      ]);

      // A live projection confirms the request resolved before the feed removes it.
      const remoteItemId = snapshot.items[0]!.id;
      h.set(scopedRemote, []);
      expect(isDecisionItemRemoved(h.registry.get(h.inbox.itemsAtom), remoteItemId)).toBe(true);
      h.registry.set(h.feeds(a), { items: [localPending] });
    } finally {
      stopItems();
      stopSummary();
      h.registry.dispose();
    }
  });

  it("routes forwarded remote pending items to a connected remote Pen environment and deduplicates loaded remote feeds", () => {
    const h = harness();
    h.registry.set(h.shells, []);
    const catalog = h.registry.get(h.catalog);
    const remoteNodeId = "node-mac-studio";
    const remoteEntry = {
      target: new Goat2PenConnectionTarget({
        environmentId: b,
        label: "Mac Studio",
        connectionId: "pen-b",
        nodeId: remoteNodeId,
        noisePub: "pub",
        relays: [],
        phoneKeyRef: "ref",
      }),
      profile: Option.none(),
      enabled: true,
    };
    h.registry.set(h.catalog, {
      ...catalog,
      entries: new Map([...catalog.entries, [b, remoteEntry]]),
    });
    const stopSummary = h.registry.mount(h.inbox.summaryAtom);
    const stopItems = h.registry.mount(h.inbox.itemsAtom);
    try {
      const remoteThreadId = ThreadId.make("t-mac-studio");
      const base = {
        id: "pending:t-mac-studio:req-mac",
        source: "pending_request",
        title: "Approve on Mac Studio",
        context: "Run build",
        options: [],
        recommended: null,
        requiredProfile: "person",
        expiresAt: null,
        status: "open",
        answer: null,
        answeredBy: null,
        createdAt: "2026-10-13T00:05:00.000Z",
        updatedAt: "2026-10-13T00:05:00.000Z",
        humanRequired: true,
        routedTo: "person",
        pending: {
          threadId: remoteThreadId,
          requestId: RuntimeRequestId.make("req-mac"),
          questions: [],
          approval: { kind: "command", prompt: "cargo build" },
        },
      } as const;
      const forwardedFromHome: DurableDecision = {
        ...base,
        from: {
          environmentId: a,
          host: remoteNodeId,
          threadId: remoteThreadId,
          threadTitle: "Mac Studio Thread",
        },
      };
      const directFromRemote: DurableDecision = {
        ...base,
        from: {
          environmentId: b,
          threadId: remoteThreadId,
          threadTitle: "Mac Studio Thread",
        },
      };

      // Home would error if subscribed; remote owns the live request.
      h.set(ref(a, remoteThreadId), [], "live", "not_found");
      h.set(ref(b, remoteThreadId), [request("req-mac", "2026-10-13T00:05:00Z")]);
      // First: remote is connected but its own feed has not loaded yet.
      h.registry.set(h.feeds(a), { items: [forwardedFromHome] });
      h.registry.set(h.feeds(b), null);

      expect(h.registry.get(h.inbox.summaryAtom)).toMatchObject({
        count: 1,
        total: 1,
        refs: [ref(b, remoteThreadId)],
      });
      let snapshot = h.registry.get(h.inbox.itemsAtom);
      expect(snapshot.errors).toEqual([]);
      expect(h.sourceReads.has(threadKey(ref(a, remoteThreadId)))).toBe(false);
      expect(snapshot.items.map((entry) => [entry.kind, entry.ref.environmentId, entry.ref.threadId])).toEqual([
        ["approval", b, remoteThreadId],
      ]);

      // Once remote's own feed loads with the same item, it is not double-counted or duplicated.
      h.registry.set(h.feeds(b), { items: [directFromRemote] });
      expect(h.registry.get(h.inbox.summaryAtom)).toMatchObject({
        count: 1,
        total: 1,
        refs: [ref(b, remoteThreadId)],
      });
      snapshot = h.registry.get(h.inbox.itemsAtom);
      expect(snapshot.errors).toEqual([]);
      expect(snapshot.items).toHaveLength(1);
      expect(snapshot.items[0]?.ref).toEqual(ref(b, remoteThreadId));
    } finally {
      stopItems();
      stopSummary();
      h.registry.dispose();
    }
  });
});

it("shares one open question with the bot and removes it in both views even if the decision feed lags", () => {
  const h = harness();
  const scope = ref(a);
  const bot = h.inbox.botQuestionsAtom(scope);
  const stop = h.registry.mount(bot);
  try {
    const createdAt = "2026-10-13T00:02:00Z";
    const open = { ...request("question", createdAt), kind: "user_input", responseCapability: { type: "message" } } as const;
    h.set(scope, [open], "live", null, [questionItem]);
    h.set(ref(b), [open], "cached", null, [questionItem]);
    const snapshot = () => h.registry.get(bot);
    expect(snapshot().items).toHaveLength(1);
    expect(snapshot().isLoading).toBe(false);
    expect(snapshot().items[0]?.ref).toEqual(scope);
    h.flush();
    expect([...h.activeSources]).toEqual([threadKey(scope)]);
    const decision: DurableDecision = {
      id: "decision:thread:question", source: "decision", from: scope, title: "Layout", context: "",
      options: [{ id: "line", label: "Single line", consequence: "" }], recommended: null,
      requiredProfile: "default", expiresAt: null, status: "open", answer: null, answeredBy: null,
      createdAt, updatedAt: createdAt, humanRequired: false,
    };
    h.registry.set(h.feeds(a), { items: [decision] });
    const inbox = () => h.registry.get(h.inbox.itemsAtom).items.filter((entry) => entry.ref.environmentId === a);
    expect(inbox()).toHaveLength(1);
    expect(snapshot().items).toEqual(inbox());
    h.set(scope, [{ ...open, status: "resolved", resolvedAt: v2Now }]);
    expect(snapshot().items).toEqual([]);
    expect(inbox()).toEqual([]);
  } finally {
    stop();
    h.registry.dispose();
  }
});

it("surfaces 100/100 machines' Hub-projected remote pending_request items (including machine #95) over a single Hub connection", () => {
  const h = harness();
  // Clear provisional thread shells: only Hub (a) is connected (machines #2..#100 have no direct socket).
  h.registry.set(h.shells, []);
  h.registry.set(h.presentations(b), null);
  const stopSummary = h.registry.mount(h.inbox.summaryAtom);
  const stopItems = h.registry.mount(h.inbox.itemsAtom);
  try {
    const hubItems: DurableDecision[] = [];
    for (let i = 1; i <= 100; i += 1) {
      const nodeId = `node-${String(i).padStart(3, "0")}`;
      const threadId = ThreadId.make(`thr-${String(i).padStart(3, "0")}`);
      const scopedRemote = ref(a, `goat2-remote:${nodeId}:${threadId}`);
      const createdAt = `2026-12-18T00:${String(Math.floor(i / 60)).padStart(2, "0")}:${String(i % 60).padStart(2, "0")}.000Z`;
      // Exact wire shape projected by Hub feeds_inbox.rs for remote pending requests:
      // source === "pending_request", from.host === nodeId, from.threadId === threadId, pending === undefined!
      hubItems.push({
        id: `pending:${threadId}:remote-${nodeId}-approval`,
        source: "pending_request",
        from: {
          environmentId: a,
          host: nodeId,
          threadId,
          threadTitle: `Machine ${i} thread`,
        },
        title: `Approve deploy on ${nodeId}`,
        context: "",
        options: [],
        recommended: null,
        requiredProfile: "person",
        expiresAt: null,
        status: "open",
        answer: null,
        answeredBy: null,
        createdAt,
        updatedAt: createdAt,
        humanRequired: true,
        routedTo: "person",
      });
      h.set(scopedRemote, [request(`req-${i}`, createdAt)]);
    }
    h.registry.set(h.feeds(a), { items: hubItems });

    const summary = h.registry.get(h.inbox.summaryAtom);
    expect(summary.count).toBe(100);
    expect(summary.total).toBe(100);
    expect(summary.refs).toContainEqual(ref(a, "goat2-remote:node-095:thr-095"));
    expect(summary.refs).toContainEqual(ref(a, "goat2-remote:node-100:thr-100"));

    const snapshot = h.registry.get(h.inbox.itemsAtom);
    expect(snapshot.items).toHaveLength(100);
    const machine95 = snapshot.items.find(
      (entry) => entry.ref.threadId === "goat2-remote:node-095:thr-095",
    );
    expect(machine95).toMatchObject({
      kind: "approval",
      routing: { routedTo: "person", threadTitle: "Machine 95 thread" },
    });
  } finally {
    stopItems();
    stopSummary();
    h.registry.dispose();
  }
});

it("deduplicates Hub-projected remote pending_request against matching remote card hints without double-counting", () => {
  const h = harness();
  const remote95 = ref(a, "goat2-remote:node-095:thr-095");
  h.registry.set(h.shells, [
    shell(remote95, {
      pendingRuntimeRequest: null,
      remoteMachine: { nodeId: "node-095", name: "Machine 95" },
      remoteNeedsYou: true,
      remoteOpenAsks: 1,
    }),
  ]);
  h.registry.set(h.presentations(b), null);
  const stopSummary = h.registry.mount(h.inbox.summaryAtom);
  const stopItems = h.registry.mount(h.inbox.itemsAtom);
  try {
    h.registry.set(h.feeds(a), {
      items: [
        {
          id: "pending:thr-095:remote-node-095-approval",
          source: "pending_request",
          from: {
            environmentId: a,
            host: "node-095",
            threadId: ThreadId.make("thr-095"),
            threadTitle: "Machine 95 thread",
          },
          title: "Approve deploy on node-095",
          context: "",
          options: [],
          recommended: null,
          requiredProfile: "person",
          expiresAt: null,
          status: "open",
          answer: null,
          answeredBy: null,
          createdAt: "2026-12-18T00:01:00.000Z",
          updatedAt: "2026-12-18T00:01:00.000Z",
          humanRequired: true,
          routedTo: "person",
        },
      ],
    });
    h.set(remote95, [request("req-95", "2026-12-18T00:01:00.000Z")]);
    expect(h.registry.get(h.inbox.summaryAtom)).toMatchObject({
      count: 1,
      total: 1,
      refs: [remote95],
    });
    expect(h.registry.get(h.inbox.itemsAtom).items).toHaveLength(1);
  } finally {
    stopItems();
    stopSummary();
    h.registry.dispose();
  }
});

it("machine-qualifies parentRef on Hub-relayed items while keeping raw parentRef on direct connections", () => {
  const h = harness();
  h.registry.set(h.shells, []);
  h.registry.set(h.presentations(b), null);
  const stopSummary = h.registry.mount(h.inbox.summaryAtom);
  const stopItems = h.registry.mount(h.inbox.itemsAtom);
  try {
    const remoteChildRef = ref(a, "goat2-remote:node-095:child-1");
    h.set(remoteChildRef, [request("req-child", "2026-12-18T00:01:00.000Z")]);
    h.set(ref(a, "local-child"), [request("req-local", "2026-12-18T00:02:00.000Z")]);
    h.registry.set(h.feeds(a), {
      items: [
        {
          id: "pending:child-1:remote-node-095-approval",
          source: "pending_request",
          from: {
            environmentId: a,
            host: "node-095",
            threadId: ThreadId.make("child-1"),
            threadTitle: "Remote Child",
            parentThreadId: ThreadId.make("p"),
            parentThreadTitle: "Remote Parent",
          },
          title: "Approve remote child",
          context: "",
          options: [],
          recommended: null,
          requiredProfile: "person",
          expiresAt: null,
          status: "open",
          answer: null,
          answeredBy: null,
          createdAt: "2026-12-18T00:01:00.000Z",
          updatedAt: "2026-12-18T00:01:00.000Z",
          humanRequired: true,
          routedTo: "person",
        },
        {
          id: "pending:local-child:req-local",
          source: "pending_request",
          from: {
            environmentId: a,
            threadId: ThreadId.make("local-child"),
            threadTitle: "Local Child",
            parentThreadId: ThreadId.make("p"),
            parentThreadTitle: "Local Parent",
          },
          title: "Approve local child",
          context: "",
          options: [],
          recommended: null,
          requiredProfile: "person",
          expiresAt: null,
          status: "open",
          answer: null,
          answeredBy: null,
          createdAt: "2026-12-18T00:02:00.000Z",
          updatedAt: "2026-12-18T00:02:00.000Z",
          humanRequired: true,
          routedTo: "person",
          pending: {
            threadId: ThreadId.make("local-child"),
            requestId: RuntimeRequestId.make("req-local"),
            questions: [],
            approval: { kind: "command", prompt: "echo ok" },
          },
        },
      ],
    });
    const snapshot = h.registry.get(h.inbox.itemsAtom);
    const remoteItem = snapshot.items.find((entry) => entry.ref.threadId === remoteChildRef.threadId);
    const localItem = snapshot.items.find((entry) => entry.ref.threadId === ThreadId.make("local-child"));
    expect(remoteItem?.routing.parentRef).toEqual({
      environmentId: a,
      threadId: ThreadId.make("goat2-remote:node-095:p"),
    });
    expect(localItem?.routing.parentRef).toEqual({
      environmentId: a,
      threadId: ThreadId.make("p"),
    });
  } finally {
    stopItems();
    stopSummary();
    h.registry.dispose();
  }
});

it("deduplicates one remote owner across two relaying Hubs and across direct-loading plus Hub hint", () => {
  // Case 1: Two connected Hubs (a and b) both relay the same owner node-095 / thread thr-95 / req-95.
  const h1 = harness();
  h1.registry.set(h1.shells, []);
  const stopSummary1 = h1.registry.mount(h1.inbox.summaryAtom);
  const stopItems1 = h1.registry.mount(h1.inbox.itemsAtom);
  try {
    const makeRelayed = (env: EnvironmentId): DurableDecision => ({
      id: "pending:thr-95:remote-node-095-approval",
      source: "pending_request",
      from: {
        environmentId: env,
        host: "node-095",
        threadId: ThreadId.make("thr-95"),
        threadTitle: "Machine 95 thread",
      },
      title: "Approve deploy",
      context: "",
      options: [],
      recommended: null,
      requiredProfile: "person",
      expiresAt: null,
      status: "open",
      answer: null,
      answeredBy: null,
      createdAt: "2026-12-18T00:01:00.000Z",
      updatedAt: "2026-12-18T00:01:00.000Z",
      humanRequired: true,
      routedTo: "person",
    });
    h1.set(ref(a, "goat2-remote:node-095:thr-95"), [request("req-95", "2026-12-18T00:01:00.000Z")]);
    h1.set(ref(b, "goat2-remote:node-095:thr-95"), [request("req-95", "2026-12-18T00:01:00.000Z")]);
    h1.registry.set(h1.feeds(a), { items: [makeRelayed(a)] });
    h1.registry.set(h1.feeds(b), { items: [makeRelayed(b)] });

    const summary1 = h1.registry.get(h1.inbox.summaryAtom);
    expect(summary1.count).toBe(1);
    expect(summary1.total).toBe(1);
    expect(summary1.refs).toHaveLength(1);
    expect(h1.registry.get(h1.inbox.itemsAtom).items).toHaveLength(1);
  } finally {
    stopItems1();
    stopSummary1();
    h1.registry.dispose();
  }

  // Case 2: Direct owner (env b, whose nodeId is b) is connected with feed still loading (null)
  // and shell flagged, while Hub a also has a remoteHint + forwarded item for owner b / thr-direct.
  const h2 = harness();
  const directRef = ref(b, "thr-direct");
  const relayedRef = ref(a, `goat2-remote:${b}:thr-direct`);
  h2.registry.set(h2.shells, [
    shell(directRef),
    shell(relayedRef, {
      pendingRuntimeRequest: null,
      remoteMachine: { nodeId: b, name: "Machine B" },
      remoteNeedsYou: true,
      remoteOpenAsks: 1,
    }),
  ]);
  h2.set(directRef, [request("req-direct", "2026-12-18T00:01:00.000Z")]);
  h2.set(relayedRef, [request("req-direct", "2026-12-18T00:01:00.000Z")]);
  // Hub a loaded feed, direct owner b still loading (feed = null).
  h2.registry.set(h2.feeds(a), { items: [] });
  h2.registry.set(h2.feeds(b), null);
  const stopSummary2 = h2.registry.mount(h2.inbox.summaryAtom);
  const stopItems2 = h2.registry.mount(h2.inbox.itemsAtom);
  try {
    const summary2 = h2.registry.get(h2.inbox.summaryAtom);
    expect(summary2.count).toBe(1);
    expect(summary2.total).toBe(1);
    expect(summary2.refs).toEqual([directRef]);
    expect(h2.registry.get(h2.inbox.itemsAtom).items).toHaveLength(1);
  } finally {
    stopItems2();
    stopSummary2();
    h2.registry.dispose();
  }
});

it("keeps distinct threads of one owner across two Hubs, preserves parent context regardless of hint order, and reconciles multi-ask direct-loading counts", () => {
  // 1. Hub A reports owner node-095 / thread T; Hub B reports owner node-095 / thread U -> BOTH appear.
  const h1 = harness();
  h1.registry.set(h1.shells, []);
  const stopS1 = h1.registry.mount(h1.inbox.summaryAtom);
  const stopI1 = h1.registry.mount(h1.inbox.itemsAtom);
  try {
    const makeItem = (env: EnvironmentId, thr: string, parentTitle: string): DurableDecision => ({
      id: `pending:${thr}:remote-node-095-approval`,
      source: "pending_request",
      from: {
        environmentId: env,
        host: "node-095",
        threadId: ThreadId.make(thr),
        threadTitle: `Thread ${thr}`,
        parentThreadId: ThreadId.make("parent-1"),
        parentThreadTitle: parentTitle,
      },
      title: `Approve ${thr}`,
      context: "",
      options: [],
      recommended: null,
      requiredProfile: "person",
      expiresAt: null,
      status: "open",
      answer: null,
      answeredBy: null,
      createdAt: "2026-12-18T00:01:00.000Z",
      updatedAt: "2026-12-18T00:01:00.000Z",
      humanRequired: true,
      routedTo: "person",
    });
    h1.set(ref(a, "goat2-remote:node-095:thr-T"), [request("req-T", "2026-12-18T00:01:00.000Z")]);
    h1.set(ref(b, "goat2-remote:node-095:thr-U"), [request("req-U", "2026-12-18T00:02:00.000Z")]);
    h1.registry.set(h1.feeds(a), { items: [makeItem(a, "thr-T", "Parent T")] });
    h1.registry.set(h1.feeds(b), { items: [makeItem(b, "thr-U", "Parent U")] });

    expect(h1.registry.get(h1.inbox.summaryAtom)).toMatchObject({ count: 2, total: 2 });
    expect(h1.registry.get(h1.inbox.itemsAtom).items).toHaveLength(2);
  } finally {
    stopI1();
    stopS1();
    h1.registry.dispose();
  }

  // 2. Both Hubs report node-095 / thr-shared, with Hub B's shell hint appearing BEFORE Hub A's
  //    -> deterministic Hub A selection keeps parentTitle + machine-qualified parentRef intact.
  const h2 = harness();
  const hubARef = ref(a, "goat2-remote:node-095:thr-shared");
  const hubBRef = ref(b, "goat2-remote:node-095:thr-shared");
  h2.registry.set(h2.shells, [
    shell(hubBRef, {
      pendingRuntimeRequest: null,
      remoteMachine: { nodeId: "node-095", name: "M95" },
      remoteNeedsYou: true,
      remoteOpenAsks: 1,
    }),
    shell(hubARef, {
      pendingRuntimeRequest: null,
      remoteMachine: { nodeId: "node-095", name: "M95" },
      remoteNeedsYou: true,
      remoteOpenAsks: 1,
    }),
  ]);
  const sharedItem = (env: EnvironmentId): DurableDecision => ({
    id: "pending:thr-shared:remote-node-095-approval",
    source: "pending_request",
    from: {
      environmentId: env,
      host: "node-095",
      threadId: ThreadId.make("thr-shared"),
      threadTitle: "Shared Thread",
      parentThreadId: ThreadId.make("parent-x"),
      parentThreadTitle: "Shared Parent Title",
    },
    title: "Approve shared",
    context: "",
    options: [],
    recommended: null,
    requiredProfile: "person",
    expiresAt: null,
    status: "open",
    answer: null,
    answeredBy: null,
    createdAt: "2026-12-18T00:01:00.000Z",
    updatedAt: "2026-12-18T00:01:00.000Z",
    humanRequired: true,
    routedTo: "person",
  });
  h2.set(hubARef, [request("req-shared", "2026-12-18T00:01:00.000Z")]);
  h2.set(hubBRef, [request("req-shared", "2026-12-18T00:01:00.000Z")]);
  h2.registry.set(h2.feeds(a), { items: [sharedItem(a)] });
  h2.registry.set(h2.feeds(b), { items: [sharedItem(b)] });
  const stopS2 = h2.registry.mount(h2.inbox.summaryAtom);
  const stopI2 = h2.registry.mount(h2.inbox.itemsAtom);
  try {
    const sum = h2.registry.get(h2.inbox.summaryAtom);
    expect(sum.refs).toEqual([hubARef]);
    const snap = h2.registry.get(h2.inbox.itemsAtom);
    expect(snap.items).toHaveLength(1);
    expect(snap.items[0]?.routing.parentTitle).toBe("Shared Parent Title");
    expect(snap.items[0]?.routing.parentRef).toEqual({
      environmentId: a,
      threadId: ThreadId.make("goat2-remote:node-095:parent-x"),
    });
  } finally {
    stopI2();
    stopS2();
    h2.registry.dispose();
  }

  // 3. Direct owner b (loading feed = null) has 1 flagged shell + Hub a hint remoteOpenAsks: 3
  //    + 3 live approvals -> summary count/total is 3, refs has 1 direct ref, items has 3 approvals.
  const h3 = harness();
  const directRef = ref(b, "thr-multi");
  const hintRef = ref(a, `goat2-remote:${b}:thr-multi`);
  h3.registry.set(h3.shells, [
    shell(directRef),
    shell(hintRef, {
      pendingRuntimeRequest: null,
      remoteMachine: { nodeId: b, name: "Machine B" },
      remoteNeedsYou: true,
      remoteOpenAsks: 3,
    }),
  ]);
  h3.set(directRef, [
    request("req-1", "2026-12-18T00:01:00.000Z"),
    request("req-2", "2026-12-18T00:02:00.000Z"),
    request("req-3", "2026-12-18T00:03:00.000Z"),
  ]);
  h3.registry.set(h3.feeds(a), { items: [] });
  h3.registry.set(h3.feeds(b), null);
  const stopS3 = h3.registry.mount(h3.inbox.summaryAtom);
  const stopI3 = h3.registry.mount(h3.inbox.itemsAtom);
  try {
    expect(h3.registry.get(h3.inbox.summaryAtom)).toMatchObject({
      count: 3,
      total: 3,
      refs: [directRef],
    });
    expect(h3.registry.get(h3.inbox.itemsAtom).items).toHaveLength(3);
  } finally {
    stopI3();
    stopS3();
    h3.registry.dispose();
  }
});
