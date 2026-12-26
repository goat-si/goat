import { describe, expect, it } from "vitest";
import type { ClientFrame, LogLine } from "@goat2/contracts-rs";
import type { StoragePort } from "./ports.ts";
import {
  Outbox,
  collectAcceptedClientRequestIds,
  createStorageOutbox,
  createThreadConfirmationTracker,
  memoryStorage,
  type OutboxEntry,
  type OutboxStorage,
  type OutboxTraceEvent,
} from "./outbox.ts";

const makeIds = () => {
  let n = 0;
  return () => `id-${++n}`;
};

describe("Outbox", () => {
  describe("a quoted message", () => {
    const quote = { excerpt: "one", messageId: "m1" };
    const to = (t: { threadId?: string | undefined }) => t.threadId ?? null;
    const setup = (supported: boolean) => {
      const host = { supported };
      const sent: ClientFrame[] = [];
      const store = memoryStorage();
      const ids = makeIds();
      const open = () => new Outbox(store, ids, undefined, { quotedReplySupported: () => host.supported });
      return { host, sent, open, send: (f: ClientFrame) => void sent.push(f) };
    };
    const forms = (sent: readonly ClientFrame[]) =>
      sent.map((f) => (f.type === "send_input" ? { text: f.text, quotedMessage: f.quotedMessage } : null));

    it("goes as a field, or above the text for a host that does not know it", () => {
      for (const supported of [true, false]) {
        const { sent, open, send } = setup(supported);
        const box = open();
        box.add({ threadId: "t" }, "why?", "followup", undefined, undefined, undefined, quote);
        box.flush(to, send);
        expect(forms(sent)).toEqual([supported ? { text: "why?", quotedMessage: quote } : { text: "> one\n\nwhy?", quotedMessage: undefined }]);
        expect(box.list()[0]).toMatchObject({ text: "why?", quotedMessage: quote });
      }
    });

    it("keeps its first form on a retry after the host was upgraded and the app restarted", () => {
      const { host, sent, open, send } = setup(false);
      const first = open();
      const entry = first.add({ threadId: "t" }, "why?", "followup", undefined, undefined, undefined, quote);
      first.flush(to, send);
      first.onDisconnect();
      host.supported = true;
      open().resend(entry.clientRequestId, true, to, send);
      expect(forms(sent)).toEqual([forms(sent)[0], forms(sent)[0]]);
      expect(forms(sent)[0]?.text).toBe("> one\n\nwhy?");
    });

    it("goes as text once after a host refuses the field", () => {
      const { sent, open, send } = setup(true);
      const box = open();
      box.add({ threadId: "t" }, "why?", "followup", undefined, undefined, undefined, quote);
      const refuse = () => {
        const last = sent.at(-1);
        const error = { code: "invalid_request", reason: "bad_frame", message: "bad", retryable: false } as const;
        return box.onResult({ type: "command_result", reqId: last?.type === "send_input" ? last.reqId : "", ok: false, error } as never);
      };
      box.flush(to, send);
      expect(refuse()).toBe(true);
      box.flush(to, send);
      expect(forms(sent)[1]).toEqual({ text: "> one\n\nwhy?", quotedMessage: undefined });
      expect(refuse()).toBe(false);
      expect(box.list()[0]?.status).toBe("failed");
    });

    it("leaves a slash command without one", () => {
      const { open } = setup(true);
      expect(open().add({ threadId: "t" }, "/goal pause", "followup", undefined, undefined, undefined, quote).quotedMessage).toBeUndefined();
    });
  });

  it("pins the machine and owner across reload and resend without upgrading standalone messages", () => {
    const store = memoryStorage();
    const ids = makeIds();
    const box = new Outbox(store, ids);
    const sent: ClientFrame[] = [];
    const machine = { nodeId: "hub", name: "Hub" };
    const expectedPoolOwner = { clusterId: "c", nodeId: "hub", generation: "9007199254740993", rosterRevision: "3" };
    const selected = { ...expectedPoolOwner, v: 1, phase: "ready", roster: { "origin/goat": "goat" } };
    const target = { machine, threadId: "t", expectedPoolOwner: selected };
    const entry = box.add(target, "hi", "followup");
    target.expectedPoolOwner.generation = "7";
    box.flush((t) => t.threadId ?? null, (frame) => sent.push(frame));
    const restored = new Outbox(store, ids);
    restored.resend(entry.clientRequestId, true, (t) => t.threadId ?? null, (frame) => sent.push(frame));
    expect(sent).toHaveLength(2);
    for (const frame of sent) {
      expect(frame).toMatchObject({ machine, threadId: "t" });
      expect(frame.type === "send_input" && frame.expectedPoolOwner).toEqual(expectedPoolOwner);
    }
    restored.add({ threadId: "ordinary" }, "hi", "followup");
    restored.flush((t) => t.threadId ?? null, (frame) => sent.push(frame));
    expect(sent[2]).not.toHaveProperty("expectedPoolOwner");
  });

  it("adopts another client's kept entries once, as unconfirmed when they were sending, never the confirmed ones", () => {
    const store = memoryStorage();
    const box = new Outbox(store, makeIds(), () => "2026-12-12T00:00:00.000Z");
    const mine = box.add({ threadId: "t1" }, "from the main window", "followup");
    const kept = (clientRequestId: string, status: OutboxEntry["status"]): OutboxEntry => ({
      clientRequestId,
      target: { threadId: "t2" },
      text: "from a popout " + status,
      mode: "followup",
      reqIds: status === "queued" ? [] : ["r-" + clientRequestId],
      status,
      error: null,
      createdAt: "2026-12-12T00:00:00.000Z",
    });
    const joined = box.adopt([
      kept("p-queued", "queued"),
      kept("p-sending", "sending"),
      kept("p-failed", "failed"),
      kept("p-confirmed", "confirmed"),
      { ...mine, status: "failed" },
    ]);
    expect(joined).toBe(3);
    expect(box.list().map((e) => [e.clientRequestId, e.status])).toEqual([
      [mine.clientRequestId, "queued"],
      ["p-queued", "queued"],
      ["p-sending", "unconfirmed"],
      ["p-failed", "failed"],
    ]);
    expect(store.saved.map((e) => e.clientRequestId)).toEqual(box.list().map((e) => e.clientRequestId));
    expect(box.adopt([kept("p-queued", "queued")])).toBe(0);
  });

  it("preserves exact trace -> storage -> listener -> send ordering on add and flush", () => {
    const events: string[] = [];
    let saved: OutboxEntry[] = [];
    const storage: OutboxStorage = {
      load: () => saved.map((e) => ({ ...e })),
      save: (entries) => {
        events.push(`save:${entries.map((e) => e.status).join(",")}`);
        saved = entries.map((e) => ({ ...e }));
      },
    };
    const box = new Outbox(storage, makeIds(), () => "2026-12-08T00:00:00.000Z", {
      onTrace: (ev: OutboxTraceEvent) => {
        events.push(
          ev.stage === "target_gate"
            ? `trace:${ev.stage}:${ev.targetResolved}`
            : `trace:${ev.stage}`,
        );
      },
    });
    events.length = 0; // discard constructor persist

    box.subscribe(() => events.push(`listen:${box.list().map((e) => e.status).join(",")}`));
    box.add({ threadId: "t1" }, "hello", "followup");
    expect(events).toEqual([
      "trace:outbox_before_persist",
      "save:queued",
      "trace:outbox_after_persist",
      "listen:queued",
    ]);

    events.length = 0;
    const sent: ClientFrame[] = [];
    box.flush(
      () => {
        events.push("resolve");
        return "t1";
      },
      (frame) => {
        events.push(`send:${frame.type}`);
        sent.push(frame);
      },
      () => {
        events.push("beforeSend");
        return null;
      },
    );
    expect(events).toEqual([
      "resolve",
      "trace:target_gate:true",
      "beforeSend",
      "save:sending",
      "listen:sending",
      "send:send_input",
    ]);
    expect(sent).toHaveLength(1);
  });

  it("handles reload sending->unconfirmed, explicit resend, old reqId dedup, and ModelUnavailable clearing", () => {
    const ids = makeIds();
    const store = memoryStorage([
      {
        clientRequestId: "c-1",
        target: { threadId: "t1", machine: { nodeId: "n1", name: "Studio" } },
        text: "ping",
        mode: "steer",
        reqIds: ["r-old"],
        status: "sending",
        error: null,
        createdAt: "2026-12-08T00:00:00.000Z",
      },
    ]);
    const box = new Outbox(store, ids, () => "2026-12-08T00:00:01.000Z");
    expect(box.list()[0]?.status).toBe("unconfirmed");

    // Flush must never auto-resend unconfirmed entries
    const sent: ClientFrame[] = [];
    box.flush(() => "t1", (f) => sent.push(f));
    expect(sent).toHaveLength(0);

    // Explicit resend keeps clientRequestId and allocates new reqId
    box.resend("c-1", true, () => "t1", (f) => sent.push(f));
    expect(sent).toHaveLength(1);
    const resentReqId = (sent[0] as { reqId: string }).reqId;
    expect(resentReqId).not.toBe("r-old");

    // Refusal with ModelUnavailable details attaches modelUnavailable
    box.onResult({
      type: "command_result",
      reqId: resentReqId,
      ok: false,
      error: {
        code: "failed_precondition",
        reason: "model_unavailable",
        message: "Model offline",
        retryable: false,
        details: {
          reason: "model_not_found",
          selection: { instanceId: "codex", model: "gpt-x" },
        },
      },
    });
    expect(box.list()[0]?.status).toBe("failed");
    expect(box.list()[0]?.modelUnavailable).toBeDefined();

    // Subsequent refusal without ModelUnavailable clears stale modelUnavailable
    box.resend("c-1", true, () => "t1", (f) => sent.push(f));
    const req3 = (sent[1] as { reqId: string }).reqId;
    box.onResult({
      type: "command_result",
      reqId: req3,
      ok: false,
      error: { code: "failed_precondition", reason: "other", message: "Other failure", retryable: true },
    });
    expect(box.list()[0]?.modelUnavailable).toBeUndefined();
    expect(box.list()[0]?.error).toBe("Other failure");

    // Late ok for the original reqId still settles the entry
    box.onResult({ type: "command_result", reqId: "r-old", ok: true, value: { deduped: true } });
    expect(box.list()[0]?.status).toBe("confirmed");

    // Late failure after confirmed is ignored
    box.onResult({
      type: "command_result",
      reqId: req3,
      ok: false,
      error: { code: "internal", reason: "late", message: "Late", retryable: false },
    });
    expect(box.list()[0]?.status).toBe("confirmed");
  });

  it("handles beforeSend defer/refuse, disconnect, remove, and empty-id onAccepted", () => {
    const box = new Outbox(memoryStorage(), makeIds(), () => "2026-12-08T00:00:00.000Z");
    const e1 = box.add({ threadId: "t1" }, "a", "followup");
    const sent: ClientFrame[] = [];

    box.flush(() => "t1", (f) => sent.push(f), () => "defer");
    expect(box.list()[0]?.status).toBe("queued");
    expect(sent).toHaveLength(0);

    box.flush(() => "t1", (f) => sent.push(f), () => "Unsupported override");
    expect(box.list()[0]).toMatchObject({ status: "failed", error: "Unsupported override" });

    // Resend when disconnected or deferred transitions back to queued
    box.resend(e1.clientRequestId, false, () => "t1", (f) => sent.push(f));
    expect(box.list()[0]).toMatchObject({ status: "queued", error: null });

    box.flush(() => "t1", (f) => sent.push(f));
    expect(box.list()[0]?.status).toBe("sending");
    box.onDisconnect();
    expect(box.list()[0]?.status).toBe("unconfirmed");

    box.resend(e1.clientRequestId, true, () => "t1", (f) => sent.push(f), () => "defer");
    expect(box.list()[0]?.status).toBe("queued");

    box.remove(e1.clientRequestId);
    expect(box.list()).toHaveLength(0);

    // Persisted entry with empty clientRequestId is only settled when empty string is in the set
    const emptyBox = new Outbox(
      memoryStorage([
        {
          clientRequestId: "",
          target: { threadId: "t1" },
          text: "empty-id",
          mode: "followup",
          reqIds: [],
          status: "queued",
          error: null,
          createdAt: "",
        },
      ]),
      makeIds(),
    );
    emptyBox.onAccepted(new Set(["other"]));
    expect(emptyBox.list()).toHaveLength(1);
    emptyBox.onAccepted(new Set([""]));
    expect(emptyBox.list()).toHaveLength(0);
  });

  it("preserves StoragePort non-array JSON and throwing-storage behavior", () => {
    const data = new Map<string, string>();
    const port: StoragePort = {
      getItem: (k) => data.get(k) ?? null,
      setItem: (k, v) => { data.set(k, v); },
      removeItem: (k) => { data.delete(k); },
    };
    const outboxStorage = createStorageOutbox("k", () => port);
    data.set("k", "null");
    expect(outboxStorage.load()).toBeNull();
    // Constructor preserves existing Outbox behavior (expects array from storage.load()).
    expect(() => new Outbox(outboxStorage, makeIds())).toThrow(TypeError);

    data.set("k", "{not-json");
    expect(new Outbox(outboxStorage, makeIds()).list()).toEqual([]);

    const throwingCustom: OutboxStorage = {
      load: () => { throw new Error("custom load failure"); },
      save: () => { throw new Error("custom save failure"); },
    };
    expect(() => new Outbox(throwingCustom, makeIds())).toThrow("custom load failure");
  });
});

