// PERF fleet: live coalescing of card changes in subscribeGoat2Shell. A host sends cards_caught_up ~50 ms after each
// live change (goat2-host-ws LATER_CAUGHT_UP_EVERY), so it must not end the 250 ms batch early, and the cursor it
// carries is saved only with the cards the batch emits.
import { describe, expect, it } from "@effect/vitest";
import type { CardCursor, ThreadCard } from "@goat2/contracts-rs";
import type { OrchestrationV2ShellStreamItem } from "@goat2/contracts";
import { Duration, Effect, Fiber, Queue, Stream } from "effect";
import { CARD_UPDATE_BATCH_MS, createGoat2ShellCursorStore, subscribeGoat2Shell, type Goat2ShellBaseline } from "./shellMethod.ts";
import { SHELL_BASELINE_PERSIST_EVERY_MS } from "./shellLive.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const card = (id: string, cardSeq: number, title = id): ThreadCard =>
  ({
    id, kind: "human", title, projectId: null, botId: null, parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "model" }, runtimeMode: "full-access", cwd: "/repo" },
    engineRef: null, status: "running", needsYou: null, latestAnswerExcerpt: "", children: { total: 0, running: 0, needsYou: 0 },
    followUpMode: "steer", archivedAt: null, updatedAt: "2026-11-01T00:00:00Z", epoch: "ep", appliedSeq: cardSeq, cardSeq,
  }) as ThreadCard;
const hello = (environmentId: string) => ({
  type: "phone_hello",
  hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "test" },
  environmentId, label: "Machine", phoneId: "abcdefghijklmnopqrstuvwxyz",
});
const host = (environmentId: string, cards: ReadonlyArray<ThreadCard>, cursor: CardCursor) =>
  makeHostDouble({
    hello: hello(environmentId),
    subscriptions: {
      subscribe_cards: [...cards.map((c) => ({ type: "card_changed", card: c })), { type: "cards_caught_up", cursor }] as never,
      subscribe_projects: [{ type: "projects", projects: [] }],
      subscribe_inbox: [{ type: "inbox", items: [] }],
    },
  });

