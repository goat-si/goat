import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { expect, it } from "@effect/vitest";
import {
  ServerSelfUpdateError,
  ServerSelfUpdateProgressEvent,
  type ServerSelfUpdateResult,
  ThreadId,
} from "@goat/contracts";
import * as HostProcess from "@goat/shared/HostProcess";
import * as Cause from "effect/Cause";
import * as Deferred from "effect/Deferred";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";
import { HttpClient, HttpClientRequest, HttpClientResponse } from "effect/http";
import * as ChildProcessSpawner from "effect/process/ChildProcessSpawner";

import * as ServerConfig from "../config.ts";
import * as DesktopAppUpdate from "../desktopUpdate/DesktopAppUpdate.ts";
import * as MaintenanceAudit from "../maintenance/MaintenanceAudit.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import * as ProcessRunner from "../processRunner.ts";
import * as RuntimeAdmission from "../runtimeAdmission.ts";
import * as ServerSelfUpdate from "./selfUpdate.ts";
import * as ServiceLauncherClient from "./serviceLauncherClient.ts";
import * as SshRuntimeAutoUpdate from "./sshRuntimeAutoUpdate.ts";
import { SERVICE_LAUNCHER_PROTOCOL } from "./serviceProtocol.ts";

const encodeUpdateError = Schema.encodeSync(ServerSelfUpdateError);
const decodeUpdateError = Schema.decodeUnknownSync(ServerSelfUpdateError);
const encodeProgressEvent = Schema.encodeSync(ServerSelfUpdateProgressEvent);
const decodeProgressEvent = Schema.decodeUnknownSync(ServerSelfUpdateProgressEvent);

interface HarnessOptions {
  readonly activity?: () => "idle" | "busy";
  readonly mode?: "web" | "desktop";
  readonly managed?: boolean;
  readonly preflight?: "ready" | "blocked";
  readonly preflightDuration?: Duration.Input;
  readonly preflightStarted?: Deferred.Deferred<void>;
  readonly beforeDownload?: Effect.Effect<void>;
  readonly corruptChecksum?: boolean;
  readonly httpClient?: HttpClient.HttpClient;
  readonly requestUpdate?: ServiceLauncherClient.ServiceLauncherClient["Service"]["requestUpdate"];
  readonly desktopAppUpdate?: DesktopAppUpdate.DesktopAppUpdate["Service"];
  readonly sshRuntime?: SshRuntimeAutoUpdate.SshRuntimeAutoUpdate["Service"];
}

const FAKE_LAUNCHER_PID = 4242;
const FAKE_LAUNCHER_START = "fixture-launcher-start";
const archiveBytes = new TextEncoder().encode("not really a tarball");
const releaseHttpClient = (
  order: string[],
  beforeDownload?: Effect.Effect<void>,
  corruptChecksum = false,
) =>
  HttpClient.make((request) =>
    Effect.gen(function* () {
      if (request.url.endsWith("/SHA256SUMS")) {
        const digest = yield* Effect.promise(() => crypto.subtle.digest("SHA-256", archiveBytes));
        const hex = Array.from(new Uint8Array(digest), (byte) =>
          byte.toString(16).padStart(2, "0"),
        ).join("");
        return HttpClientResponse.fromWeb(
          request,
          new Response(`${corruptChecksum ? "0".repeat(64) : hex}  goat-1.1.0-linux-x64.tar.gz\n`),
        );
      }
      if (beforeDownload) yield* beforeDownload;
      order.push("download");
      return HttpClientResponse.fromWeb(request, new Response(archiveBytes));
    }),
  );

