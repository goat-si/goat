import { describe, expect, it, vi } from "@effect/vitest";
import { OrchestratorMcpFailure, pendingDecisionId, type DecisionFeed } from "@goat/contracts";
import type { AgentSurfaceErrorCode, DecisionItem as Goat2DecisionItem } from "@goat2/contracts-rs";
import { Effect, Fiber, Queue, Stream } from "effect";
import {
  answerGoat2Decision,
  getGoat2Decision,
  listGoat2Decisions,
  subscribeGoat2Decisions,
} from "./decisionMethod.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { Goat2SubscriptionError, makeGoat2Wire } from "./wire.ts";

const AT = "2026-12-01T12:00:00Z";

type DecisionOverrides = {
  [K in keyof Goat2DecisionItem]?: Goat2DecisionItem[K] | undefined;
};

const makeDecision = (overrides: DecisionOverrides = {}): Goat2DecisionItem => {
  const base: Goat2DecisionItem = {
    id: "dec-1",
    source: "decision",
    kind: "decision",
    counted: true,
    dock: { threadId: "thread-1", requestId: "req-1" },
    from: { threadId: "thread-1", threadTitle: "Main thread" },
    title: "Choose strategy",
    context: "Pick an option.",
    options: [{ id: "opt-a", label: "Option A", consequence: "Fast path" }],
    recommended: "opt-a",
    expiresAt: null,
    status: "open",
    answer: null,
    answeredBy: null,
    createdAt: AT,
    updatedAt: AT,
    humanRequired: true,
    routedTo: "person",
  };
  const merged = { ...base, ...overrides };
  if (overrides.dock === undefined && "dock" in overrides) delete merged.dock;
  if (overrides.pending === undefined && "pending" in overrides) delete merged.pending;
  return merged as Goat2DecisionItem;
};

const runScoped = <A, E>(
  host: ReturnType<typeof makeHostDouble>,
  fn: (wire: Effect.Success<ReturnType<typeof makeGoat2Wire>>) => Effect.Effect<A, E>,
) =>
  Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(host.socket);
        return yield* fn(wire);
      }),
    ).pipe(Effect.timeout("10 seconds")),
  );

