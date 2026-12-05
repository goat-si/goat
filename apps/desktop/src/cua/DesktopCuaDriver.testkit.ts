// Shared fixture for the DesktopCuaDriver suites; one fake per native dependency.
import { CUA_DRIVER_VERSION } from "@goat/shared/cuaDriverRelease";
import * as NodePath from "@effect/platform-node/NodePath";
import type {
  ComputerUseReadiness,
  DesktopCuaAppsReport,
  DesktopCuaDriverReport,
  DesktopCuaDriverRequest,
  DesktopCuaPersonStopReport,
  DesktopCuaPrivateModeReport,
  DesktopCuaReadinessReport,
  DesktopCuaSessionLockReport,
} from "@goat/contracts";
import {
  admittedCuaApplications,
  cuaDriverCapabilityManifest,
  type CuaDriverListedApp,
  type CuaRequestableOptions,
} from "@goat/shared/cuaDriverManifest";
import type { ToolResult } from "@trycua/cua-driver";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";

import * as DesktopConfig from "../app/DesktopConfig.ts";
import * as DesktopEnvironment from "../app/DesktopEnvironment.ts";
import { DesktopTelemetryPublisher } from "../telemetry/DesktopTelemetryPublisher.ts";
import type { HelperEvent } from "./ComputerUseHelper.ts";
import { makeHelperServiceManager } from "./ComputerUseHelperService.ts";
import { makeAppCatalog } from "./appCatalog.ts";
import {
  make,
  type DesktopCuaDriverDependencies,
  type DesktopCuaPowerEvent,
} from "./DesktopCuaDriver.ts";
import type { AgentRouteOutcome } from "./agentRouteProbe.ts";

// The embedded allowlist forwards only these opt-outs; DO_NOT_TRACK would fail construction.
export const privacyEnvironment = [
  { name: "CUA_DRIVER_RS_TELEMETRY_ENABLED", value: "false" },
  { name: "CUA_TELEMETRY_ENABLED", value: "false" },
  { name: "CUA_DRIVER_RS_UPDATE_CHECK", value: "false" },
];

export const descriptor = {
  command: "/native/driver",
  args: ["mcp", "--session", "opaque-session"],
  environment: [{ name: "CUA_SESSION", value: "private-session-token" }],
  socketPath: "/private/driver.sock",
};

export const HOST_PID = 4242;
export const HELPER_PID = 5151;
/** The stable channel's helper: the fixture runs a packaged 1.0.0 under its own app id. */
export const HELPER_ID = "si.goat.desktop.computer-use";
export const HELPER_BUNDLE = "/Helpers/GOAT Computer Use.app";

/** The helper's answer to a grant check; detail and blocker are its Windows refusal. */
export interface HelperAnswer {
  readonly granted: boolean;
  readonly inputMonitoring?: boolean;
  readonly detail?: string;
  readonly blocker?: ComputerUseReadiness["blockers"][number];
  /** Fails the read the way a helper that cannot answer does. */
  readonly fails?: Error;
  /** Whether the probed helper's hello lists watch, when it differs from the running one's. */
  readonly canWatch?: boolean;
}

export const toolResult = (structured: unknown, images: ToolResult["images"] = []): ToolResult => ({
  text: "",
  images,
  structuredJson: JSON.stringify(structured),
  isError: false,
  degraded: false,
  rawJson: "{}",
});

// Shapes recorded from the pinned 0.37.0 daemon, trimmed to the fields the verifier reads.
export const healthyTools = (): Record<string, ToolResult> => ({
  check_permissions: toolResult({
    accessibility: true,
    screen_recording: true,
    source: { attribution: "host", embedded: true, host_bundle_id: "codes.t3.host-test" },
  }),
  health_report: toolResult({
    checks: [
      {
        name: "bundle_identity",
        status: "pass",
        data: {
          bundle_identifier: "codes.t3.host-test",
          identity_source: "parent_application",
          parent_process_id: HOST_PID,
        },
      },
    ],
  }),
  list_windows: toolResult({ windows: [{ app_name: "GOAT", pid: HOST_PID, window_id: 77 }] }),
  get_window_state: toolResult({ app_name: "GOAT", element_count: 42 }, [
    { mimeType: "image/png", dataBase64: "cGl4ZWxz" },
  ]),
});

