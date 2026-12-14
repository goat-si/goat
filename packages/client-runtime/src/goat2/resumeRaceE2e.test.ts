import { expect, it } from "@effect/vitest";
import { EnvironmentId, ThreadId, type OrchestrationV2ThreadStreamItem } from "@goat2/contracts";
import type { LogLine } from "@goat2/contracts-rs";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Random from "effect/Random";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";
import type * as Socket from "effect/socket/Socket";

import * as RemoteEnvironmentAuthorization from "../authorization/service.ts";
import * as Connectivity from "../connection/connectivity.ts";
import * as Driver from "../connection/driver.ts";
import { Goat2PenConnectionTarget } from "../connection/model.ts";
import { connectionStatusText, presentConnectionState } from "../connection/presentation.ts";
import * as Resolver from "../connection/resolver.ts";
import * as EnvironmentSupervisor from "../connection/supervisor.ts";
import * as ConnectionWakeups from "../connection/wakeups.ts";
import { QUIET_RESUME_MS } from "../connection/wakeups.ts";
import * as ClientCapabilities from "../platform/capabilities.ts";
import { subscribeThreadItems } from "../rpc/client.ts";
import * as RpcHttp from "../rpc/http.ts";
import * as RpcSession from "../rpc/session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { clearDefaultGoat2ThreadCursorStoreForTests } from "./threadMethod.ts";

const AT = "2026-11-01T00:00:00.000Z";
const THREAD = ThreadId.make("t-1");
const TARGET = new Goat2PenConnectionTarget({
  environmentId: EnvironmentId.make("machine"),
  label: "Machine",
  connectionId: "pen:node",
  nodeId: "node",
  noisePub: "key",
  relays: [],
  phoneKeyRef: "ref",
});

const created: LogLine = {
  type: "thread.created",
  kind: "human",
  title: "Demo Thread",
  projectId: "proj-1",
  botId: null,
  parent: null,
  engine: {
    providerInstanceId: "codex",
    modelSelection: { instanceId: "codex", model: "gpt-5" },
    runtimeMode: "full-access",
    cwd: "/repo",
  },
  followUpMode: "steer",
  v: 1,
  seq: 1,
  at: AT,
} as LogLine;
const message = (seq: number, text: string): LogLine =>
  ({
    type: "item.completed",
    runId: "run-1",
    item: {
      id: `m-${seq}`,
      threadId: "t-1",
      runId: "run-1",
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: seq,
      status: "completed",
      title: null,
      startedAt: AT,
      completedAt: AT,
      updatedAt: AT,
      type: "assistant_message",
      messageId: `m-${seq}`,
      text,
      streaming: false,
    },
    engineLocator: null,
    v: 1,
    seq,
    at: AT,
  }) as LogLine;

