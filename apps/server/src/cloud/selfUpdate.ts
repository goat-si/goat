import {
  ServerSelfUpdateError,
  type ServerSelfUpdateCapability,
  type ServerSelfUpdateInput,
  type ServerSelfUpdateProgressEvent,
  type ServerSelfUpdateProgressStage,
  type ServerSelfUpdateResult,
  type ThreadId,
  SERVER_UPDATE_BUSY_REASON,
} from "@goat/contracts";
import * as HostProcess from "@goat/shared/HostProcess";
import * as Cause from "effect/Cause";
import * as Config from "effect/Config";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as FileSystem from "effect/FileSystem";
import * as HashSet from "effect/HashSet";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as Queue from "effect/Queue";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";
import { HttpClient } from "effect/http";
import packageJson from "../../package.json" with { type: "json" };

import { CLI_RELEASE_BASE_URL_ENV } from "@goat/shared/cliRelease";

import * as ServerConfig from "../config.ts";
import * as DesktopAppUpdate from "../desktopUpdate/DesktopAppUpdate.ts";
import * as MaintenanceAudit from "../maintenance/MaintenanceAudit.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import * as ProcessRunner from "../processRunner.ts";
import * as RuntimeAdmission from "../runtimeAdmission.ts";
import { processStartIdentity, writeServiceUpdateHandoff } from "../serviceUpdateHandoff.ts";
import {
  ensurePinnedRuntimeInstalled,
  pinnedRuntimePaths,
  prunePinnedRuntimes,
} from "./pinnedRuntime.ts";
import * as ServiceLauncherClient from "./serviceLauncherClient.ts";
import * as SshRuntimeAutoUpdate from "./sshRuntimeAutoUpdate.ts";
import { bootServiceRuntimeReferences } from "./bootServiceRuntimeReferences.ts";
import { runStagedServicePreflight } from "./servicePreflight.ts";
import { isExactServiceVersion } from "./serviceProtocol.ts";

export { SERVER_UPDATE_BUSY_REASON };

export function resolveServerSelfUpdateCapability(input: {
  readonly desktopManaged: boolean;
  readonly launcherManaged: boolean;
}): ServerSelfUpdateCapability | null {
  if (input.desktopManaged) return "desktop-managed" as const;
  return input.launcherManaged ? ("boot-service" as const) : null;
}

export class ServerSelfUpdate extends Context.Service<
  ServerSelfUpdate,
  {
    readonly capability: ServerSelfUpdateCapability | null;
    readonly isUpdating: Effect.Effect<boolean>;
    readonly prepare: (targetVersion: string) => Effect.Effect<void, ServerSelfUpdateError>;
    readonly update: (
      input: ServerSelfUpdateInput,
      reportProgress?: (
        stage: ServerSelfUpdateProgressStage,
      ) => Effect.Effect<void, ServerSelfUpdateError>,
      onHandoffAccepted?: () => Effect.Effect<void>,
      actor?: MaintenanceAudit.MaintenanceActor,
    ) => Effect.Effect<ServerSelfUpdateResult, ServerSelfUpdateError>;
    readonly commitDesktopUpdate: (
      requestId: string,
      onHandoffAccepted?: () => Effect.Effect<void>,
    ) => Effect.Effect<never, ServerSelfUpdateError>;
  }
>()("goat/cloud/selfUpdate/ServerSelfUpdate") {}

