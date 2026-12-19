import { describe, expect, it } from "@effect/vitest";
import {
  AuthAccessReadScope,
  AuthAccessWriteScope,
  AuthDiagnosticsReadScope,
  AuthEnvironmentMaintainScope,
  AuthFilesystemReadScope,
  AuthHubProxyScope,
  AuthMemorySyncScope,
  AuthOrchestrationApproveScope,
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  AuthProvidersManageScope,
  AuthSettingsWriteScope,
  AuthSourceControlWriteScope,
  AuthVoiceManageScope,
  CHANNEL_GATEWAY_WS_METHODS,
  EnvironmentId,
  ORCHESTRATION_V2_WS_METHODS,
  ThreadId,
  WS_METHODS,
  authScopeResponse,
  sessionGrantsScope,
  type AuthSessionState,
} from "@goat2/contracts";
import * as Clock from "effect/Clock";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";

import {
  AVAILABLE_CONNECTION_STATE,
  Goat2PenConnectionTarget,
  PrimaryConnectionTarget,
  type PreparedConnection,
} from "../connection/model.ts";
import * as EnvironmentRegistry from "../connection/registry.ts";
import * as EnvironmentSupervisor from "../connection/supervisor.ts";
import * as RpcHttp from "../rpc/http.ts";
import type { RpcSession } from "../rpc/session.ts";
import { blockedAssetUrlState } from "./assets.ts";
import { createCommandPermissions } from "./commandPermissions.ts";
import { resolveFilesystemReadAccess } from "./filesystem.ts";
import { reconcileGoat2PhoneScopes } from "../goat2/phonePolicy.ts";
import { createEnvironmentSessionAtoms, sessionDeniesScope } from "./session.ts";
import { resolveUsageAccess } from "./usageAccess.ts";

const TARGET = new PrimaryConnectionTarget({
  environmentId: EnvironmentId.make("environment-1"),
  label: "Test environment",
  httpBaseUrl: "https://environment.example.test",
  wsBaseUrl: "wss://environment.example.test",
});
const PREPARED: PreparedConnection = {
  environmentId: TARGET.environmentId,
  label: TARGET.label,
  httpBaseUrl: "https://environment.example.test",
  socketUrl: "wss://environment.example.test/ws",
  httpAuthorization: { _tag: "Bearer", token: "bearer-token" },
  target: TARGET,
};
const SESSION = {
  authenticated: true,
  auth: {
    policy: "remote-reachable",
    bootstrapMethods: [],
    sessionMethods: [],
    sessionCookieName: "t3_session",
  },
  scopes: ["orchestration:read"],
} satisfies AuthSessionState;

const rpcSession = (): RpcSession => ({ closed: Effect.never }) as unknown as RpcSession;

const makeHarness = Effect.fn("TestSessionState.makeHarness")(function* (
  reply: (requestNumber: number) => Promise<Response>,
) {
  let requestCount = 0;
  const transport = yield* SubscriptionRef.make(Option.some(rpcSession()));
  const supervisor = EnvironmentSupervisor.EnvironmentSupervisor.of({
    target: TARGET,
    state: yield* SubscriptionRef.make(AVAILABLE_CONNECTION_STATE),
    session: transport,
    prepared: yield* SubscriptionRef.make(Option.some(PREPARED)),
    connect: Effect.void,
    disconnect: Effect.void,
    retryNow: Effect.void,
  } satisfies EnvironmentSupervisor.EnvironmentSupervisor["Service"]);
  const followStream: EnvironmentRegistry.EnvironmentRegistry["Service"]["followStream"] = (
    _environmentId,
    stream,
  ) => Stream.provideService(stream, EnvironmentSupervisor.EnvironmentSupervisor, supervisor);
  const runtime = Atom.runtime(
    Layer.mergeAll(
      Layer.succeed(
        EnvironmentRegistry.EnvironmentRegistry,
        EnvironmentRegistry.EnvironmentRegistry.of({
          followStream,
        } as unknown as EnvironmentRegistry.EnvironmentRegistry["Service"]),
      ),
      RpcHttp.layerRemoteHttpClient(async () => reply(++requestCount)),
      // The test's clock, so the retry wait moves with `TestClock.adjust`.
      Layer.succeed(Clock.Clock, yield* Clock.Clock),
    ),
  );
  const registry = yield* Effect.acquireRelease(Effect.sync(AtomRegistry.make), (registry) =>
    Effect.sync(() => registry.dispose()),
  );
  const results = yield* Queue.unbounded<AsyncResult.AsyncResult<AuthSessionState, unknown>>();
  const atom = createEnvironmentSessionAtoms(runtime).sessionStateAtom(TARGET.environmentId);
  const unsubscribe = registry.subscribe(atom, (result) => Queue.offerUnsafe(results, result), {
    immediate: true,
  });
  yield* Effect.addFinalizer(() => Effect.sync(unsubscribe));
  const nextSettled = Effect.fn("TestSessionState.nextSettled")(function* () {
    for (;;) {
      const result = yield* Queue.take(results);
      if (!result.waiting && result._tag !== "Initial") return result;
    }
  });
  return { transport, nextSettled };
});