describe("collectAcceptedClientRequestIds", () => {
  const lines = [
    {
      v: 1,
      seq: 1,
      at: "2026-12-08T00:00:00.000Z",
      type: "input.accepted",
      inputId: "i1",
      from: { kind: "user" },
      mode: "followup",
      text: "hi",
      clientRequestId: "c1",
    },
    {
      v: 1,
      seq: 2,
      at: "2026-12-08T00:00:01.000Z",
      type: "input.accepted",
      inputId: "i2",
      from: { kind: "user" },
      mode: "followup",
      text: "empty",
      clientRequestId: "",
    },
    {
      v: 1,
      seq: 3,
      at: "2026-12-08T00:00:02.000Z",
      type: "run.finished",
      runId: "r1",
      outcome: "completed",
    },
  ] as unknown as LogLine[];

  it("filters empty clientRequestIds by default, preserves them with includeEmpty, and tolerates malformed cached lines", () => {
    expect([...collectAcceptedClientRequestIds(lines)]).toEqual(["c1"]);
    expect([...collectAcceptedClientRequestIds(lines, { includeEmpty: true })]).toEqual(["c1", ""]);

    const malformed = [
      { v: 1, seq: 1, at: "2026-12-08T00:00:00.000Z", type: "input.accepted", inputId: "m1" },
      { v: 1, seq: 2, at: "2026-12-08T00:00:00.000Z", type: "input.accepted", inputId: "m2", clientRequestId: null },
      null,
      ...lines,
    ] as unknown as LogLine[];
    expect([...collectAcceptedClientRequestIds(malformed)]).toEqual(["c1"]);
    expect([...collectAcceptedClientRequestIds(malformed, { includeEmpty: true })]).toEqual(["c1", ""]);
  });
});

