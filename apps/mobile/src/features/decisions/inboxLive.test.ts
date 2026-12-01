import {
  type DecisionFeed,
  type DecisionItem as V1DecisionItem,
  EnvironmentId,
  type OrchestrationV2ShellSnapshot,
  type OrchestrationV2ShellStreamItem,
  RuntimeRequestId,
  ThreadId,
} from "@goat/contracts";
import { PrimaryConnectionTarget, type EnvironmentPresentation } from "@goat/client-runtime/connection";
import type { EnvironmentCatalogState } from "@goat/client-runtime/state/connections";
import { createDecisionInboxAtoms } from "@goat/client-runtime/state/decision-inbox";
import { presentThreadShell, type EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import { Effect, Fiber, Option, Queue, Stream } from "effect";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { describe, expect, it } from "vite-plus/test";
import type {
  ClientFrame,
  DecisionItem as HostDecisionItem,
  Project as HostProject,
  ThreadCard,
} from "../../../../../packages/contracts-rs/src/index.ts";
import { subscribeGoat2Shell } from "../../../../../packages/v1/client-runtime/src/goat2/shellMethod.ts";
import { makeHostDouble } from "../../../../../packages/v1/client-runtime/src/goat2/testing/hostDouble.ts";
import {
  Goat2CommandError,
  Goat2ResultUnknownError,
  makeGoat2Wire,
} from "../../../../../packages/v1/client-runtime/src/goat2/wire.ts";
import { applyShellStreamEvent } from "../../../../../packages/v1/client-runtime/src/state/shellReducer.ts";
import { createEnvironmentThreadDetailAtoms } from "../../../../../packages/v1/client-runtime/src/state/threadDetail.ts";
import { EMPTY_ENVIRONMENT_THREAD_STATE } from "../../../../../packages/v1/client-runtime/src/state/threadState.ts";

const AT = "2026-11-01T10:00:00Z";
const LATER = "2026-11-01T10:01:00Z";
const ENV_ID = EnvironmentId.make("machine");

const makeCard = (id: string, overrides: Partial<ThreadCard> = {}): ThreadCard => ({
  id,
  kind: "human",
  title: `Thread ${id}`,
  projectId: "proj-1",
  botId: null,
  parent: null,
  engine: {
    providerInstanceId: "codex",
    modelSelection: { instanceId: "codex", model: "gpt-5" },
    runtimeMode: "full-access",
    cwd: "/repo",
  },
  engineRef: null,
  status: "idle",
  needsYou: null,
  latestAnswerExcerpt: "",
  children: { total: 0, running: 0, needsYou: 0 },
  followUpMode: "steer",
  archivedAt: null,
  updatedAt: AT,
  epoch: "epoch-1",
  appliedSeq: 1,
  cardSeq: 1,
  ...overrides,
});

const makeProject = (id: string, title: string, workspaceRoot: string): HostProject => ({
  id,
  title,
  workspaceRoot,
  defaultModelSelection: null,
  scripts: [],
  createdAt: AT,
  updatedAt: AT,
  deletedAt: null,
});

const makeHostInboxItem = (
  overrides: Partial<HostDecisionItem> &
    Pick<HostDecisionItem, "id" | "title" | "status" | "dock">,
): HostDecisionItem => ({
  source: "pending_request",
  counted: overrides.status === "open",
  from: { threadId: overrides.dock?.threadId },
  context: "Action required",
  options: [],
  recommended: null,
  expiresAt: null,
  answer: null,
  answeredBy: null,
  createdAt: AT,
  updatedAt: AT,
  humanRequired: true,
  ...overrides,
});

const makeV1FeedItem = (
  overrides: Partial<V1DecisionItem> & Pick<V1DecisionItem, "id" | "title" | "routedTo">,
): V1DecisionItem => ({
  source: "decision",
  from: { threadId: ThreadId.make("thread-approval"), threadTitle: "Deploy service" },
  context: "Choose rollout strategy",
  options: [{ id: "opt-1", label: "Canary", consequence: "Gradual rollout" }],
  recommended: "opt-1",
  requiredProfile: "default",
  expiresAt: null,
  status: "open",
  answer: null,
  answeredBy: null,
  createdAt: AT,
  updatedAt: AT,
  humanRequired: true,
  ...overrides,
});

function createInboxAtomHarness() {
  const registry = AtomRegistry.make();
  const entry = {
    target: new PrimaryConnectionTarget({
      environmentId: ENV_ID,
      label: "Machine",
      httpBaseUrl: "https://machine.example.test",
      wsBaseUrl: "wss://machine.example.test/ws",
    }),
    profile: Option.none(),
    enabled: true,
  };
  const catalogAtom = Atom.make<EnvironmentCatalogState>({
    isReady: true,
    entries: new Map([[ENV_ID, entry]]),
  });
  const presentationAtom = Atom.make<EnvironmentPresentation | null>({
    entry,
    connection: { phase: "connected", error: null, traceId: null },
    serverConfig: null,
    refusedRouteIds: [],
  });
  const threadShellsAtom = Atom.make<ReadonlyArray<EnvironmentThreadShell>>([]);
  const feedAtom = Atom.make<DecisionFeed | null>(null);
  const emptyDetailAtom = Atom.make(AsyncResult.success(EMPTY_ENVIRONMENT_THREAD_STATE)).pipe(
    Atom.keepAlive,
  );
  const details = createEnvironmentThreadDetailAtoms(() => emptyDetailAtom);
  const inbox = createDecisionInboxAtoms({
    catalogValueAtom: catalogAtom,
    threadShellsAtom,
    presentationAtom: () => presentationAtom,
    details,
    feedAtom: () => feedAtom,
  });
  return { registry, threadShellsAtom, feedAtom, inbox };
}

function projectShellItem(
  current: OrchestrationV2ShellSnapshot | null,
  item: OrchestrationV2ShellStreamItem,
): OrchestrationV2ShellSnapshot | null {
  if (item.kind === "snapshot") return item.snapshot;
  if (item.kind === "synchronized" || item.kind === "snapshot-required" || current === null) {
    return current;
  }
  return applyShellStreamEvent(current, item);
}

describe("mobile inbox live stream & badge count parity", () => {
  it("tracks live badge count 2 -> 1 -> 0 through subscribeGoat2Shell and excludes parent-routed items from badge count", async () => {
    const approvalThreadId = "thread-approval";
    const questionThreadId = "thread-question";

    const approvalCard = makeCard(approvalThreadId, {
      title: "Deploy service",
      status: "needs_you",
      needsYou: { kind: "approval", summary: "Run deploy script" },
      needsYouAt: AT,
      cardSeq: 1,
    });
    const questionCard = makeCard(questionThreadId, {
      title: "Configure region",
      status: "needs_you",
      needsYou: { kind: "question", summary: "Which region?" },
      needsYouAt: LATER,
      cardSeq: 2,
    });

    const openApproval = makeHostInboxItem({
      id: "inbox-approval-1",
      kind: "approval",
      title: "Run deploy script",
      status: "open",
      dock: { threadId: approvalThreadId, requestId: "req-approval-1" },
    });
    const openQuestion = makeHostInboxItem({
      id: "inbox-question-1",
      kind: "question",
      title: "Which region?",
      status: "open",
      dock: { threadId: questionThreadId, requestId: "req-question-1" },
      createdAt: LATER,
      updatedAt: LATER,
    });

    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: approvalCard },
          { type: "card_changed", card: questionCard },
          { type: "cards_caught_up", cursor: { epoch: "epoch-1", cardSeq: 2 } },
        ],
        subscribe_projects: [
          { type: "projects", projects: [makeProject("proj-1", "Main Repo", "/repo")] },
        ],
        subscribe_inbox: [{ type: "inbox", items: [openApproval, openQuestion] }],
      },
    });

    const harness = createInboxAtomHarness();
    const stopSummary = harness.registry.mount(harness.inbox.summaryAtom);
    let snapshot: OrchestrationV2ShellSnapshot | null = null;
    const applyStreamItem = (item: OrchestrationV2ShellStreamItem) => {
      snapshot = projectShellItem(snapshot, item);
      if (snapshot !== null) {
        harness.registry.set(
          harness.threadShellsAtom,
          snapshot.threads.map((thread) => presentThreadShell(ENV_ID, thread)),
        );
      }
    };

    try {
      const counts = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const wire = yield* makeGoat2Wire(host.socket);
            const items = yield* Queue.unbounded<OrchestrationV2ShellStreamItem>();
            const fiber = yield* Effect.forkChild(
              Stream.runForEach(subscribeGoat2Shell(wire, {}), (item) => Queue.offer(items, item)),
            );

            // Initial authoritative snapshot + synchronized marker.
            const initial = yield* Queue.take(items);
            const synchronized = yield* Queue.take(items);
            expect(initial.kind).toBe("snapshot");
            expect(synchronized.kind).toBe("synchronized");
            applyStreamItem(initial);

            const initialSummary = harness.registry.get(harness.inbox.summaryAtom);
            expect(initialSummary.count).toBe(2);
            expect(initialSummary.total).toBe(2);
            expect(initialSummary.refs.map((ref) => ref.threadId)).toEqual([
              ThreadId.make(approvalThreadId),
              ThreadId.make(questionThreadId),
            ]);

            const cardsSub = host.sent.find(
              (frame): frame is Extract<ClientFrame, { type: "subscribe_cards" }> =>
                frame.type === "subscribe_cards",
            );
            const inboxSub = host.sent.find(
              (frame): frame is Extract<ClientFrame, { type: "subscribe_inbox" }> =>
                frame.type === "subscribe_inbox",
            );
            if (!cardsSub || !inboxSub) throw new Error("missing shell subscriptions");

            // Resolve 1st item via live inbox update + card_changed clearing needsYou.
            host.push({
              type: "inbox",
              subId: inboxSub.subId,
              items: [
                { ...openApproval, status: "answered", counted: false, answer: "accept" },
                openQuestion,
              ],
            });
            applyStreamItem(yield* Queue.take(items));

            host.push({
              type: "card_changed",
              subId: cardsSub.subId,
              card: { ...approvalCard, status: "running", needsYou: null, cardSeq: 3 },
            });
            applyStreamItem(yield* Queue.take(items));

            const afterFirstResolved = harness.registry.get(harness.inbox.summaryAtom);
            expect(afterFirstResolved.count).toBe(1);
            expect(afterFirstResolved.total).toBe(1);
            expect(afterFirstResolved.refs.map((ref) => ref.threadId)).toEqual([
              ThreadId.make(questionThreadId),
            ]);

            // Resolve remaining item via live inbox update + card_changed clearing needsYou.
            host.push({
              type: "inbox",
              subId: inboxSub.subId,
              items: [
                { ...openApproval, status: "answered", counted: false, answer: "accept" },
                { ...openQuestion, status: "answered", counted: false, answer: "us-west" },
              ],
            });
            applyStreamItem(yield* Queue.take(items));

            host.push({
              type: "card_changed",
              subId: cardsSub.subId,
              card: { ...questionCard, status: "idle", needsYou: null, cardSeq: 4 },
            });
            applyStreamItem(yield* Queue.take(items));

            const afterAllResolved = harness.registry.get(harness.inbox.summaryAtom);
            expect(afterAllResolved.count).toBe(0);
            expect(afterAllResolved.total).toBe(0);
            expect(afterAllResolved.refs).toEqual([]);

            yield* Fiber.interrupt(fiber);
            return {
              initial: initialSummary.count,
              afterFirst: afterFirstResolved.count,
              afterAll: afterAllResolved.count,
            };
          }),
        ).pipe(Effect.timeout("10 seconds")),
      );

      expect(counts).toEqual({ initial: 2, afterFirst: 1, afterAll: 0 });

      // Items routed to a parent agent increase total without inflating the person badge count.
      harness.registry.set(harness.feedAtom, {
        items: [
          makeV1FeedItem({
            id: "decision-person",
            title: "Approve production release",
            routedTo: "person",
          }),
          makeV1FeedItem({
            id: "decision-parent",
            title: "Subagent tool choice",
            routedTo: "parent",
            from: {
              threadId: ThreadId.make("child-thread"),
              threadTitle: "Worker",
              parentThreadId: ThreadId.make(approvalThreadId),
              parentThreadTitle: "Deploy service",
            },
            pending: {
              threadId: ThreadId.make("child-thread"),
              requestId: RuntimeRequestId.make("req-child"),
              questions: [],
            },
          }),
        ],
      });

      const withParentRouted = harness.registry.get(harness.inbox.summaryAtom);
      expect(withParentRouted.count).toBe(1);
      expect(withParentRouted.total).toBe(2);
    } finally {
      stopSummary();
      harness.registry.dispose();
    }
  });
});