const makeHarness = Effect.fn("test.make_self_update_harness")(function* (
  options: HarnessOptions = {},
) {
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const baseDir = yield* fs.makeTempDirectoryScoped({ prefix: "goat-self-update-test-" });
  const order: string[] = [];
  const runner = ProcessRunner.ProcessRunner.of({
    run: (input) =>
      Effect.gen(function* () {
        if (input.command === "busctl")
          return {
            stdout: "",
            stderr: "",
            code: ChildProcessSpawner.ExitCode(1),
            timedOut: false,
            stdoutTruncated: false,
            stderrTruncated: false,
            stdoutInvalidUtf8: false,
            stderrInvalidUtf8: false,
          };
        if (input.command === "tar") {
          order.push("extract");
          const stagingDir = input.args[input.args.indexOf("-C") + 1];
          if (stagingDir === undefined) return yield* Effect.die("missing tar target");
          yield* fs
            .writeFileString(path.join(stagingDir, "goat"), "#!/bin/sh\n")
            .pipe(Effect.orDie);
          return {
            stdout: "",
            stderr: "",
            code: ChildProcessSpawner.ExitCode(0),
            timedOut: false,
            stdoutTruncated: false,
            stderrTruncated: false,
            stdoutInvalidUtf8: false,
            stderrInvalidUtf8: false,
          };
        }
        if (options.preflightStarted) yield* Deferred.succeed(options.preflightStarted, undefined);
        if (options.preflightDuration !== undefined) {
          // Like the real runner, fail once the caller's timeout elapses.
          const timeout = Duration.fromInputUnsafe(input.timeout ?? "60 seconds");
          const finished = yield* Effect.sleep(options.preflightDuration).pipe(
            Effect.timeoutOption(timeout),
          );
          if (finished._tag === "None") {
            return yield* new ProcessRunner.ProcessTimeoutError({
              command: input.command,
              argumentCount: input.args.length,
              timeoutMs: Duration.toMillis(timeout),
            });
          }
        }
        order.push("preflight");
        const result =
          options.preflight === "blocked"
            ? { status: "blocked", version: "1.1.0", reason: "local update required" }
            : {
                status: "ready",
                version: "1.1.0",
                launcherProtocol: SERVICE_LAUNCHER_PROTOCOL,
              };
        return {
          stdout: JSON.stringify(result),
          stderr: "",
          code: ChildProcessSpawner.ExitCode(0),
          timedOut: false,
          stdoutTruncated: false,
          stderrTruncated: false,
          stdoutInvalidUtf8: false,
          stderrInvalidUtf8: false,
        };
      }),
  });
  const launcher = ServiceLauncherClient.ServiceLauncherClient.of({
    managed: options.managed ?? true,
    requestUpdate:
      options.requestUpdate ??
      (() =>
        Effect.sync(() => {
          order.push("accept");
          return "launcher-id";
        })),
    prepareTrial: Effect.undefined,
  });
  const config = yield* ServerConfig.ServerConfig.pipe(
    Effect.provide(ServerConfig.layerTest(process.cwd(), baseDir)),
  );
  const admission = yield* RuntimeAdmission.RuntimeAdmission.pipe(
    Effect.provide(RuntimeAdmission.layer),
  );
  const audit = yield* MaintenanceAudit.MaintenanceAudit.pipe(
    Effect.provide(MaintenanceAudit.layer),
    Effect.provideService(ServerConfig.ServerConfig, config),
  );
  const selfUpdate = yield* ServerSelfUpdate.make({
    launcherIdentity: () => Promise.resolve({ pid: FAKE_LAUNCHER_PID, start: FAKE_LAUNCHER_START }),
  }).pipe(
    Effect.provideService(RuntimeAdmission.RuntimeAdmission, admission),
    Effect.provideService(MaintenanceAudit.MaintenanceAudit, audit),
    Effect.provide(
      Layer.mock(ProjectionStore.ProjectionStoreV2)({
        getServerActivity: () => Effect.sync(() => options.activity?.() ?? "idle"),
      }),
    ),
    Effect.provideService(ProcessRunner.ProcessRunner, runner),
    Effect.provideService(ServiceLauncherClient.ServiceLauncherClient, launcher),
    Effect.provideService(
      DesktopAppUpdate.DesktopAppUpdate,
      options.desktopAppUpdate ?? {
        available: false,
        run: () => Effect.die("unexpected desktop app update run"),
      },
    ),
    Effect.provideService(
      HttpClient.HttpClient,
      options.httpClient ??
        releaseHttpClient(order, options.beforeDownload, options.corruptChecksum),
    ),
    Effect.provideService(HostProcess.Platform, "linux"),
    Effect.provideService(HostProcess.Architecture, "x64"),
    Effect.provide(ServerConfig.layer({ ...config, mode: options.mode ?? "web" })),
    options.sshRuntime === undefined
      ? (effect) => effect
      : Effect.provideService(SshRuntimeAutoUpdate.SshRuntimeAutoUpdate, options.sshRuntime),
  );
  return {
    selfUpdate,
    order,
    admission,
    journal: path.join(config.stateDir, "maintenance-audit.jsonl"),
  };
});

const makeProgressHarness = Effect.fn("test.make_update_progress_harness")(function* (
  update: ServerSelfUpdate.ServerSelfUpdate["Service"]["update"],
) {
  const queue = yield* Queue.unbounded<
    ServerSelfUpdateProgressEvent,
    ServerSelfUpdateError | Cause.Done
  >();
  const selfUpdate = ServerSelfUpdate.ServerSelfUpdate.of({
    capability: "boot-service",
    isUpdating: Effect.succeed(false),
    prepare: () => Effect.void,
    update,
    commitDesktopUpdate: () => Effect.never,
  });
  const run = Effect.suspend(() =>
    ServerSelfUpdate.runUpdateProgressProducer(queue, selfUpdate, { targetVersion: "1.1.0" }),
  );
  return { queue, run };
});

