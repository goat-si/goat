import {
  EnvironmentId,
  ORCHESTRATION_V2_WS_METHODS,
  type OrchestrationV2ShellStreamItem,
  type OrchestrationV2SubscribeShellInput,
} from "@goat2/contracts";
import { afterEach, beforeEach, describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";

import {
  AVAILABLE_CONNECTION_STATE,
  PrimaryConnectionTarget,
  type PreparedConnection,
} from "../connection/model.ts";
import * as EnvironmentSupervisor from "../connection/supervisor.ts";
import { setHydrationSchedulingEnabled } from "../connection/hydrationScheduler.ts";
import { setViewedEnvironment } from "../connection/viewedEnvironment.ts";
import * as ConnectionWakeups from "../connection/wakeups.ts";
import * as Persistence from "../platform/persistence.ts";
import type { WsRpcProtocolClient } from "../rpc/protocol.ts";
import type { RpcSession } from "../rpc/session.ts";
import { makeEnvironmentShellState } from "./shell.ts";
import * as ShellSnapshotLoader from "./shellSnapshotHttp.ts";

const emptyCache = Persistence.EnvironmentCacheStore.of({
  loadShell: () => Effect.succeedNone,
  saveShell: () => Effect.void,
  loadShellMeta: () => Effect.succeedNone,
  saveShellMeta: () => Effect.void,
  loadThread: () => Effect.succeedNone,
  saveThread: () => Effect.void,
  removeThread: () => Effect.void,
  loadServerConfig: () => Effect.succeedNone,
  saveServerConfig: () => Effect.void,
  loadVcsRefs: () => Effect.succeedNone,
  saveVcsRefs: () => Effect.void,
  removeVcsRefs: () => Effect.void,
  clearVcsRefs: () => Effect.void,
  clear: () => Effect.void,
});

const mountShell = Effect.fn("test.mountShell")(function* (name: string) {
  const target = new PrimaryConnectionTarget({
    environmentId: EnvironmentId.make(name),
    label: name,
    httpBaseUrl: `https://${name}.example.test`,
    wsBaseUrl: `wss://${name}.example.test`,
  });
  const prepared: PreparedConnection = {
    environmentId: target.environmentId,
    label: target.label,
    httpBaseUrl: target.httpBaseUrl,
    socketUrl: target.wsBaseUrl,
    httpAuthorization: null,
    target,
  };
  const subscriptions = yield* Queue.unbounded<OrchestrationV2SubscribeShellInput>();
  const events = yield* Queue.unbounded<OrchestrationV2ShellStreamItem>();
  const client = {
    [ORCHESTRATION_V2_WS_METHODS.subscribeShell]: (input: OrchestrationV2SubscribeShellInput) =>
      Stream.unwrap(Queue.offer(subscriptions, input).pipe(Effect.as(Stream.fromQueue(events)))),
  } as unknown as WsRpcProtocolClient;
  const session: RpcSession = {
    client,
    initialConfig: Effect.succeed({ environment: { environmentId: target.environmentId } } as never),
    subscribeServerConfig: (input) => client.subscribeServerConfig(input ?? {}),
    ready: Effect.void,
    probe: Effect.void,
    inboundFrames: Effect.succeed(0),
    closed: Effect.never,
  };
  const supervisor = EnvironmentSupervisor.EnvironmentSupervisor.of({
    target,
    state: yield* SubscriptionRef.make(AVAILABLE_CONNECTION_STATE),
    session: yield* SubscriptionRef.make(Option.some(session)),
    prepared: yield* SubscriptionRef.make(Option.some(prepared)),
    connect: Effect.void,
    disconnect: Effect.void,
    retryNow: Effect.void,
  });
  const wakeups = yield* Queue.unbounded<ConnectionWakeups.ConnectionWakeup>();
  yield* makeEnvironmentShellState().pipe(
    Effect.provideService(EnvironmentSupervisor.EnvironmentSupervisor, supervisor),
    Effect.provideService(Persistence.EnvironmentCacheStore, emptyCache),
    Effect.provideService(ConnectionWakeups.ConnectionWakeups, {
      changes: Stream.fromQueue(wakeups),
    }),
    Effect.provideService(ShellSnapshotLoader.ShellSnapshotLoader, {
      load: () => Effect.succeedNone,
    }),
  );
  // The first subscription after mount.
  yield* Queue.take(subscriptions);
  return { id: target.environmentId, subscriptions, wakeups };
});

type Shell = Effect.Success<ReturnType<typeof mountShell>>;

const resubscriptions = (shell: Shell) => Queue.size(shell.subscriptions);
const settle = TestClock.adjust("0 millis");

beforeEach(() => {
  setHydrationSchedulingEnabled(true);
});

afterEach(() => {
  setViewedEnvironment(null);
  setHydrationSchedulingEnabled(false);
});

describe("foreground resume stagger", () => {
  it.effect("resubscribes the viewed shell at once and the others one stagger step apart", () =>
    Effect.gen(function* () {
      const a = yield* mountShell("stagger-a");
      const b = yield* mountShell("stagger-b");
      const c = yield* mountShell("stagger-c");
      setViewedEnvironment(b.id);

      for (const shell of [a, b, c]) yield* Queue.offer(shell.wakeups, "application-active-long");
      yield* Queue.take(b.subscriptions);
      yield* settle;
      expect([yield* resubscriptions(a), yield* resubscriptions(c)]).toEqual([0, 0]);

      yield* TestClock.adjust("149 millis");
      expect(yield* resubscriptions(a)).toBe(0);
      yield* TestClock.adjust("1 millis");
      yield* Queue.take(a.subscriptions);
      expect(yield* resubscriptions(c)).toBe(0);

      yield* TestClock.adjust("150 millis");
      yield* Queue.take(c.subscriptions);
      yield* TestClock.adjust("1 second");
      expect([
        yield* resubscriptions(a),
        yield* resubscriptions(b),
        yield* resubscriptions(c),
      ]).toEqual([0, 0, 0]);
    }),
  );

  it.effect("folds wakeups that arrive during the delay into one resubscribe", () =>
    Effect.gen(function* () {
      const viewed = yield* mountShell("fold-viewed");
      const other = yield* mountShell("fold-other");
      setViewedEnvironment(viewed.id);

      yield* Queue.offer(other.wakeups, "application-active-long");
      yield* settle;
      yield* TestClock.adjust("50 millis");
      yield* Queue.offer(other.wakeups, "application-active");
      yield* TestClock.adjust("50 millis");
      yield* Queue.offer(other.wakeups, "application-active-long");
      yield* settle;
      expect(yield* resubscriptions(other)).toBe(0);

      yield* TestClock.adjust("50 millis");
      yield* Queue.take(other.subscriptions);
      yield* TestClock.adjust("1 second");
      expect(yield* resubscriptions(other)).toBe(0);
    }),
  );

  it.effect("fires at once when the waiting shell becomes the viewed one", () =>
    Effect.gen(function* () {
      const first = yield* mountShell("promote-first");
      const second = yield* mountShell("promote-second");
      setViewedEnvironment(first.id);

      yield* Queue.offer(second.wakeups, "application-active-long");
      yield* settle;
      yield* TestClock.adjust("50 millis");
      expect(yield* resubscriptions(second)).toBe(0);

      setViewedEnvironment(second.id);
      yield* Queue.take(second.subscriptions);
      yield* TestClock.adjust("1 second");
      expect(yield* resubscriptions(second)).toBe(0);
    }),
  );
});