describe("GOAT 2 decisionSubscribe", () => {
  it("projects whole snapshots, injects environmentId, preserves remote-machine host attribution, sanitizes fields, and filters invalid/usage_limit items", async () => {
    const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      const host = makeHostDouble({
        subscriptions: {
          subscribe_inbox: [
            {
              type: "inbox",
              items: [
                makeDecision({
                  id: "dec-blank-title",
                  title: "   ",
                  humanRequired: false,
                  options: [
                    { id: "  ", label: "Drop me", consequence: "" },
                    { id: "keep", label: " Keep ", consequence: "Safe" },
                  ],
                }),
                makeDecision({
                  id: "req-approval",
                  source: "pending_request",
                  kind: "approval",
                  dock: { threadId: "t-2", requestId: "r-2" },
                  from: { threadId: "t-2" },
                  pending: {
                    threadId: "t-2",
                    requestId: "r-2",
                    questions: [
                      {
                        id: " ",
                        header: " ",
                        question: "  Confirm action?  ",
                        options: [
                          { label: " ", description: " " },
                          { label: "Yes", description: "  " },
                        ],
                      },
                    ],
                    approval: { kind: "future-custom-kind", prompt: "Run tool?" },
                  },
                }),
                makeDecision({ id: "remote-1", machine: { nodeId: "node-remote", name: "Remote" } }),
                makeDecision({ id: "limit-1", kind: "usage_limit" }),
                makeDecision({ id: "closed-1", status: "answered" }),
                makeDecision({ id: "   " }),
              ],
            },
          ],
        },
      });

      const result = await runScoped(host, (wire) =>
        Effect.gen(function* () {
          const feeds = yield* Queue.unbounded<DecisionFeed>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(subscribeGoat2Decisions(wire, {}), (feed) => Queue.offer(feeds, feed)),
          );
          const first = yield* Queue.take(feeds);
          const sub = host.sent.find((f) => f.type === "subscribe_inbox");
          if (!sub || sub.type !== "subscribe_inbox") throw new Error("missing subscribe_inbox");
          host.push({ type: "inbox", subId: sub.subId, items: [makeDecision({ id: "live-2", title: "Live push" })] });
          const second = yield* Queue.take(feeds);
          yield* Fiber.interrupt(fiber);
          return { first, second, sub };
        }),
      );

      expect(result.sub).toMatchObject({ type: "subscribe_inbox", acceptParts: true });
      expect(result.first.items.map((i) => i.id)).toEqual(["dec-blank-title", "req-approval", "remote-1"]);
      expect(result.first.items[0]).toMatchObject({
        title: "Request",
        requiredProfile: "agent",
        from: { environmentId: "machine", threadId: "thread-1" },
        options: [{ id: "keep", label: "Keep", consequence: "Safe" }],
      });
      expect(result.first.items[1]).toMatchObject({
        requiredProfile: "person",
        from: { environmentId: "machine", threadId: "t-2" },
        pending: {
          threadId: "t-2",
          requestId: "r-2",
          approval: { kind: "permission", prompt: "Run tool?" },
          questions: [
            {
              id: "question-1",
              header: "Confirm action?",
              question: "Confirm action?",
              options: [{ label: "Yes", description: "Yes" }],
            },
          ],
        },
      });
      expect(result.first.items[2]).toMatchObject({
        id: "remote-1",
        from: { environmentId: "machine", host: "node-remote", threadId: "thread-1", threadTitle: "Main thread" },
      });
      expect(result.second.items.map((i) => i.id)).toEqual(["live-2"]);
      expect(warnSpy).toHaveBeenCalled();
    } finally {
      warnSpy.mockRestore();
    }
  });

  it("reassembles multi-part InboxPart snapshots before emitting", async () => {
    const host = makeHostDouble({
      subscriptions: {
        subscribe_inbox: [
          { type: "inbox", items: [makeDecision({ id: "part-0" })], part: { snapshotId: "snap-1", index: 0, last: false } },
          { type: "inbox", items: [makeDecision({ id: "part-1" })], part: { snapshotId: "snap-1", index: 1, last: false } },
          {
            type: "inbox",
            items: [makeDecision({ id: "part-2" })],
            part: { snapshotId: "snap-1", index: 2, last: true },
            unreadable: { threadIds: ["corrupt-1"], total: 1 },
          },
        ],
      },
    });

    const feeds = await runScoped(host, (wire) =>
      Stream.runCollect(subscribeGoat2Decisions(wire, {}).pipe(Stream.take(1))),
    );
    const list = Array.from(feeds);
    expect(list).toHaveLength(1);
    expect(list[0]?.items.map((i) => i.id)).toEqual(["part-0", "part-1", "part-2"]);
  });

  it("recovers from transient store_error and malformed part sequences, while propagating fatal errors", async () => {
    let subAttempts = 0;
    const recoveryHost = makeHostDouble({
      onSend(frame, { push }) {
        if (frame.type !== "subscribe_inbox") return;
        subAttempts += 1;
        if (subAttempts === 1) {
          push({ type: "error", subId: frame.subId, code: "store_error", message: "busy" });
        } else if (subAttempts === 2) {
          push({
            type: "inbox",
            subId: frame.subId,
            items: [makeDecision({ id: "dropped-bad" })],
            part: { snapshotId: "bad-1", index: 0, last: false },
            unreadable: { threadIds: ["t-x"], total: 1 },
          });
        } else if (subAttempts === 3) {
          push({ type: "inbox", subId: frame.subId, items: [makeDecision({ id: "dropped-ooo" })], part: { snapshotId: "bad-2", index: 0, last: false } });
          push({ type: "inbox", subId: frame.subId, items: [makeDecision({ id: "dropped-ooo-2" })], part: { snapshotId: "bad-2", index: 2, last: true } });
        } else {
          push({ type: "inbox", subId: frame.subId, items: [makeDecision({ id: "recovered" })] });
        }
      },
    });

    const recovered = await runScoped(recoveryHost, (wire) =>
      Stream.runCollect(subscribeGoat2Decisions(wire, {}).pipe(Stream.take(1))),
    );
    expect(subAttempts).toBe(4);
    expect(Array.from(recovered)[0]?.items.map((i) => i.id)).toEqual(["recovered"]);
    const subIds = recoveryHost.sent.filter((f) => f.type === "subscribe_inbox").map((f) => f.subId);
    expect(new Set(subIds).size).toBe(4);
    expect(recoveryHost.sent.filter((f) => f.type === "unsubscribe").length).toBeGreaterThanOrEqual(3);

    for (const fatalCode of ["denied", "payload_too_large"]) {
      const fatalHost = makeHostDouble({
        subscriptions: { subscribe_inbox: [{ type: "error", code: fatalCode, message: "fatal" }] },
      });
      const err = await runScoped(fatalHost, (wire) =>
        Effect.flip(Stream.runDrain(subscribeGoat2Decisions(wire, {}))),
      );
      expect(err).toBeInstanceOf(Goat2SubscriptionError);
      expect(err).toMatchObject({ code: fatalCode });
      expect(fatalHost.sent.filter((f) => f.type === "subscribe_inbox")).toHaveLength(1);
    }

    const dropHost = makeHostDouble();
    const closedErr = await runScoped(dropHost, (wire) =>
      Effect.gen(function* () {
        yield* wire.hello;
        const fiber = yield* Effect.forkChild(Effect.flip(Stream.runDrain(subscribeGoat2Decisions(wire, {}))));
        yield* Effect.yieldNow;
        dropHost.drop(4001, "bye");
        return yield* Fiber.join(fiber);
      }),
    );
    expect(closedErr).toMatchObject({ code: 4001, reason: "bye" });
  });
});