const expectProgressFailure = Effect.fn("test.expect_update_progress_failure")(function* (
  queue: Queue.Queue<ServerSelfUpdateProgressEvent, ServerSelfUpdateError | Cause.Done>,
) {
  expect(yield* Queue.offer(queue, { type: "progress", stage: "downloading" })).toBe(false);
  const exit = yield* Queue.collect(queue).pipe(Effect.exit);
  expect(Exit.isFailure(exit)).toBe(true);
  if (Exit.isSuccess(exit)) return yield* Effect.die("Expected update progress failure");
  expect(Cause.hasFails(exit.cause)).toBe(true);
  expect(Cause.hasDies(exit.cause)).toBe(false);
  expect(Cause.hasInterrupts(exit.cause)).toBe(false);
  return yield* Effect.failCause(exit.cause).pipe(Effect.flip);
});

it.effect.each(["before progress", "after progress", "synchronous throw"] as const)(
  "closes update progress with the existing error on a producer defect: %s",
  (scenario) =>
    Effect.gen(function* () {
      let starts = 0;
      const h = yield* makeProgressHarness((_input, reportProgress = () => Effect.void) => {
        starts += 1;
        const defect = new Error("synthetic private path /fixture/secret and credential");
        if (scenario === "synchronous throw") throw defect;
        return (scenario === "after progress" ? reportProgress("downloading") : Effect.void).pipe(
          Effect.andThen(Effect.die(defect)),
        );
      });
      yield* h.run.pipe(Effect.exit);
      expect(yield* Queue.offer(h.queue, { type: "progress", stage: "installing" })).toBe(false);
      if (scenario === "after progress") {
        expect(yield* Queue.take(h.queue)).toEqual({ type: "progress", stage: "downloading" });
      }
      const error = yield* expectProgressFailure(h.queue);
      expect(error.reason).toBe(
        "The update progress producer exited unexpectedly. Check update status before retrying.",
      );
      expect(error.cause).toBeUndefined();
      const encoded = encodeUpdateError(error);
      expect(decodeUpdateError(encoded).reason).toBe(error.reason);
      expect(JSON.stringify(encoded)).not.toContain("/fixture/secret");
      expect(starts).toBe(1);
    }),
);

it.effect("closes update progress when the held producer is interrupted", () =>
  Effect.gen(function* () {
    const entered = yield* Deferred.make<void>();
    const release = yield* Deferred.make<ServerSelfUpdateResult>();
    const h = yield* makeProgressHarness(() =>
      Deferred.succeed(entered, undefined).pipe(Effect.andThen(Deferred.await(release))),
    );
    const producer = yield* Effect.forkChild(h.run);
    yield* Deferred.await(entered);
    yield* Fiber.interrupt(producer);
    const error = yield* expectProgressFailure(h.queue);
    expect(error.reason).toBe(
      "The update progress producer exited unexpectedly. Check update status before retrying.",
    );
    expect(error.cause).toBeUndefined();
  }),
);

it.effect("closes update progress with the original typed error", () =>
  Effect.gen(function* () {
    const original = new ServerSelfUpdateError({ reason: "synthetic launcher rejection" });
    const h = yield* makeProgressHarness(() => Effect.fail(original));
    yield* h.run;
    expect(yield* expectProgressFailure(h.queue)).toBe(original);
  }),
);

it.effect.each([
  { targetVersion: "1.1.0", method: "boot-service", updateId: "synthetic-update-id" },
  { targetVersion: "1.1.0", method: "desktop-app", desktopUpdateToken: "synthetic-desktop-token" },
] satisfies ServerSelfUpdateResult[])(
  "closes update progress after exactly one complete event for $method",
  (result) =>
    Effect.gen(function* () {
      const h = yield* makeProgressHarness((_input, reportProgress = () => Effect.void) =>
        reportProgress("downloading").pipe(
          Effect.andThen(reportProgress("installing")),
          Effect.as(result),
        ),
      );
      yield* h.run;
      expect(yield* Queue.offer(h.queue, { type: "progress", stage: "downloading" })).toBe(false);
      const events = yield* Queue.collect(h.queue);
      expect(events).toEqual([
        { type: "progress", stage: "downloading" },
        { type: "progress", stage: "installing" },
        { type: "complete", result },
      ]);
      for (const event of events) {
        const encoded = encodeProgressEvent(event);
        expect(decodeProgressEvent(encoded)).toEqual(event);
      }
    }),
);