const unreachable = () => Promise.reject(new TypeError("Network request failed"));

describe("environment session state", () => {
  it.effect("fetches permissions again when the connection is re-established", () =>
    Effect.gen(function* () {
      const harness = yield* makeHarness((requestNumber) =>
        requestNumber === 1 ? unreachable() : Promise.resolve(Response.json(SESSION)),
      );
      expect((yield* harness.nextSettled())._tag).toBe("Failure");

      yield* SubscriptionRef.set(harness.transport, Option.some(rpcSession()));

      expect(yield* harness.nextSettled()).toMatchObject({ _tag: "Success", value: SESSION });
    }),
  );

  it.effect("retries a failed permission check with backoff that restarts per connection", () =>
    Effect.gen(function* () {
      const harness = yield* makeHarness((requestNumber) =>
        requestNumber <= 3 ? unreachable() : Promise.resolve(Response.json(SESSION)),
      );
      expect((yield* harness.nextSettled())._tag).toBe("Failure");

      yield* TestClock.adjust("2 seconds");
      expect((yield* harness.nextSettled())._tag).toBe("Failure");

      yield* SubscriptionRef.set(harness.transport, Option.some(rpcSession()));
      expect((yield* harness.nextSettled())._tag).toBe("Failure");

      yield* TestClock.adjust("2 seconds");
      expect(yield* harness.nextSettled()).toMatchObject({ _tag: "Success", value: SESSION });
    }),
  );

  // "Cannot control" must reflect the host's answer, not a lookup still pending or lost on the network.
  it.effect("denies a scope only once the host has answered without it", () =>
    Effect.gen(function* () {
      const harness = yield* makeHarness((requestNumber) => {
        if (requestNumber === 1) return Promise.resolve(Response.json(SESSION));
        if (requestNumber === 2) return unreachable();
        return Promise.resolve(new Response(null, { status: 401 }));
      });
      expect(sessionDeniesScope(AsyncResult.initial(), "orchestration:read")).toBe(false);

      const answered = yield* harness.nextSettled();
      expect(sessionDeniesScope(answered, "orchestration:read")).toBe(false);
      expect(sessionDeniesScope(answered, "orchestration:operate")).toBe(true);

      yield* SubscriptionRef.set(harness.transport, Option.some(rpcSession()));
      const networkFailure = yield* harness.nextSettled();
      expect(networkFailure._tag).toBe("Failure");
      expect(sessionDeniesScope(networkFailure, "orchestration:operate")).toBe(false);

      yield* SubscriptionRef.set(harness.transport, Option.some(rpcSession()));
      expect(sessionDeniesScope(yield* harness.nextSettled(), "orchestration:read")).toBe(true);
    }),
  );
  it("leaves a legacy session with no grant details unknown", () => {
    const { scopes: _scopes, ...legacy } = SESSION;
    expect(sessionDeniesScope(AsyncResult.success(legacy), "orchestration:operate")).toBe(false);
  });

  it.effect(
    "grants Pen sessions diagnostics and orchestration scopes without HTTP requests once connected",
    () =>
      Effect.gen(function* () {
        const penTarget = new Goat2PenConnectionTarget({
          environmentId: EnvironmentId.make("pen-machine-1"),
          label: "Mac Studio",
          connectionId: "pen-1",
          nodeId: "node-1",
          noisePub: "pub-1",
          relays: [],
          phoneKeyRef: "phone-key-1",
        });
        const penPrepared: PreparedConnection = {
          environmentId: penTarget.environmentId,
          label: penTarget.label,
          httpBaseUrl: "http://pen.invalid",
          socketUrl: "ws://pen.invalid/ws",
          httpAuthorization: null,
          target: penTarget,
        };
        let httpRequests = 0;
        const transport = yield* SubscriptionRef.make(Option.none<RpcSession>());
        const supervisor = EnvironmentSupervisor.EnvironmentSupervisor.of({
          target: penTarget,
          state: yield* SubscriptionRef.make(AVAILABLE_CONNECTION_STATE),
          session: transport,
          prepared: yield* SubscriptionRef.make(Option.some(penPrepared)),
          connect: Effect.void,
          disconnect: Effect.void,
          retryNow: Effect.void,
        } satisfies EnvironmentSupervisor.EnvironmentSupervisor["Service"]);
        const followStream: EnvironmentRegistry.EnvironmentRegistry["Service"]["followStream"] = (
          _environmentId,
          stream,
        ) => Stream.provideService(stream, EnvironmentSupervisor.EnvironmentSupervisor, supervisor);
        const runtime = Atom.runtime(
          Layer.mergeAll(
            Layer.succeed(
              EnvironmentRegistry.EnvironmentRegistry,
              EnvironmentRegistry.EnvironmentRegistry.of({
                followStream,
              } as unknown as EnvironmentRegistry.EnvironmentRegistry["Service"]),
            ),
            RpcHttp.layerRemoteHttpClient(async () => {
              httpRequests += 1;
              throw new Error("Pen targets must not invoke HTTP session auth");
            }),
            Layer.succeed(Clock.Clock, yield* Clock.Clock),
          ),
        );
        const registry = yield* Effect.acquireRelease(
          Effect.sync(AtomRegistry.make),
          (reg) => Effect.sync(() => reg.dispose()),
        );
        const sessions = createEnvironmentSessionAtoms(runtime);
        const atom = sessions.sessionStateAtom(penTarget.environmentId);
        const results = yield* Queue.unbounded<AsyncResult.AsyncResult<AuthSessionState, unknown>>();
        const unsubscribe = registry.subscribe(atom, (result) => Queue.offerUnsafe(results, result), {
          immediate: true,
        });
        yield* Effect.addFinalizer(() => Effect.sync(unsubscribe));

        // Disconnected Pen connection stays pending and does not claim authenticated yet.
        const initial = yield* Queue.take(results);
        expect(initial._tag).toBe("Initial");
        expect(httpRequests).toBe(0);

        // Once the paired Pen transport session is established, sessionStateAtom resolves without HTTP.
        yield* SubscriptionRef.set(transport, Option.some(rpcSession()));
        let settled: AsyncResult.AsyncResult<AuthSessionState, unknown>;
        for (;;) {
          const next = yield* Queue.take(results);
          if (!next.waiting && next._tag !== "Initial") {
            settled = next;
            break;
          }
        }
        expect(httpRequests).toBe(0);
        expect(settled._tag).toBe("Success");
        if (settled._tag !== "Success") return;

        expect(settled.value.authenticated).toBe(true);
        expect(sessionGrantsScope(settled.value, AuthDiagnosticsReadScope)).toBe(true);
        expect(sessionGrantsScope(settled.value, AuthOrchestrationReadScope)).toBe(true);
        expect(sessionGrantsScope(settled.value, AuthOrchestrationOperateScope)).toBe(true);
        expect(sessionGrantsScope(settled.value, AuthFilesystemReadScope)).toBe(true);
        expect(sessionDeniesScope(settled, AuthProvidersManageScope)).toBe(true);
        expect(sessionDeniesScope(settled, AuthSettingsWriteScope)).toBe(true);
        expect(sessionDeniesScope(settled, AuthHubProxyScope)).toBe(true);
        expect(sessionDeniesScope(settled, AuthAccessReadScope)).toBe(true);
        expect(sessionDeniesScope(settled, AuthAccessWriteScope)).toBe(true);
        expect(sessionDeniesScope(settled, AuthEnvironmentMaintainScope)).toBe(true);
        expect(sessionDeniesScope(settled, AuthMemorySyncScope)).toBe(true);
        expect(sessionDeniesScope(settled, AuthVoiceManageScope)).toBe(true);
        expect(sessionDeniesScope(settled, AuthOrchestrationApproveScope)).toBe(true);

        // Paired Pen phone sessions can browse host folders, read files, and mint workspace/media assets.
        const fileAccess = resolveFilesystemReadAccess({
          isCatalogReady: true,
          connection: { phase: "connected", error: null },
          session: settled.value,
          sessionError: null,
        });
        expect(fileAccess).toEqual({
          canReadFiles: true,
          isPending: false,
          error: null,
        });
        expect(
          blockedAssetUrlState(
            { _tag: "workspace-file", threadId: ThreadId.make("thr-1"), path: "/repo/a.png" },
            fileAccess,
          ),
        ).toBeNull();
        expect(
          blockedAssetUrlState(
            { _tag: "media-file", threadId: ThreadId.make("thr-1"), path: "/repo/v.mp4" },
            fileAccess,
          ),
        ).toBeNull();
        expect(
          blockedAssetUrlState(
            { _tag: "draft-workspace-file", cwd: "/repo", path: "a.png" },
            fileAccess,
          ),
        ).toBeNull();

        // Real resolveUsageAccess and commandPermissions (serverRefreshProviders) both succeed.
        expect(
          resolveUsageAccess({
            connectionPhase: "connected",
            session: settled.value,
            hasSessionError: false,
          }),
        ).toEqual({
          canReadDiagnostics: true,
          isPending: false,
          error: null,
        });

        const refreshPermissions = createCommandPermissions(
          runtime,
          WS_METHODS.serverRefreshProviders,
        );
        yield* refreshPermissions.authorize(registry, penTarget.environmentId, {});
        expect(httpRequests).toBe(0);
      }),
  );

  it.effect(
    "keeps restricted non-Pen sessions without filesystem:read blocked from browsing and workspace assets",
    () =>
      Effect.gen(function* () {
        const restrictedSession = {
          ...SESSION,
          ...authScopeResponse([AuthOrchestrationReadScope]),
        } satisfies AuthSessionState;
        const harness = yield* makeHarness(() =>
          Promise.resolve(Response.json(restrictedSession)),
        );
        const settled = yield* harness.nextSettled();
        expect(settled._tag).toBe("Success");
        if (settled._tag !== "Success") return;

        expect(sessionGrantsScope(settled.value, AuthFilesystemReadScope)).toBe(false);
        const fileAccess = resolveFilesystemReadAccess({
          isCatalogReady: true,
          connection: { phase: "connected", error: null },
          session: settled.value,
          sessionError: null,
        });
        expect(fileAccess).toEqual({
          canReadFiles: false,
          isPending: false,
          error: null,
        });
        expect(
          blockedAssetUrlState(
            { _tag: "workspace-file", threadId: ThreadId.make("thr-1"), path: "/repo/a.png" },
            fileAccess,
          ),
        ).toEqual({ _tag: "Failure", reason: "missing-file-access" });
      }),
  );

  it.effect(
    "uses host-authoritative sessionState from the connected GOAT 2 Pen RpcSession instead of fallback",
    () =>
      Effect.gen(function* () {
        const penTarget = new Goat2PenConnectionTarget({
          environmentId: EnvironmentId.make("pen-machine-auth-1"),
          label: "Owner Pen Mac",
          connectionId: "pen-auth-1",
          nodeId: "node-pen-auth-1",
          noisePub: "pub-auth-1",
          relays: [],
          phoneKeyRef: "key-pen-auth-1",
        });
        const penPrepared: PreparedConnection = {
          environmentId: penTarget.environmentId,
          label: penTarget.label,
          httpBaseUrl: "http://pen.invalid",
          socketUrl: "ws://pen.invalid/ws",
          httpAuthorization: null,
          target: penTarget,
        };
        const hostState = {
          ...SESSION,
          ...authScopeResponse([AuthOrchestrationReadScope, AuthSettingsWriteScope]),
        } satisfies AuthSessionState;
        const transport = yield* SubscriptionRef.make<Option.Option<RpcSession>>(
          Option.some({
            ...rpcSession(),
            sessionState: Effect.succeed(hostState),
          }),
        );
        const supervisor = EnvironmentSupervisor.EnvironmentSupervisor.of({
          target: penTarget,
          state: yield* SubscriptionRef.make(AVAILABLE_CONNECTION_STATE),
          session: transport,
          prepared: yield* SubscriptionRef.make(Option.some(penPrepared)),
          connect: Effect.void,
          disconnect: Effect.void,
          retryNow: Effect.void,
        } satisfies EnvironmentSupervisor.EnvironmentSupervisor["Service"]);
        const followStream: EnvironmentRegistry.EnvironmentRegistry["Service"]["followStream"] = (
          _environmentId,
          stream,
        ) => Stream.provideService(stream, EnvironmentSupervisor.EnvironmentSupervisor, supervisor);
        const runtime = Atom.runtime(
          Layer.mergeAll(
            Layer.succeed(
              EnvironmentRegistry.EnvironmentRegistry,
              EnvironmentRegistry.EnvironmentRegistry.of({
                followStream,
              } as unknown as EnvironmentRegistry.EnvironmentRegistry["Service"]),
            ),
            Layer.succeed(Clock.Clock, yield* Clock.Clock),
          ),
        );
        const registry = yield* Effect.acquireRelease(
          Effect.sync(AtomRegistry.make),
          (reg) => Effect.sync(() => reg.dispose()),
        );
        const atoms = createEnvironmentSessionAtoms(runtime);
        const atom = atoms.sessionStateAtom(penTarget.environmentId);
        const results = yield* Queue.unbounded<AsyncResult.AsyncResult<AuthSessionState, unknown>>();
        const unsubscribe = registry.subscribe(atom, (result) => Queue.offerUnsafe(results, result), {
          immediate: true,
        });
        yield* Effect.addFinalizer(() => Effect.sync(unsubscribe));

        let settled: AsyncResult.AsyncResult<AuthSessionState, unknown>;
        for (;;) {
          const next = yield* Queue.take(results);
          if (!next.waiting && next._tag !== "Initial") {
            settled = next;
            break;
          }
        }
        expect(settled._tag).toBe("Success");
        if (settled._tag !== "Success") return;

        // Reflects host-announced scopes exactly: grants settings:write and denies filesystem:read.
        expect(sessionGrantsScope(settled.value, AuthOrchestrationReadScope)).toBe(true);
        expect(sessionGrantsScope(settled.value, AuthSettingsWriteScope)).toBe(true);
        expect(sessionGrantsScope(settled.value, AuthFilesystemReadScope)).toBe(false);
        expect(sessionGrantsScope(settled.value, AuthOrchestrationOperateScope)).toBe(false);
      }),
  );

  it.effect(
    "clears stale cached grants on disconnect and blocks local-only Pen RPC methods even with standard scopes",
    () =>
      Effect.gen(function* () {
        const penTarget = new Goat2PenConnectionTarget({
          environmentId: EnvironmentId.make("pen-machine-disconnect-1"),
          label: "Owner Pen Mac",
          connectionId: "pen-disc-1",
          nodeId: "node-pen-disc-1",
          noisePub: "pub-disc-1",
          relays: [],
          phoneKeyRef: "key-pen-disc-1",
        });
        const penPrepared: PreparedConnection = {
          environmentId: penTarget.environmentId,
          label: penTarget.label,
          httpBaseUrl: "http://pen.invalid",
          socketUrl: "ws://pen.invalid/ws",
          httpAuthorization: null,
          target: penTarget,
        };
        const broadState = {
          ...SESSION,
          ...authScopeResponse([
            AuthOrchestrationReadScope,
            AuthOrchestrationOperateScope,
            AuthFilesystemReadScope,
            AuthSettingsWriteScope,
          ]),
        } satisfies AuthSessionState;
        const narrowedState = {
          ...SESSION,
          ...authScopeResponse([AuthOrchestrationReadScope]),
        } satisfies AuthSessionState;
        const transport = yield* SubscriptionRef.make<Option.Option<RpcSession>>(
          Option.some({
            ...rpcSession(),
            sessionState: Effect.succeed(broadState),
          }),
        );
        const supervisor = EnvironmentSupervisor.EnvironmentSupervisor.of({
          target: penTarget,
          state: yield* SubscriptionRef.make(AVAILABLE_CONNECTION_STATE),
          session: transport,
          prepared: yield* SubscriptionRef.make(Option.some(penPrepared)),
          connect: Effect.void,
          disconnect: Effect.void,
          retryNow: Effect.void,
        } satisfies EnvironmentSupervisor.EnvironmentSupervisor["Service"]);
        const followStream: EnvironmentRegistry.EnvironmentRegistry["Service"]["followStream"] = (
          _environmentId,
          stream,
        ) => Stream.provideService(stream, EnvironmentSupervisor.EnvironmentSupervisor, supervisor);
        const runtime = Atom.runtime(
          Layer.mergeAll(
            Layer.succeed(
              EnvironmentRegistry.EnvironmentRegistry,
              EnvironmentRegistry.EnvironmentRegistry.of({
                followStream,
              } as unknown as EnvironmentRegistry.EnvironmentRegistry["Service"]),
            ),
            Layer.succeed(Clock.Clock, yield* Clock.Clock),
          ),
        );
        const registry = yield* Effect.acquireRelease(
          Effect.sync(AtomRegistry.make),
          (reg) => Effect.sync(() => reg.dispose()),
        );
        const sessions = createEnvironmentSessionAtoms(runtime);
        const atom = sessions.sessionStateAtom(penTarget.environmentId);
        const results = yield* Queue.unbounded<AsyncResult.AsyncResult<AuthSessionState, unknown>>();
        const unsubscribe = registry.subscribe(atom, (result) => Queue.offerUnsafe(results, result), {
          immediate: true,
        });
        yield* Effect.addFinalizer(() => Effect.sync(unsubscribe));

        let settled: AsyncResult.AsyncResult<AuthSessionState, unknown>;
        for (;;) {
          const next = yield* Queue.take(results);
          if (!next.waiting && next._tag !== "Initial") {
            settled = next;
            break;
          }
        }
        expect(settled._tag).toBe("Success");
        expect(registry.get(sessions.sessionStateValueAtom(penTarget.environmentId))).not.toBeNull();

        // Local-only Pen RPC methods are hidden even while connected with broad scopes.
        const updateSettingsPerm = createCommandPermissions(runtime, WS_METHODS.serverUpdateSettings);
        const resumeCuaPerm = createCommandPermissions(runtime, WS_METHODS.computerUseResume);
        const penResumeCuaPerm = createCommandPermissions(runtime, "goat2.resumeComputerUse");
        const cloneProjectPerm = createCommandPermissions(runtime, WS_METHODS.projectCloneStart);
        const rotateWebhookPerm = createCommandPermissions(
          runtime,
          WS_METHODS.scheduledTasksRotateWebhookToken,
        );
        const rotateWebhookSecretPerm = createCommandPermissions(
          runtime,
          WS_METHODS.scheduledTasksRotateWebhookSecret,
        );
        const storageCleanupPerm = createCommandPermissions(
          runtime,
          WS_METHODS.serverRunStorageCleanup,
        );
        const previewFramesPerm = createCommandPermissions(runtime, WS_METHODS.previewSessionsFrames);
        const providerInstallPerm = createCommandPermissions(runtime, WS_METHODS.providerInstallStart);
        const acpPreparePerm = createCommandPermissions(
          runtime,
          WS_METHODS.serverPrepareAcpRegistryAgent,
        );
        const syncOpenCodexPerm = createCommandPermissions(runtime, WS_METHODS.serverSyncOpenCodex);
        const revertResolutionPerm = createCommandPermissions(
          runtime,
          WS_METHODS.memoryRevertResolution,
        );
        const createWorktreePerm = createCommandPermissions(runtime, WS_METHODS.vcsCreateWorktree);
        const archiveBotPerm = createCommandPermissions(runtime, CHANNEL_GATEWAY_WS_METHODS.deleteBot);
        const dispatchCommandPerm = createCommandPermissions(
          runtime,
          ORCHESTRATION_V2_WS_METHODS.dispatchCommand,
        );
        const stopCuaPerm = createCommandPermissions(runtime, WS_METHODS.computerUseStopAll);
        expect(registry.get(updateSettingsPerm.permissionAtom(penTarget.environmentId))).toBe(false);
        // #6330: model picker stars are the one settings change a paired phone sends (settings:write).
        const starInput = {
          patch: { setModelFavorites: [{ provider: "codex", model: "gpt-6-luna", favorite: true }] },
        };
        expect(
          registry.get(updateSettingsPerm.permissionAtom(penTarget.environmentId, starInput)),
        ).toBe(true);
        yield* updateSettingsPerm.authorize(registry, penTarget.environmentId, starInput);
        expect(
          (yield* updateSettingsPerm
            .authorize(registry, penTarget.environmentId, { patch: { enableCua: false } })
            .pipe(Effect.flip)).message,
        ).toBe("This action is only available on the host desktop app.");
        expect(registry.get(resumeCuaPerm.permissionAtom(penTarget.environmentId))).toBe(false);
        expect(registry.get(penResumeCuaPerm.permissionAtom(penTarget.environmentId))).toBe(false);
        expect(registry.get(cloneProjectPerm.permissionAtom(penTarget.environmentId))).toBe(false);
        // Routine writes and a signing-secret rotation reach owner phones with settings:write
        // (W2-B09); URL token rotation stays at the desktop (W1-A).
        expect(registry.get(rotateWebhookSecretPerm.permissionAtom(penTarget.environmentId))).toBe(
          true,
        );
        expect(registry.get(rotateWebhookPerm.permissionAtom(penTarget.environmentId))).toBe(false);
        expect(registry.get(storageCleanupPerm.permissionAtom(penTarget.environmentId))).toBe(false);
        expect(registry.get(previewFramesPerm.permissionAtom(penTarget.environmentId))).toBe(false);
        expect(registry.get(providerInstallPerm.permissionAtom(penTarget.environmentId))).toBe(false);
        expect(registry.get(acpPreparePerm.permissionAtom(penTarget.environmentId))).toBe(false);
        expect(registry.get(syncOpenCodexPerm.permissionAtom(penTarget.environmentId))).toBe(false);
        expect(registry.get(revertResolutionPerm.permissionAtom(penTarget.environmentId))).toBe(
          false,
        );
        expect(registry.get(createWorktreePerm.permissionAtom(penTarget.environmentId))).toBe(false);
        expect(registry.get(archiveBotPerm.permissionAtom(penTarget.environmentId))).toBe(true);
        expect(
          registry.get(
            dispatchCommandPerm.permissionAtom(penTarget.environmentId, {
              type: "checkpoint.rollback",
            }),
          ),
        ).toBe(false);
        expect(
          registry.get(
            dispatchCommandPerm.permissionAtom(penTarget.environmentId, {
              type: "thread.pull-request.link",
            }),
          ),
        ).toBe(false);
        expect(
          registry.get(
            dispatchCommandPerm.permissionAtom(penTarget.environmentId, {
              type: "thread.pull-request.unlink",
            }),
          ),
        ).toBe(false);
        expect(
          registry.get(
            dispatchCommandPerm.permissionAtom(penTarget.environmentId, {
              type: "thread.promote",
            }),
          ),
        ).toBe(false);
        expect(
          registry.get(
            dispatchCommandPerm.permissionAtom(penTarget.environmentId, {
              type: "message.dispatch",
            }),
          ),
        ).toBe(true);
        expect(
          (yield* dispatchCommandPerm
            .authorize(registry, penTarget.environmentId, { type: "checkpoint.rollback" })
            .pipe(Effect.flip))._tag,
        ).toBe("EnvironmentAuthorizationError");
        expect(
          (yield* dispatchCommandPerm
            .authorize(registry, penTarget.environmentId, { type: "thread.pull-request.link" })
            .pipe(Effect.flip))._tag,
        ).toBe("EnvironmentAuthorizationError");
        yield* dispatchCommandPerm.authorize(registry, penTarget.environmentId, {
          type: "message.dispatch",
        });
        expect(registry.get(stopCuaPerm.permissionAtom(penTarget.environmentId))).toBe(true);
        expect(
          reconcileGoat2PhoneScopes([
            AuthOrchestrationOperateScope,
            AuthProvidersManageScope,
            AuthAccessWriteScope,
            AuthEnvironmentMaintainScope,
            AuthSourceControlWriteScope,
            AuthSettingsWriteScope,
          ]),
        ).toEqual([
          AuthOrchestrationOperateScope,
          AuthSourceControlWriteScope,
          AuthSettingsWriteScope,
        ]);

        // Disconnect MUST immediately clear stale cached grants (no lingering Success value).
        yield* SubscriptionRef.set(transport, Option.none());
        let afterDisconnect: AsyncResult.AsyncResult<AuthSessionState, unknown>;
        for (;;) {
          const next = yield* Queue.take(results);
          if (next._tag === "Initial") {
            afterDisconnect = next;
            break;
          }
        }
        expect(afterDisconnect._tag).toBe("Initial");
        expect(registry.get(sessions.sessionStateValueAtom(penTarget.environmentId))).toBeNull();
        expect(sessionDeniesScope(afterDisconnect, AuthOrchestrationOperateScope)).toBe(false);
        expect(registry.get(stopCuaPerm.permissionAtom(penTarget.environmentId))).toBe(false);

        // Reconnect with narrowed scopes replaces grants cleanly.
        yield* SubscriptionRef.set(
          transport,
          Option.some({ ...rpcSession(), sessionState: Effect.succeed(narrowedState) }),
        );
        let reconnected: AsyncResult.AsyncResult<AuthSessionState, unknown>;
        for (;;) {
          const next = yield* Queue.take(results);
          if (!next.waiting && next._tag !== "Initial") {
            reconnected = next;
            break;
          }
        }
        expect(reconnected._tag).toBe("Success");
        expect(sessionDeniesScope(reconnected, AuthOrchestrationOperateScope)).toBe(true);
        expect(sessionDeniesScope(reconnected, AuthFilesystemReadScope)).toBe(true);
      }),
  );

  it.effect(
    "does not flash stale cached grants while a reconnected Pen session awaits phone_hello, and keeps same-session SWR revalidations flicker-free",
    () =>
      Effect.gen(function* () {
        const penTarget = new Goat2PenConnectionTarget({
          environmentId: EnvironmentId.make("pen-machine-reconnect-pending"),
          label: "Mac Studio",
          connectionId: "pen-reconnect",
          nodeId: "node-reconnect",
          noisePub: "pub-reconnect",
          relays: [],
          phoneKeyRef: "phone-key-reconnect",
        });
        const penPrepared: PreparedConnection = {
          environmentId: penTarget.environmentId,
          label: penTarget.label,
          httpBaseUrl: "http://pen.invalid",
          socketUrl: "ws://pen.invalid/ws",
          httpAuthorization: null,
          target: penTarget,
        };
        const broadState = {
          ...SESSION,
          ...authScopeResponse([AuthOrchestrationReadScope, AuthOrchestrationOperateScope]),
        } satisfies AuthSessionState;
        const narrowedState = {
          ...SESSION,
          ...authScopeResponse([AuthOrchestrationReadScope]),
        } satisfies AuthSessionState;
        const transport = yield* SubscriptionRef.make<Option.Option<RpcSession>>(
          Option.some({
            ...rpcSession(),
            sessionState: Effect.succeed(broadState),
          }),
        );
        const supervisor = EnvironmentSupervisor.EnvironmentSupervisor.of({
          target: penTarget,
          state: yield* SubscriptionRef.make(AVAILABLE_CONNECTION_STATE),
          session: transport,
          prepared: yield* SubscriptionRef.make(Option.some(penPrepared)),
          connect: Effect.void,
          disconnect: Effect.void,
          retryNow: Effect.void,
        } satisfies EnvironmentSupervisor.EnvironmentSupervisor["Service"]);
        const followStream: EnvironmentRegistry.EnvironmentRegistry["Service"]["followStream"] = (
          _environmentId,
          stream,
        ) => Stream.provideService(stream, EnvironmentSupervisor.EnvironmentSupervisor, supervisor);
        const runtime = Atom.runtime(
          Layer.mergeAll(
            Layer.succeed(
              EnvironmentRegistry.EnvironmentRegistry,
              EnvironmentRegistry.EnvironmentRegistry.of({
                followStream,
              } as unknown as EnvironmentRegistry.EnvironmentRegistry["Service"]),
            ),
            Layer.succeed(Clock.Clock, yield* Clock.Clock),
          ),
        );
        const registry = yield* Effect.acquireRelease(
          Effect.sync(AtomRegistry.make),
          (reg) => Effect.sync(() => reg.dispose()),
        );
        const sessions = createEnvironmentSessionAtoms(runtime);
        const atom = sessions.sessionStateAtom(penTarget.environmentId);
        const stopCuaPerm = createCommandPermissions(runtime, WS_METHODS.computerUseStopAll);
        const results = yield* Queue.unbounded<AsyncResult.AsyncResult<AuthSessionState, unknown>>();
        const unsubscribe = registry.subscribe(atom, (result) => Queue.offerUnsafe(results, result), {
          immediate: true,
        });
        yield* Effect.addFinalizer(() => Effect.sync(unsubscribe));

        const drainSettled = Effect.gen(function* () {
          for (;;) {
            const next = yield* Queue.take(results);
            if (!next.waiting && next._tag !== "Initial") {
              return next;
            }
          }
        });

        const firstSettled = yield* drainSettled;
        expect(firstSettled._tag).toBe("Success");
        expect(registry.get(stopCuaPerm.permissionAtom(penTarget.environmentId))).toBe(true);

        // Disconnect clears cached grants without falsely flagging scopes as denied.
        yield* SubscriptionRef.set(transport, Option.none());
        for (;;) {
          const next = yield* Queue.take(results);
          if (next._tag === "Initial") break;
        }
        expect(registry.get(stopCuaPerm.permissionAtom(penTarget.environmentId))).toBe(false);
        expect(registry.get(sessions.sessionStateValueAtom(penTarget.environmentId))).toBeNull();

        // Reconnect before `phone_hello` resolves: new session's sessionState is still pending!
        const nextHello = yield* Deferred.make<AuthSessionState>();
        let readsOnNewSession = 0;
        const refreshDeferred = yield* Deferred.make<AuthSessionState>();
        const newSession: RpcSession = {
          ...rpcSession(),
          sessionState: Effect.suspend(() => {
            readsOnNewSession += 1;
            return readsOnNewSession === 1
              ? Deferred.await(nextHello)
              : Deferred.await(refreshDeferred);
          }),
        };
        yield* SubscriptionRef.set(transport, Option.some(newSession));
        yield* Effect.yieldNow;

        // CRITICAL: must NOT flash s1's stale `broadState` while s2 awaits `phone_hello`!
        const pendingReconnect = registry.get(atom);
        expect(pendingReconnect._tag).toBe("Initial");
        expect(pendingReconnect.waiting).toBe(true);
        expect(registry.get(sessions.sessionStateValueAtom(penTarget.environmentId))).toBeNull();
        expect(sessionDeniesScope(pendingReconnect, AuthOrchestrationOperateScope)).toBe(false);
        expect(registry.get(stopCuaPerm.permissionAtom(penTarget.environmentId))).toBe(false);

        // Once s2's `phone_hello` resolves with broadState, grants become active.
        yield* Deferred.succeed(nextHello, broadState);
        const reconnectedSettled = yield* drainSettled;
        expect(reconnectedSettled._tag).toBe("Success");
        expect(registry.get(stopCuaPerm.permissionAtom(penTarget.environmentId))).toBe(true);

        // Same-session SWR revalidation must keep the existing grants (no flicker to Initial)
        // while awaiting refreshDeferred, then settle cleanly to narrowedState.
        registry.refresh(atom);
        yield* Effect.yieldNow;
        const refreshing = registry.get(atom);
        expect(refreshing._tag).toBe("Success");
        expect(refreshing.waiting).toBe(true);
        expect(registry.get(stopCuaPerm.permissionAtom(penTarget.environmentId))).toBe(true);

        yield* Deferred.succeed(refreshDeferred, narrowedState);
        const refreshedSettled = yield* drainSettled;
        expect(refreshedSettled._tag).toBe("Success");
        expect(sessionDeniesScope(refreshedSettled, AuthOrchestrationOperateScope)).toBe(true);
        expect(registry.get(stopCuaPerm.permissionAtom(penTarget.environmentId))).toBe(false);
      }),
  );
});
