import { expect, it } from "@effect/vitest";
import type { ServerConfigStreamEvent, ServerProvider } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";
import { AVAILABLE_CONNECTION_STATE, type PreparedConnection } from "../connection/model.ts";
import * as EnvironmentSupervisor from "../connection/supervisor.ts";
import * as Persistence from "../platform/persistence.ts";
import type * as RpcSession from "../rpc/session.ts";
import { PREPARED, SERVER_CONFIG, TARGET } from "../rpc/sessionTestFixtures.ts";
import { makeEnvironmentServerConfigState } from "./serverConfigState.ts";

const provider = (instanceId: string, checkedAt: string, models: ReadonlyArray<string>) =>
  ({
    instanceId,
    driver: "codex",
    enabled: true,
    installed: true,
    version: "1.0.0",
    status: "ready",
    auth: { status: "authenticated" },
    checkedAt,
    cli: "present",
    cliCheckedAt: checkedAt,
    models: models.map((slug) => ({ slug, name: slug, isCustom: false, capabilities: null })),
    slashCommands: [],
    skills: [{ name: "review", path: "/skills/review", enabled: true }],
  }) as unknown as ServerProvider;

const statuses = (providers: ReadonlyArray<ServerProvider>): ServerConfigStreamEvent => ({
  version: 1,
  type: "providerStatuses",
  payload: { providers },
});

it.effect("a re-check that only moves provider check stamps neither publishes nor rewrites the cached config", () =>
  Effect.scoped(Effect.gen(function* () {
    const saved = yield* Queue.unbounded<unknown>();
    const events = yield* Queue.unbounded<ServerConfigStreamEvent>();
    const session = {
      subscribeServerConfig: () => Stream.fromQueue(events),
    } as unknown as RpcSession.RpcSession;
    const supervisor = EnvironmentSupervisor.EnvironmentSupervisor.of({
      target: TARGET,
      state: yield* SubscriptionRef.make(AVAILABLE_CONNECTION_STATE),
      session: yield* SubscriptionRef.make<Option.Option<RpcSession.RpcSession>>(Option.some(session)),
      prepared: yield* SubscriptionRef.make<Option.Option<PreparedConnection>>(Option.some(PREPARED)),
      connect: Effect.void,
      disconnect: Effect.void,
      retryNow: Effect.void,
    });
    const cache = Persistence.EnvironmentCacheStore.of({
      loadShellMeta: () => Effect.succeedNone,
      saveShellMeta: () => Effect.void,
      loadShell: () => Effect.succeedNone,
      saveShell: () => Effect.void,
      loadThread: () => Effect.succeedNone,
      saveThread: () => Effect.void,
      removeThread: () => Effect.void,
      loadServerConfig: () => Effect.succeedNone,
      saveServerConfig: (_id, config) => Queue.offer(saved, config).pipe(Effect.asVoid),
      loadVcsRefs: () => Effect.succeedNone,
      saveVcsRefs: () => Effect.void,
      removeVcsRefs: () => Effect.void,
      clearVcsRefs: () => Effect.void,
      clear: () => Effect.void,
    });
    const state = yield* makeEnvironmentServerConfigState({}).pipe(
      Effect.provideService(EnvironmentSupervisor.EnvironmentSupervisor, supervisor),
      Effect.provideService(Persistence.EnvironmentCacheStore, cache),
    );
    yield* Queue.offer(events, {
      version: 1,
      type: "snapshot",
      config: {
        ...SERVER_CONFIG,
        providers: [provider("codex", "2026-12-18T00:00:00Z", ["gpt"]), provider("claude", "2026-12-18T00:00:00Z", ["opus"])],
      },
    });
    const published: Array<unknown> = [];
    yield* SubscriptionRef.changes(state).pipe(
      Stream.filter(Option.isSome),
      Stream.runForEach((projection) => Effect.sync(() => void published.push(projection.value))),
      Effect.forkScoped,
    );
    const settled = Option.getOrThrow(
      yield* SubscriptionRef.changes(state).pipe(Stream.filter(Option.isSome), Stream.runHead, Effect.map(Option.flatten)),
    );
    yield* TestClock.adjust("1 second");
    expect(yield* Queue.size(saved)).toBe(1);

    for (let tick = 1; tick <= 5; tick += 1) {
      const at = "2026-12-18T00:0" + tick + ":00Z";
      yield* Queue.offer(events, statuses([provider("codex", at, ["gpt"]), provider("claude", at, ["opus"])]));
    }
    yield* Queue.offer(
      events,
      statuses([provider("codex", "2026-12-18T00:09:00Z", ["gpt", "gpt-mini"]), provider("claude", "2026-12-18T00:09:00Z", ["opus"])]),
    );
    // Events apply in order: once the real change shows, every re-check before it was applied too.
    const changed = Option.getOrThrow(
      yield* SubscriptionRef.changes(state).pipe(
        Stream.filter((projection) => Option.isSome(projection) && projection.value !== settled),
        Stream.runHead,
        Effect.map(Option.flatten),
      ),
    );
    // Cache writes are at least 10 s apart (runCachePersistence).
    yield* TestClock.adjust("11 seconds");
    expect(changed.config.providers[0]!.models).toHaveLength(2);
    expect(changed.config.providers[0]!.checkedAt).toBe("2026-12-18T00:09:00Z");
    // The provider that only moved its stamp keeps its object.
    expect(changed.config.providers[1]).toBe(settled.config.providers[1]);
    // Before: each of the five re-checks published a new config and rewrote the whole cached config.
    expect(published).toEqual([settled, changed]);
    expect(yield* Queue.size(saved)).toBe(2);
  })),
);
