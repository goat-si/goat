import { assert, it } from "@effect/vitest";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";
import * as HttpClient from "effect/http/HttpClient";
import * as NetService from "@goat/shared/Net";
import { ChildProcessSpawner } from "effect/process";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";
import { vi } from "vite-plus/test";

vi.mock("electron", () => ({}));
vi.mock("@clerk/electron", () => ({ createClerkBridge: vi.fn() }));
vi.mock("@clerk/electron/storage", () => ({ storage: vi.fn() }));
vi.mock("../ipc/DesktopIpcHandlers.ts", () => ({
  installDesktopIpcHandlers: () => Effect.void,
}));
vi.mock("../updates/DesktopRemoteUpdates.ts", () => ({ listen: Effect.void }));
vi.mock("./DesktopStartupRecovery.ts", () => ({ listen: Effect.void }));

import * as BrowserSession from "../preview/BrowserSession.ts";
import * as DesktopAssets from "./DesktopAssets.ts";
import * as DesktopBrowserHost from "../preview/DesktopBrowserHost.ts";
import * as DesktopHeadlessServer from "../backend/DesktopHeadlessServer.ts";
import * as DesktopWindowMaterial from "../window/material/DesktopWindowMaterial.ts";
import * as DesktopApp from "./DesktopApp.ts";
import * as DesktopAppActivation from "./DesktopAppActivation.ts";
import * as DesktopAppIdentity from "./DesktopAppIdentity.ts";
import * as DesktopClerk from "./DesktopClerk.ts";
import { MARKER } from "./DesktopCliShim.ts";
import * as DesktopEnvironment from "./DesktopEnvironment.ts";
import * as DesktopLegacyLocalStorage from "./DesktopLegacyLocalStorage.ts";
import * as DesktopLifecycle from "./DesktopLifecycle.ts";
import * as DesktopLinuxUrlHandler from "./DesktopLinuxUrlHandler.ts";
import * as DesktopPreReadyPlatform from "./DesktopPreReadyPlatform.ts";
import * as DesktopShutdown from "./DesktopShutdown.ts";
import * as DesktopState from "./DesktopState.ts";
import * as DesktopBackendPool from "../backend/DesktopBackendPool.ts";
import * as DesktopServerExposure from "../backend/DesktopServerExposure.ts";
import * as ElectronApp from "../electron/ElectronApp.ts";
import * as ElectronDialog from "../electron/ElectronDialog.ts";
import * as ElectronProtocol from "../electron/ElectronProtocol.ts";
import * as ElectronSafeStorage from "../electron/ElectronSafeStorage.ts";
import * as PreviewPasskeys from "../preview/Passkeys.ts";
import * as DesktopAppSettings from "../settings/DesktopAppSettings.ts";
import * as DesktopShellEnvironment from "../shell/DesktopShellEnvironment.ts";
import * as DesktopSnapShot from "../snapShot/DesktopSnapShot.ts";
import * as DesktopRendererHistory from "../telemetry/DesktopRendererHistory.ts";
import * as DesktopUpdates from "../updates/DesktopUpdates.ts";
import * as DesktopApplicationMenu from "../window/DesktopApplicationMenu.ts";
import * as DesktopWindow from "../window/DesktopWindow.ts";
import * as DesktopWslBackend from "../wsl/DesktopWslBackend.ts";

import * as BrowserImport from "../preview/BrowserImport/BrowserImport.ts";
import * as DesktopBackendConfiguration from "../backend/DesktopBackendConfiguration.ts";
import * as DesktopCliCommand from "./DesktopCliCommand.ts";
import * as DesktopClientSettings from "../settings/DesktopClientSettings.ts";
import * as DesktopConnectionCatalogStore from "./DesktopConnectionCatalogStore.ts";
import * as DesktopIpc from "../ipc/DesktopIpc.ts";
import * as DesktopLocalEnvironmentAuth from "../backend/DesktopLocalEnvironmentAuth.ts";
import * as MediaPermissions from "../permissions/MediaPermissions.ts";
import * as DesktopRendererOriginMigration from "./DesktopRendererOriginMigration.ts";
import * as DesktopSafeStorageKeyMigration from "./DesktopSafeStorageKeyMigration.ts";
import * as DesktopCuaDriver from "../cua/DesktopCuaDriver.ts";
import * as DesktopPrimaryPaste from "./DesktopPrimaryPaste.ts";
import * as DesktopSshEnvironment from "../ssh/DesktopSshEnvironment.ts";
import * as DesktopSshPasswordPrompts from "../ssh/DesktopSshPasswordPrompts.ts";
import * as DesktopTelemetryPublisher from "../telemetry/DesktopTelemetryPublisher.ts";
import * as DesktopWebLinks from "./DesktopWebLinks.ts";
import * as DesktopWslEnvironment from "../wsl/DesktopWslEnvironment.ts";
import * as ElectronMenu from "../electron/ElectronMenu.ts";
import * as ElectronShell from "../electron/ElectronShell.ts";
import * as ElectronTheme from "../electron/ElectronTheme.ts";
import * as ElectronWindow from "../electron/ElectronWindow.ts";
import * as MacPermissions from "../permissions/MacPermissions.ts";
import * as PreviewManager from "../preview/Manager.ts";