describe("resolve_request wire dispatch & fail-closed behavior", () => {
  it("dispatches strictly typed approval, decision, and user-input resolve_request frames with reqId + clientRequestId", async () => {
    let idSeq = 0;
    const host = makeHostDouble();

    const sent = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket, {
            newId: () => `id-${++idSeq}`,
          });

          // Approval accept
          yield* wire.command(
            {
              type: "resolve_request",
              threadId: "thread-approval",
              requestId: "req-approve-1",
              outcome: "accept",
            },
            { clientRequestId: "cid-approve-accept" },
          );

          // Approval decline
          yield* wire.command(
            {
              type: "resolve_request",
              threadId: "thread-approval",
              requestId: "req-approve-2",
              outcome: "decline",
            },
            { clientRequestId: "cid-approve-decline" },
          );

          // Durable decision answer
          yield* wire.command(
            {
              type: "resolve_request",
              threadId: "thread-decision",
              requestId: "req-decision-1",
              outcome: "decided",
              optionId: "opt-canary",
              text: "Roll out to 10% first",
            },
            { clientRequestId: "cid-decision-1" },
          );

          // User-input answer
          yield* wire.command(
            {
              type: "resolve_request",
              threadId: "thread-question",
              requestId: "req-question-1",
              outcome: "answered",
              answers: { region: "us-west-2", confirm: true },
            },
            { clientRequestId: "cid-question-1" },
          );

          return host.sent;
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );

    const expectedFrames: ReadonlyArray<ClientFrame> = [
      {
        type: "resolve_request",
        reqId: "id-1",
        clientRequestId: "cid-approve-accept",
        threadId: "thread-approval",
        requestId: "req-approve-1",
        outcome: "accept",
      },
      {
        type: "resolve_request",
        reqId: "id-2",
        clientRequestId: "cid-approve-decline",
        threadId: "thread-approval",
        requestId: "req-approve-2",
        outcome: "decline",
      },
      {
        type: "resolve_request",
        reqId: "id-3",
        clientRequestId: "cid-decision-1",
        threadId: "thread-decision",
        requestId: "req-decision-1",
        outcome: "decided",
        optionId: "opt-canary",
        text: "Roll out to 10% first",
      },
      {
        type: "resolve_request",
        reqId: "id-4",
        clientRequestId: "cid-question-1",
        threadId: "thread-question",
        requestId: "req-question-1",
        outcome: "answered",
        answers: { region: "us-west-2", confirm: true },
      },
    ];

    expect(sent).toEqual(expectedFrames);
  });

  it("fails closed with Goat2CommandError when host returns command_result { ok: false, error }", async () => {
    const host = makeHostDouble({
      command: () => ({
        type: "command_result",
        ok: false,
        error: {
          code: "not_found",
          reason: "request_not_found",
          message: "Request is no longer open",
          retryable: false,
        },
      }),
    });

    const failure = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          return yield* Effect.flip(
            wire.command(
              {
                type: "resolve_request",
                threadId: "thread-approval",
                requestId: "req-stale",
                outcome: "accept",
              },
              { clientRequestId: "cid-stale" },
            ),
          );
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );

    expect(failure).toBeInstanceOf(Goat2CommandError);
    if (!(failure instanceof Goat2CommandError)) throw failure;
    expect(failure.code).toBe("not_found");
    expect(failure.reason).toBe("request_not_found");
    expect(failure.message).toBe("Request is no longer open");
  });

  it("fails closed with Goat2ResultUnknownError when socket drops mid-command before any reply", async () => {
    const host = makeHostDouble({
      command: () => undefined,
    });

    const failure = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          const fiber = yield* Effect.forkChild(
            Effect.flip(
              wire.command(
                {
                  type: "resolve_request",
                  threadId: "thread-approval",
                  requestId: "req-in-flight",
                  outcome: "accept",
                },
                { clientRequestId: "cid-in-flight" },
              ),
            ),
          );
          yield* Effect.yieldNow;
          expect(host.sent.some((frame) => frame.type === "resolve_request")).toBe(true);
          host.drop(1006, "offline");
          return yield* Fiber.join(fiber);
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );

    expect(failure).toBeInstanceOf(Goat2ResultUnknownError);
    if (!(failure instanceof Goat2ResultUnknownError)) throw failure;
    expect(failure.code).toBe(1006);
    expect(failure.reason).toBe("offline");
  });

  it("fails closed with Goat2CommandError idempotency_conflict when reusing clientRequestId with different args", async () => {
    const host = makeHostDouble();

    const result = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);

          // First attempt succeeds.
          yield* wire.command(
            {
              type: "resolve_request",
              threadId: "thread-approval",
              requestId: "req-idem",
              outcome: "accept",
            },
            { clientRequestId: "cid-idem-1" },
          );

          // Reusing the same clientRequestId with different arguments fails closed.
          const conflict = yield* Effect.flip(
            wire.command(
              {
                type: "resolve_request",
                threadId: "thread-approval",
                requestId: "req-idem",
                outcome: "decline",
              },
              { clientRequestId: "cid-idem-1" },
            ),
          );

          return { conflict, sent: host.sent };
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );

    expect(result.conflict).toBeInstanceOf(Goat2CommandError);
    if (!(result.conflict instanceof Goat2CommandError)) throw result.conflict;
    expect(result.conflict.code).toBe("conflict");
    expect(result.conflict.reason).toBe("idempotency_conflict");
    expect(result.conflict.message).toBe("Different arguments");

    const resolves = result.sent.filter(
      (frame): frame is Extract<ClientFrame, { type: "resolve_request" }> =>
        frame.type === "resolve_request",
    );
    expect(resolves).toHaveLength(2);
    expect(resolves[0]?.clientRequestId).toBe("cid-idem-1");
    expect(resolves[1]?.clientRequestId).toBe("cid-idem-1");
    expect(resolves[0]?.reqId).not.toBe(resolves[1]?.reqId);
  });
});