it.effect(
  "a resume race replacement resumes the thread stream from its cursor and delivers each event once",
  () =>
    Effect.gen(function* () {
      clearDefaultGoat2ThreadCursorStoreForTests();
      // The host's thread log; the phone sees it through whichever socket is live.
      const log: Array<LogLine> = [created, message(2, "one"), message(3, "two")];
      const serveThread = (frame: { readonly after?: { readonly seq: number } | null }) => [
        ...log
          .filter((entry) => entry.seq > (frame.after?.seq ?? 0))
          .map((entry) => ({ type: "thread_event" as const, threadId: "t-1", line: entry })),
        { type: "thread_caught_up" as const, threadId: "t-1", cursor: { epoch: "ep-1", seq: log.at(-1)!.seq } },
      ];
      const hosts: Array<ReturnType<typeof makeHostDouble>> = [];
      // The OS killed the first socket in background: it still looks open, nothing gets through.
      let oldDead = false;
      const dial = (): Socket.WebSocketLike => {
        const host = makeHostDouble({ subscriptions: { subscribe_thread: serveThread as never } });
        hosts.push(host);
        if (hosts.length > 1) return host.socket;
        return {
          get readyState() {
            return host.socket.readyState;
          },
          addEventListener: host.socket.addEventListener.bind(host.socket),
          removeEventListener: host.socket.removeEventListener.bind(host.socket),
          close: host.socket.close.bind(host.socket),
          send: (data) => {
            if (!oldDead) host.socket.send(data);
          },
        };
      };
      const opens: Array<ClientCapabilities.Goat2PenSocketOpenOptions | undefined> = [];
      const wakeups = yield* Queue.unbounded<ConnectionWakeups.ConnectionWakeup>();
      const driver = yield* Driver.make.pipe(
        Effect.provide(
          Layer.mergeAll(
            Layer.mock(RemoteEnvironmentAuthorization.RemoteEnvironmentAuthorization)({
              rememberCheckedDescriptor: () => Effect.void,
            }),
            Layer.mock(Resolver.ConnectionResolver)({ prepare: () => Effect.die("v1 resolver must not run") }),
            Layer.mock(RpcSession.RpcSessionFactory)({ connect: () => Effect.die("v1 session must not run") }),
            Layer.succeed(ClientCapabilities.PrimaryEnvironmentAuth, { bearerToken: Effect.succeed(Option.none()) }),
            RpcHttp.layerRemoteHttpClient(() => Promise.reject(new Error("No HTTP request expected."))),
            Layer.succeed(ClientCapabilities.Goat2PenSocket, {
              open: (_target, options) => {
                opens.push(options);
                return dial();
              },
            }),
          ),
        ),
      );
      const supervisor = yield* EnvironmentSupervisor.make(
        { target: TARGET, profile: Option.none(), enabled: true },
        { initiallyDesired: true },
      ).pipe(
        Effect.provide(
          Layer.mergeAll(
            Layer.succeed(Random.Random, { nextDoubleUnsafe: () => 0.5, nextIntUnsafe: () => 0 }),
            Layer.succeed(Connectivity.Connectivity, {
              status: Effect.succeed("online" as const),
              changes: Stream.never,
            }),
            Layer.succeed(ConnectionWakeups.ConnectionWakeups, { changes: Stream.fromQueue(wakeups) }),
            Layer.succeed(Driver.ConnectionDriver, driver),
          ),
        ),
      );

      // A screen keeps the thread open: it resubscribes after its last snapshot on every session.
      const items: Array<OrchestrationV2ThreadStreamItem> = [];
      let afterSequence: number | undefined;
      yield* subscribeThreadItems(THREAD, () =>
        Effect.sync(() => ({
          threadId: THREAD,
          ...(afterSequence === undefined ? {} : { afterSequence }),
        })),
      ).pipe(
        Stream.runForEach(([, item]) =>
          Effect.sync(() => {
            items.push(item);
            if (item.kind === "snapshot") afterSequence = item.snapshotSequence;
          }),
        ),
        Effect.provideService(EnvironmentSupervisor.EnvironmentSupervisor, supervisor),
        Effect.forkScoped,
      );
      const settle = Effect.gen(function* () {
        for (let i = 0; i < 200; i++) yield* Effect.yieldNow;
      });
      const waitFor = (predicate: () => boolean) =>
        Effect.gen(function* () {
          for (let i = 0; i < 2_000 && !predicate(); i++) yield* Effect.yieldNow;
          const state = yield* SubscriptionRef.get(supervisor.state);
          expect(predicate(), JSON.stringify({ state: { phase: state.phase, generation: state.generation, failure: state.lastFailure }, items: items.map((item) => item.kind), opens, sent: hosts.map((host) => host.sent.map((f) => f.type)) })).toBe(true);
        });
      yield* waitFor(() => items.some((item) => item.kind === "synchronized"));
      expect((yield* SubscriptionRef.get(supervisor.state)).generation).toBe(1);

      // What a person sees: the connection status text over time.
      const seen: Array<{ readonly at: number; readonly text: string }> = [];
      yield* SubscriptionRef.changes(supervisor.state).pipe(
        Stream.runForEach((state) =>
          Effect.gen(function* () {
            seen.push({
              at: yield* Clock.currentTimeMillis,
              text: connectionStatusText(presentConnectionState(state)),
            });
          }),
        ),
        Effect.forkScoped,
      );

      // In background: the socket dies and the host appends two events the phone has not seen.
      oldDead = true;
      log.push(message(4, "three"), message(5, "four"));
      const resumedAt = yield* Clock.currentTimeMillis;
      yield* Queue.offer(wakeups, "application-active-long");
      yield* settle;
      yield* TestClock.adjust("149 millis");
      yield* settle;
      expect(opens).toHaveLength(1);
      yield* TestClock.adjust("1 millis");
      yield* waitFor(() => opens.length === 2);
      expect(opens[1]).toEqual({ replacement: true });
      // The replacement connects in no time here, so the phone is live again at 150 ms.
      yield* waitFor(() => items.filter((item) => item.kind === "synchronized").length >= 2);
      const live = yield* SubscriptionRef.get(supervisor.state);
      expect(live).toMatchObject({ phase: "connected", generation: 2 });
      expect((yield* Clock.currentTimeMillis) - resumedAt).toBe(150);
      // The status never leaves "Connected" for as long as the pill's quiet hold, so the person
      // sees no "Reconnecting" chrome, only the missed messages arriving.
      expect(seen.at(-1)?.text).toBe("Connected");
      let degradedSince: number | undefined;
      let longestDegradedMs = 0;
      for (const entry of seen) {
        if (entry.text === "Connected") {
          if (degradedSince !== undefined) longestDegradedMs = Math.max(longestDegradedMs, entry.at - degradedSince);
          degradedSince = undefined;
        } else degradedSince ??= entry.at;
      }
      expect(longestDegradedMs).toBeLessThan(QUIET_RESUME_MS);

      const [oldHost, newHost] = hosts as [ReturnType<typeof makeHostDouble>, ReturnType<typeof makeHostDouble>];
      // The replacement resumed from the cursor; the dead socket was closed and only one is open.
      const resumed = newHost.sent.filter((frame) => frame.type === "subscribe_thread");
      expect(resumed).toHaveLength(1);
      expect(resumed[0]).toMatchObject({ after: { epoch: "ep-1", seq: 3 } });
      expect(oldHost.socket.readyState).toBe(3);
      expect(newHost.socket.readyState).toBe(1);
      // A late frame from the old host reaches nobody.
      oldHost.push({ type: "thread_event", subId: "late", threadId: "t-1", line: message(4, "three") });
      yield* settle;

      const snapshots = items.filter(
        (item): item is Extract<OrchestrationV2ThreadStreamItem, { readonly kind: "snapshot" }> =>
          item.kind === "snapshot",
      );
      const latest = snapshots.at(-1)!;
      // Every event exactly once, in order: nothing lost across the swap, nothing replayed twice.
      const ids = ["m-2", "m-3", "m-4", "m-5"];
      expect(latest.projection.messages.map((entry) => entry.id)).toEqual(ids);
      expect(latest.projection.turnItems.map((entry) => entry.id)).toEqual(ids);
      expect(latest.projection.visibleTurnItems.map((entry) => entry.sourceItemId)).toEqual(ids);
    }).pipe(Effect.scoped, Effect.provide(TestClock.layer())),
);