export const withRunningThreadContinuation = Effect.fn(
  "cloud.server_self_update.withRunningThreadContinuation",
)(function* (input: {
  readonly mode: ServerConfig.RuntimeMode;
  readonly selfUpdate: ServerSelfUpdate["Service"];
  readonly prepare: Effect.Effect<ReadonlyArray<ThreadId>, ServerSelfUpdateError>;
  readonly clear: (
    threadIds: ReadonlyArray<ThreadId>,
  ) => Effect.Effect<void, ServerSelfUpdateError>;
}) {
  const desktopContinuationTokens = yield* Ref.make(HashSet.empty<string>());
  const clearOnError = <A>(
    effect: Effect.Effect<A, ServerSelfUpdateError>,
    threadIds: () => ReadonlyArray<ThreadId>,
    handoffAccepted: () => boolean,
  ): Effect.Effect<A, ServerSelfUpdateError> =>
    effect.pipe(
      Effect.catchCause((cause) =>
        (handoffAccepted() && Cause.hasInterruptsOnly(cause)
          ? Effect.void
          : input.clear(threadIds())
        ).pipe(Effect.andThen(Effect.failCause(cause))),
      ),
    );

  const update: ServerSelfUpdate["Service"]["update"] = (
    request,
    reportProgress = () => Effect.void,
    _onHandoffAccepted,
    actor,
  ) => {
    let prepared = false;
    let handoffAccepted = false;
    let continuationThreadIds: ReadonlyArray<ThreadId> = [];
    return clearOnError(
      input.selfUpdate
        .update(
          request,
          (stage) =>
            (request.continueRunningThreads === true &&
            input.mode !== "desktop" &&
            stage === "installing" &&
            !prepared
              ? input.prepare.pipe(
                  Effect.tap((threadIds) =>
                    Effect.sync(() => {
                      prepared = true;
                      continuationThreadIds = threadIds;
                    }),
                  ),
                  Effect.asVoid,
                )
              : Effect.void
            ).pipe(Effect.andThen(reportProgress(stage))),
          () =>
            Effect.sync(() => {
              handoffAccepted = true;
            }),
          actor,
        )
        .pipe(
          Effect.tap((result) => {
            if (
              result.method === "desktop-app" &&
              result.desktopUpdateToken !== undefined &&
              request.continueRunningThreads === true
            ) {
              return Ref.update(desktopContinuationTokens, HashSet.add(result.desktopUpdateToken));
            }
            return Effect.void;
          }),
        ),
      () => continuationThreadIds,
      () => handoffAccepted,
    );
  };

  return ServerSelfUpdate.of({
    ...input.selfUpdate,
    update,
    commitDesktopUpdate: Effect.fn("selfUpdate.commitDesktopUpdate")(function* (requestId) {
      const shouldContinue = yield* Ref.modify(desktopContinuationTokens, (tokens) => [
        HashSet.has(tokens, requestId),
        HashSet.remove(tokens, requestId),
      ]);
      let handoffAccepted = false;
      let continuationThreadIds: ReadonlyArray<ThreadId> = [];
      return yield* clearOnError(
        Effect.gen(function* () {
          continuationThreadIds = shouldContinue ? yield* input.prepare : [];
          return yield* input.selfUpdate.commitDesktopUpdate(requestId, () =>
            Effect.sync(() => {
              handoffAccepted = true;
            }),
          );
        }),
        () => continuationThreadIds,
        () => handoffAccepted,
      ).pipe(
        Effect.catchCause((cause) =>
          (shouldContinue && !handoffAccepted
            ? Ref.update(desktopContinuationTokens, HashSet.add(requestId))
            : Effect.void
          ).pipe(Effect.andThen(Effect.failCause(cause))),
        ),
      );
    }),
  });
});

/**
 * A server starting from the runtime its launcher settled on means runtimes left by earlier
 * updates can go. The boot service says so through its IPC context. The SSH launcher and the
 * install script's `goat` start this home's pinned runtime directly, without one.
 */