it.effect.each([
  {
    name: "stops backends before history and completes shutdown",
    stopDefect: false,
    localEnabled: true,
  },
  { name: "completes shutdown after a backend stop defect", stopDefect: true, localEnabled: true },
  {
    name: "refreshes the internal launcher when the local environment is disabled",
    stopDefect: false,
    localEnabled: false,
  },
])("$name", ({ stopDefect, localEnabled }) =>
  Effect.gen(function* () {
    const registrationStarted = yield* Deferred.make<void>();
    const releaseRegistration = yield* Deferred.make<void>();
    const registrationStopped = yield* Deferred.make<void>();
    const windowStarted = yield* Deferred.make<void>();
    const firstStopStarted = yield* Deferred.make<void>();
    const secondStopStarted = yield* Deferred.make<void>();
    const releaseStops = yield* Deferred.make<void>();
    const historyStarted = yield* Deferred.make<void>();
    const releaseHistory = yield* Deferred.make<void>();
    const quitting = yield* Ref.make(false);
    const stopReason = yield* Ref.make<"quit" | "relaunch">("quit");
    const events: string[] = [];
    const path = yield* Path.Path;
    const shim = "/isolated/goat/bin/goat";
    const files = new Map([[shim, `# ${MARKER}\nexec /previous/GOAT`]]);
    const record = (event: string) =>
      Effect.sync(() => {
        events.push(event);
      });
    const runApp = DesktopApp.program
      .pipe(
        Effect.provide(NodeCrypto.layer),
        Effect.provideService(DesktopAppIdentity.DesktopAppIdentity, {
          resolveUserDataPath: Effect.succeed("/isolated/userdata"),
          configure: record("identity"),
        } as DesktopAppIdentity.DesktopAppIdentity["Service"]),
        Effect.provideService(ElectronApp.ElectronApp, {
          setPath: () => Effect.void,
          preferredLanguages: Effect.succeed(["en"]),
          whenReady: record("ready"),
        } as unknown as ElectronApp.ElectronApp["Service"]),
        Effect.provideService(ElectronDialog.ElectronDialog, {
          showErrorBox: () => Effect.die("unexpected fatal startup error"),
        } as unknown as ElectronDialog.ElectronDialog["Service"]),
        Effect.provideService(DesktopEnvironment.DesktopEnvironment, {
          branding: { stageLabel: "" },
          platform: "linux",
          isDevelopment: false,
          isPackaged: true,
          stateDir: "/isolated/userdata",
          baseDir: "/isolated/goat",
          serverRoot: "/current/GOAT/resources/server",
          appImagePath: Option.none(),
          path,
          configuredBackendPort: Option.some(3773),
          defaultDesktopSettings: { serverExposureMode: "local-only" },
        } as unknown as DesktopEnvironment.DesktopEnvironment["Service"]),
        Effect.provideService(DesktopPreReadyPlatform.DesktopPreReadyElectronOptions, {
          linux: null,
          linuxPasswordStoreCommandLine: "basic",
        }),
        Effect.provideService(DesktopShellEnvironment.DesktopShellEnvironment, {
          installIntoProcess: Effect.succeed(true),
          awaitDiscovery: Effect.succeed(true),
          discoverySettled: Effect.succeed(true),
          updates: Stream.empty,
        }),
        Effect.provideService(DesktopAppSettings.DesktopAppSettings, {
          load: Effect.void,
          get: Effect.succeed({
            localEnvironmentEnabled: localEnabled,
            serverExposureMode: "local-only",
          }),
        } as unknown as DesktopAppSettings.DesktopAppSettings["Service"]),
        Effect.provideService(DesktopLifecycle.DesktopLifecycle, {
          register: Effect.void,
          relaunch: () => Effect.void,
        }),
        Effect.provideService(DesktopClerk.DesktopClerk, {
          configure: Effect.void,
        } as DesktopClerk.DesktopClerk["Service"]),
        Effect.provideService(ElectronSafeStorage.ElectronSafeStorage, {
          selectedStorageBackend: Effect.succeedNone,
        } as unknown as ElectronSafeStorage.ElectronSafeStorage["Service"]),
        Effect.provideService(PreviewPasskeys.PreviewPasskeys, {
          configure: Effect.void,
        } as PreviewPasskeys.PreviewPasskeys["Service"]),
        Effect.provideService(DesktopApplicationMenu.DesktopApplicationMenu, {
          configure: () => Effect.void,
        }),
        Effect.provideService(DesktopUpdates.DesktopUpdates, {
          configure: Effect.void,
        } as unknown as DesktopUpdates.DesktopUpdates["Service"]),
        Effect.provideService(DesktopLinuxUrlHandler.DesktopLinuxUrlHandler, {
          register: Deferred.succeed(registrationStarted, undefined).pipe(
            Effect.andThen(Deferred.await(releaseRegistration)),
            Effect.ensuring(Deferred.succeed(registrationStopped, undefined)),
          ),
        }),
      )
      .pipe(
        Effect.provideService(ElectronProtocol.ElectronProtocol, {
          registerDesktopProtocol: () => Effect.void,
        } as unknown as ElectronProtocol.ElectronProtocol["Service"]),
        Effect.provideService(DesktopLegacyLocalStorage.DesktopLegacyLocalStorage, {
          load: () => Effect.void,
        } as unknown as DesktopLegacyLocalStorage.DesktopLegacyLocalStorage["Service"]),
        Effect.provideService(DesktopSnapShot.DesktopSnapShot, {
          initialize: Effect.void,
        } as DesktopSnapShot.DesktopSnapShot["Service"]),
        Effect.provideService(DesktopState.DesktopState, {
          quitting,
          stopReason,
        } as DesktopState.DesktopState["Service"]),
        Effect.provideService(DesktopWindow.DesktopWindow, {
          ensureMain: record("window").pipe(
            Effect.andThen(Deferred.succeed(windowStarted, undefined)),
          ),
          createMainIfBackendReady: record("remote-only window").pipe(
            Effect.andThen(Deferred.succeed(windowStarted, undefined)),
          ),
        } as unknown as DesktopWindow.DesktopWindow["Service"]),
        Effect.provideService(DesktopBackendPool.DesktopBackendPool, {
          primary: Effect.succeed({
            start: record("backend").pipe(
              Effect.andThen(Deferred.succeed(windowStarted, undefined)),
            ),
            currentConfig: Effect.succeedSome({ preflightFailure: Option.none() }),
          }),
          list: Effect.succeed([
            {
              stop: () =>
                Deferred.succeed(firstStopStarted, undefined).pipe(
                  Effect.andThen(Deferred.await(releaseStops)),
                  Effect.andThen(stopDefect ? Effect.die("stop defect") : Effect.void),
                ),
            },
            {
              stop: () =>
                Deferred.succeed(secondStopStarted, undefined).pipe(
                  Effect.andThen(Deferred.await(releaseStops)),
                ),
            },
          ]),
        } as unknown as DesktopBackendPool.DesktopBackendPool["Service"]),
        Effect.provideService(DesktopServerExposure.DesktopServerExposure, {
          configureFromSettings: () => Effect.succeed({ mode: "local-only" }),
          backendConfig: Effect.succeed({ httpBaseUrl: new URL("http://127.0.0.1:3773") }),
        } as unknown as DesktopServerExposure.DesktopServerExposure["Service"]),
        Effect.provideService(DesktopWslBackend.DesktopWslBackend, {
          reconcile: Effect.void,
        } as DesktopWslBackend.DesktopWslBackend["Service"]),
        Effect.provideService(DesktopAppActivation.DesktopAppActivation, {
          start: Effect.void,
        } as unknown as DesktopAppActivation.DesktopAppActivation["Service"]),
        Effect.provideService(DesktopRendererHistory.DesktopRendererHistory, {
          shutdown: Deferred.succeed(historyStarted, undefined).pipe(
            Effect.andThen(Deferred.await(releaseHistory)),
            Effect.asVoid,
          ),
        } as DesktopRendererHistory.DesktopRendererHistory["Service"]),
      );
    const app = yield* runApp.pipe(
      Effect.provide(
        Layer.mergeAll(
          Layer.mock(BrowserSession.BrowserSession, { isPartition: () => false }),
          Layer.mock(DesktopAssets.DesktopAssets, {}),
          Layer.mock(DesktopBrowserHost.DesktopBrowserHost, {
            attach: () => {
              throw new Error("unexpected attach");
            },
            detach: () => {
              throw new Error("unexpected detach");
            },
            setShown: () => {},
            setCaptureDrawn: () => {},
            loadFailed: () => {},
            humanStartedDownload: () => false,
            agentLedPage: () => false,
            placeDownload: () => false,
          }),
          Layer.mock(DesktopHeadlessServer.DesktopHeadlessServer, {}),
          Layer.mock(DesktopWindowMaterial.DesktopWindowMaterial, {}),
          Layer.mock(BrowserImport.BrowserImport, {}),
          Layer.mock(ChildProcessSpawner.ChildProcessSpawner, {}),
          Layer.mock(DesktopBackendConfiguration.DesktopBackendConfiguration, {}),
          Layer.mock(DesktopCliCommand.DesktopCliCommand, {}),
          DesktopClientSettings.layerTest(),
          Layer.mock(DesktopConnectionCatalogStore.DesktopConnectionCatalogStore, {}),
          Layer.mock(DesktopIpc.DesktopIpc, {}),
          Layer.mock(DesktopLocalEnvironmentAuth.DesktopLocalEnvironmentAuth, {}),
          Layer.succeed(MediaPermissions.MediaPermissions, {
            installOnDefaultSession: Effect.void,
          } as MediaPermissions.MediaPermissions["Service"]),
          Layer.succeed(DesktopRendererOriginMigration.DesktopRendererOriginMigration, {
            run: () => Effect.void,
          } as DesktopRendererOriginMigration.DesktopRendererOriginMigration["Service"]),
          Layer.succeed(DesktopSafeStorageKeyMigration.DesktopSafeStorageKeyMigration, {
            run: () => Effect.void,
          } as DesktopSafeStorageKeyMigration.DesktopSafeStorageKeyMigration["Service"]),
          Layer.mock(DesktopCuaDriver.DesktopCuaDriver, { listen: Effect.void }),
          Layer.succeed(DesktopPrimaryPaste.DesktopPrimaryPaste, { enabled: true }),
          Layer.mock(DesktopSshEnvironment.DesktopSshEnvironment, {}),
          Layer.mock(DesktopSshPasswordPrompts.DesktopSshPasswordPrompts, {}),
          Layer.mock(DesktopTelemetryPublisher.DesktopTelemetryPublisher, {}),
          Layer.mock(DesktopWebLinks.DesktopWebLinks, {}),
          Layer.mock(DesktopWslEnvironment.DesktopWslEnvironment, {}),
          Layer.mock(ElectronMenu.ElectronMenu, {}),
          Layer.mock(ElectronShell.ElectronShell, {}),
          Layer.mock(ElectronTheme.ElectronTheme, {}),
          Layer.mock(ElectronWindow.ElectronWindow, {}),
          Layer.mock(MacPermissions.MacPermissions, {}),
          Layer.mock(PreviewManager.PreviewManager, {
            isBrowserPartition: () => {
              throw new Error("unexpected browser partition lookup");
            },
          }),
          FileSystem.layerNoop({
            lstat: (file) =>
              file === shim
                ? Effect.succeed({ type: "File" } as FileSystem.File.Info)
                : Effect.die("unexpected lstat"),
            readFileString: (file) =>
              file === shim ? Effect.succeed(files.get(shim) ?? "") : Effect.die("unexpected read"),
            makeDirectory: () => Effect.void,
            writeFileString: (file, content) =>
              Effect.sync(() => {
                files.set(file, content);
              }),
            rename: (from, to) =>
              Effect.sync(() => {
                const content = files.get(from);
                if (content === undefined) throw new Error("Missing staged launcher");
                files.set(to, content);
                files.delete(from);
              }),
          }),
          Layer.mock(NetService.NetService, {}),
          Path.layer,
          Layer.succeed(
            HttpClient.HttpClient,
            HttpClient.make(() => Effect.die("unexpected HTTP request")),
          ),
        ),
      ),
      Effect.forkScoped,
    );
    yield* Deferred.await(registrationStarted);
    yield* Effect.raceFirst(
      Deferred.await(windowStarted),
      Fiber.join(app).pipe(Effect.andThen(Effect.die("app stopped before backend started"))),
    );
    if (localEnabled) {
      assert.deepEqual(events, ["identity", "ready", "identity", "backend"]);
    }
    const launcherAtStartup = files.get(shim);
    assert.isFalse(yield* Deferred.isDone(registrationStopped));
    const shutdown = yield* DesktopShutdown.DesktopShutdown;
    yield* shutdown.request;
    yield* Deferred.await(firstStopStarted);
    yield* Deferred.await(secondStopStarted);
    assert.isFalse(yield* Deferred.isDone(historyStarted));
    assert.isFalse(yield* shutdown.isComplete);
    yield* Deferred.succeed(releaseStops, undefined);
    yield* Deferred.await(historyStarted);
    assert.isFalse(yield* shutdown.isComplete);
    yield* Deferred.succeed(releaseHistory, undefined);
    const result = yield* Fiber.await(app);
    assert.equal(Exit.isFailure(result), stopDefect);
    assert.isTrue(yield* shutdown.isComplete);
    assert.isTrue(yield* Deferred.isDone(registrationStopped));
    if (!localEnabled) {
      assert.deepEqual(events, ["identity", "ready", "identity", "remote-only window"]);
      assert.include(launcherAtStartup, "/current/GOAT/resources/server");
    }
  }).pipe(Effect.provide(Layer.mergeAll(DesktopShutdown.layer, Path.layer))),
);
