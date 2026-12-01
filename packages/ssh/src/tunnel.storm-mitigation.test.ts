import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { assert, describe, it } from "@effect/vitest";
import { ORCHESTRATION_PROTOCOL_VERSION, type DesktopSshEnvironmentTarget } from "@goat/contracts";
import * as NetService from "@goat/shared/Net";
import { SSH_RUNTIME_PROTOCOL_VERSION } from "@goat/shared/sshRuntimeProtocol";
import * as ConfigProvider from "effect/ConfigProvider";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";
import { HttpClient } from "effect/http";
import { ChildProcessSpawner } from "effect/process";

import * as SshAuth from "./auth.ts";
import { makeCanonicalPreparations, preparationAdmissionLane } from "./canonicalPreparation.ts";
import { makeSshPreparationAdmission, SshPreparationAdmission } from "./preparationAdmission.ts";
import {
  ARCHIVE,
  arch,
  isRemoteLaunch,
  makeRunningProcess,
  makeSuccessfulProcess,
  makeUploadFixture,
  platform,
  testHttpClient,
  testNetService,
  uploadTarget,
} from "./tunnel.fixture.ts";
import { SshEnvironmentManager, type SshEnvironmentManagerOptions } from "./tunnel.ts";

const nodeLayer = Layer.mergeAll(NodeServices.layer, NodeCrypto.layer);

const extractTargetAlias = (args: ReadonlyArray<string>): string => {
  // `-G` passes `[..., alias]`; normal commands pass `[..., user@alias, remoteCmd...]` or `[..., alias, remoteCmd...]`.
  if (args.includes("-G")) return args.at(-1) ?? "";
  for (let i = 0; i < args.length; i++) {
    const arg = args[i]!;
    if (arg === "-o" || arg === "-p" || arg === "-L" || arg === "-i" || arg === "-F") {
      i++;
      continue;
    }
    if (arg.startsWith("-")) continue;
    const at = arg.indexOf("@");
    return at >= 0 ? arg.slice(at + 1) : arg;
  }
  return "";
};