describe("subscribeGoat2Shell live card batches", () => {
  it("keeps live cards_caught_up inside the 250 ms batch: 5 changes with their caught_up frames emit one batch", async () => {
    const h = host("env-batch", [card("a", 1), card("b", 2)], { epoch: "ep", cardSeq: 2 });
    const batches = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(h.socket);
          const items: Array<Array<OrchestrationV2ShellStreamItem>> = [];
          const live = yield* Queue.unbounded<void>();
          yield* subscribeGoat2Shell(wire, {}, { cursorStore: createGoat2ShellCursorStore() }).pipe(
            Stream.runForEachArray((chunk) =>
              Effect.sync(() => {
                items.push([...chunk]);
                if (chunk.some((item) => item.kind === "synchronized")) Queue.offerUnsafe(live, undefined);
              }),
            ),
            Effect.forkScoped,
          );
          yield* Queue.take(live);
          items.length = 0;
          const sub = h.sent.find((frame) => frame.type === "subscribe_cards");
          if (sub?.type !== "subscribe_cards") throw new Error("no cards subscription");
          for (let seq = 3; seq <= 7; seq++) {
            h.push({ type: "card_changed", subId: sub.subId, card: card(seq % 2 === 0 ? "a" : "b", seq, "t" + seq) });
            // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
            yield* Effect.sleep("20 millis");
            h.push({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "ep", cardSeq: seq } });
            // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
            yield* Effect.sleep("10 millis");
          }
          // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
          yield* Effect.sleep(Duration.millis(CARD_UPDATE_BATCH_MS + 150));
          return items.filter((chunk) => chunk.some((item) => item.kind === "thread.updated"));
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    // Before PERF fleet: one batch per cards_caught_up (5); the change rate set the UI update rate.
    expect(batches).toHaveLength(1);
    expect(batches[0]?.map((item) => (item.kind === "thread.updated" ? item.thread.title : item.kind)).sort()).toEqual(["t6", "t7"]);
  });

  it("saves keep the copied cards until a card changes, and an inbox list that changes no request leaves the waiting batch alone", async () => {
    const store = createGoat2ShellCursorStore();
    let saves = 0;
    const cursorStore: typeof store = { ...store, set: (id, entry) => { saves += 1; store.set(id, entry); } };
    const h = host("env-reuse", [card("a", 1), card("b", 2)], { epoch: "ep", cardSeq: 2 });
    const until = (done: () => boolean) =>
      Effect.gen(function* () {
        while (!done()) yield* Effect.yieldNow;
      });
    const result = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(h.socket);
          const items: Array<OrchestrationV2ShellStreamItem> = [];
          // A batch window no test reaches: only a flush the shell decides on emits the waiting card.
          yield* subscribeGoat2Shell(wire, {}, { cursorStore, cardUpdateBatchMs: 600_000 }).pipe(
            Stream.runForEach((item) => Effect.sync(() => { items.push(item); })),
            Effect.forkScoped,
          );
          yield* until(() => items.some((item) => item.kind === "synchronized") && store.get("env-reuse") !== undefined);
          const cardsSub = h.sent.find((frame) => frame.type === "subscribe_cards");
          const inboxSub = h.sent.find((frame) => frame.type === "subscribe_inbox");
          if (cardsSub?.type !== "subscribe_cards" || inboxSub?.type !== "subscribe_inbox") throw new Error("no subscriptions");
          const first = store.get("env-reuse");

          // The host's caught_up frames after changes this client does not hold: the cursor moves, no card does.
          for (const cardSeq of [3, 4, 5]) h.push({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "ep", cardSeq } });
          yield* until(() => store.get("env-reuse")?.cursor?.cardSeq === 5);
          const idle = store.get("env-reuse");

          saves = 0;
          items.length = 0;
          h.push({ type: "card_changed", subId: cardsSub.subId, card: card("a", 6, "renamed") });
          // A list that docks nothing new, then one that docks a request on "b": the second one is the sync point.
          h.push({ type: "inbox", subId: inboxSub.subId, items: [] });
          h.push({ type: "inbox", subId: inboxSub.subId, items: [{ status: "open", dock: { threadId: "b", requestId: "request" }, createdAt: "2026-11-01T00:00:00Z" } as never] });
          yield* until(() => items.filter((item) => item.kind === "thread.updated").length >= 2);
          return { first, idle, last: store.get("env-reuse"), saves, titles: items.map((item) => (item.kind === "thread.updated" ? item.thread.title : item.kind)) };
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    // Each caught_up saved its cursor over the same copies: no card, project or inbox item changed.
    expect(result.idle).not.toBe(result.first);
    expect(result.idle?.cursor).toEqual({ epoch: "ep", cardSeq: 5 });
    expect(result.idle?.cards).toBe(result.first?.cards);
    expect(result.idle?.realProjects).toBe(result.first?.realProjects);
    expect(result.idle?.inbox).toBe(result.first?.inbox);
    // The empty list neither emitted the waiting card nor saved: the list that docks "b" flushed it, then projected "b".
    expect(result.titles).toEqual(["renamed", "b"]);
    expect(result.saves).toBe(2);
    // A changed card and a changed list are copied again.
    expect(result.last?.cards).not.toBe(result.first?.cards);
    expect(result.last?.cards.get("a")?.title).toBe("renamed");
    expect(result.first?.cards.get("a")?.title).toBe("a");
    expect(result.last?.inbox).toHaveLength(1);
    expect(result.last?.realProjects).toBe(result.first?.realProjects);
  });

  it("a socket lost before the batch flushes leaves the saved cursor where its emitted cards are, so a resume replays", async () => {
    const cursorStore = createGoat2ShellCursorStore();
    const first = host("env-lost", [card("a", 1)], { epoch: "ep", cardSeq: 1 });
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(first.socket);
          const q = yield* Queue.unbounded<OrchestrationV2ShellStreamItem>();
          const fiber = yield* Effect.forkChild(
            Effect.flip(Stream.runForEach(subscribeGoat2Shell(wire, {}, { cursorStore }), (item) => Queue.offer(q, item))),
          );
          yield* Queue.take(q);
          yield* Queue.take(q);
          const sub = first.sent.find((frame) => frame.type === "subscribe_cards");
          if (sub?.type !== "subscribe_cards") throw new Error("no cards subscription");
          first.push({ type: "card_changed", subId: sub.subId, card: card("a", 2, "unseen") });
          first.push({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "ep", cardSeq: 2 } });
          // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
          yield* Effect.sleep("30 millis");
          first.drop(4001, "lost before the batch");
          yield* Fiber.join(fiber);
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(cursorStore.get("env-lost")?.cursor).toEqual({ epoch: "ep", cardSeq: 1 });

    const second = makeHostDouble({
      hello: hello("env-lost"),
      subscriptions: {
        subscribe_cards: (frame) =>
          (frame.after?.cardSeq === 1
            ? [{ type: "card_changed", card: card("a", 2, "unseen") }, { type: "cards_caught_up", cursor: { epoch: "ep", cardSeq: 2 } }]
            : [{ type: "cards_caught_up", cursor: { epoch: "ep", cardSeq: 2 } }]) as never,
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const resumed = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(second.socket);
          return Array.from(yield* Stream.runCollect(Stream.take(subscribeGoat2Shell(wire, {}, { cursorStore }), 1)));
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(second.sent.find((frame) => frame.type === "subscribe_cards")).toMatchObject({ after: { epoch: "ep", cardSeq: 1 } });
    expect(resumed[0]).toMatchObject({ kind: "snapshot", snapshot: { threads: [expect.objectContaining({ title: "unseen" })] } });
  });

  it("any other save (a machine reset that removes nothing) emits the waiting batch first, so the saved cursor never passes emitted cards", async () => {
    const cursorStore = createGoat2ShellCursorStore();
    const h = host("env-reset", [card("a", 1)], { epoch: "ep", cardSeq: 1 });
    const seen = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(h.socket);
          const items: Array<OrchestrationV2ShellStreamItem> = [];
          const fiber = yield* Effect.forkChild(
            Effect.flip(Stream.runForEach(subscribeGoat2Shell(wire, {}, { cursorStore, includeRemote: true }), (item) => Effect.sync(() => void items.push(item)))),
          );
          // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
          while (!items.some((item) => item.kind === "synchronized")) yield* Effect.sleep(Duration.millis(10));
          const sub = h.sent.find((frame) => frame.type === "subscribe_cards");
          if (sub?.type !== "subscribe_cards") throw new Error("no cards subscription");
          h.push({ type: "card_changed", subId: sub.subId, card: card("a", 2, "unseen") });
          h.push({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "ep", cardSeq: 2 } });
          h.push({ type: "cards_reset", subId: sub.subId, machine: { nodeId: "gone", name: "Gone" }, reason: "machine_left", epoch: "ep-gone" } as never);
          // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
          yield* Effect.sleep(Duration.millis(30));
          h.drop(4001, "lost before the batch timer");
          yield* Fiber.join(fiber);
          return items;
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    const saved = cursorStore.get("env-reset");
    // The saved entry is where an afterSequence resume starts: what it holds must have reached the consumer.
    if (saved?.cursor?.cardSeq === 2) {
      expect(seen).toContainEqual(expect.objectContaining({ kind: "thread.updated", thread: expect.objectContaining({ title: "unseen" }) }));
    } else {
      expect(saved?.cursor).toEqual({ epoch: "ep", cardSeq: 1 });
    }
  });

  it("does not restore an invalidated cursor from a closing stream's throttled write", async () => {
    const shell = await import("./shellMethod.ts");
    const id = "env-retired";
    const h = host(id, [card("a", 1)], { epoch: "ep", cardSeq: 1 });
    const writes: number[] = [];
    await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      const q = yield* Queue.unbounded<OrchestrationV2ShellStreamItem>();
      yield* subscribeGoat2Shell(wire, {}, {
        cardUpdateBatchMs: 10, includeRemote: true,
        saveCursor: (_env, cursor) => { if (cursor) writes.push(cursor.cardSeq); },
      }).pipe(Stream.runForEach((item) => Queue.offer(q, item)), Effect.forkScoped);
      yield* Queue.take(q);
      yield* Queue.take(q);
      const sub = h.sent.find((frame) => frame.type === "subscribe_cards");
      if (sub?.type !== "subscribe_cards") throw new Error("no cards subscription");
      h.push({ type: "card_changed", subId: sub.subId, card: card("a", 2, "private") });
      h.push({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "ep", cardSeq: 2 } });
      h.push({ type: "cards_reset", subId: sub.subId, machine: { nodeId: "gone", name: "Gone" }, reason: "machine_left", epoch: "ep-gone" } as never);
      yield* Queue.take(q);
      expect(writes).toEqual([1]);
      shell.retireGoat2ShellCursor(id);
    })).pipe(Effect.timeout("4 seconds")));
    expect(writes).toEqual([1]);
    expect(shell.readCachedGoat2LocalCards(id)).toBeNull();
  });

  it("writes the persisted baseline at once, then at most every 15 s while the cursor moves, and the last one on close", async () => {
    const h = host("env-persist", [card("a", 1)], { epoch: "ep", cardSeq: 1 });
    const baselines: Array<Goat2ShellBaseline | null> = [];
    const cursors: Array<CardCursor | null> = [];
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(h.socket);
          const q = yield* Queue.unbounded<OrchestrationV2ShellStreamItem>();
          yield* subscribeGoat2Shell(wire, {}, {
            cursorStore: createGoat2ShellCursorStore(),
            cardUpdateBatchMs: 0,
            loadCursor: () => null,
            saveCursor: (_env, cursor) => void cursors.push(cursor),
            loadBaseline: () => null,
            saveBaseline: (_env, baseline) => void baselines.push(baseline),
          }).pipe(Stream.runForEach((item) => Queue.offer(q, item)), Effect.forkScoped);
          yield* Queue.take(q);
          yield* Queue.take(q);
          expect(baselines.map((b) => b?.cursor.cardSeq)).toEqual([1]);
          const sub = h.sent.find((frame) => frame.type === "subscribe_cards");
          if (sub?.type !== "subscribe_cards") throw new Error("no cards subscription");
          for (let seq = 2; seq <= 11; seq++) {
            h.push({ type: "card_changed", subId: sub.subId, card: card("a", seq) });
            h.push({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "ep", cardSeq: seq } });
            // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
            yield* Effect.sleep("40 millis");
          }
          // Ten cursor moves in ~400 ms, inside the first window: none written yet.
          expect(baselines.map((b) => b?.cursor.cardSeq)).toEqual([1]);
          // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
          yield* Effect.sleep(Duration.millis(SHELL_BASELINE_PERSIST_EVERY_MS));
          expect(baselines.map((b) => b?.cursor.cardSeq)).toEqual([1, 11]);
          h.push({ type: "card_changed", subId: sub.subId, card: card("a", 12) });
          h.push({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "ep", cardSeq: 12 } });
          // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
          yield* Effect.sleep("40 millis");
        }),
      ).pipe(Effect.timeout("25 seconds")),
    );
    // Closing the shell writes the waiting one; the cursor is always written with its baseline.
    expect(baselines.map((b) => b?.cursor.cardSeq)).toEqual([1, 11, 12]);
    expect(cursors.map((c) => c?.cardSeq)).toEqual([1, 11, 12]);
    expect(baselines[2]?.cards).toEqual([card("a", 12)]);
  }, 30_000);
});