export const pruneRuntimesOnStart = Effect.fn("cloud.server_self_update.prune_on_start")(
  function* (input: { readonly baseDir: string; readonly managed: boolean }) {
    const fs = yield* FileSystem.FileSystem;
    const path = yield* Path.Path;
    const platform = yield* HostProcess.Platform;
    const executablePath = yield* HostProcess.ExecutablePath;
    const { entryPath } = pinnedRuntimePaths(path, input.baseDir, packageJson.version, platform);
    // The executable path is resolved, so it names the real path of a symlinked GOAT home.
    const realEntryPath = yield* fs.realPath(entryPath).pipe(Effect.orElseSucceed(() => entryPath));
    if (!input.managed && executablePath !== entryPath && executablePath !== realEntryPath) {
      return [];
    }
    const references = yield* bootServiceRuntimeReferences();
    if (references === undefined) return [];
    const removed = yield* prunePinnedRuntimes({
      baseDir: input.baseDir,
      keep: [packageJson.version],
      references,
    });
    if (removed.length > 0) {
      yield* Effect.logInfo("Removed unused GOAT runtimes.", { versions: removed });
    }
    return removed;
  },
);

export const make = Effect.fn("cloud.server_self_update.make")(function* (options?: {
  readonly launcherIdentity?: () => Promise<{ readonly pid: number; readonly start: string }>;
}) {
  const serverConfig = yield* ServerConfig.ServerConfig;
  const desktopAppUpdate = yield* DesktopAppUpdate.DesktopAppUpdate;
  const launcher = yield* ServiceLauncherClient.ServiceLauncherClient;
  const sshRuntime = yield* Effect.serviceOption(SshRuntimeAutoUpdate.SshRuntimeAutoUpdate);
  const runner = yield* ProcessRunner.ProcessRunner;
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const platform = yield* HostProcess.Platform;
  const arch = yield* HostProcess.Architecture;
  const httpClient = yield* HttpClient.HttpClient;
  const releaseBaseUrl = Option.getOrUndefined(
    yield* Config.String(CLI_RELEASE_BASE_URL_ENV).pipe(Config.option),
  );
  type InFlightState =
    | { readonly _tag: "Idle" }
    | {
        readonly _tag: "Preparing";
        readonly targetVersion: string;
        readonly deferred: Deferred.Deferred<void, ServerSelfUpdateError>;
      }
    | { readonly _tag: "Updating" };
  const inFlightState = yield* Ref.make<InFlightState>({ _tag: "Idle" });
  const audit = yield* MaintenanceAudit.MaintenanceAudit;
  const admission = yield* RuntimeAdmission.RuntimeAdmission;
  const projections = yield* ProjectionStore.ProjectionStoreV2;
  const random = yield* SecureRandom.SecureRandom;
  const requireIdle = Effect.gen(function* () {
    const activity = yield* projections
      .getServerActivity()
      .pipe(Effect.orElseSucceed(() => "busy" as const));
    if ((yield* admission.inFlight) !== 0 || activity !== "idle") {
      return yield* new ServerSelfUpdateError({
        reason: SERVER_UPDATE_BUSY_REASON,
      });
    }
  });

  yield* pruneRuntimesOnStart({ baseDir: serverConfig.baseDir, managed: launcher.managed }).pipe(
    Effect.forkScoped,
  );

  const capability: ServerSelfUpdateCapability | null =
    serverConfig.mode === "desktop" ? "desktop-managed" : launcher.managed ? "boot-service" : null;
  const failWith = (reason: string, cause?: unknown) =>
    cause === undefined
      ? new ServerSelfUpdateError({ reason })
      : new ServerSelfUpdateError({ reason, cause });

  const prepareRuntime = Effect.fn("cloud.server_self_update.prepare_runtime")(function* (
    targetVersion: string,
  ) {
    return yield* ensurePinnedRuntimeInstalled({
      baseDir: serverConfig.baseDir,
      version: targetVersion,
      fs,
      path,
      runner,
      httpClient,
      platform,
      arch,
      releaseBaseUrl,
      // A cached target runs unattended after activation, so its bytes must match the verified
      // install. Never for the running version, whose directory a mismatch would remove.
      verifyCachedInstall: targetVersion !== packageJson.version,
      validate: (runtime) =>
        runStagedServicePreflight({
          runner,
          runtime,
          targetVersion,
          databasePath: serverConfig.dbPath,
        }),
    }).pipe(
      Effect.mapError((error) => {
        if (error._tag === "PinnedRuntimePreflightBlockedError")
          return failWith(error.reason, error);
        const details = [
          error.httpStatus === undefined ? undefined : `HTTP ${error.httpStatus}`,
          error.downloadHost === undefined ? undefined : `from ${error.downloadHost}`,
        ]
          .filter((part) => part !== undefined)
          .join(" ");
        return failWith(
          `Could not prepare goat@${targetVersion} while ${error.step}${details ? ` (${details})` : ""}.`,
          error,
        );
      }),
    );
  });

  const canStageSshRuntime = Effect.gen(function* () {
    if (capability !== null || Option.isNone(sshRuntime) || !sshRuntime.value.supported) {
      return false;
    }
    return yield* sshRuntime.value.owned;
  });

  const prepare: ServerSelfUpdate["Service"]["prepare"] = (targetVersion) =>
    Effect.uninterruptibleMask((restore) =>
      Effect.gen(function* () {
        const sshStageable = capability === "boot-service" ? false : yield* canStageSshRuntime;
        if (
          (capability !== "boot-service" && !sshStageable) ||
          !isExactServiceVersion(targetVersion)
        ) {
          return yield* failWith(
            "Background preparation requires a launcher-managed server and an exact goat version.",
          );
        }
        type PrepareDecision =
          | {
              readonly _tag: "Start";
              readonly deferred: Deferred.Deferred<void, ServerSelfUpdateError>;
            }
          | {
              readonly _tag: "Join";
              readonly deferred: Deferred.Deferred<void, ServerSelfUpdateError>;
            }
          | { readonly _tag: "Busy" };
        const nextDeferred = yield* Deferred.make<void, ServerSelfUpdateError>();
        const decision = yield* Ref.modify(
          inFlightState,
          (state): readonly [PrepareDecision, InFlightState] => {
            if (state._tag === "Idle") {
              return [
                { _tag: "Start", deferred: nextDeferred },
                { _tag: "Preparing", targetVersion, deferred: nextDeferred },
              ];
            }
            if (state._tag === "Preparing" && state.targetVersion === targetVersion) {
              return [{ _tag: "Join", deferred: state.deferred }, state];
            }
            return [{ _tag: "Busy" }, state];
          },
        );
        if (decision._tag === "Busy") {
          return yield* failWith("A server update is already in progress.");
        }
        if (decision._tag === "Join") {
          return yield* restore(Deferred.await(decision.deferred));
        }
        const work =
          capability === "boot-service"
            ? prepareRuntime(targetVersion).pipe(Effect.asVoid)
            : Effect.gen(function* () {
                if (Option.isNone(sshRuntime)) {
                  return yield* failWith(
                    "Background preparation requires a launcher-managed server and an exact goat version.",
                  );
                }
                if (yield* sshRuntime.value.isUpdating) {
                  return yield* failWith("A server update is already in progress.");
                }
                yield* sshRuntime.value.prepare(targetVersion);
              });
        const settled = yield* restore(work).pipe(
          Effect.result,
          Effect.onExit((exit) =>
            Exit.isFailure(exit)
              ? Ref.set(inFlightState, { _tag: "Idle" }).pipe(
                  Effect.andThen(
                    Deferred.fail(
                      decision.deferred,
                      failWith("Background preparation was interrupted."),
                    ),
                  ),
                )
              : Effect.void,
          ),
        );
        yield* Ref.set(inFlightState, { _tag: "Idle" });
        if (settled._tag === "Success") {
          yield* Deferred.succeed(decision.deferred, undefined);
          return;
        }
        yield* Deferred.fail(decision.deferred, settled.failure);
        return yield* settled.failure;
      }),
    );

  const update: ServerSelfUpdate["Service"]["update"] = Effect.fn(
    "cloud.server_self_update.update",
  )(function* (
    input,
    reportProgress = () => Effect.void,
    onHandoffAccepted = () => Effect.void,
    actor = { kind: "internal" },
  ) {
    if (input.stageOnly === true) {
      const targetVersion = input.targetVersion.trim();
      yield* reportProgress("downloading");
      yield* prepare(targetVersion);
      return {
        targetVersion,
        method: capability === "boot-service" ? ("boot-service" as const) : ("respawn" as const),
      };
    }
    if (capability === "desktop-managed") {
      if (desktopAppUpdate.available) {
        return yield* desktopAppUpdate.run(reportProgress);
      }
      return yield* failWith(
        "This server is managed by the GOAT desktop app on its machine; update the desktop app to update it.",
      );
    }
    if (capability === null) {
      return yield* failWith(
        "Remote updates require the GOAT background service. Run `goat service install` on the server machine.",
      );
    }

    const targetVersion = input.targetVersion.trim();
    if (!isExactServiceVersion(targetVersion)) {
      return yield* failWith(`'${targetVersion}' is not an exact goat version.`);
    }
    const acquired = yield* Ref.modify(inFlightState, (state) =>
      state._tag === "Idle" ? [true, { _tag: "Updating" as const }] : [false, state],
    );
    if (!acquired) {
      return yield* failWith("A server update is already in progress.");
    }

    return yield* Effect.gen(function* () {
      if (input.confirmReplacement !== true) yield* requireIdle;
      yield* reportProgress("downloading");
      const paths = yield* prepareRuntime(targetVersion);

      const operationId = yield* random
        .uuidV4()
        .pipe(
          Effect.mapError((cause) => failWith("Could not allocate an update operation ID.", cause)),
        );
      const entry = {
        operationId,
        operation: "server-update" as const,
        actor,
        fromVersion: packageJson.version,
        targetVersion,
        mode: input.confirmReplacement === true ? ("confirmed" as const) : ("idle" as const),
      };
      let accepted = false;
      const launcherIdentity = yield* Effect.tryPromise({
        try:
          options?.launcherIdentity ??
          (async () => {
            const pid = process.ppid;
            return { pid, start: await processStartIdentity(pid, platform) };
          }),
        catch: (cause) => failWith("Could not identify the service launcher.", cause),
      }).pipe(
        Effect.tapError(() =>
          Effect.logWarning("Could not identify the service launcher for update handoff."),
        ),
        Effect.option,
      );
      const updateId = yield* Effect.uninterruptibleMask((restore) =>
        Effect.gen(function* () {
          yield* admission.beginDrain;
          return yield* Effect.gen(function* () {
            // Recheck after staging with admission closed so a new turn cannot race activation.
            if (input.confirmReplacement !== true) yield* requireIdle;
            yield* restore(reportProgress("installing"));
            yield* audit
              .append({ ...entry, outcome: "requested" })
              .pipe(
                Effect.mapError((cause) => failWith("Could not record the update request.", cause)),
              );
            return yield* launcher
              .requestUpdate({ targetVersion, dbPath: serverConfig.dbPath })
              .pipe(
                Effect.mapError((error) =>
                  failWith(
                    error._tag === "ServiceLauncherRejectedError"
                      ? error.reason
                      : "Could not ask the service launcher to activate the prepared update.",
                    error,
                  ),
                ),
                Effect.tap((updateId) => {
                  const marker = Option.isSome(launcherIdentity)
                    ? Effect.tryPromise({
                        try: () =>
                          writeServiceUpdateHandoff(
                            serverConfig.baseDir,
                            updateId,
                            launcherIdentity.value.pid,
                            launcherIdentity.value.start,
                          ),
                        catch: (cause) =>
                          failWith("Could not record the service update handoff.", cause),
                      }).pipe(
                        Effect.catch(() =>
                          Effect.logWarning("Could not record the service update handoff."),
                        ),
                      )
                    : Effect.void;
                  return marker.pipe(
                    Effect.andThen(
                      Effect.sync(() => {
                        accepted = true;
                      }),
                    ),
                    Effect.andThen(Effect.suspend(onHandoffAccepted)),
                  );
                }),
                Effect.tap((updateId) =>
                  audit
                    .append({ ...entry, updateId, outcome: "accepted" })
                    .pipe(Effect.ignore({ log: true })),
                ),
                Effect.onError(() =>
                  audit.append({ ...entry, outcome: "failed" }).pipe(Effect.ignore({ log: true })),
                ),
              );
          }).pipe(
            Effect.ensuring(Effect.suspend(() => (accepted ? Effect.void : admission.resume))),
          );
        }),
      );

      yield* Effect.logInfo("Server update prepared; handing off to the service launcher.", {
        updateId,
        targetVersion,
        runtimePath: paths.entryPath,
      });
      return { targetVersion, method: "boot-service" as const, updateId };
    }).pipe(Effect.onError(() => Ref.set(inFlightState, { _tag: "Idle" })));
  });

  return ServerSelfUpdate.of({
    capability,
    isUpdating: Ref.get(inFlightState).pipe(Effect.map((state) => state._tag !== "Idle")),
    prepare,
    update,
    commitDesktopUpdate: Effect.fn("ServerSelfUpdate.commitDesktopUpdate")(
      function (requestId, onHandoffAccepted) {
        return desktopAppUpdate.commit(requestId, onHandoffAccepted);
      },
    ),
  });
});