describe("createThreadConfirmationTracker", () => {
  it("tracks projection and messages WeakMap identities and evicts LRU buckets independently", () => {
    const tracker = createThreadConfirmationTracker({ maxTrackedThreads: 2, maxIdsPerThread: 2 });
    const projA = { messages: { list: "a" } };
    const projB = { messages: { list: "b" } };
    const projC = { messages: { list: "c" } };

    // WeakMap works via projection or messages identity even without scope
    tracker.recordClientRequestIds(projA, projA.messages, new Set(["req-weak"]));
    expect(
      tracker.hasConfirmedClientRequestId({
        environmentId: "env1",
        threadId: "t-unscoped",
        projection: projA,
        clientRequestId: "req-weak",
      }),
    ).toBe(true);
    expect(
      tracker.hasConfirmedClientRequestId({
        environmentId: "env1",
        threadId: "t-unscoped",
        projection: { messages: projA.messages },
        clientRequestId: "req-weak",
      }),
    ).toBe(true);
    expect(
      tracker.hasConfirmedClientRequestId({
        environmentId: "env1",
        threadId: "t-unscoped",
        projection: projA,
        clientRequestId: "",
      }),
    ).toBe(false);

    // LRU per-thread clientRequestIds (cap = 2 threads, 2 ids per thread)
    tracker.recordClientRequestIds(projA, projA.messages, new Set(["", "id1", "id2", "id3"]), {
      environmentId: "env1",
      threadId: "t1",
    });
    expect(tracker.hasConfirmedClientRequestId({ environmentId: "env1", threadId: "t1", clientRequestId: "id1" })).toBe(false);
    expect(tracker.hasConfirmedClientRequestId({ environmentId: "env1", threadId: "t1", clientRequestId: "id2" })).toBe(true);
    expect(tracker.hasConfirmedClientRequestId({ environmentId: "env1", threadId: "t1", clientRequestId: "id3" })).toBe(true);

    tracker.recordClientRequestIds(projB, projB.messages, new Set(["b1"]), { environmentId: "env1", threadId: "t2" });
    // Touch t1 to refresh recency so t2 is evicted when t3 arrives
    tracker.recordClientRequestIds(projA, projA.messages, new Set(["id2"]), { environmentId: "env1", threadId: "t1" });
    tracker.recordClientRequestIds(projC, projC.messages, new Set(["c1"]), { environmentId: "env1", threadId: "t3" });

    expect(tracker.hasConfirmedClientRequestId({ environmentId: "env1", threadId: "t1", clientRequestId: "id2" })).toBe(true);
    expect(tracker.hasConfirmedClientRequestId({ environmentId: "env1", threadId: "t2", clientRequestId: "b1" })).toBe(false);
    expect(tracker.hasConfirmedClientRequestId({ environmentId: "env1", threadId: "t3", clientRequestId: "c1" })).toBe(true);

    // Independent follow-up mode LRU (cap = 2 threads) does not disturb threadClientRequestIds
    tracker.recordFollowUpMode(projA, "steer", "env1", "t1");
    tracker.recordFollowUpMode(projB, "followup", "env1", "t2");
    tracker.recordFollowUpMode(projC, "steer", "env1", "t3"); // evicts t1 from followUpModes only
    expect(tracker.getFollowUpMode(null, "env1", "t1")).toBeUndefined();
    expect(tracker.getFollowUpMode(projA, "env1", "t1")).toBe("steer"); // still on WeakMap
    expect(tracker.getFollowUpMode(null, "env1", "t2")).toBe("followup");
    expect(tracker.getFollowUpMode(null, "env1", "t3")).toBe("steer");
    // t1 clientRequestIds are still intact
    expect(tracker.hasConfirmedClientRequestId({ environmentId: "env1", threadId: "t1", clientRequestId: "id2" })).toBe(true);

    tracker.clearForTests();
    expect(tracker.hasConfirmedClientRequestId({ environmentId: "env1", threadId: "t1", clientRequestId: "id2" })).toBe(false);
    // WeakMap lookup still works on existing projection reference
    expect(
      tracker.hasConfirmedClientRequestId({
        environmentId: "env1",
        threadId: "t1",
        projection: projA,
        clientRequestId: "id2",
      }),
    ).toBe(true);
  });
});