it.effect(
  "20 silent drops between bursts of healthy network notices: each swap resumes from its cursor, nothing lost or repeated, no reconnect on a healthy burst",
  () =>
    Effect.gen(function* () {
      clearDefaultGoat2ThreadCursorStoreForTests();
      const CYCLES = 20;
      const BURST = 5;
      const log: Array<LogLine> = [created, message(2, "one"), message(3, "two")];
      const serveThread = (frame: { readonly after?: { readonly seq: number } | null }) => [
        ...log
          .filter((entry) => entry.seq > (frame.after?.seq ?? 0))
          .map((entry) => ({ type: "thread_event" as const, threadId: "t-1", line: entry })),
        { type: "thread_caught_up" as const, threadId: "t-1", cursor: { epoch: "ep-1", seq: log.at(-1)!.seq } },
      ];
      const hosts: Array<ReturnType<typeof makeHostDouble>> = [];
      /** Frame types each socket tried to send, including the ones a silent socket swallowed. */
      const attempted: Array<Array<string>> = [];
      /** Sockets 1..deadThrough went silent (the OS killed them on the path the phone left): sends go nowhere. */
      let deadThrough = 0;
      const dial = (): Socket.WebSocketLike => {
        const host = makeHostDouble({ subscriptions: { subscribe_thread: serveThread as never } });
        hosts.push(host);
        const index = hosts.length;
        const frames: Array<string> = [];
        attempted.push(frames);
        return {
          get readyState() {
            return host.socket.readyState;
          },
          addEventListener: host.socket.addEventListener.bind(host.socket),
          removeEventListener: host.socket.removeEventListener.bind(host.socket),
          close: host.socket.close.bind(host.socket),
          send: (data) => {
            const text = typeof data === "string" ? data : new TextDecoder().decode(data);
            frames.push((JSON.parse(text) as { readonly type: string }).type);
            if (index > deadThrough) host.socket.send(data);
          },
        };
      };
      const opens: Array<ClientCapabilities.Goat2PenSocketOpenOptions | undefined> = [];
      const wakeups = yield* Queue.unbounded<ConnectionWakeups.ConnectionWakeup>();
      const driver = yield* Driver.make.pipe(
        Effect.provide(
          Layer.mergeAll(
            Layer.mock(RemoteEnvironmentAuthorization.RemoteEnvironmentAuthorization)({
              rememberCheckedDescriptor: () => Effect.void,
            }),
            Layer.mock(Resolver.ConnectionResolver)({ prepare: () => Effect.die("v1 resolver must not run") }),
            Layer.mock(RpcSession.RpcSessionFactory)({ connect: () => Effect.die("v1 session must not run") }),
            Layer.succeed(ClientCapabilities.PrimaryEnvironmentAuth, { bearerToken: Effect.succeed(Option.none()) }),
            RpcHttp.layerRemoteHttpClient(() => Promise.reject(new Error("No HTTP request expected."))),
            Layer.succeed(ClientCapabilities.Goat2PenSocket, {
              open: (_target, options) => {
                opens.push(options);
                return dial();
              },
            }),
          ),
        ),
      );
      const supervisor = yield* EnvironmentSupervisor.make(
        { target: TARGET, profile: Option.none(), enabled: true },
        { initiallyDesired: true },
      ).pipe(
        Effect.provide(
          Layer.mergeAll(
            Layer.succeed(Random.Random, { nextDoubleUnsafe: () => 0.5, nextIntUnsafe: () => 0 }),
            Layer.succeed(Connectivity.Connectivity, {
              status: Effect.succeed("online" as const),
              changes: Stream.never,
            }),
            Layer.succeed(ConnectionWakeups.ConnectionWakeups, { changes: Stream.fromQueue(wakeups) }),
            Layer.succeed(Driver.ConnectionDriver, driver),
          ),
        ),
      );
      const items: Array<OrchestrationV2ThreadStreamItem> = [];
      let afterSequence: number | undefined;
      yield* subscribeThreadItems(THREAD, () =>
        Effect.sync(() => ({ threadId: THREAD, ...(afterSequence === undefined ? {} : { afterSequence }) })),
      ).pipe(
        Stream.runForEach(([, item]) =>
          Effect.sync(() => {
            items.push(item);
            if (item.kind === "snapshot") afterSequence = item.snapshotSequence;
          }),
        ),
        Effect.provideService(EnvironmentSupervisor.EnvironmentSupervisor, supervisor),
        Effect.forkScoped,
      );
      const settle = Effect.gen(function* () {
        for (let i = 0; i < 200; i++) yield* Effect.yieldNow;
      });
      const waitFor = (label: string, predicate: () => boolean) =>
        Effect.gen(function* () {
          for (let i = 0; i < 4_000 && !predicate(); i++) yield* Effect.yieldNow;
          expect(predicate(), label).toBe(true);
        });
      const synchronized = () => items.filter((item) => item.kind === "synchronized").length;
      yield* waitFor("first sync", () => synchronized() >= 1);

      // Every supervisor state with its virtual time: a zero-length transition and a visible interruption differ.
      const states: Array<{ readonly at: number; readonly phase: string; readonly generation: number; readonly text: string }> = [];
      yield* SubscriptionRef.changes(supervisor.state).pipe(
        Stream.runForEach((state) =>
          Effect.gen(function* () {
            states.push({
              at: yield* Clock.currentTimeMillis,
              phase: state.phase,
              generation: state.generation,
              text: connectionStatusText(presentConnectionState(state)),
            });
          }),
        ),
        Effect.forkScoped,
      );
      let sessionGaps = 0;
      yield* SubscriptionRef.changes(supervisor.session).pipe(
        Stream.runForEach((session) => Effect.sync(() => void (Option.isNone(session) && (sessionGaps += 1)))),
        Effect.forkScoped,
      );
      const openSockets = () => hosts.filter((host) => host.socket.readyState === 1).length;
      // A probe is a host-status round trip (wire.ts probe); each new socket also sends one while it sets up.
      const statusFrames = (frames: ReadonlyArray<string>) => frames.filter((type) => type === "subscribe_host_status").length;
      const probesSent = () => attempted.reduce((count, frames) => count + Math.max(0, statusFrames(frames) - 1), 0);
      const setupStatusFrames = () => attempted.reduce((count, frames) => count + Math.min(1, statusFrames(frames)), 0);
      const startedAt = yield* Clock.currentTimeMillis;
      const initialProbes = probesSent();
      let notices = 0;
      let healthyBurstReconnects = 0;
      let swapProbes = 0;
      const swapTimes: Array<number> = [];

      for (let cycle = 0; cycle < CYCLES; cycle++) {
        // A burst of path notices with the socket healthy (a VPN re-read, a duplicate event): no reconnect.
        const opensBefore = opens.length;
        const generationBefore = (yield* SubscriptionRef.get(supervisor.state)).generation;
        for (let notice = 0; notice < BURST; notice++) {
          yield* Queue.offer(wakeups, "network-changed");
          notices += 1;
          yield* settle;
        }
        yield* TestClock.adjust("5 seconds");
        yield* settle;
        if (opens.length !== opensBefore || (yield* SubscriptionRef.get(supervisor.state)).generation !== generationBefore) {
          healthyBurstReconnects += 1;
        }
        expect(openSockets(), `cycle ${cycle} burst`).toBe(1);

        // The live socket goes silent on a move, and the host appends two events the phone has not seen yet.
        deadThrough = hosts.length;
        const seenSeq = log.at(-1)!.seq;
        log.push(message(seenSeq + 1, `m${seenSeq + 1}`), message(seenSeq + 2, `m${seenSeq + 2}`));
        const probesBefore = probesSent();
        const droppedAt = yield* Clock.currentTimeMillis;
        yield* Queue.offer(wakeups, "network-changed");
        notices += 1;
        yield* settle;
        yield* TestClock.adjust("150 millis");
        yield* waitFor(`cycle ${cycle} replacement dial`, () => opens.length === opensBefore + 1);
        yield* waitFor(`cycle ${cycle} resync`, () => synchronized() >= cycle + 2);
        swapTimes.push((yield* Clock.currentTimeMillis) - droppedAt);
        swapProbes += probesSent() - probesBefore;
        expect(opens.at(-1), `cycle ${cycle}`).toEqual({ replacement: true });
        // The new socket's subscription resumes after the last event the phone saw: same epoch, its seq.
        const resumed = hosts.at(-1)!.sent.filter((frame) => frame.type === "subscribe_thread");
        expect(resumed, `cycle ${cycle}`).toHaveLength(1);
        expect(resumed[0], `cycle ${cycle}`).toMatchObject({ after: { epoch: "ep-1", seq: seenSeq } });
        yield* settle;
        expect(openSockets(), `cycle ${cycle} swap`).toBe(1);
      }

      const snapshots = items.filter(
        (item): item is Extract<OrchestrationV2ThreadStreamItem, { readonly kind: "snapshot" }> => item.kind === "snapshot",
      );
      const ids = Array.from({ length: 2 + 2 * CYCLES }, (_unused, index) => `m-${index + 2}`);
      const latest = snapshots.at(-1)!;
      // Every message exactly once, in order, across 20 swaps.
      expect(latest.projection.messages.map((entry) => entry.id)).toEqual(ids);
      expect(latest.projection.visibleTurnItems.map((entry) => entry.sourceItemId)).toEqual(ids);

      // Status: any state that left "connected", with how long it lasted. Zero-length ones are supervisor
      // transitions inside one instant; visible ones would show in the pill.
      let zeroLength = 0;
      let visible = 0;
      let degradedMs = 0;
      let transientStatus = 0;
      for (let index = 0; index < states.length; index++) {
        const entry = states[index]!;
        if (entry.phase === "connected") continue;
        transientStatus += 1;
        const back = states.slice(index + 1).find((later) => later.phase === "connected");
        const lasted = (back?.at ?? (yield* Clock.currentTimeMillis)) - entry.at;
        if (lasted === 0) zeroLength += 1;
        else {
          visible += 1;
          degradedMs += lasted;
        }
      }
      const summary = {
        notices,
        silentSwaps: CYCLES,
        opens: opens.length,
        probesOnHealthyBursts: probesSent() - initialProbes - swapProbes,
        probesOnSwaps: swapProbes,
        setupStatusFrames: setupStatusFrames(),
        transientStatus,
        zeroLengthTransitions: zeroLength,
        visibleInterruptions: visible,
        degradedMs,
        sessionGaps,
        healthyBurstReconnects,
        swapMsMax: Math.max(...swapTimes),
        messagesReceived: latest.projection.messages.length - 2,
        virtualMs: (yield* Clock.currentTimeMillis) - startedAt,
      };
      console.info(JSON.stringify(summary));
      expect(summary).toMatchObject({
        notices: CYCLES * (BURST + 1),
        opens: CYCLES + 1,
        healthyBurstReconnects: 0,
        transientStatus: 0,
        visibleInterruptions: 0,
        degradedMs: 0,
        sessionGaps: 0,
        messagesReceived: 2 * CYCLES,
      });
      // A swap starts with the silent socket's probe; a healthy notice costs one probe and nothing else.
      expect(summary.probesOnSwaps).toBe(CYCLES);
      expect(summary.probesOnHealthyBursts).toBeLessThanOrEqual(CYCLES * BURST);
      expect(summary.setupStatusFrames).toBe(CYCLES + 1);
      expect(openSockets()).toBe(1);
    }).pipe(Effect.scoped, Effect.provide(TestClock.layer())),
  120_000,
);