const makeMultiHostFixture = (input: {
  readonly hostDownload?: boolean;
  readonly hostDownloadFails?: boolean;
  readonly resolveG?: (alias: string) => { hostname: string; user: string; port: number };
  readonly resolveCanonicalHostKey?: SshEnvironmentManagerOptions["resolveCanonicalHostKey"];
  readonly holdHostDownload?: boolean;
  readonly holdUpload?: boolean;
  readonly sharedRemoteMachine?: (alias: string) => string;
  readonly preinstalledMachines?: ReadonlySet<string>;
  readonly refreshOwnedRuntimeOnFirstConnection?: boolean;
}) =>
  Effect.gen(function* () {
    const archive = yield* makeUploadFixture();
    const installedMachines = new Set<string>(input.preinstalledMachines ?? []);
    const hostDownloadRelease = yield* Deferred.make<void>();
    const uploadRelease = yield* Deferred.make<void>();
    const hostDownloadBarrier = new Map<number, Deferred.Deferred<void>>();
    const uploadBarrier = new Map<number, Deferred.Deferred<void>>();
    const counts = {
      acquisitions: 0,
      hostDownloads: 0,
      uploads: 0,
      launches: 0,
      clientSessions: 0,
      forwards: 0,
      inFlightHostDownloads: 0,
      peakHostDownloads: 0,
      inFlightUploads: 0,
      peakUploads: 0,
    };
    const awaitHostDownloadCount = (n: number) =>
      Effect.suspend(() => {
        if (counts.hostDownloads >= n) return Effect.void;
        let d = hostDownloadBarrier.get(n);
        if (d === undefined) {
          d = Deferred.makeUnsafe<void>();
          hostDownloadBarrier.set(n, d);
        }
        return Deferred.await(d);
      });
    const awaitUploadCount = (n: number) =>
      Effect.suspend(() => {
        if (counts.uploads >= n) return Effect.void;
        let d = uploadBarrier.get(n);
        if (d === undefined) {
          d = Deferred.makeUnsafe<void>();
          uploadBarrier.set(n, d);
        }
        return Deferred.await(d);
      });
    const spawner = ChildProcessSpawner.make((command) =>
      Effect.gen(function* () {
        if (command._tag !== "StandardCommand") return yield* Effect.die("Unexpected command");
        const args = command.args.map(String);
        const alias = extractTargetAlias(args);
        const machine = input.sharedRemoteMachine?.(alias) ?? alias;
        if (args.includes("-G")) {
          const resolved = input.resolveG?.(alias) ?? {
            hostname: `${alias}.example.com`,
            user: "alex",
            port: 2222,
          };
          return makeSuccessfulProcess(
            `hostname ${resolved.hostname}\nuser ${resolved.user}\nport ${resolved.port}\n`,
          );
        }
        if (args.includes("-N")) {
          counts.forwards++;
          return makeRunningProcess(() => {});
        }
        if (args.includes("goat-runtime-cleanup")) return makeSuccessfulProcess("");
        if (args.includes("goat-app-server-probe"))
          return makeSuccessfulProcess("GOAT_APP_SERVER=none\n");
        const stdin = command.options.stdin;
        const script =
          stdin !== undefined &&
          typeof stdin === "object" &&
          "stream" in stdin &&
          Stream.isStream(stdin.stream)
            ? yield* stdin.stream.pipe(Stream.decodeText(), Stream.mkString)
            : "";
        if (script.includes("goat_host_fetch")) {
          counts.hostDownloads++;
          counts.inFlightHostDownloads++;
          counts.peakHostDownloads = Math.max(
            counts.peakHostDownloads,
            counts.inFlightHostDownloads,
          );
          for (const [n, d] of hostDownloadBarrier) {
            if (counts.hostDownloads >= n) Deferred.doneUnsafe(d, Effect.void);
          }
          const exitCode = (
            input.holdHostDownload ? Deferred.await(hostDownloadRelease) : Effect.void
          ).pipe(
            Effect.ensuring(
              Effect.sync(() => {
                counts.inFlightHostDownloads--;
                if (!input.hostDownloadFails) installedMachines.add(machine);
              }),
            ),
            Effect.as(ChildProcessSpawner.ExitCode(input.hostDownloadFails ? 6 : 0)),
          );
          return { ...makeSuccessfulProcess(""), exitCode };
        }
        if (args.includes("-c")) {
          counts.uploads++;
          counts.inFlightUploads++;
          counts.peakUploads = Math.max(counts.peakUploads, counts.inFlightUploads);
          for (const [n, d] of uploadBarrier) {
            if (counts.uploads >= n) Deferred.doneUnsafe(d, Effect.void);
          }
          const exitCode = (input.holdUpload ? Deferred.await(uploadRelease) : Effect.void).pipe(
            Effect.ensuring(
              Effect.sync(() => {
                counts.inFlightUploads--;
                installedMachines.add(machine);
              }),
            ),
            Effect.as(ChildProcessSpawner.ExitCode(0)),
          );
          return { ...makeSuccessfulProcess(""), exitCode };
        }
        if (script.includes('"$RUNNER_FILE" auth session issue --base-dir')) {
          counts.clientSessions++;
          return makeSuccessfulProcess(
            JSON.stringify({
              token: `session-token-${counts.clientSessions}`,
              expiresAt: "2026-12-31T00:00:00.000Z",
              scopes: ["orchestration:read"],
            }),
          );
        }
        if (isRemoteLaunch(args)) {
          counts.launches++;
          return makeSuccessfulProcess(
            JSON.stringify({
              status: "ready",
              selectedVersion: ARCHIVE.archiveVersion,
              remotePort: 3773,
              serverKind: "managed",
            }),
          );
        }
        const installed = installedMachines.has(machine);
        const liveSignals = {
          serverVersion: ARCHIVE.archiveVersion,
          sshRuntimeProtocolVersion: SSH_RUNTIME_PROTOCOL_VERSION,
          orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION,
        };
        return makeSuccessfulProcess(
          JSON.stringify(
            installed
              ? {
                  platform,
                  arch,
                  ready: true,
                  liveStatus: "live",
                  liveVersion: ARCHIVE.archiveVersion,
                  livePort: 3773,
                  liveOwned: true,
                  liveDrain: true,
                  liveSignals,
                  liveBinarySignals: liveSignals,
                }
              : { platform, arch, ready: false },
          ),
        );
      }),
    );
    const fs: FileSystem.FileSystem = {
      ...archive.fs,
      readFile: (path) => {
        if (path.startsWith(archive.directory) && path.endsWith(".tar.gz")) counts.acquisitions++;
        return archive.fs.readFile(path);
      },
    };
    const runner = {
      ...ARCHIVE,
      archiveDirectory: archive.directory,
      refreshOwnedRuntimeOnFirstConnection: input.refreshOwnedRuntimeOnFirstConnection ?? false,
      publishedFallback: false,
      attachAppServer: false,
      ...(input.hostDownload ? { hostDownload: true } : {}),
    };
    const layer = Layer.mergeAll(
      NodeServices.layer,
      NodeCrypto.layer,
      ConfigProvider.layer(ConfigProvider.fromUnknown({ HOME: archive.root })),
      Layer.succeed(FileSystem.FileSystem, fs),
      Layer.succeed(ChildProcessSpawner.ChildProcessSpawner, spawner),
      Layer.succeed(NetService.NetService, testNetService),
      Layer.succeed(HttpClient.HttpClient, testHttpClient),
      SshAuth.SshPasswordPrompt.disabledLayer,
      SshEnvironmentManager.layer({
        resolveCliRunner: Effect.succeed(runner),
        leaveRemoteServerRunning: true,
        ...(input.resolveCanonicalHostKey === undefined
          ? {}
          : { resolveCanonicalHostKey: input.resolveCanonicalHostKey }),
      }),
    );
    return {
      layer,
      counts,
      hostDownloadRelease,
      uploadRelease,
      awaitHostDownloadCount,
      awaitUploadCount,
      installedMachines,
    };
  });

