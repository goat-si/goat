import {
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerConfig,
  type ServerConfigStreamEvent,
  type ServerProvider,
} from "@goat/contracts";
import { assert, it } from "@effect/vitest";
import { applyProviderStatusChanges } from "@goat/shared/providerStatusChanges";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Stream from "effect/Stream";

import {
  resolveOpenDiscoveryForConfig,
  withLateEditorConfig,
  withProviderStatusChanges,
} from "./serverConfigUpdates.ts";

const provider = (instanceId: string, checkedAt: string): ServerProvider => ({
  instanceId: ProviderInstanceId.make(instanceId),
  driver: ProviderDriverKind.make("codex"),
  enabled: true,
  installed: true,
  version: "1.0.0",
  status: "ready",
  auth: { status: "authenticated" },
  checkedAt,
  models: [],
  slashCommands: [],
  skills: [{ name: "skill", path: "/skills/" + instanceId, enabled: true }],
});

const snapshot = (providers: ReadonlyArray<ServerProvider>): ServerConfigStreamEvent => ({
  version: 1,
  type: "snapshot",
  config: { providers } as unknown as ServerConfig,
});
const statuses = (providers: ReadonlyArray<ServerProvider>): ServerConfigStreamEvent => ({
  version: 1,
  type: "providerStatuses",
  payload: { providers },
});

it.effect(
  "a subscriber that asked for changes gets only what differs from what it last received",
  () =>
    Effect.gen(function* () {
      const first = [
        provider("codex", "2026-10-30T00:00:00.000Z"),
        provider("claude", "2026-10-30T00:00:00.000Z"),
      ];
      const refreshed = [provider("codex", "2026-10-30T00:01:00.000Z"), first[1]!];
      const later = [refreshed[0]!, provider("claude", "2026-10-30T00:02:00.000Z")];

      const events = Array.from(
        yield* withProviderStatusChanges(
          Stream.make(
            snapshot(first),
            statuses(refreshed),
            statuses(refreshed),
            snapshot(refreshed),
            statuses(later),
          ),
        ).pipe(Stream.runCollect),
      );

      assert.deepEqual(
        events.map((event) => event.type),
        ["snapshot", "providerStatusChanges", "snapshot", "providerStatusChanges"],
      );
      const [, change, , next] = events;
      if (change?.type !== "providerStatusChanges" || next?.type !== "providerStatusChanges") {
        return yield* Effect.die("Expected provider status changes");
      }
      assert.deepEqual(
        change.payload.instanceIds,
        refreshed.map((entry) => entry.instanceId),
      );
      assert.deepEqual(
        change.payload.providers.map((entry) => entry.instanceId),
        ["codex"],
      );
      assert.notProperty(change.payload.providers[0], "skills");
      assert.deepEqual(applyProviderStatusChanges(first, change.payload), refreshed);
      assert.deepEqual(
        next.payload.providers.map((entry) => entry.instanceId),
        ["claude"],
      );
      assert.deepEqual(applyProviderStatusChanges(refreshed, next.payload), later);
    }),
);

it.effect("runs editor, remote target and direct endpoint discovery concurrently", () =>
  Effect.gen(function* () {
    const editorsStarted = yield* Deferred.make<void>();
    const targetsStarted = yield* Deferred.make<void>();
    const endpointsStarted = yield* Deferred.make<void>();
    const startThenAwait = <A>(started: Deferred.Deferred<void>, value: A) =>
      Deferred.succeed(started, undefined).pipe(
        Effect.andThen(
          Effect.forEach([editorsStarted, targetsStarted, endpointsStarted], Deferred.await),
        ),
        Effect.as(value),
      );
    const discovery = yield* resolveOpenDiscoveryForConfig({
      editors: startThenAwait(editorsStarted, ["file-manager" as const]),
      fileManagerRevealKind: Effect.succeed("finder" as const),
      remoteOpenTargets: startThenAwait(targetsStarted, []),
      directEndpoints: startThenAwait(endpointsStarted, []),
    });
    assert.deepEqual(discovery, {
      availableEditors: ["file-manager"],
      shellRevealInFileManager: true,
      shellRevealInFileManagerKind: "finder",
      remoteOpenTargets: [],
      directEndpoints: [],
    });
  }),
);