export const fixture = Effect.fn(function* (
  options: {
    platform?: NodeJS.Platform;
    processArch?: string;
    isPackaged?: boolean;
    /** Runs as a dev launcher does: a dev server URL and the checkout's own app id. */
    development?: { readonly appUserModelId: string };
    denyPermissions?: boolean;
    failFirstStart?: boolean;
    helperStartFailure?: Error;
    failStop?: boolean;
    failStopOnce?: boolean;
    /**
     * helperStart holds the first agent helper's start, checkStart the first readiness check
     * helper's, until release or that host's stop. helperStop holds the stop of a helper that
     * exited on its own until release.
     */
    hold?:
      | "start"
      | "stop"
      | "monitor"
      | "helperStart"
      | "helperStop"
      | "checkStart"
      | "agentManifest"
      | "manifestOnly"
      | "listing"
      | "capture"
      | "grants";
    tools?: Record<string, ToolResult>;
    /** After this tool answers, the helper's service identity is withdrawn (a second hello). */
    withdrawIdentityAfter?: string;
    blankCapture?: boolean;
    refuseStart?: boolean;
    /** Ship the GOAT Computer Use helper; its grants are separate from Electron's. */
    helper?: HelperAnswer | "unusable";
    /** A helper build from before the watch method: its hello lists no features. */
    helperWithoutWatch?: boolean;
    /** A helper build whose agent connections do not report a person's input. */
    helperWithoutInput?: boolean;
    /** The helper refuses to list apps, as it does for a driver that fails its seal check. */
    helperAppsFail?: boolean;
    /** The app update puts a new helper generation beside the one already running. */
    updatedHelper?: boolean;
    /** How the helper answers when started the way agents start it (macOS). */
    agentRoute?: AgentRouteOutcome;
    /**
     * The helper's hello lists captureCheck, and how its capture check of a GOAT window ends:
     * a picture, an error it answers, or the helper process dying (as CGS_REQUIRE_INIT did).
     */
    captureCheck?: "pictured" | { readonly error: string } | "crashed";
    publisher?: DesktopTelemetryPublisher["Service"];
    appListing?: () => Promise<ReadonlyArray<CuaDriverListedApp>>;
  } = {},
) {
  const appRequests = yield* Queue.sliding<void>(1);
  const pendingAppRequests = new Set<string>();
  const appReports = yield* Queue.unbounded<DesktopCuaAppsReport>();
  let computerUseEnabled = true;
  let strictInputGuards = true;
  const requests = yield* Queue.unbounded<DesktopCuaDriverRequest>();
  const reports = yield* Queue.unbounded<DesktopCuaDriverReport>();
  const readiness: DesktopCuaReadinessReport[] = [];
  const watching = yield* Queue.unbounded<boolean>();
  const approvals = yield* Queue.unbounded<{
    apps: ReadonlyArray<string>;
    done: Deferred.Deferred<void>;
  }>();
  const manifests = new Map<string, string>();
  let listedApps: ReadonlyArray<CuaDriverListedApp> = [
    { bundle_id: "com.apple.TextEdit", name: "TextEdit" },
  ];
  const safety: DesktopCuaPrivateModeReport[] = [];
  const personStopReports: DesktopCuaPersonStopReport[] = [];
  const sessionLockReports: DesktopCuaSessionLockReport[] = [];
  const safetyHeard = yield* Queue.unbounded<void>();
  const powerSaveEvents: Array<
    | { readonly kind: "start"; readonly type: string; readonly id: number }
    | { readonly kind: "stop"; readonly id: number }
  > = [];
  const activePowerSaveIds = new Set<number>();
  let nextPowerSaveId = 0;
  const powerSaveBlocker = {
    start: (type: "prevent-display-sleep" | "prevent-app-suspension") => {
      const id = ++nextPowerSaveId;
      activePowerSaveIds.add(id);
      powerSaveEvents.push({ kind: "start", type, id });
      return id;
    },
    stop: (id: number) => {
      activePowerSaveIds.delete(id);
      powerSaveEvents.push({ kind: "stop", id });
    },
    isStarted: (id: number) => activePowerSaveIds.has(id),
  };
  /** The helper's watch calls, in order, and a way to raise its private-mode event. */
  const helperWatches = yield* Queue.unbounded<"watch" | "unwatch">();
  let raise: ((active: boolean, windowId: number) => void) | undefined;
  let raiseStop: (() => void) | undefined;
  const starting = yield* Deferred.make<void>();
  const helperStarting = yield* Deferred.make<void>();
  let helperStartHeld = false;
  const manifestPreparing = yield* Deferred.make<void>();
  let manifestHeld = false;
  const stopSeen = yield* Deferred.make<void>();
  const listing = yield* Deferred.make<void>();
  let listingCancelled = false;
  const capturing = yield* Deferred.make<void>();
  let captureCancelled = false;
  const askingGrants = yield* Deferred.make<void>();
  let grantsCancelled = false;
  const stopping = yield* Deferred.make<void>();
  const helperStopping = yield* Deferred.make<void>();
  const destroyed = yield* Queue.unbounded<void>();
  const agentMonitors = yield* Queue.unbounded<Effect.Effect<void>>();
  const gate = Promise.withResolvers<void>();
  const constructors: Array<{
    path: string;
    bundleId: string;
    environment: ReadonlyArray<{ name: string; value: string }>;
  }> = [];
  const exits: Array<() => void> = [];
  const launches: Array<{
    scope: string;
    hostBundleIds: ReadonlyArray<string>;
    manifestPath: string | undefined;
    permissionMode: number | undefined;
    approved: boolean;
  }> = [];
  const prepared = new Map<string, { scope: string; hostBundleIds: ReadonlyArray<string> }>();
  const holdMonitor = options.hold === "monitor";
  let allowed = !options.denyPermissions;
  let helperAnswer = typeof options.helper === "object" ? options.helper : undefined;
  let helperLost: "unusable" | "absent" | undefined;
  let updatedHelper = options.updatedHelper === true;
  let starts = 0;
  let stops = 0;
  let destroys = 0;
  const toolCalls: Array<{ name: string; input: unknown }> = [];
  let clientsOpen = 0;
  let socketConnections = 0;
  const helperProbes: Array<{ bundleId: string; prompt: boolean }> = [];
  /** The helper executables started the way agents start them. */
  const agentRouteProbes: string[] = [];
  /** The windows a readiness check asked the helper to capture. */
  const captureChecks: Array<{ bundleId: string; pid: number; windowId: number }> = [];
  /** Power and session events, as Electron's powerMonitor raises them. */
  const powerListeners = new Map<string, Set<() => void>>();
  /** How each manifest got its app list: through the helper, or by running the driver here. */
  const manifestListings: Array<{ scope: string; through: "helper" | "driver"; apps: number }> = [];
  const helperAppListings: string[] = [];
  let appListingFails = options.helperAppsFail === true;
  const helperLaunches: Array<{
    bundleId: string;
    driverPath: string;
    driverVersion: string;
    manifestPath: string;
    environment: ReadonlyArray<{ name: string; value: string }>;
    direct: boolean;
    verify: boolean;
  }> = [];
  let identityWithdrawn = false;
  const createClient = (): Awaited<ReturnType<DesktopCuaDriverDependencies["connect"]>> => {
    clientsOpen++;
    return {
      callTool: async (name, input) => {
        toolCalls.push({ name, input: JSON.parse(input) });
        const result = (options.tools ?? healthyTools())[name];
        if (!result) throw new Error(`unexpected tool ${name}`);
        if (name === options.withdrawIdentityAfter) identityWithdrawn = true;
        return result;
      },
      uniffiDestroy: () => {
        clientsOpen--;
      },
    };
  };
  const dependencies: DesktopCuaDriverDependencies = {
    connect: async () => {
      socketConnections++;
      return createClient();
    },
    checkGrants: async () => ({ accessibility: allowed, screenRecording: allowed }),
    helperGrants: async (bundle, prompt, _platform, signal) => {
      helperProbes.push({ bundleId: bundle.bundleId, prompt });
      // grants holds the first prompt until the start it serves is stopped.
      if (options.hold === "grants" && prompt && signal && !grantsCancelled) {
        Deferred.doneUnsafe(askingGrants, Exit.void);
        await new Promise<void>((resolve) => {
          if (signal.aborted) resolve();
          else signal.addEventListener("abort", () => resolve(), { once: true });
        });
        grantsCancelled = true;
        throw signal.reason;
      }
      if (helperAnswer?.fails) throw helperAnswer.fails;
      const granted = helperAnswer?.granted ?? false;
      return {
        accessibility: granted,
        screenRecording: granted,
        ...(helperAnswer?.inputMonitoring === undefined
          ? {}
          : { inputMonitoring: helperAnswer.inputMonitoring }),
        // A probe's helper says in its hello what it can do, as an agent's helper does.
        features: {
          canWatch: helperAnswer?.canWatch ?? options.helperWithoutWatch !== true,
          reportsInput: options.helperWithoutWatch !== true && options.helperWithoutInput !== true,
          canFrame: options.captureCheck !== undefined,
          canCheckCapture: options.captureCheck !== undefined,
        },
        ...(helperAnswer?.detail === undefined ? {} : { detail: helperAnswer.detail }),
        ...(helperAnswer?.blocker === undefined ? {} : { blocker: helperAnswer.blocker }),
      };
    },
    captureCheck: async (bundle, target, signal) => {
      captureChecks.push({ bundleId: bundle.bundleId, ...target });
      // capture holds the first capture check until the start it serves is stopped.
      if (options.hold === "capture" && signal && !captureCancelled) {
        Deferred.doneUnsafe(capturing, Exit.void);
        await new Promise<void>((resolve) => {
          if (signal.aborted) resolve();
          else signal.addEventListener("abort", () => resolve(), { once: true });
        });
        captureCancelled = true;
        return { kind: "failed", reason: "stopped" };
      }
      const outcome = options.captureCheck ?? "pictured";
      if (outcome === "pictured") return { kind: "pictured", width: 64, height: 40 };
      if (outcome === "crashed") return { kind: "failed", reason: "exited (code 134)" };
      return { kind: "failed", reason: outcome.error };
    },
    // The fake helper host below never claims a real service.
    helperService: () =>
      makeHelperServiceManager({
        open: () => Promise.reject(new Error("The fake helper host opens no service.")),
      }),
    agentRoute: async (mcp) => {
      agentRouteProbes.push(mcp.command);
      return options.agentRoute ?? { kind: "answered" };
    },
    helperBundlePath: async ({ busy }) =>
      options.helper === "unusable" || helperLost === "unusable"
        ? { kind: "unusable", message: "GOAT Computer Use at /Helpers cannot be used (EACCES)." }
        : options.helper && helperLost === undefined
          ? {
              kind: "found",
              path: updatedHelper && !busy ? HELPER_BUNDLE + "/generations/new" : HELPER_BUNDLE,
            }
          : { kind: "absent" },
    helperHost: (helper) => {
      helperLaunches.push({
        bundleId: helper.bundle.bundleId,
        driverPath: helper.bundle.driverPath,
        driverVersion: helper.driverVersion,
        manifestPath: helper.capabilityManifestPath,
        environment: helper.environment,
        direct: helper.direct === true,
        verify: helper.verify === true,
      });
      const manifest = prepared.get(helper.capabilityManifestPath);
      launches.push({
        scope: manifest?.scope ?? "none",
        hostBundleIds: manifest?.hostBundleIds ?? [],
        manifestPath: helper.capabilityManifestPath,
        permissionMode: 0,
        approved: true,
      });
      const exit = Promise.withResolvers<void>();
      const stopped = Promise.withResolvers<boolean>();
      let running = false;
      let exited = false;
      let readinessClient: ReturnType<typeof createClient> | undefined;
      let listener: ((event: HelperEvent["event"]) => void) | undefined;
      const session = {
        canWatch: options.helperWithoutWatch !== true,
        reportsInput: options.helperWithoutWatch !== true && options.helperWithoutInput !== true,
        canFrame: false,
        frames: async () => undefined,
        onFrame: () => () => undefined,
        watch: async (_watchId: string) => {
          Queue.offerUnsafe(helperWatches, "watch");
          // A watch's first state follows its answer.
          raise = (active, windowId) =>
            listener?.({ type: "privateMode", active, target: { pid: 7, windowId } });
          raiseStop = () => listener?.({ type: "personStop", reason: "person_esc" });
        },
        unwatch: async () => {
          Queue.offerUnsafe(helperWatches, "unwatch");
        },
        onEvent: (next: (event: HelperEvent["event"]) => void) => {
          listener = next;
          return () => {
            listener = undefined;
          };
        },
      };
      return {
        servicePid: () => (running && !identityWithdrawn ? HELPER_PID : undefined),
        readinessPeer: () => readinessClient,
        // The macOS readiness check runs the helper as an MCP child, which has no session.
        session: () =>
          running && !(helper.verify && (options.platform ?? "linux") === "darwin")
            ? session
            : undefined,
        start: async () => {
          starts++;
          running = true;
          if (options.helperStartFailure) throw options.helperStartFailure;
          if (helper.verify) {
            const peer = createClient();
            let closed = false;
            readinessClient = {
              ...peer,
              uniffiDestroy: () => {
                if (closed) return;
                closed = true;
                peer.uniffiDestroy?.();
                running = false;
                exit.resolve();
              },
            };
          }
          Deferred.doneUnsafe(starting, Exit.void);
          // agentManifest also holds that agent's start, until its host stops.
          const held =
            options.hold === (helper.verify ? "checkStart" : "helperStart") ||
            (options.hold === "agentManifest" && !helper.verify);
          if (held && !helperStartHeld) {
            helperStartHeld = true;
            Deferred.doneUnsafe(helperStarting, Exit.void);
            // As makeHelperHost: a stop during the start cancels it.
            const until =
              options.hold === "agentManifest"
                ? stopped.promise
                : Promise.race([gate.promise.then(() => false), stopped.promise]);
            if (await until) throw new Error("Computer use stopped while the helper was starting.");
          }
          // As makeHelperHost: an agent connection gets the helper's own command, no socket.
          if (helper.direct)
            return {
              socketPath: "",
              pid: HELPER_PID,
              generation: String(starts),
              driverVersion: CUA_DRIVER_VERSION,
              contractVersion: "",
              mcpProtocolVersion: "",
              mcp: {
                command: helper.bundle.executable,
                args: ["--mcp", "--capability-manifest", helper.capabilityManifestPath],
                environment: [...helper.environment],
              },
            };
          return {
            socketPath: "/tmp/goat-cu-x/driver.sock",
            pid: 777,
            generation: String(starts),
            driverVersion: CUA_DRIVER_VERSION,
            contractVersion: "0.8.0",
            mcpProtocolVersion: "2025-06-18",
            mcp: {
              command: helper.bundle.driverPath,
              args: ["mcp", "--embedded", "--socket", "/tmp/goat-cu-x/driver.sock"],
              environment: [],
            },
          };
        },
        stop: async () => {
          stops++;
          running = false;
          if (options.hold === "helperStop" && exited) {
            Deferred.doneUnsafe(helperStopping, Exit.void);
            await gate.promise;
          }
          stopped.resolve(true);
          if (options.failStop) throw new Error("fake stop failure");
          readinessClient?.uniffiDestroy?.();
          readinessClient = undefined;
          exit.resolve();
        },
        waitForExit: (_generation, operation) => {
          const crash = () => {
            exited = true;
            exit.resolve();
            return exit.promise;
          };
          exits.push(crash);
          operation.signal.addEventListener("abort", () => exit.resolve(), { once: true });
          // Await this host's registered exit before detaching, without picking a previous check.
          if (manifest?.scope === "agents") Queue.offerUnsafe(agentMonitors, Effect.promise(crash));
          return exit.promise;
        },
        uniffiDestroy: () => {
          destroys++;
          Queue.offerUnsafe(destroyed, undefined);
        },
      };
    },
    imageHasContent: async () => !options.blankCapture,
    prepareManifest: async (input) => {
      // agentManifest and manifestOnly hold the first agent manifest until release.
      if (
        (options.hold === "agentManifest" || options.hold === "manifestOnly") &&
        input.scope === "agents" &&
        !manifestHeld
      ) {
        manifestHeld = true;
        Deferred.doneUnsafe(manifestPreparing, Exit.void);
        await gate.promise;
      }
      const path = `${input.directory}/${input.scope}.yaml`;
      prepared.set(path, { scope: input.scope, hostBundleIds: input.hostBundleIds });
      const apps =
        input.scope === "agents" ? await (input.listApplications?.() ?? Promise.resolve([])) : [];
      if (input.scope === "agents")
        manifestListings.push({
          scope: input.scope,
          through: input.listApplications ? "helper" : "driver",
          apps: apps.length,
        });
      manifests.set(
        path,
        cuaDriverCapabilityManifest({
          applications: admittedCuaApplications(apps, input.hostBundleIds, input.includeProtected),
        }),
      );
      return path;
    },
    listApps: async () => listedApps,
    appCatalog: (() => {
      const catalog = makeAppCatalog(async () => new Map());
      return (
        listed: ReadonlyArray<CuaDriverListedApp>,
        hostBundleIds: ReadonlyArray<string>,
        _platform: NodeJS.Platform,
        options?: CuaRequestableOptions,
      ) => catalog(listed, hostBundleIds, options);
    })(),
    computerUseEnabled: async () => computerUseEnabled,
    strictInputGuards: async () => strictInputGuards,
    readManifest: async (path) => {
      const text = manifests.get(path);
      if (text === undefined) throw new Error("missing manifest");
      return text;
    },
    helperApps: async (bundle, _platform, signal) => {
      if (signal?.aborted) throw signal.reason;
      helperAppListings.push(bundle.bundleId);
      if (appListingFails) throw new Error("driver_untrusted");
      // listing holds the first listing until the start it serves is stopped.
      if (options.hold === "listing" && signal && !listingCancelled) {
        Deferred.doneUnsafe(listing, Exit.void);
        await new Promise<void>((resolve) => {
          if (signal.aborted) resolve();
          else signal.addEventListener("abort", () => resolve(), { once: true });
        });
        listingCancelled = true;
        throw signal.reason;
      }
      return options.appListing ? options.appListing() : listedApps;
    },
    processId: HOST_PID,
    executablePath: "C:\\Program Files\\GOAT\\GOAT.exe",
    powerSaveBlocker,
    loadElectron: async () => ({
      requestMacOSPermissions: () => ({ accessibility: allowed, screenRecording: allowed }),
      hasRequiredMacOSPermissions: (permissions) =>
        permissions.accessibility && permissions.screenRecording,
    }),
    loadEmbedded: async () => ({
      EmbeddedCuaDriverHost: class {
        static withOptions(options: {
          binaryPath: string;
          hostBundleId: string;
          environment: ReadonlyArray<{ name: string; value: string }>;
          capabilityManifestPath?: string;
          permissionMode?: number;
          approveCapabilityManifest: boolean;
        }) {
          constructors.push({
            path: options.binaryPath,
            bundleId: options.hostBundleId,
            environment: options.environment,
          });
          const manifest = prepared.get(options.capabilityManifestPath ?? "");
          launches.push({
            scope: manifest?.scope ?? "none",
            hostBundleIds: manifest?.hostBundleIds ?? [],
            manifestPath: options.capabilityManifestPath,
            permissionMode: options.permissionMode,
            approved: options.approveCapabilityManifest,
          });
          return new this();
        }
        readonly exit = Promise.withResolvers<{ generation: string; success: boolean }>();
        readonly first = constructors.length === 1;
        async start() {
          starts++;
          Deferred.doneUnsafe(starting, Exit.void);
          if (this.first && options.hold === "start") await gate.promise;
          if (this.first && options.failFirstStart) throw new Error("private native failure");
          if (options.refuseStart)
            throw new Error("embedded cua-driver exited before readiness (code=Some(64))");
          return {
            socketPath: descriptor.socketPath,
            pid: 123,
            generation: String(starts),
            driverVersion: CUA_DRIVER_VERSION,
            contractVersion: "0.8.0",
            mcpProtocolVersion: "1",
            mcp: {
              command: descriptor.command,
              args: descriptor.args,
              environment: descriptor.environment,
            },
          };
        }
        async stop() {
          stops++;
          Deferred.doneUnsafe(stopping, Exit.void);
          if (options.failStop || (options.failStopOnce && stops === 1))
            throw new Error("stop failed");
          if (this.first && options.hold === "stop") await gate.promise;
        }
        waitForExit(generation: string, operation?: { signal: AbortSignal }) {
          const finish = () => this.exit.resolve({ generation, success: false });
          exits.push(finish);
          operation?.signal.addEventListener("abort", finish, { once: true });
          return this.first && holdMonitor
            ? gate.promise.then(() => ({ generation, success: false }))
            : this.exit.promise;
        }
        uniffiDestroy() {
          destroys++;
          Queue.offerUnsafe(destroyed, undefined);
        }
      },
    }),
  };
  const publisher = DesktopTelemetryPublisher.of({
    latest: Effect.succeedNone,
    changes: Stream.empty,
    encoded: Stream.empty,
    encodedForSource: () => Stream.empty,
    handleControlForSource: () => Effect.void,
    removeControlSource: () => Effect.void,
    updateRequests: Stream.empty,
    updateCommits: Stream.empty,
    updateCancellations: Stream.empty,
    publishUpdateReport: () => Effect.void,
    cuaAppsRequests: Stream.fromQueue(appRequests),
    takeCuaAppsRequests: Effect.sync(() => {
      const requestIds = [...pendingAppRequests];
      pendingAppRequests.clear();
      return {
        requestIds,
        publish: (report: DesktopCuaAppsReport) =>
          Queue.offer(appReports, report).pipe(Effect.asVoid),
      };
    }),
    // A Stop passes here just before the driver notes it, in the same fiber.
    cuaRequests: Stream.fromQueue(requests).pipe(
      Stream.tap((request) =>
        request.enabled ? Effect.void : Deferred.succeed(stopSeen, undefined),
      ),
    ),
    cuaWatch: Stream.fromQueue(watching),
    cuaWatchApps: Stream.fromQueue(approvals).pipe(
      Stream.flatMap(({ apps, done }) =>
        Stream.concat(
          Stream.make(apps),
          Stream.drain(Stream.fromEffect(Deferred.succeed(done, undefined))),
        ),
      ),
    ),
    publishCuaReport: (report) => Queue.offer(reports, report).pipe(Effect.asVoid),
    publishCuaReadiness: (report) =>
      Effect.sync(() => {
        readiness.push(report);
      }),
    cuaFrames: Stream.empty,
    publishCuaFrame: () => Effect.void,
    publishCuaSafety: (report) =>
      Effect.sync(() => {
        if (report.type === "cuaPrivateMode") safety.push(report);
        else if (report.type === "cuaPersonStop") personStopReports.push(report);
        else if (report.type === "cuaSessionLock") sessionLockReports.push(report);
      }).pipe(Effect.andThen(Queue.offer(safetyHeard, undefined)), Effect.asVoid),
  });
  const environment = DesktopEnvironment.layer({
    dirname: "/app",
    homeDirectory: "/home/test",
    platform: options.platform ?? "linux",
    processArch: options.processArch ?? "x64",
    appVersion: "1.0.0",
    appPath: "/app",
    isPackaged: options.isPackaged ?? true,
    resourcesPath: "/resources",
    runningUnderArm64Translation: false,
  }).pipe(
    Layer.provide(
      Layer.mergeAll(
        NodePath.layerPosix,
        DesktopConfig.layerTest(
          options.development === undefined
            ? { GOAT_DESKTOP_APP_USER_MODEL_ID: "codes.t3.host-test" }
            : {
                GOAT_DESKTOP_APP_USER_MODEL_ID: options.development.appUserModelId,
                VITE_DEV_SERVER_URL: "http://localhost:5733",
              },
        ),
      ),
    ),
  );
  const powerHandled = yield* Queue.unbounded<void>();
  const powerMonitor = {
    handled: () => Queue.offerUnsafe(powerHandled, undefined),
    on: (event: DesktopCuaPowerEvent, listener: () => void) =>
      Effect.acquireRelease(
        Effect.sync(() => {
          const set = powerListeners.get(event) ?? new Set();
          set.add(listener);
          powerListeners.set(event, set);
        }),
        () => Effect.sync(() => void powerListeners.get(event)?.delete(listener)),
      ),
  };
  const driver = yield* make(dependencies, powerMonitor).pipe(
    Effect.provideService(DesktopTelemetryPublisher, options.publisher ?? publisher),
    Effect.provide(environment),
  );
  yield* driver.listen;
  return {
    requestApps: (requestId: string) =>
      Effect.sync(() => {
        pendingAppRequests.add(requestId);
      }).pipe(Effect.andThen(Queue.offer(appRequests, undefined))),
    nextApps: Queue.take(appReports),
    setComputerUseEnabled: (enabled: boolean) =>
      Effect.sync(() => {
        computerUseEnabled = enabled;
      }),
    setStrictInputGuards: (strict: boolean) =>
      Effect.sync(() => {
        strictInputGuards = strict;
      }),
    manifest: () => manifests.get(launches.at(-1)?.manifestPath ?? "") ?? "",
    failAppListing: Effect.sync(() => {
      appListingFails = true;
    }),
    listApps: (apps: ReadonlyArray<CuaDriverListedApp>) =>
      Effect.sync(() => {
        listedApps = apps;
      }),
    approveApps: (apps: ReadonlyArray<string>) =>
      Effect.gen(function* () {
        const done = yield* Deferred.make<void>();
        yield* Queue.offer(approvals, { apps, done });
        yield* Deferred.await(done);
      }),
    restart: driver.restart,
    verify: driver.verify,
    grants: driver.grants,
    grantTarget: driver.grantTarget,
    toolCalls,
    clientsOpen: () => clientsOpen,
    socketConnections: () => socketConnections,
    request: (requestId: string, enabled = true) =>
      Queue.offer(requests, { version: 1, type: "cuaDriverRequest", requestId, enabled }),
    next: Queue.take(reports),
    pendingReports: Queue.size(reports),
    starting: Deferred.await(starting),
    helperStarting: Deferred.await(helperStarting),
    manifestPreparing: Deferred.await(manifestPreparing),
    /** The driver has seen the first Stop sent to it. */
    stopSeen: Deferred.await(stopSeen),
    /** The agent manifest's app listing has started. */
    listing: Deferred.await(listing),
    listingCancelled: () => listingCancelled,
    /** The readiness check's capture check has started. */
    capturing: Deferred.await(capturing),
    captureCancelled: () => captureCancelled,
    /** The agent start's grant prompt is showing. */
    askingGrants: Deferred.await(askingGrants),
    grantsCancelled: () => grantsCancelled,
    stopping: Deferred.await(stopping),
    /** A crashed helper's stop has begun; with hold helperStop it waits for release. */
    helperStopping: Deferred.await(helperStopping),
    destroyed: Queue.take(destroyed),
    nextAgentCrash: Queue.take(agentMonitors),
    release: Effect.sync(() => gate.resolve()),
    grantPermissions: Effect.sync(() => {
      allowed = true;
    }),
    denyPermissions: Effect.sync(() => {
      allowed = false;
    }),
    /** What the helper answers to its next grant check. */
    answerAsHelper: (answer: HelperAnswer) =>
      Effect.sync(() => {
        helperAnswer = answer;
      }),
    /** The shipped helper can no longer be used (its bundle lost its permissions) or is gone. */
    loseHelper: (how: "unusable" | "absent") =>
      Effect.sync(() => {
        helperLost = how;
      }),
    restoreHelper: Effect.sync(() => {
      helperLost = undefined;
    }),
    crash: Effect.sync(() => exits.at(-1)?.()),
    constructors,
    launches,
    helperProbes,
    agentRouteProbes,
    captureChecks,
    /** The machine wakes or its screen unlocks. */
    power: (event: "resume" | "unlock-screen") =>
      Effect.sync(() => {
        for (const listener of powerListeners.get(event) ?? []) listener();
      }).pipe(Effect.andThen(Queue.take(powerHandled))),
    emitPower: (event: DesktopCuaPowerEvent) =>
      Effect.sync(() => {
        for (const listener of powerListeners.get(event) ?? []) listener();
      }),
    manifestListings,
    helperAppListings,
    helperLaunches,
    readiness,
    /** The server says whether agents control the host. */
    applyHelperUpdate: Effect.sync(() => {
      updatedHelper = true;
    }),
    setWatching: (active: boolean) => Queue.offer(watching, active).pipe(Effect.asVoid),
    nextHelperWatch: Queue.take(helperWatches),
    raisePrivateMode: (active: boolean, windowId: number) =>
      Effect.sync(() => raise?.(active, windowId)),
    raisePersonStop: Effect.sync(() => raiseStop?.()),
    safety,
    personStopReports,
    sessionLockReports,
    powerSaveEvents,
    activePowerSaveCount: () => activePowerSaveIds.size,
    nextSafety: Queue.take(safetyHeard),
    counts: () => ({ starts, stops, destroys }),
  };
});

export const VERIFICATION_IDS = [
  "grants",
  "restart",
  "agentRoute",
  "permissions",
  "identity",
  "capture",
  "accessibility",
] as const;

/** A healthy driver whose health report names the helper bundle and its parent process. */
export const helperTools = (identity: { bundle: string; parent: number }) => ({
  ...healthyTools(),
  health_report: toolResult({
    checks: [
      {
        name: "bundle_identity",
        status: "pass",
        data: {
          bundle_identifier: identity.bundle,
          identity_source: "parent_application",
          parent_process_id: identity.parent,
        },
      },
    ],
  }),
});