it.layer(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer))("server self update", (it) => {
  it.effect("records the launcher identity before completing an accepted handoff", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const h = yield* makeHarness();
      const baseDir = path.dirname(path.dirname(h.journal));
      const marker = path.join(baseDir, "runtime", "service-update-handoff.json");
      let value: unknown;
      const result = yield* h.selfUpdate.update({ targetVersion: "1.1.0" }, undefined, () =>
        fs.readFileString(marker).pipe(
          Effect.orDie,
          Effect.map((contents) => {
            value = JSON.parse(contents);
          }),
        ),
      );
      expect(value).toMatchObject({ generation: result.updateId, launcherPid: FAKE_LAUNCHER_PID });
    }),
  );
  it.effect("continues the accepted handoff if the marker cannot be written", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const h = yield* makeHarness();
      const baseDir = path.dirname(path.dirname(h.journal));
      const next = path.join(baseDir, "runtime", `service-update-handoff.json.${process.pid}.next`);
      yield* fs.makeDirectory(next, { recursive: true });
      let handoffCalled = false;
      const result = yield* h.selfUpdate.update({ targetVersion: "1.1.0" }, undefined, () =>
        Effect.sync(() => {
          handoffCalled = true;
        }),
      );
      expect(result.updateId).toBe("launcher-id");
      expect(handoffCalled).toBe(true);
    }),
  );
  it.effect.each([
    { asset: "checksums", status: 504 },
    { asset: "archive", status: 503 },
    { asset: "checksums", status: 403 },
  ])("reports an HTTP $status downloading $asset and allows retry", ({ asset, status }) =>
    Effect.gen(function* () {
      let failDownload = true;
      const downloadFailed = yield* Deferred.make<void>();
      const { selfUpdate, order } = yield* makeHarness({
        httpClient: releaseHttpClient([]).pipe(
          HttpClient.transform((response, request) => {
            if (!failDownload || request.url.endsWith("/SHA256SUMS") !== (asset === "checksums"))
              return response;
            Deferred.doneUnsafe(downloadFailed, Effect.void);
            return Effect.succeed(
              HttpClientResponse.fromWeb(
                HttpClientRequest.get("https://user:password@cdn.example/private?token=secret"),
                new Response("private response body", { status }),
              ),
            );
          }),
        ),
      });
      const failing = yield* selfUpdate
        .update({ targetVersion: "1.1.0" })
        .pipe(Effect.flip, Effect.forkScoped);
      yield* Deferred.await(downloadFailed);
      yield* TestClock.adjust("14 seconds");
      const error = yield* Fiber.join(failing);
      expect(error.reason).toBe(
        `Could not prepare goat@1.1.0 while downloading the GOAT release ${asset} (HTTP ${status} from cdn.example).`,
      );
      expect(order).toEqual([]);
      failDownload = false;
      expect((yield* selfUpdate.update({ targetVersion: "1.1.0" })).updateId).toBe("launcher-id");
    }),
  );
  it.effect(
    "prepares with checksum and preflight while busy, then reuses the download after idle refusal",
    () =>
      Effect.gen(function* () {
        let busy = true;
        const h = yield* makeHarness({ activity: () => (busy ? "busy" : "idle") });
        yield* h.selfUpdate.prepare("1.1.0");
        expect(h.order).toEqual(["download", "extract", "preflight"]);
        expect(yield* h.selfUpdate.isUpdating).toBe(false);
        const error = yield* h.selfUpdate.update({ targetVersion: "1.1.0" }).pipe(Effect.flip);
        expect(error.reason).toBe(ServerSelfUpdate.SERVER_UPDATE_BUSY_REASON);
        expect(h.order).toEqual(["download", "extract", "preflight"]);
        busy = false;
        yield* h.selfUpdate.update({ targetVersion: "1.1.0" });
        expect(h.order).toEqual(["download", "extract", "preflight", "preflight", "accept"]);
      }),
  );

  it.effect(
    "stages a boot-service update while busy without draining or requesting a restart",
    () =>
      Effect.gen(function* () {
        const h = yield* makeHarness({ activity: () => "busy" });
        const staged = yield* h.selfUpdate.update({ targetVersion: "1.1.0", stageOnly: true });
        expect(staged).toEqual({ targetVersion: "1.1.0", method: "boot-service" });
        expect(h.order).toEqual(["download", "extract", "preflight"]);
        expect(yield* h.selfUpdate.isUpdating).toBe(false);
      }),
  );

  it.effect(
    "stages an owned SSH-managed runtime via SshRuntimeAutoUpdate.prepare and coalesces concurrent same-version prepares",
    () =>
      Effect.gen(function* () {
        const entered = yield* Deferred.make<void>();
        const release = yield* Deferred.make<void>();
        const preparedVersions: string[] = [];
        const h = yield* makeHarness({
          managed: false,
          sshRuntime: SshRuntimeAutoUpdate.SshRuntimeAutoUpdate.of({
            supported: true,
            owned: Effect.succeed(true),
            replacedInto: Effect.undefined,
            isUpdating: Effect.succeed(false),
            failedTarget: Effect.undefined,
            prepare: (targetVersion) =>
              Effect.sync(() => {
                preparedVersions.push(targetVersion);
              }).pipe(
                Effect.andThen(Deferred.succeed(entered, undefined)),
                Effect.andThen(Deferred.await(release)),
              ),
            activate: () => Effect.die("unexpected activate"),
            clearPending: Effect.void,
            admitDrain: () => Effect.succeed(true),
          }),
        });

        const first = yield* Effect.forkChild(
          h.selfUpdate.update({ targetVersion: "1.1.0", stageOnly: true }),
          { startImmediately: true },
        );
        yield* Deferred.await(entered);
        expect(yield* h.selfUpdate.isUpdating).toBe(true);

        const second = yield* Effect.forkChild(
          h.selfUpdate.update({ targetVersion: "1.1.0", stageOnly: true }),
          { startImmediately: true },
        );
        expect(
          (yield* h.selfUpdate
            .update({ targetVersion: "1.2.0", stageOnly: true })
            .pipe(Effect.flip)).reason,
        ).toContain("already in progress");

        yield* Deferred.succeed(release, undefined);
        expect(yield* Fiber.join(first)).toEqual({ targetVersion: "1.1.0", method: "respawn" });
        expect(yield* Fiber.join(second)).toEqual({ targetVersion: "1.1.0", method: "respawn" });
        expect(preparedVersions).toEqual(["1.1.0"]);
        expect(yield* h.selfUpdate.isUpdating).toBe(false);
      }),
  );

  it.effect.each([
    { label: "unsupported", supported: false, owned: true, version: "1.1.0" },
    { label: "not owned", supported: true, owned: false, version: "1.1.0" },
    { label: "non-exact version", supported: true, owned: true, version: "latest" },
  ])("refuses stage-only on an SSH runtime when $label", ({ supported, owned, version }) =>
    Effect.gen(function* () {
      let called = false;
      const h = yield* makeHarness({
        managed: false,
        sshRuntime: SshRuntimeAutoUpdate.SshRuntimeAutoUpdate.of({
          supported,
          owned: Effect.succeed(owned),
          replacedInto: Effect.undefined,
          isUpdating: Effect.succeed(false),
          failedTarget: Effect.undefined,
          prepare: () =>
            Effect.sync(() => {
              called = true;
            }),
          activate: () => Effect.die("unexpected activate"),
          clearPending: Effect.void,
          admitDrain: () => Effect.succeed(true),
        }),
      });
      const error = yield* h.selfUpdate
        .update({ targetVersion: version, stageOnly: true })
        .pipe(Effect.flip);
      expect(error.reason).toContain("Background preparation requires a launcher-managed server");
      expect(called).toBe(false);
    }),
  );

  it.effect("refuses stage-only for a desktop-managed back end without preparing the app", () =>
    Effect.gen(function* () {
      const h = yield* makeHarness({ mode: "desktop" });
      const failure = yield* h.selfUpdate
        .update({
          targetVersion: "1.1.0",
          stageOnly: true,
        })
        .pipe(Effect.flip);
      expect(failure.reason).toContain("Background preparation requires a launcher-managed server");
      expect(h.order).toEqual([]);
    }),
  );

  it.effect("background preparation refuses a checksum mismatch before preflight or handoff", () =>
    Effect.gen(function* () {
      const h = yield* makeHarness({ corruptChecksum: true });
      yield* h.selfUpdate.prepare("1.1.0").pipe(Effect.flip);
      expect(h.order).toEqual(["download"]);
      expect(yield* h.selfUpdate.isUpdating).toBe(false);
    }),
  );

  it.effect("background preparation refuses a blocked preflight", () =>
    Effect.gen(function* () {
      const h = yield* makeHarness({ preflight: "blocked" });
      const error = yield* h.selfUpdate.prepare("1.1.0").pipe(Effect.flip);
      expect(error.reason).toBe("local update required");
      expect(h.order).toEqual(["download", "extract", "preflight"]);
    }),
  );

  it.effect("background preparation and manual activation share one in-flight guard", () =>
    Effect.gen(function* () {
      const entered = yield* Deferred.make<void>();
      const release = yield* Deferred.make<void>();
      const h = yield* makeHarness({
        beforeDownload: Deferred.succeed(entered, undefined).pipe(
          Effect.andThen(Deferred.await(release)),
        ),
      });
      const fiber = yield* Effect.forkChild(h.selfUpdate.prepare("1.1.0"));
      yield* Deferred.await(entered);
      expect(yield* h.selfUpdate.isUpdating).toBe(true);
      expect(
        (yield* h.selfUpdate.update({ targetVersion: "1.1.0" }).pipe(Effect.flip)).reason,
      ).toContain("already in progress");
      expect((yield* h.selfUpdate.prepare("1.1.1").pipe(Effect.flip)).reason).toContain(
        "already in progress",
      );
      yield* Deferred.succeed(release, undefined);
      yield* Fiber.join(fiber);
      expect(yield* h.selfUpdate.isUpdating).toBe(false);
    }),
  );

  it.effect("interrupted background preparation releases the shared in-flight guard", () =>
    Effect.gen(function* () {
      const entered = yield* Deferred.make<void>();
      const h = yield* makeHarness({
        beforeDownload: Deferred.succeed(entered, undefined).pipe(Effect.andThen(Effect.never)),
      });
      const fiber = yield* Effect.forkChild(h.selfUpdate.prepare("1.1.0"));
      yield* Deferred.await(entered);
      yield* Fiber.interrupt(fiber);
      expect(yield* h.selfUpdate.isUpdating).toBe(false);
      yield* h.admission.admit(Effect.void);
    }),
  );

  it.effect(
    "refuses a busy unconfirmed service without downloading or contacting the launcher",
    () =>
      Effect.gen(function* () {
        const { selfUpdate, order, admission } = yield* makeHarness({ activity: () => "busy" });
        const error = yield* selfUpdate
          .update({ targetVersion: "1.1.0", continueRunningThreads: true })
          .pipe(Effect.flip);
        expect(error.reason).toContain("running threads");
        expect(order).toEqual([]);
        yield* admission.admit(Effect.void);
      }),
  );

  it.effect("records the confirmed requester durably before launcher handoff", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      let journal = "";
      const harness = yield* makeHarness({
        activity: () => "busy",
        requestUpdate: () =>
          Effect.gen(function* () {
            const lines = (yield* fs.readFileString(journal).pipe(Effect.orDie))
              .trim()
              .split("\n")
              .map((line) => JSON.parse(line));
            expect(lines).toHaveLength(1);
            expect(lines[0]).toMatchObject({
              operation: "server-update",
              actor: { kind: "browser-session", sessionId: "requester" },
              targetVersion: "1.1.0",
              mode: "confirmed",
              outcome: "requested",
            });
            return "launcher-id";
          }),
      });
      journal = harness.journal;
      yield* harness.selfUpdate.update(
        { targetVersion: "1.1.0", confirmReplacement: true },
        undefined,
        undefined,
        { kind: "browser-session", sessionId: "requester" },
      );
      const lines = (yield* fs.readFileString(journal).pipe(Effect.orDie))
        .trim()
        .split("\n")
        .map((line) => JSON.parse(line));
      expect(lines[1]).toMatchObject({
        operationId: lines[0].operationId,
        updateId: "launcher-id",
        outcome: "accepted",
      });
      expect(yield* harness.admission.admit(Effect.void).pipe(Effect.flip)).toMatchObject({
        _tag: "ServerDrainingError",
      });
    }),
  );

  it.effect("rechecks activity after staging and reopens admission on refusal", () =>
    Effect.gen(function* () {
      let activity: "idle" | "busy" = "idle";
      const { selfUpdate, order, admission } = yield* makeHarness({
        activity: () => activity,
        beforeDownload: Effect.sync(() => {
          activity = "busy";
        }),
      });
      expect(
        (yield* selfUpdate.update({ targetVersion: "1.1.0" }).pipe(Effect.flip)).reason,
      ).toContain("running threads");
      expect(order).toEqual(["download", "extract", "preflight"]);
      yield* admission.admit(Effect.void);
    }),
  );

  it.effect("refuses handoff when the journal cannot be written and reopens admission", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const { selfUpdate, journal, admission, order } = yield* makeHarness();
      yield* fs.makeDirectory(journal, { recursive: true });
      const error = yield* selfUpdate.update({ targetVersion: "1.1.0" }).pipe(Effect.flip);
      expect(error.reason).toBe("Could not record the update request.");
      expect(order).toEqual(["download", "extract", "preflight"]);
      yield* admission.admit(Effect.void);
    }),
  );

  it.effect("idle projections do not bypass an admitted dispatch", () =>
    Effect.gen(function* () {
      const { selfUpdate, admission, order } = yield* makeHarness();
      const error = yield* admission.admit(
        selfUpdate.update({ targetVersion: "1.1.0" }).pipe(Effect.flip),
      );
      expect(error.reason).toContain("running threads");
      expect(order).toEqual([]);
    }),
  );

  it.effect("marks running threads at the boot-service handoff", () =>
    Effect.gen(function* () {
      const events: string[] = [];
      const selfUpdate = yield* ServerSelfUpdate.withRunningThreadContinuation({
        mode: "web",
        selfUpdate: {
          capability: "boot-service",
          isUpdating: Effect.succeed(false),
          prepare: () => Effect.void,
          update: (_input, reportProgress = () => Effect.void) =>
            reportProgress("downloading").pipe(
              Effect.andThen(reportProgress("installing")),
              Effect.as({
                targetVersion: "1.1.0",
                method: "boot-service" as const,
                updateId: "update-id",
              }),
            ),
          commitDesktopUpdate: () => Effect.never,
        },
        prepare: Effect.sync(() => {
          events.push("prepare");
          return [ThreadId.make("thread-running")];
        }),
        clear: () => Effect.sync(() => void events.push("clear")),
      });

      yield* selfUpdate.update({ targetVersion: "1.1.0", continueRunningThreads: true }, (stage) =>
        Effect.sync(() => void events.push(stage)),
      );

      expect(events).toEqual(["downloading", "prepare", "installing"]);
    }),
  );

  it.effect("marks desktop threads only when the prepared update commits", () =>
    Effect.gen(function* () {
      const threadId = ThreadId.make("thread-running-desktop");
      const events: string[] = [];
      const commitError = new ServerSelfUpdateError({ reason: "install failed" });
      const selfUpdate = yield* ServerSelfUpdate.withRunningThreadContinuation({
        mode: "desktop",
        selfUpdate: {
          capability: "boot-service",
          isUpdating: Effect.succeed(false),
          prepare: () => Effect.void,
          update: (_input, reportProgress = () => Effect.void) =>
            reportProgress("installing").pipe(
              Effect.as({
                targetVersion: "1.2.0",
                method: "desktop-app" as const,
                desktopUpdateToken: "desktop-token",
              }),
            ),
          commitDesktopUpdate: () =>
            Effect.sync(() => events.push("commit")).pipe(Effect.andThen(Effect.fail(commitError))),
        },
        prepare: Effect.sync(() => {
          events.push("prepare");
          return [threadId];
        }),
        clear: (threadIds) => Effect.sync(() => void events.push(`clear:${threadIds.join(",")}`)),
      });

      yield* selfUpdate.update({ targetVersion: "1.2.0", continueRunningThreads: true }, (stage) =>
        Effect.sync(() => void events.push(stage)),
      );
      expect(events).toEqual(["installing"]);
      expect(yield* selfUpdate.commitDesktopUpdate("desktop-token").pipe(Effect.flip)).toBe(
        commitError,
      );
      expect(events).toEqual(["installing", "prepare", "commit", `clear:${threadId}`]);
      expect(yield* selfUpdate.commitDesktopUpdate("desktop-token").pipe(Effect.flip)).toBe(
        commitError,
      );
      expect(events).toEqual([
        "installing",
        "prepare",
        "commit",
        `clear:${threadId}`,
        "prepare",
        "commit",
        `clear:${threadId}`,
      ]);
    }),
  );

  it.effect("keeps continuation markers after the boot-service handoff is accepted", () =>
    Effect.gen(function* () {
      const events: string[] = [];
      const selfUpdate = yield* ServerSelfUpdate.withRunningThreadContinuation({
        mode: "web",
        selfUpdate: {
          capability: "boot-service",
          isUpdating: Effect.succeed(false),
          prepare: () => Effect.void,
          update: (
            _input,
            reportProgress = () => Effect.void,
            onHandoffAccepted = () => Effect.void,
          ) =>
            reportProgress("installing").pipe(
              Effect.andThen(onHandoffAccepted()),
              Effect.andThen(Effect.interrupt),
            ),
          commitDesktopUpdate: () => Effect.never,
        },
        prepare: Effect.sync(() => {
          events.push("prepare");
          return [ThreadId.make("thread-accepted-boot-handoff")];
        }),
        clear: () => Effect.sync(() => void events.push("clear")),
      });

      const exit = yield* selfUpdate
        .update({ targetVersion: "1.1.0", continueRunningThreads: true })
        .pipe(Effect.exit);

      expect(exit._tag).toBe("Failure");
      expect(events).toEqual(["prepare"]);
    }),
  );

  it.effect("clears continuation markers for mixed failure and interrupt causes", () =>
    Effect.gen(function* () {
      const events: string[] = [];
      const commitError = new ServerSelfUpdateError({ reason: "install failed" });
      const selfUpdate = yield* ServerSelfUpdate.withRunningThreadContinuation({
        mode: "desktop",
        selfUpdate: {
          capability: "boot-service",
          isUpdating: Effect.succeed(false),
          prepare: () => Effect.void,
          update: () =>
            Effect.succeed({
              targetVersion: "1.2.0",
              method: "desktop-app" as const,
              desktopUpdateToken: "failed-desktop-token",
            }),
          commitDesktopUpdate: (_requestId, onHandoffAccepted = () => Effect.void) =>
            onHandoffAccepted().pipe(
              Effect.andThen(
                Effect.failCause(
                  Cause.fromReasons([
                    Cause.makeFailReason(commitError),
                    Cause.makeInterruptReason(),
                  ]),
                ),
              ),
            ),
        },
        prepare: Effect.sync(() => [ThreadId.make("thread-failed-desktop-install")]),
        clear: () => Effect.sync(() => void events.push("clear")),
      });

      yield* selfUpdate.update({
        targetVersion: "1.2.0",
        continueRunningThreads: true,
      });
      const exit = yield* selfUpdate.commitDesktopUpdate("failed-desktop-token").pipe(Effect.exit);
      expect(exit._tag).toBe("Failure");
      if (exit._tag === "Failure") {
        expect(Cause.hasInterrupts(exit.cause)).toBe(true);
        expect(Cause.hasInterruptsOnly(exit.cause)).toBe(false);
      }
      expect(events).toEqual(["clear"]);
    }),
  );

  // regression: #5181 make remote updates rollback-safe
  it.effect("rejects invalid versions and desktop-managed servers before staging", () =>
    Effect.gen(function* () {
      const web = yield* makeHarness();
      expect(
        (yield* web.selfUpdate.update({ targetVersion: "latest" }).pipe(Effect.flip)).reason,
      ).toBe("'latest' is not an exact goat version.");
      const desktop = yield* makeHarness({ mode: "desktop" });
      expect(
        (yield* desktop.selfUpdate.update({ targetVersion: "1.1.0" }).pipe(Effect.flip)).reason,
      ).toContain("desktop app");
      expect([...web.order, ...desktop.order]).toEqual([]);
    }),
  );

  it.effect("delegates desktop-managed updates to the desktop app when available", () =>
    Effect.gen(function* () {
      const stages: string[] = [];
      const { selfUpdate, order } = yield* makeHarness({
        mode: "desktop",
        desktopAppUpdate: {
          available: true,
          run: (reportProgress) =>
            reportProgress("downloading").pipe(
              Effect.andThen(reportProgress("installing")),
              Effect.as({ targetVersion: "1.2.0", method: "desktop-app" as const }),
            ),
          commit: () => Effect.never,
        },
      });
      const result = yield* selfUpdate.update({ targetVersion: "1.1.0" }, (stage) =>
        Effect.sync(() => void stages.push(stage)),
      );
      expect(result).toEqual({ targetVersion: "1.2.0", method: "desktop-app" });
      expect(stages).toEqual(["downloading", "installing"]);
      expect(order).toEqual([]);
    }),
  );

  it.effect("allows only one update at a time", () =>
    Effect.gen(function* () {
      const requested = yield* Deferred.make<void>();
      const accepted = yield* Deferred.make<string>();
      const { selfUpdate } = yield* makeHarness({
        requestUpdate: () =>
          Deferred.succeed(requested, undefined).pipe(Effect.andThen(Deferred.await(accepted))),
      });
      const first = yield* Effect.forkChild(selfUpdate.update({ targetVersion: "1.1.0" }), {
        startImmediately: true,
      });
      yield* Deferred.await(requested);
      expect((yield* selfUpdate.update({ targetVersion: "1.1.1" }).pipe(Effect.flip)).reason).toBe(
        "A server update is already in progress.",
      );
      yield* Deferred.succeed(accepted, "launcher-id");
      expect((yield* Fiber.join(first)).updateId).toBe("launcher-id");
    }),
  );

  // regression: #28198 a slow staged preflight on a loaded host no longer fails the update
  it.effect("waits for a staged preflight that takes a minute on a loaded host", () =>
    Effect.gen(function* () {
      const preflightStarted = yield* Deferred.make<void>();
      const { selfUpdate, order } = yield* makeHarness({
        preflightDuration: "60 seconds",
        preflightStarted,
      });
      const update = yield* Effect.forkChild(selfUpdate.update({ targetVersion: "1.1.0" }), {
        startImmediately: true,
      });
      yield* Deferred.await(preflightStarted);
      yield* TestClock.adjust("60 seconds");
      const exit = yield* Fiber.await(update);
      expect(exit._tag === "Failure" ? String(exit.cause) : "launcher handoff").toBe(
        "launcher handoff",
      );
      expect(order).toEqual(["download", "extract", "preflight", "accept"]);
    }),
  );

  it.effect("keeps preparing after the progress stream closes", () =>
    Effect.gen(function* () {
      const releaseDownload = yield* Deferred.make<void>();
      const sawDownloading = yield* Deferred.make<void>();
      const accepted = yield* Deferred.make<void>();
      const settled = yield* Deferred.make<void>();
      const { selfUpdate, order } = yield* makeHarness({
        beforeDownload: Deferred.await(releaseDownload),
        requestUpdate: () =>
          Effect.sync(() => {
            order.push("accept");
          }).pipe(Effect.andThen(Deferred.succeed(accepted, undefined)), Effect.as("launcher-id")),
      });

      const tracked = ServerSelfUpdate.ServerSelfUpdate.of({
        ...selfUpdate,
        update: (...args) =>
          selfUpdate.update(...args).pipe(Effect.ensuring(Deferred.succeed(settled, undefined))),
      });
      const consumed = yield* ServerSelfUpdate.updateProgressStream(tracked, {
        targetVersion: "1.1.0",
      }).pipe(
        Stream.tap((event) =>
          event.type === "progress" && event.stage === "downloading"
            ? Deferred.succeed(sawDownloading, undefined)
            : Effect.void,
        ),
        Stream.runDrain,
        Effect.forkChild,
      );

      yield* Deferred.await(sawDownloading);
      yield* Fiber.interrupt(consumed);
      expect((yield* selfUpdate.update({ targetVersion: "1.2.0" }).pipe(Effect.flip)).reason).toBe(
        "A server update is already in progress.",
      );

      yield* Deferred.succeed(releaseDownload, undefined);
      yield* Deferred.await(accepted);
      yield* Deferred.await(settled);
      expect(order).toEqual(["download", "extract", "preflight", "accept"]);
      expect((yield* selfUpdate.update({ targetVersion: "1.1.0" }).pipe(Effect.flip)).reason).toBe(
        "A server update is already in progress.",
      );
    }),
  );
});