it.effect("late endpoint discovery emits a compatible config snapshot", () =>
  Effect.gen(function* () {
    const initial = {
      availableEditors: [],
      directEndpoints: [],
      providers: [],
    } as unknown as ServerConfig;
    const endpoint = { kind: "tailnet" as const, httpBaseUrl: "https://fixture.tail1234.ts.net/" };
    const events = yield* withLateEditorConfig(
      initial,
      Stream.empty,
      {
        resolveAvailableEditors: () => Effect.succeed([]),
        resolveFileManagerRevealKind: () => Effect.sync(() => undefined),
      },
      Stream.empty,
      Stream.empty,
      Effect.succeed([endpoint]),
    ).pipe(Stream.runCollect);
    assert.equal(events.length, 1);
    const event = events[0];
    assert.equal(event?.type, "snapshot");
    if (event?.type === "snapshot") assert.deepEqual(event.config.directEndpoints, [endpoint]);
  }),
);

it.effect("publishes the telemetry override after shell discovery settles", () =>
  Effect.gen(function* () {
    const initial = {
      availableEditors: [],
      directEndpoints: [],
      providers: [],
      observability: {},
    } as unknown as ServerConfig;
    const settled = yield* Deferred.make<"enabled" | "disabled" | undefined>();
    const events = yield* withLateEditorConfig(
      initial,
      Stream.empty,
      {
        resolveAvailableEditors: () => Effect.succeed([]),
        resolveFileManagerRevealKind: () => Effect.sync(() => undefined),
      },
      Stream.empty,
      Stream.empty,
      Effect.succeed([]),
      Deferred.await(settled),
    ).pipe(Stream.runCollect, Effect.forkChild);
    yield* Deferred.succeed(settled, "disabled");
    const result = yield* Fiber.join(events);
    assert.equal(result.length, 1);
    const event = result[0];
    assert.equal(event?.type, "snapshot");
    if (event?.type === "snapshot")
      assert.equal(event.config.observability.telemetryOverride, "disabled");
  }),
);

it.effect("does not send a duplicate snapshot when the telemetry override is unchanged", () =>
  Effect.gen(function* () {
    const initial = {
      availableEditors: [],
      directEndpoints: [],
      providers: [],
      observability: { telemetryOverride: "enabled" },
    } as unknown as ServerConfig;
    const events = yield* withLateEditorConfig(
      initial,
      Stream.empty,
      {
        resolveAvailableEditors: () => Effect.succeed([]),
        resolveFileManagerRevealKind: () => Effect.sync(() => undefined),
      },
      Stream.empty,
      Stream.empty,
      Effect.succeed([]),
      Effect.succeed("enabled" as const),
    ).pipe(Stream.runCollect);
    assert.equal(events.length, 0);
  }),
);

it.effect("emits a fresh snapshot when penClientEndpoint changes and suppresses duplicates", () =>
  Effect.gen(function* () {
    const initial = {
      availableEditors: [],
      directEndpoints: [],
      providers: [],
      observability: {},
    } as unknown as ServerConfig;
    const ep1 = {
      nodeId: "a".repeat(26),
      serverNoisePub: "b".repeat(43),
      relays: ["wss://relay-1.example.com"],
    };
    const ep2 = {
      nodeId: "a".repeat(26),
      serverNoisePub: "b".repeat(43),
      relays: ["wss://relay-2.example.com"],
    };
    const events = yield* withLateEditorConfig(
      initial,
      Stream.empty,
      {
        resolveAvailableEditors: () => Effect.succeed([]),
        resolveFileManagerRevealKind: () => Effect.sync(() => undefined),
      },
      Stream.empty,
      Stream.empty,
      Effect.succeed([]),
      undefined,
      Stream.make(undefined, ep1, ep1, ep2, undefined),
    ).pipe(Stream.runCollect);

    assert.equal(events.length, 3);
    assert.deepEqual(
      events.map((event) => (event.type === "snapshot" ? event.config.penClientEndpoint : "other")),
      [ep1, ep2, undefined],
    );
  }),
);