describe("GOAT 2 decisionList", () => {
  it("performs one-shot split snapshot read with unsubscribe, handles status, limit, and host filters", async () => {
    const host = makeHostDouble({
      subscriptions: {
        subscribe_inbox: [
          { type: "inbox", items: [makeDecision({ id: "d-1" }), makeDecision({ id: "d-2" })], part: { snapshotId: "list-snap", index: 0, last: false } },
          { type: "inbox", items: [makeDecision({ id: "d-3" })], part: { snapshotId: "list-snap", index: 1, last: true } },
        ],
      },
    });

    const result = await runScoped(host, (wire) =>
      Effect.gen(function* () {
        const limited = yield* listGoat2Decisions(wire, { status: "open", limit: 2 });
        const closed = yield* listGoat2Decisions(wire, { status: "answered" });
        const foreignOnly = yield* listGoat2Decisions(wire, { host: "remote-a" });
        const mixedHosts = yield* listGoat2Decisions(wire, { hosts: ["machine", "remote-a", "remote-b"] });
        return { limited, closed, foreignOnly, mixedHosts };
      }),
    );

    expect(result.limited.items.map((i) => i.id)).toEqual(["d-1", "d-2"]);
    expect(result.limited.truncated).toBe(true);
    expect(result.limited.unavailableHosts).toEqual([]);
    expect(result.closed).toEqual({ items: [], unavailableHosts: [], truncated: false });
    expect(result.foreignOnly).toEqual({
      items: [],
      unavailableHosts: [{ host: "remote-a", code: "host_unavailable", message: "Host is not connected on this GOAT 2 session." }],
      truncated: false,
    });
    expect(result.mixedHosts.items.map((i) => i.id)).toEqual(["d-1", "d-2", "d-3"]);
    expect(result.mixedHosts.truncated).toBe(false);
    expect(result.mixedHosts.unavailableHosts.map((h) => h.host)).toEqual(["remote-a", "remote-b"]);

    const subs = host.sent.filter((f) => f.type === "subscribe_inbox");
    const unsubs = host.sent.filter((f) => f.type === "unsubscribe");
    expect(subs).toHaveLength(3);
    expect(subs.every((s) => s.acceptParts === true)).toBe(true);
    expect(unsubs.map((u) => u.subId)).toEqual(subs.map((s) => s.subId));
  });

  it("reuses warm cache from an active decisionSubscribe without extra subscribe_inbox", async () => {
    const host = makeHostDouble({
      subscriptions: { subscribe_inbox: [{ type: "inbox", items: [makeDecision({ id: "warm-1" })] }] },
    });

    const listed = await runScoped(host, (wire) =>
      Effect.gen(function* () {
        const ready = yield* Queue.unbounded<DecisionFeed>();
        const fiber = yield* Effect.forkChild(
          Stream.runForEach(subscribeGoat2Decisions(wire, {}), (feed) => Queue.offer(ready, feed)),
        );
        yield* Queue.take(ready);
        const result = yield* listGoat2Decisions(wire, {});
        yield* Fiber.interrupt(fiber);
        return result;
      }),
    );

    expect(listed.items.map((i) => i.id)).toEqual(["warm-1"]);
    expect(host.sent.filter((f) => f.type === "subscribe_inbox")).toHaveLength(1);
  });
});

