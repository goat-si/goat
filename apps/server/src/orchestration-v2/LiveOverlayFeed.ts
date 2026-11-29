import type {
  OrchestrationV2DomainEvent,
  OrchestrationV2LiveOverlay,
  RunId,
  ThreadId,
  TurnItemId,
} from "@goat/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as Semaphore from "effect/Semaphore";
import { LiveOverlayBuffer } from "./LiveOverlayBuffer.ts";

type OverlayInput = Omit<OrchestrationV2LiveOverlay, "kind" | "epoch" | "revision">;
export type LiveOverlayItemReservation = {
  readonly threadId: ThreadId;
  readonly runId: RunId;
  readonly itemId: TurnItemId;
  valid: boolean;
};
const reservationKey = (threadId: ThreadId, itemId: TurnItemId) =>
  `${threadId.length}:${threadId}:${itemId}`;

type Subscriber = {
  readonly pending: LiveOverlayBuffer<OrchestrationV2LiveOverlay>;
  readonly wake: Queue.Queue<void>;
  readonly checkpoints: Map<number, { readonly key: string; readonly revision: number }>;
  receivedOverlay: boolean;
};
const entityKey = (input: OverlayInput) => {
  const id = input.payload.kind === "node" ? input.payload.node.id : input.payload.item.id;
  return `${input.runId.length}:${input.runId}:${input.payload.kind}:${id}`;
};
const size = (value: object) => Buffer.byteLength(JSON.stringify(value), "utf8");

export class LiveOverlayCapacityError extends Schema.TaggedError<LiveOverlayCapacityError>()(
  "LiveOverlayCapacityError",
  {},
) {}

export class LiveOverlayInvalidatedError extends Schema.TaggedError<LiveOverlayInvalidatedError>()(
  "LiveOverlayInvalidatedError",
  {},
) {}