export const layer = Layer.effect(ServerSelfUpdate, make()).pipe(
  Layer.provide(ProcessRunner.layer),
  Layer.provide(MaintenanceAudit.layer),
);

export const runUpdateProgressProducer = Effect.fn("cloud.server_self_update.progress_producer")(
  function* (
    queue: Queue.Enqueue<ServerSelfUpdateProgressEvent, ServerSelfUpdateError | Cause.Done>,
    selfUpdate: ServerSelfUpdate["Service"],
    input: ServerSelfUpdateInput,
    actor?: MaintenanceAudit.MaintenanceActor,
  ) {
    const offer = (event: ServerSelfUpdateProgressEvent) =>
      Queue.offer(queue, event).pipe(Effect.ignore);
    return yield* Effect.suspend(() =>
      selfUpdate.update(input, (stage) => offer({ type: "progress", stage }), undefined, actor),
    ).pipe(
      Effect.flatMap((result) => offer({ type: "complete", result })),
      Effect.catchTags({
        ServerSelfUpdateError: (error) => Queue.fail(queue, error).pipe(Effect.ignore),
      }),
    );
  },
  (effect, queue) =>
    effect.pipe(
      Effect.onExit((exit) =>
        Exit.isFailure(exit)
          ? Queue.fail(
              queue,
              new ServerSelfUpdateError({
                reason:
                  "The update progress producer exited unexpectedly. Check update status before retrying.",
              }),
            ).pipe(Effect.ignore)
          : Effect.void,
      ),
      Effect.ensuring(Queue.end(queue).pipe(Effect.ignore)),
      Effect.catchCause(() =>
        Effect.logWarning("Server update progress producer exited unexpectedly"),
      ),
    ),
);

// The update outlives client sockets; progress offers to a closed queue are ignored.
export const updateProgressStream = (
  selfUpdate: ServerSelfUpdate["Service"],
  input: ServerSelfUpdateInput,
  actor?: MaintenanceAudit.MaintenanceActor,
) =>
  Stream.callback<ServerSelfUpdateProgressEvent, ServerSelfUpdateError>((queue) =>
    runUpdateProgressProducer(queue, selfUpdate, input, actor).pipe(Effect.forkDetach),
  );