describe("GOAT 2 decisionGet", () => {
  it("finds by raw id or pendingDecisionId and fails on missing or foreign host", async () => {
    const host = makeHostDouble({
      subscriptions: {
        subscribe_inbox: [
          {
            type: "inbox",
            items: [
              makeDecision({ id: "raw-id", dock: { threadId: "t/1", requestId: "r:1" } }),
              makeDecision({ id: "other-id", source: "pending_request", dock: undefined, pending: { threadId: "t-2", requestId: "r-2", questions: [] } }),
            ],
          },
        ],
      },
    });

    const outcome = await runScoped(host, (wire) =>
      Effect.gen(function* () {
        const byRaw = yield* getGoat2Decision(wire, { id: "raw-id" });
        const byDockPending = yield* getGoat2Decision(wire, { id: pendingDecisionId("t/1", "r:1") });
        const byPending = yield* getGoat2Decision(wire, { id: pendingDecisionId("t-2", "r-2") });
        const missing = yield* Effect.flip(getGoat2Decision(wire, { id: "nope" }));
        const foreign = yield* Effect.flip(getGoat2Decision(wire, { id: "raw-id", host: "other-host" }));
        return { byRaw, byDockPending, byPending, missing, foreign };
      }),
    );

    expect(outcome.byRaw.id).toBe("raw-id");
    expect(outcome.byDockPending.id).toBe("raw-id");
    expect(outcome.byPending.id).toBe("other-id");
    expect(outcome.missing).toBeInstanceOf(OrchestratorMcpFailure);
    expect(outcome.missing).toMatchObject({ code: "not_found" });
    expect(outcome.foreign).toBeInstanceOf(OrchestratorMcpFailure);
    expect(outcome.foreign).toMatchObject({ code: "host_unavailable" });
  });
});