export const makeLiveOverlayFeed = Effect.fn("LiveOverlayFeed.make")(function* () {
  const epoch = yield* (yield* SecureRandom.SecureRandom).uuidV4().pipe(Effect.orDie);
  const publicationLane = yield* Semaphore.make(1);
  let revision = 0;
  let activeBytes = 0;
  const active = new Map<
    ThreadId,
    Map<string, { overlay: OrchestrationV2LiveOverlay; bytes: number }>
  >();
  let activeCount = 0;
  const subscribers = new Map<ThreadId, Set<Subscriber>>();
  const reservations = new Map<string, Set<LiveOverlayItemReservation>>();
  let reservationCount = 0;
  let reservationBytes = 0;
  const reserveItem = (threadId: ThreadId, runId: RunId, itemId: TurnItemId) =>
    Effect.sync(() => {
      const key = reservationKey(threadId, itemId);
      const bytes = Buffer.byteLength(key, "utf8") + Buffer.byteLength(runId, "utf8");
      if (reservationCount >= 1024 || reservationBytes + bytes > 16 * 1024 * 1024) return undefined;
      const token: LiveOverlayItemReservation = { threadId, runId, itemId, valid: true };
      const group = reservations.get(key) ?? new Set<LiveOverlayItemReservation>();
      group.add(token);
      reservations.set(key, group);
      reservationCount++;
      reservationBytes += bytes;
      return token;
    });
  const releaseItemReservation = (token: LiveOverlayItemReservation) =>
    Effect.sync(() => {
      const key = reservationKey(token.threadId, token.itemId);
      const group = reservations.get(key);
      token.valid = false;
      if (group?.delete(token)) {
        reservationCount--;
        reservationBytes -= Buffer.byteLength(key, "utf8") + Buffer.byteLength(token.runId, "utf8");
        if (group.size === 0) reservations.delete(key);
      }
    });
  const isItemReservationCurrent = (token: LiveOverlayItemReservation) =>
    Effect.sync(
      () =>
        token.valid &&
        (reservations.get(reservationKey(token.threadId, token.itemId))?.has(token) ?? false),
    );
  const invalidateItem = Effect.fn("LiveOverlayFeed.invalidateItem")(function* (
    threadId: ThreadId,
    itemId: TurnItemId,
  ) {
    const group = reservations.get(reservationKey(threadId, itemId));
    if (group === undefined) return;
    for (const token of group) yield* releaseItemReservation(token);
  });
  const invalidateLifecycle = Effect.fn("LiveOverlayFeed.invalidateLifecycle")(function* (
    threadId: ThreadId,
    runId?: RunId,
  ) {
    for (const group of reservations.values()) {
      for (const token of group) {
        if (token.threadId === threadId && (runId === undefined || token.runId === runId))
          yield* releaseItemReservation(token);
      }
    }
  });
  const publish = Effect.fn("LiveOverlayFeed.publish")(function* (input: OverlayInput) {
    const key = entityKey(input);
    const threadActive = active.get(input.threadId) ?? new Map();
    const previous = threadActive.get(key);
    const overlay: OrchestrationV2LiveOverlay = {
      kind: "live-overlay",
      epoch,
      revision: revision + 1,
      ...input,
    };
    const bytes = size(overlay);
    if (
      activeBytes - (previous?.bytes ?? 0) + bytes > 16 * 1024 * 1024 ||
      (previous === undefined && activeCount >= 1024)
    )
      return yield* new LiveOverlayCapacityError();
    revision++;
    activeBytes += bytes - (previous?.bytes ?? 0);
    if (previous === undefined) activeCount++;
    threadActive.set(key, { overlay, bytes });
    active.set(input.threadId, threadActive);
    const targets = Array.from(subscribers.get(input.threadId) ?? []);
    for (const subscriber of targets) {
      subscriber.receivedOverlay = true;
      subscriber.pending.offer(key, overlay);
    }
    yield* Effect.forEach(targets, (subscriber) => Queue.offer(subscriber.wake, undefined), {
      discard: true,
    });
    return overlay;
  });
  const publishReserved = Effect.fn("LiveOverlayFeed.publishReserved")(function* (
    input: OverlayInput,
    token: LiveOverlayItemReservation,
  ) {
    if (
      input.payload.kind !== "turn-item" ||
      input.threadId !== token.threadId ||
      input.runId !== token.runId ||
      input.payload.item.id !== token.itemId ||
      !(yield* isItemReservationCurrent(token))
    )
      return yield* new LiveOverlayInvalidatedError();
    return yield* publish(input);
  });
  const release = Effect.fn("LiveOverlayFeed.release")(
    (input: OverlayInput, throughRevision: number) =>
      Effect.sync(() => {
        const threadActive = active.get(input.threadId);
        const key = entityKey(input);
        const previous = threadActive?.get(key);
        if (previous !== undefined && previous.overlay.revision <= throughRevision) {
          threadActive?.delete(key);
          activeBytes -= previous.bytes;
          activeCount--;
          if (threadActive?.size === 0) active.delete(input.threadId);
        }
      }),
  );
  const checkpointCommitted = Effect.fn("LiveOverlayFeed.checkpointCommitted")(function* (
    input: OverlayInput,
    throughRevision: number,
    sequence: number,
  ) {
    yield* release(input, throughRevision);
    const targets = Array.from(subscribers.get(input.threadId) ?? []);
    for (const subscriber of targets) {
      if (subscriber.checkpoints.size >= 64) subscriber.pending.overflow();
      else
        subscriber.checkpoints.set(sequence, { key: entityKey(input), revision: throughRevision });
    }
    yield* Effect.forEach(targets, (subscriber) => Queue.offer(subscriber.wake, undefined), {
      discard: true,
    });
  });
  const resetSubscribers = Effect.fn("LiveOverlayFeed.resetSubscribers")(function* (
    threadId: ThreadId,
  ) {
    const targets = Array.from(subscribers.get(threadId) ?? []);
    for (const subscriber of targets) subscriber.pending.overflow();
    yield* Effect.forEach(targets, (subscriber) => Queue.offer(subscriber.wake, undefined), {
      discard: true,
    });
  });
  const replacementCommitted = Effect.fn("LiveOverlayFeed.replacementCommitted")(function* (
    event: OrchestrationV2DomainEvent,
    sequence: number,
  ) {
    if (
      event.type === "thread.deleted" ||
      (event.type === "run.updated" &&
        (event.payload.status === "completed" ||
          event.payload.status === "interrupted" ||
          event.payload.status === "failed" ||
          event.payload.status === "cancelled" ||
          event.payload.status === "rolled_back"))
    ) {
      const terminalRun = event.type === "run.updated" ? event.payload.id : undefined;
      yield* invalidateLifecycle(event.threadId, terminalRun);
      const entries = Array.from(active.get(event.threadId)?.values() ?? []);
      const matches =
        terminalRun === undefined
          ? entries
          : entries.filter(({ overlay }) => overlay.runId === terminalRun);
      for (const { overlay } of matches) yield* release(overlay, overlay.revision);
      if (
        matches.length > 0 ||
        Array.from(subscribers.get(event.threadId) ?? []).some(
          (subscriber) => subscriber.receivedOverlay,
        )
      )
        yield* resetSubscribers(event.threadId);
      return;
    }
    if (event.type !== "turn-item.updated" && event.type !== "node.updated") return;
    const kind = event.type === "node.updated" ? "node" : "turn-item";
    const matches = Array.from(active.get(event.threadId)?.values() ?? []).filter(
      ({ overlay }) =>
        overlay.payload.kind === kind &&
        (overlay.payload.kind === "node" ? overlay.payload.node.id : overlay.payload.item.id) ===
          event.payload.id,
    );
    if (matches.length > 1) {
      for (const { overlay } of matches) yield* release(overlay, overlay.revision);
      yield* resetSubscribers(event.threadId);
    } else if (matches[0] !== undefined) {
      const { overlay } = matches[0];
      yield* checkpointCommitted(overlay, overlay.revision, sequence);
    }
  });
  const subscribe = Effect.fn("LiveOverlayFeed.subscribe")(function* (threadId: ThreadId) {
    const wake = yield* Queue.sliding<void>(1);
    const subscriber: Subscriber = {
      pending: new LiveOverlayBuffer(),
      wake,
      checkpoints: new Map(),
      receivedOverlay: false,
    };
    const existing = subscribers.get(threadId) ?? new Set<Subscriber>();
    existing.add(subscriber);
    subscribers.set(threadId, existing);
    for (const [key, entry] of active.get(threadId) ?? []) {
      subscriber.receivedOverlay = true;
      subscriber.pending.offer(key, entry.overlay);
    }
    yield* Effect.addFinalizer(() =>
      Effect.sync(() => {
        existing.delete(subscriber);
        if (existing.size === 0) subscribers.delete(threadId);
      }).pipe(Effect.andThen(Queue.shutdown(wake))),
    );
    const takeNext = () => {
      const next = subscriber.pending.take();
      return next === "reset" ? { kind: "live-overlay-reset" as const } : next;
    };
    const takeAvailable = Effect.sync(takeNext);
    const take: Effect.Effect<
      OrchestrationV2LiveOverlay | { readonly kind: "live-overlay-reset" }
    > = Effect.suspend(() => {
      const next = takeNext();
      if (next !== undefined) return Effect.succeed(next);
      return Queue.take(wake).pipe(Effect.andThen(take));
    });
    const reconcile = (throughSequence: number) =>
      Effect.sync(() => {
        for (const [sequence, checkpoint] of subscriber.checkpoints) {
          if (sequence > throughSequence) continue;
          subscriber.pending.discard(
            checkpoint.key,
            (overlay) => overlay.revision <= checkpoint.revision,
          );
          subscriber.checkpoints.delete(sequence);
        }
      });
    const checkpointFor = (sequence: number) =>
      Effect.sync(() => {
        const checkpoint = subscriber.checkpoints.get(sequence);
        if (checkpoint === undefined) return undefined;
        subscriber.checkpoints.delete(sequence);
        subscriber.pending.discard(
          checkpoint.key,
          (overlay) => overlay.revision <= checkpoint.revision,
        );
        return { epoch, revision: checkpoint.revision };
      });
    return { take, takeAvailable, reconcile, checkpointFor };
  });
  return {
    epoch,
    hasActivity: () => activeCount > 0 || reservationCount > 0 || subscribers.size > 0,
    publicationLane,
    publish,
    publishReserved,
    reserveItem,
    releaseItemReservation,
    isItemReservationCurrent,
    invalidateItem,
    release,
    checkpointCommitted,
    replacementCommitted,
    resetSubscribers,
    subscribe,
  };
});

export class LiveOverlayFeed extends Context.Service<
  LiveOverlayFeed,
  Effect.Success<ReturnType<typeof makeLiveOverlayFeed>>
>()("goat/orchestration-v2/LiveOverlayFeed") {}
export const layer = Layer.effect(LiveOverlayFeed, makeLiveOverlayFeed()).pipe(
  Layer.provide(SecureRandom.layerWebCrypto),
);