const targetFor = (alias: string): DesktopSshEnvironmentTarget => ({
  alias,
  hostname: alias,
  username: null,
  port: null,
});

describe("SSH update storm mitigations", () => {
  it.effect(
    "runs 6 concurrent host-downloads beyond upload cap while capping fallback uploads to upload concurrency",
    () =>
      Effect.gen(function* () {
        const admission = makeSshPreparationAdmission(2, {
          hostDownloadConcurrency: 20,
          sessionConcurrency: 32,
        });
        // Part 1: 6 concurrent host-downloads run in parallel (not capped at upload concurrency 2).
        const dl = yield* makeMultiHostFixture({ hostDownload: true, holdHostDownload: true });
        yield* Effect.gen(function* () {
          const manager = yield* SshEnvironmentManager;
          const fibers = yield* Effect.forEach(
            Array.from({ length: 6 }, (_, i) => targetFor(`dl-host-${i}`)),
            (target) =>
              manager.ensureEnvironment(target).pipe(Effect.forkChild({ startImmediately: true })),
          );
          yield* dl.awaitHostDownloadCount(6);
          assert.equal(dl.counts.peakHostDownloads, 6);
          assert.equal(dl.counts.uploads, 0);
          yield* Deferred.succeed(dl.hostDownloadRelease, undefined);
          yield* Effect.forEach(fibers, Fiber.join);
        }).pipe(
          Effect.provide(dl.layer),
          Effect.provideService(SshPreparationAdmission, admission),
          Effect.scoped,
        );

        // Part 2: when host-download fails and falls back to hub->remote upload, uploads stay capped at 2.
        const fb = yield* makeMultiHostFixture({
          hostDownload: true,
          hostDownloadFails: true,
          holdUpload: true,
        });
        yield* Effect.gen(function* () {
          const manager = yield* SshEnvironmentManager;
          const fibers = yield* Effect.forEach(
            Array.from({ length: 4 }, (_, i) => targetFor(`fb-host-${i}`)),
            (target) =>
              manager.ensureEnvironment(target).pipe(Effect.forkChild({ startImmediately: true })),
          );
          yield* fb.awaitUploadCount(2);
          assert.equal(admission.stats("upload").inFlight, 2);
          assert.equal(fb.counts.inFlightUploads, 2);
          yield* Deferred.succeed(fb.uploadRelease, undefined);
          yield* Effect.forEach(fibers, Fiber.join);
          assert.equal(fb.counts.peakUploads, 2);
          assert.equal(fb.counts.uploads, 4);
        }).pipe(
          Effect.provide(fb.layer),
          Effect.provideService(SshPreparationAdmission, admission),
          Effect.scoped,
        );
      }).pipe(Effect.provide(nodeLayer), Effect.scoped),
  );

  it.effect(
    "coalesces concurrent preparations for pen-<name>, pen-<nodeId>, and a Tailscale alias resolving to the same canonical host",
    () =>
      Effect.gen(function* () {
        const nodeId = "a".repeat(26);
        const canonical = `pen-node:${nodeId}`;
        const aliases = ["pen-cc-05", `pen-${nodeId}`, "macmini-ts"] as const;
        const admission = makeSshPreparationAdmission(4);
        const f = yield* makeMultiHostFixture({
          holdUpload: true,
          sharedRemoteMachine: () => "physical-macmini",
          resolveG: (alias) =>
            alias === "macmini-ts"
              ? { hostname: "100.64.0.5", user: "alex", port: 22 }
              : { hostname: alias, user: "alex", port: 22 },
          resolveCanonicalHostKey: (target) =>
            Effect.succeed(
              aliases.includes(target.alias as (typeof aliases)[number]) ? canonical : undefined,
            ),
        });
        yield* Effect.gen(function* () {
          const manager = yield* SshEnvironmentManager;
          const fibers = yield* Effect.forEach(aliases, (alias) =>
            manager
              .ensureEnvironment(targetFor(alias))
              .pipe(Effect.forkChild({ startImmediately: true })),
          );
          yield* f.awaitUploadCount(1);
          assert.equal(admission.stats("upload").inFlight, 1);
          assert.equal(f.counts.uploads, 1);
          yield* Deferred.succeed(f.uploadRelease, undefined);
          const results = yield* Effect.forEach(fibers, Fiber.join);
          for (const result of results) assert.notProperty(result, "type");
          assert.equal(f.counts.uploads, 1);
          assert.equal(f.counts.acquisitions, 1);
          assert.equal(f.counts.forwards, 3);
        }).pipe(
          Effect.provide(f.layer),
          Effect.provideService(SshPreparationAdmission, admission),
          Effect.scoped,
        );
      }).pipe(Effect.provide(nodeLayer), Effect.scoped),
  );

  it.effect(
    "deduplicates aliases that resolve to the same SSH endpoint via built-in canonicalizer",
    () =>
      Effect.gen(function* () {
        const admission = makeSshPreparationAdmission(4);
        const f = yield* makeMultiHostFixture({
          holdUpload: true,
          sharedRemoteMachine: () => "physical-box",
          resolveG: () => ({ hostname: "100.64.0.9", user: "alex", port: 22 }),
        });
        yield* Effect.gen(function* () {
          const manager = yield* SshEnvironmentManager;
          const first = yield* manager
            .ensureEnvironment(targetFor("box-lan"))
            .pipe(Effect.forkChild({ startImmediately: true }));
          const second = yield* manager
            .ensureEnvironment(targetFor("box-ts"))
            .pipe(Effect.forkChild({ startImmediately: true }));
          yield* f.awaitUploadCount(1);
          assert.equal(admission.stats("upload").inFlight, 1);
          assert.equal(f.counts.uploads, 1);
          yield* Deferred.succeed(f.uploadRelease, undefined);
          assert.notProperty(yield* Fiber.join(first), "type");
          assert.notProperty(yield* Fiber.join(second), "type");
          assert.equal(f.counts.uploads, 1);
          assert.equal(f.counts.acquisitions, 1);
        }).pipe(
          Effect.provide(f.layer),
          Effect.provideService(SshPreparationAdmission, admission),
          Effect.scoped,
        );
      }).pipe(Effect.provide(nodeLayer), Effect.scoped),
  );

  it.effect(
    "completes existing-only client session (Pen bearer) and status immediately while upload holds the target lock and saturates upload and host-download lanes",
    () =>
      Effect.gen(function* () {
        const admission = makeSshPreparationAdmission(1, {
          hostDownloadConcurrency: 1,
          sessionConcurrency: 4,
        });
        const f = yield* makeMultiHostFixture({
          holdUpload: true,
          sharedRemoteMachine: () => "pen-target",
        });
        const releaseHostDownload = yield* Deferred.make<void>();
        yield* Effect.gen(function* () {
          const manager = yield* SshEnvironmentManager;
          // Saturate the single upload slot AND hold uploadTarget's target lock.
          const installing = yield* manager
            .ensureEnvironment(uploadTarget)
            .pipe(Effect.forkChild({ startImmediately: true }));
          yield* f.awaitUploadCount(1);
          // Also saturate the single host-download slot.
          const hog = yield* admission
            .admit("other-host", Deferred.await(releaseHostDownload), "host-download")
            .pipe(Effect.forkChild({ startImmediately: true }));
          // Mark remote runtime installed so existing-only session issuance can use it.
          f.installedMachines.add("pen-target");
          // Both status and existing-only client session (Pen bearer) must complete immediately!
          const status = yield* manager.status(uploadTarget);
          assert.equal(status.status?.state, "preparing");
          const session = yield* manager.issueClientSession(uploadTarget, {
            installation: "existing-only",
            penMember: "a".repeat(26),
            label: "Pen bearer",
            ttl: "1h",
            scopes: ["orchestration:read"],
          });
          assert.equal(session.token, "session-token-1");
          assert.equal(f.counts.uploads, 1);
          yield* Deferred.succeed(releaseHostDownload, undefined);
          yield* Deferred.succeed(f.uploadRelease, undefined);
          yield* Fiber.join(hog);
          yield* Fiber.join(installing);
        }).pipe(
          Effect.provide(f.layer),
          Effect.provideService(SshPreparationAdmission, admission),
          Effect.scoped,
        );
      }).pipe(Effect.provide(nodeLayer), Effect.scoped),
  );

  it.effect(
    "completes client session immediately via lock-free fast path on a healthy tunnel while a refresh upload holds the target lock",
    () =>
      Effect.gen(function* () {
        const admission = makeSshPreparationAdmission(1, {
          hostDownloadConcurrency: 1,
          sessionConcurrency: 4,
        });
        const f = yield* makeMultiHostFixture({
          holdUpload: true,
          sharedRemoteMachine: () => "ready-host",
          preinstalledMachines: new Set(["ready-host"]),
          refreshOwnedRuntimeOnFirstConnection: true,
        });
        yield* Effect.gen(function* () {
          const manager = yield* SshEnvironmentManager;
          const initial = yield* manager.ensureEnvironment(uploadTarget);
          assert.notProperty(initial, "type");
          // Simulate a subsequent refresh that needs to upload a new build and holds targetLock + upload slot.
          f.installedMachines.delete("ready-host");
          const refresh = yield* manager
            .ensureEnvironment(uploadTarget, { refreshRuntime: true })
            .pipe(Effect.forkChild({ startImmediately: true }));
          yield* f.awaitUploadCount(1);
          assert.equal(admission.stats("upload").inFlight, 1);
          const session = yield* manager.issueClientSession(uploadTarget, {
            subject: "hub-proxy",
            label: "GOAT hub proxy",
            ttl: "1h",
            scopes: ["orchestration:read"],
          });
          assert.equal(session.token, "session-token-1");
          yield* Deferred.succeed(f.uploadRelease, undefined);
          yield* Fiber.join(refresh);
        }).pipe(
          Effect.provide(f.layer),
          Effect.provideService(SshPreparationAdmission, admission),
          Effect.scoped,
        );
      }).pipe(Effect.provide(nodeLayer), Effect.scoped),
  );

  it.effect(
    "keeps interruption enabled for a canonical preparation waiter after it becomes the holder",
    () =>
      Effect.gen(function* () {
        const gate = makeCanonicalPreparations(() => false);
        const releaseFirst = yield* Deferred.make<void>();
        const secondStarted = yield* Deferred.make<void>();
        const first = yield* gate
          .run("pen-node:a", () => true, Deferred.await(releaseFirst))
          .pipe(Effect.forkChild({ startImmediately: true }));
        const second = yield* gate
          .run(
            "pen-node:a",
            () => true,
            Deferred.succeed(secondStarted, undefined).pipe(Effect.andThen(Effect.never)),
          )
          .pipe(Effect.forkChild({ startImmediately: true }));
        yield* Deferred.succeed(releaseFirst, undefined);
        yield* Fiber.join(first);
        yield* Deferred.await(secondStarted);
        // Must interrupt immediately rather than hanging in an uninterruptible retry mask.
        yield* Fiber.interrupt(second);
        // After interruption, the canonical key must be released for subsequent callers.
        const next = yield* gate.run("pen-node:a", () => true, Effect.succeed("ok"));
        assert.equal(next, "ok");
      }),
  );

  it.effect(
    "routes mirrors and unpublishable versions to upload lane instead of holding host-download slots",
    () =>
      Effect.sync(() => {
        assert.equal(
          preparationAdmissionLane({
            hostDownload: true,
            archiveVersion: "0.1.18-nightly.20261201.425",
          }),
          "host-download",
        );
        assert.equal(
          preparationAdmissionLane({
            hostDownload: true,
            archiveVersion: "0.1.18-nightly.20261201.425",
            releaseBaseUrl: "https://mirror.example.com",
          }),
          "upload",
        );
        assert.equal(
          preparationAdmissionLane({
            hostDownload: true,
            archiveVersion: "0.0.0-dev",
          }),
          "upload",
        );
        assert.equal(
          preparationAdmissionLane(
            { hostDownload: false, archiveVersion: "0.0.0-dev" },
            { installation: "existing-only" },
          ),
          "host-download",
        );
      }),
  );
});