describe("GOAT 2 decisionAnswer", () => {
  it("maps optionId, decision, and answers to resolve_request and returns answered item", async () => {
    const host = makeHostDouble({
      subscriptions: {
        subscribe_inbox: [
          {
            type: "inbox",
            items: [
              makeDecision({ id: "d-opt", dock: { threadId: "t-1", requestId: "r-opt" } }),
              makeDecision({ id: "d-app", source: "pending_request", dock: { threadId: "t-2", requestId: "r-app" } }),
              makeDecision({ id: "d-ans", source: "pending_request", dock: { threadId: "t-3", requestId: "r-ans" } }),
            ],
          },
        ],
      },
    });

    const results = await runScoped(host, (wire) =>
      Effect.gen(function* () {
        const decided = yield* answerGoat2Decision(wire, { id: "d-opt", optionId: "opt-a", reason: "Looks good" });
        const accepted = yield* answerGoat2Decision(wire, { id: "d-app", decision: "accept", reason: "Approved" });
        const declined = yield* answerGoat2Decision(wire, { id: "d-app", decision: "decline", reason: "Too risky" });
        const answered = yield* answerGoat2Decision(wire, { id: "d-ans", answers: { q1: "yes", q2: ["a", "b"] }, reason: "Filled" });
        const invalid = yield* Effect.flip(answerGoat2Decision(wire, { id: "d-opt", reason: "Missing payload" }));
        return { decided, accepted, declined, answered, invalid };
      }),
    );

    expect(results.decided).toMatchObject({ id: "d-opt", status: "answered", answer: "opt-a", answeredBy: "person" });
    expect(results.accepted).toMatchObject({ status: "answered", answer: "accept" });
    expect(results.declined).toMatchObject({ status: "answered", answer: "decline" });
    expect(results.answered).toMatchObject({ status: "answered", answer: JSON.stringify({ q1: "yes", q2: ["a", "b"] }) });
    expect(results.invalid).toMatchObject({ code: "invalid_request" });

    const resolves = host.sent.filter((f) => f.type === "resolve_request");
    expect(resolves).toHaveLength(4);
    expect(resolves[0]).toMatchObject({ threadId: "t-1", requestId: "r-opt", outcome: "decided", optionId: "opt-a", text: "Looks good" });
    expect(resolves[1]).toMatchObject({ threadId: "t-2", requestId: "r-app", outcome: "accept", text: "Approved" });
    expect(resolves[2]).toMatchObject({ threadId: "t-2", requestId: "r-app", outcome: "decline", text: "Too risky" });
    expect(resolves[3]).toMatchObject({ threadId: "t-3", requestId: "r-ans", outcome: "answered", answers: { q1: "yes", q2: ["a", "b"] }, text: "Filled" });
  });


  // Lane goat2_decision_free_text: a durable decision answered in the person's own words.
  it("maps a typed answer to resolve_request answered with the text, never with an option", async () => {
    const host = makeHostDouble({
      subscriptions: {
        subscribe_inbox: [
          { type: "inbox", items: [makeDecision({ id: "d-typed", dock: { threadId: "t-1", requestId: "r-typed" } })] },
        ],
      },
    });
    const results = await runScoped(host, (wire) =>
      Effect.gen(function* () {
        yield* wire.hello;
        // A host that has not said it takes typed answers (no status yet, an older host, or one replaced by an
        // older one after a reconnect) is never sent one.
        const unsupported = yield* Effect.flip(
          answerGoat2Decision(wire, { id: "d-typed", text: "Ship Friday", reason: "Wrote it" }),
        );
        host.push({ type: "host_status", decisionFreeText: true });
        const both = yield* Effect.flip(
          answerGoat2Decision(wire, { id: "d-typed", optionId: "opt-a", text: "Ship Friday", reason: "r" }),
        );
        const typed = yield* answerGoat2Decision(wire, { id: "d-typed", text: "Ship Friday", reason: "Wrote it" });
        return { unsupported, both, typed };
      }),
    );
    expect(results.unsupported).toMatchObject({ code: "invalid_request" });
    expect(results.both).toMatchObject({ code: "invalid_request" });
    expect(results.typed).toMatchObject({ id: "d-typed", status: "answered", answer: "Ship Friday" });
    const resolves = host.sent.filter((f) => f.type === "resolve_request");
    expect(resolves).toHaveLength(1);
    expect(resolves[0]).toMatchObject({ threadId: "t-1", requestId: "r-typed", outcome: "answered", text: "Ship Friday" });
    expect(resolves[0]).not.toHaveProperty("optionId");
  });

  it("refuses truncated items (C5-21) without sending resolve_request", async () => {
    const host = makeHostDouble({
      subscriptions: {
        subscribe_inbox: [{ type: "inbox", items: [makeDecision({ id: "trunc-1", dock: { threadId: "t-1", requestId: "r-trunc" }, truncated: true })] }],
      },
    });
    const err = await runScoped(host, (wire) =>
      Effect.flip(answerGoat2Decision(wire, { id: "trunc-1", optionId: "opt-a", reason: "Try anyway" })),
    );
    expect(err).toBeInstanceOf(OrchestratorMcpFailure);
    expect(err).toMatchObject({ code: "invalid_request" });
    expect(host.sent.filter((f) => f.type === "resolve_request")).toHaveLength(0);
  });

  it("falls back to pending, decision:<t>:<r>, and pending:<t>:<r> when dock is absent", async () => {
    const host = makeHostDouble({
      subscriptions: {
        subscribe_inbox: [
          {
            type: "inbox",
            items: [
              makeDecision({ id: "via-pending", dock: undefined, pending: { threadId: "t-p", requestId: "r-p", questions: [] } }),
              makeDecision({ id: "decision:t-d:r-d", dock: undefined, pending: undefined }),
            ],
          },
        ],
      },
    });

    const unresolvable = await runScoped(host, (wire) =>
      Effect.gen(function* () {
        yield* answerGoat2Decision(wire, { id: "via-pending", decision: "accept", reason: "From pending" });
        yield* answerGoat2Decision(wire, { id: "decision:t-d:r-d", optionId: "opt-a", reason: "From decision prefix" });
        yield* answerGoat2Decision(wire, { id: pendingDecisionId("t:encoded", "r/encoded"), decision: "decline", reason: "From pending prefix" });
        return yield* Effect.flip(answerGoat2Decision(wire, { id: "opaque-unresolvable", optionId: "opt-a", reason: "No target" }));
      }),
    );

    expect(unresolvable).toMatchObject({ code: "not_found" });
    const resolves = host.sent.filter((f) => f.type === "resolve_request");
    expect(resolves).toHaveLength(3);
    expect(resolves[0]).toMatchObject({ threadId: "t-p", requestId: "r-p" });
    expect(resolves[1]).toMatchObject({ threadId: "t-d", requestId: "r-d" });
    expect(resolves[2]).toMatchObject({ threadId: "t:encoded", requestId: "r/encoded" });
  });

  it("maps CommandError codes and foreign host to OrchestratorMcpFailure", async () => {
    const cases: ReadonlyArray<readonly [AgentSurfaceErrorCode, string]> = [
      ["not_found", "not_found"],
      ["invalid_request", "invalid_request"],
      ["permission_denied", "capability_denied"],
      ["conflict", "conflict"],
      ["unavailable", "host_unavailable"],
      ["internal", "orchestration_error"],
    ];

    for (const [hostCode, expectedCode] of cases) {
      const host = makeHostDouble({
        subscriptions: { subscribe_inbox: [{ type: "inbox", items: [makeDecision({ id: "d-err" })] }] },
        command: () => ({
          type: "command_result",
          ok: false,
          error: { code: hostCode, reason: hostCode, message: `Host failed: ${hostCode}`, retryable: false },
        }),
      });
      const err = await runScoped(host, (wire) =>
        Effect.flip(answerGoat2Decision(wire, { id: "d-err", optionId: "opt-a", reason: "Go" })),
      );
      expect(err).toBeInstanceOf(OrchestratorMcpFailure);
      expect(err).toMatchObject({ code: expectedCode, message: `Host failed: ${hostCode}` });
    }

    const foreignErr = await runScoped(
      makeHostDouble({ subscriptions: { subscribe_inbox: [{ type: "inbox", items: [] }] } }),
      (wire) =>
        Effect.flip(answerGoat2Decision(wire, { host: "other-machine", id: "d-1", optionId: "opt-a", reason: "Go" })),
    );
    expect(foreignErr).toMatchObject({ code: "host_unavailable" });
  });

  it("reports outcome_unknown with mayHaveStarted and never auto-retries on disconnect mid-answer", async () => {
    const host = makeHostDouble({
      subscriptions: { subscribe_inbox: [{ type: "inbox", items: [makeDecision({ id: "d-drop" })] }] },
      command: () => undefined,
      onSend(frame, { drop }) {
        if (frame.type === "resolve_request") queueMicrotask(() => drop(1006, "network lost"));
      },
    });

    const err = await runScoped(host, (wire) =>
      Effect.flip(answerGoat2Decision(wire, { id: "d-drop", optionId: "opt-a", reason: "Send once" })),
    );

    expect(err).toBeInstanceOf(OrchestratorMcpFailure);
    expect(err).toMatchObject({ code: "orchestration_error", reason: "outcome_unknown", mayHaveStarted: true });
    expect(host.sent.filter((f) => f.type === "resolve_request")).toHaveLength(1);
  });
});

describe("GOAT 2 remote-machine decisions (CORE-P9-DECISION-MUX)", () => {
  it("routes remote approvals and questions to their owning machine", async () => {
    const machine = { nodeId: "peer-1", name: "Mac Studio" };
    const host = makeHostDouble({ subscriptions: { subscribe_inbox: [{ type: "inbox", items: [
      makeDecision({ id: "approval", machine, dock: { threadId: "same", requestId: "r-approval" } }),
      makeDecision({ id: "question", machine, dock: { threadId: "same", requestId: "r-question" } }),
    ] }] } });
    await runScoped(host, (wire) => Effect.gen(function* () {
      yield* answerGoat2Decision(wire, { id: "approval", host: "peer-1", decision: "accept", reason: "Yes" });
      yield* answerGoat2Decision(wire, { id: "question", host: "Mac Studio", answers: { q: "answer" }, reason: "Done" });
    }));
    expect(host.sent.filter((frame) => frame.type === "resolve_request")).toMatchObject([
      { threadId: "same", requestId: "r-approval", machine, outcome: "accept" },
      { threadId: "same", requestId: "r-question", machine, outcome: "answered", answers: { q: "answer" } },
    ]);
  });
  it("does not answer a remote decision whose machine node ID is blank", async () => {
    const host = makeHostDouble({ subscriptions: { subscribe_inbox: [{ type: "inbox", items: [
      makeDecision({ id: "bad", machine: { nodeId: "", name: "Mac" } }),
    ] }] } });
    const error = await runScoped(host, (wire) => Effect.flip(answerGoat2Decision(wire, { id: "bad", host: "Mac", decision: "accept", reason: "Yes" })));
    expect(error).toMatchObject({ code: "host_unavailable" });
    expect(host.sent.filter((frame) => frame.type === "resolve_request")).toHaveLength(0);
  });
  it("surfaces a peer refusal instead of reporting an answer", async () => {
    const machine = { nodeId: "peer-1", name: "Mac" };
    const host = makeHostDouble({
      subscriptions: { subscribe_inbox: [{ type: "inbox", items: [makeDecision({ id: "remote", machine })] }] },
      command: () => ({ type: "command_result", ok: false, error: { code: "permission_denied", reason: "peer_refused", message: "Peer refused", retryable: false } }),
    });
    const error = await runScoped(host, (wire) => Effect.flip(answerGoat2Decision(wire, { id: "remote", decision: "accept", reason: "Yes" })));
    expect(error).toMatchObject({ code: "capability_denied", message: "Peer refused" });
    expect(host.sent.filter((frame) => frame.type === "resolve_request")).toMatchObject([{ machine }]);
  });
  it("lists, gets, and answers remote-machine decisions while preserving host attribution and disambiguating shared ids", async () => {
    const macStudio = { nodeId: "node-mac-studio", name: "Mac Studio" };
    const linuxBox = { nodeId: "node-linux-01", name: "Linux Box" };
    const host = makeHostDouble({
      subscriptions: {
        subscribe_inbox: [
          {
            type: "inbox",
            items: [
              makeDecision({
                id: "shared-dec",
                title: "Local decision",
                dock: { threadId: "t-local", requestId: "r-local" },
                from: { threadId: "t-local", threadTitle: "Local Thread" },
              }),
              makeDecision({
                id: "shared-dec",
                machine: macStudio,
                title: "Remote Mac Studio decision",
                dock: { threadId: "t-mac", requestId: "r-mac" },
                from: { threadId: "t-mac", threadTitle: "Mac Studio Thread" },
              }),
              makeDecision({
                id: "remote-linux-1",
                machine: linuxBox,
                title: "Remote Linux approval",
                source: "pending_request",
                kind: "approval",
                dock: { threadId: "t-linux", requestId: "r-linux" },
                from: { threadId: "t-linux", threadTitle: "Linux Thread" },
              }),
              makeDecision({
                id: "remote-usage-limit",
                machine: linuxBox,
                kind: "usage_limit",
              }),
            ],
          },
        ],
      },
    });

    const outcome = await runScoped(host, (wire) =>
      Effect.gen(function* () {
        const all = yield* listGoat2Decisions(wire, {});
        const onlyMac = yield* listGoat2Decisions(wire, { host: "node-mac-studio" });
        const byName = yield* listGoat2Decisions(wire, { host: "Linux Box" });
        const mixed = yield* listGoat2Decisions(wire, {
          hosts: ["machine", "node-mac-studio", "node-offline"],
        });
        const getLocalShared = yield* getGoat2Decision(wire, { id: "shared-dec" });
        const getRemoteShared = yield* getGoat2Decision(wire, {
          id: "shared-dec",
          host: "node-mac-studio",
        });
        const getRemoteUnique = yield* getGoat2Decision(wire, { id: "remote-linux-1" });
        const missingOnKnownRemote = yield* Effect.flip(
          getGoat2Decision(wire, { id: "missing-id", host: "node-mac-studio" }),
        );
        const missingRemoteHost = yield* Effect.flip(
          getGoat2Decision(wire, { id: "shared-dec", host: "node-offline" }),
        );
        const answerRemoteShared = yield* answerGoat2Decision(wire, {
            id: "shared-dec",
            host: "node-mac-studio",
            optionId: "opt-a",
            reason: "Proceed on Mac Studio",
          });
        const answerRemoteLinux = yield* answerGoat2Decision(wire, {
            id: "remote-linux-1",
            decision: "accept",
            reason: "Approved on Linux",
          });
        const answeredLocalShared = yield* answerGoat2Decision(wire, {
          id: "shared-dec",
          host: "machine",
          optionId: "opt-a",
          reason: "Proceed locally",
        });
        const answerUnknownHost = yield* Effect.flip(
          answerGoat2Decision(wire, {
            id: "shared-dec",
            host: "node-offline",
            optionId: "opt-a",
            reason: "Should fail",
          }),
        );
        return {
          all,
          onlyMac,
          byName,
          mixed,
          getLocalShared,
          getRemoteShared,
          getRemoteUnique,
          missingOnKnownRemote,
          missingRemoteHost,
          answerRemoteShared,
          answerRemoteLinux,
          answeredLocalShared,
          answerUnknownHost,
        };
      }),
    );

    expect(outcome.all.items.map((item) => [item.id, item.from.host ?? "local"])).toEqual([
      ["shared-dec", "local"],
      ["shared-dec", "node-mac-studio"],
      ["remote-linux-1", "node-linux-01"],
    ]);
    expect(outcome.all.unavailableHosts).toEqual([]);

    expect(outcome.onlyMac.items).toHaveLength(1);
    expect(outcome.onlyMac.items[0]).toMatchObject({
      id: "shared-dec",
      title: "Remote Mac Studio decision",
      from: { environmentId: "machine", host: "node-mac-studio", threadId: "t-mac" },
    });
    expect(outcome.onlyMac.unavailableHosts).toEqual([]);

    expect(outcome.byName.items.map((i) => i.id)).toEqual(["remote-linux-1"]);
    expect(outcome.byName.unavailableHosts).toEqual([]);

    expect(outcome.mixed.items.map((i) => i.title)).toEqual([
      "Local decision",
      "Remote Mac Studio decision",
    ]);
    expect(outcome.mixed.unavailableHosts).toEqual([
      {
        host: "node-offline",
        code: "host_unavailable",
        message: "Host is not connected on this GOAT 2 session.",
      },
    ]);

    expect(outcome.getLocalShared.title).toBe("Local decision");
    expect(outcome.getLocalShared.from.host).toBeUndefined();
    expect(outcome.getRemoteShared.title).toBe("Remote Mac Studio decision");
    expect(outcome.getRemoteShared.from.host).toBe("node-mac-studio");
    expect(outcome.getRemoteUnique.from.host).toBe("node-linux-01");
    expect(outcome.missingOnKnownRemote).toMatchObject({ code: "not_found" });
    expect(outcome.missingRemoteHost).toMatchObject({ code: "host_unavailable" });

    expect(outcome.answerRemoteShared).toMatchObject({
      status: "answered", answer: "opt-a", from: { host: "node-mac-studio" },
    });
    expect(outcome.answerRemoteLinux).toMatchObject({
      status: "answered", answer: "accept", from: { host: "node-linux-01" },
    });
    expect(outcome.answerUnknownHost).toMatchObject({ code: "host_unavailable" });

    // Local decision with colliding id still answers cleanly on the local wire.
    expect(outcome.answeredLocalShared).toMatchObject({
      id: "shared-dec",
      status: "answered",
      answer: "opt-a",
      from: { environmentId: "machine", threadId: "t-local" },
    });

    const resolves = host.sent.filter((f) => f.type === "resolve_request");
    expect(resolves).toHaveLength(3);
    expect(resolves[0]).toMatchObject({ threadId: "t-mac", requestId: "r-mac", machine: macStudio, outcome: "decided" });
    expect(resolves[1]).toMatchObject({ threadId: "t-linux", requestId: "r-linux", machine: linuxBox, outcome: "accept" });
    expect(resolves[2]).toMatchObject({
      threadId: "t-local",
      requestId: "r-local",
      outcome: "decided",
      optionId: "opt-a",
      text: "Proceed locally",
    });
  });
});
