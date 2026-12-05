// @effect-diagnostics globalTimers:off -- Startup and shutdown deadlines run at child-process callback boundaries outside Effect fibers.
// @effect-diagnostics nodeBuiltinImport:off -- This desktop-only module owns the helper's child process.

import * as NodeChildProcess from "node:child_process";
import * as NodeFSP from "node:fs/promises";
import * as NodePath from "node:path";
import * as NodeReadline from "node:readline";

import { COMPUTER_USE_HELPER_NAME } from "@goat/shared/cuaDriverRelease";
import { ComputerUseEvent, type DesktopCuaFrames, PreviewSessionNoPicture } from "@goat/contracts";
import type { CuaDriverListedApp } from "@goat/shared/cuaDriverManifest";
import type { EmbeddedDriverConnection } from "@trycua/cua-driver/embedded";
import * as Schema from "effect/Schema";

import {
  type HelperServiceClaim,
  type HelperServiceManager,
  makeHelperServiceManager,
} from "./ComputerUseHelperService.ts";

/**
 * Line-delimited JSON spoken with "GOAT Computer Use.app" over its stdio
 * (apps/desktop/native/computer-use-helper/main.swift). The helper's first line is hello or a
 * refusal; requests carry an id and get exactly one reply. Unrequested lines are driverExited
 * and, while a watch is in force, its events, and while frames are requested, those frames.
 */
const HELPER_PROTOCOL_VERSION = 1;

const Hello = Schema.Struct({
  type: Schema.Literal("hello"),
  protocol: Schema.Number,
  pid: Schema.Number,
  bundleId: Schema.String,
  /** Methods beyond protocol 1's first set; absent from helpers that predate them. */
  features: Schema.optionalKey(Schema.Array(Schema.String)),
});
const Refused = Schema.Struct({
  type: Schema.Literal("refused"),
  reason: Schema.String,
  message: Schema.String,
});
const Reply = Schema.Struct({
  id: Schema.String,
  result: Schema.optionalKey(Schema.Unknown),
  error: Schema.optionalKey(Schema.Struct({ code: Schema.String, message: Schema.String })),
});
const DriverExited = Schema.Struct({
  type: Schema.Literal("driverExited"),
  driverPid: Schema.Number,
  code: Schema.Number,
});
/** Something the helper noticed while watching (#1235); never what was typed or shown. */
const HelperEvent = Schema.Struct({
  type: Schema.Literal("event"),
  watchId: Schema.String,
  event: ComputerUseEvent,
});
export type HelperEvent = typeof HelperEvent.Type;
/** One window's picture or why there is none, for the frames request framesId names (#1370). */
const HelperFrame = Schema.Union([
  Schema.Struct({
    type: Schema.Literal("frame"),
    framesId: Schema.Int,
    key: Schema.String,
    width: Schema.Int,
    height: Schema.Int,
    data: Schema.String,
    capturedAt: Schema.optionalKey(Schema.Number),
  }),
  Schema.Struct({
    type: Schema.Literal("frameUnavailable"),
    framesId: Schema.Int,
    key: Schema.String,
    reason: PreviewSessionNoPicture,
  }),
]);
export type HelperFrame = typeof HelperFrame.Type;
const Message = Schema.Union([Hello, Refused, DriverExited, HelperEvent, HelperFrame, Reply]);
const decodeMessage = Schema.decodeUnknownOption(Schema.fromJsonString(Message));

export const HelperGrants = Schema.Struct({
  accessibility: Schema.Boolean,
  screenRecording: Schema.Boolean,
  inputMonitoring: Schema.optionalKey(Schema.Boolean),
});
const decodeGrants = Schema.decodeUnknownSync(HelperGrants);
/**
 * list_apps entries as the driver reports them, with the executable the Windows helper adds for
 * running apps (#1368) and the bundle path the macOS manifest reads kill_app's binary from;
 * other fields are dropped.
 */
const decodeListedApps = Schema.decodeUnknownSync(
  Schema.Struct({
    apps: Schema.Array(
      Schema.Struct({
        bundle_id: Schema.optionalKey(Schema.NullOr(Schema.String)),
        name: Schema.optionalKey(Schema.NullOr(Schema.String)),
        executable: Schema.optionalKey(Schema.NullOr(Schema.String)),
        launch_path: Schema.optionalKey(Schema.NullOr(Schema.String)),
      }),
    ),
  }),
);
const Started = Schema.Struct({
  socketPath: Schema.String,
  driverPid: Schema.Number,
  hostBundleId: Schema.String,
});
const decodeStarted = Schema.decodeUnknownSync(Started);
const OpenedSession = Schema.Struct({
  sessionId: Schema.String,
  socketPath: Schema.String,
  launch: Schema.String,
  servicePid: Schema.Number,
});
const decodeOpenedSession = Schema.decodeUnknownSync(OpenedSession);

/** A typed failure from the helper or from talking to it; code names the cause for logs and UI. */
export class ComputerUseHelperError extends Error {
  readonly code: string;
  constructor(code: string, message: string) {
    super(message);
    this.code = code;
    this.name = "ComputerUseHelperError";
  }
}

/** The pieces of a spawned process the client uses, so tests can drive it with streams. */
export interface HelperProcess {
  readonly stdin: NodeJS.WritableStream;
  readonly stdout: NodeJS.ReadableStream;
  readonly kill: (signal: NodeJS.Signals) => void;
  readonly exited: Promise<void>;
  /**
   * The launcher's exit code once it exits (it exits with its service's code), null for a signal.
   * Absent where the process was not spawned here.
   */
  readonly exitCode?: Promise<number | null>;
}

export const spawnHelperProcess = (
  executable: string,
  platform: NodeJS.Platform,
): HelperProcess => {
  // Windows has no process groups to signal; the helper keeps its driver in a kill-on-close job,
  // so ending the helper ends the driver.
  if (platform === "win32") {
    const child = NodeChildProcess.spawn(executable, [], {
      stdio: ["pipe", "pipe", "inherit"],
      windowsHide: true,
    });
    const exitCode = new Promise<number | null>((resolve) => {
      child.once("exit", (code) => resolve(code));
      child.once("error", () => resolve(null));
    });
    const exited = exitCode.then(() => undefined);
    child.stdin.on("error", () => undefined);
    return { stdin: child.stdin, stdout: child.stdout, kill: () => child.kill(), exited, exitCode };
  }
  // Its own process group: the launcher, the service it re-execs and the driver all join it, so
  // a forced stop reaches the whole tree even when the service is stuck.
  const child = NodeChildProcess.spawn(executable, [], {
    stdio: ["pipe", "pipe", "inherit"],
    detached: true,
  });
  const exitCode = new Promise<number | null>((resolve) => {
    child.once("exit", (code) => resolve(code));
    child.once("error", () => resolve(null));
  });
  const exited = exitCode.then(() => undefined);
  // A helper that died leaves a closed pipe; the exit promise reports it instead.
  child.stdin.on("error", () => undefined);
  const kill = (signal: NodeJS.Signals) => {
    if (child.pid === undefined) return;
    try {
      process.kill(-child.pid, signal);
    } catch {
      // The group is already gone.
    }
  };
  return { stdin: child.stdin, stdout: child.stdout, kill, exited, exitCode };
};

export interface HelperSession {
  /** The service process: the driver's parent and the TCC principal. */
  readonly pid: number;
  readonly bundleId: string;
  /** One request and its undecoded result, for platform methods such as Windows readiness. */
  readonly request: (method: string, params?: object) => Promise<unknown>;
  readonly permissions: (prompt: boolean) => Promise<typeof HelperGrants.Type>;
  readonly start: (params: {
    readonly socketPath: string;
    readonly capabilityManifestPath?: string;
    readonly environment: ReadonlyArray<{ readonly name: string; readonly value: string }>;
    readonly noOverlay: boolean;
  }) => Promise<typeof Started.Type>;
  readonly stop: () => Promise<void>;
  /** Whether this helper can watch for a focused secure field (#1235). */
  readonly canWatch: boolean;
  /**
   * Whether an agent connection started from this helper's bundle reports a person's input to
   * its lease proxy (#1235, macOS --mcp).
   */
  readonly reportsInput: boolean;
  /**
   * Starts watching every window for a focused secure field, replacing any earlier watch. The
   * new watch is in force from its answer: events the old one sends before it still arrive,
   * and the new one's first state follows it.
   */
  readonly watch: (watchId: string) => Promise<void>;
  /** Stops whatever this helper watches, including a watch whose answer never arrived. */
  readonly unwatch: () => Promise<void>;
  /** Events of the watch in force; returns the unsubscribe. */
  readonly onEvent: (listener: (event: HelperEvent["event"]) => void) => () => void;
  /** Whether this helper captures single windows for the live picture (#1370). */
  readonly canFrame: boolean;
  /** Whether it answers captureCheck: one capture of GOAT's own window, size only. */
  readonly canCheckCapture: boolean;
  /**
   * Replaces the windows the helper captures; none stops it. Frames and no-picture answers
   * carry framesId, and those of an earlier request never reach onFrame once this one is sent.
   */
  readonly frames: (framesId: number, targets: DesktopCuaFrames["targets"]) => Promise<void>;
  readonly onFrame: (listener: (frame: HelperFrame) => void) => () => void;
  /**
   * Ends stdin, the helper's ownership signal, and waits for exit; kills it after a deadline, or
   * at once when forced (a start cancelled before it served anyone).
   */
  readonly close: (options?: { readonly force?: boolean }) => Promise<void>;
  /** Settles when the driver exits on its own or the helper goes away. */
  readonly ended: Promise<void>;
  /** Whether this service hosts agent sessions on its socket (ADR-0023 D3 amendment 3). */
  readonly canHostSessions: boolean;
  /**
   * Registers an agent session: the service runs a driver of its own for each connection that
   * attaches with the session's token and the launch token the reply carries.
   */
  readonly openSession: (params: {
    readonly sessionId: string;
    readonly token: string;
    readonly capabilityManifestPath: string;
    readonly environment: ReadonlyArray<{ readonly name: string; readonly value: string }>;
  }) => Promise<typeof OpenedSession.Type>;
  /** Ends the session's running driver and fences connections already accepted. */
  readonly stopSession: (sessionId: string) => Promise<void>;
  /** Stops the session and forgets it with its token; idempotent. */
  readonly closeSession: (sessionId: string) => Promise<void>;
}

const HELLO_TIMEOUT_MS = 10_000;
const REQUEST_TIMEOUT_MS = 30_000;
const CLOSE_TIMEOUT_MS = 8_000;

const timeout = (ms: number) =>
  new Promise<"timeout">((resolve) => setTimeout(() => resolve("timeout"), ms).unref?.());

/** Settles as the signal aborts; never, without one. */
const abortedBy = (signal: AbortSignal | undefined) =>
  new Promise<"aborted">((resolve) => {
    if (signal?.aborted) resolve("aborted");
    else signal?.addEventListener("abort", () => resolve("aborted"), { once: true });
  });

/** The promise, unless the signal aborts first: then its reason. */
export const unlessAborted = async <A>(promise: Promise<A>, signal: AbortSignal): Promise<A> => {
  const result = await Promise.race([promise.then((value) => ({ value })), abortedBy(signal)]);
  if (result === "aborted") throw signal.reason;
  return result.value;
};

/**
 * Opens a session once the helper greets. An abort before the greeting kills the helper's
 * process group (it has started no driver yet) and rejects with the signal's reason.
 */
export async function openHelperSession(
  process: HelperProcess,
  expectedBundleId: string,
  signal?: AbortSignal,
): Promise<HelperSession> {
  const pending = new Map<string, (reply: typeof Reply.Type) => void>();
  // Which watch each in-flight watch/unwatch request puts in force once answered.
  const watchChanges = new Map<string, string | undefined>();
  let watching: string | undefined;
  const eventListeners = new Set<(event: HelperEvent["event"]) => void>();
  const frameListeners = new Set<(frame: HelperFrame) => void>();
  let framing: number | undefined;
  let gone = false;
  let markEnded!: () => void;
  const ended = new Promise<void>((resolve) => (markEnded = resolve));
  let greet!: (message: typeof Hello.Type | typeof Refused.Type | undefined) => void;
  const greeting = new Promise<typeof Hello.Type | typeof Refused.Type | undefined>(
    (resolve) => (greet = resolve),
  );
  const finish = () => {
    if (gone) return;
    gone = true;
    greet(undefined);
    for (const resolve of pending.values())
      resolve({ id: "", error: { code: "helper_exited", message: "The helper exited." } });
    pending.clear();
    markEnded();
  };
  void process.exited.then(finish);
  const lines = NodeReadline.createInterface({ input: process.stdout });
  lines.on("line", (line) => {
    const message = decodeMessage(line);
    if (message._tag === "None") return;
    const value = message.value;
    if ("type" in value) {
      if (value.type === "hello" || value.type === "refused") greet(value);
      else if (value.type === "event") {
        if (value.watchId === watching)
          for (const listener of eventListeners) listener(value.event);
      } else if (value.type === "frame" || value.type === "frameUnavailable") {
        if (value.framesId === framing) for (const listener of frameListeners) listener(value);
      } else markEnded();
      return;
    }
    // Switched as the answer is read, before any later line: the new watch's first state is next.
    if (watchChanges.has(value.id) && value.error === undefined)
      watching = watchChanges.get(value.id);
    watchChanges.delete(value.id);
    pending.get(value.id)?.(value);
    pending.delete(value.id);
  });
  lines.on("close", finish);

  const close = async (options?: { readonly force?: boolean }) => {
    process.stdin.end();
    if (
      options?.force === true ||
      (await Promise.race([
        process.exited.then(() => "exited" as const),
        timeout(CLOSE_TIMEOUT_MS),
      ])) === "timeout"
    )
      process.kill("SIGKILL");
    await process.exited;
  };

  const hello = await Promise.race([greeting, timeout(HELLO_TIMEOUT_MS), abortedBy(signal)]);
  if (hello === "aborted") {
    process.stdin.end();
    process.kill("SIGKILL");
    await process.exited;
    throw signal?.reason;
  }
  const refuse = async (code: string, message: string): Promise<never> => {
    await close();
    throw new ComputerUseHelperError(code, message);
  };
  if (hello === "timeout") return refuse("no_hello", "GOAT Computer Use did not answer.");
  if (hello === undefined)
    return refuse("helper_exited", "GOAT Computer Use exited before it answered.");
  if (hello.type === "refused") return refuse(hello.reason, hello.message);
  if (hello.protocol !== HELPER_PROTOCOL_VERSION)
    return refuse(
      "protocol_mismatch",
      "GOAT Computer Use speaks protocol " +
        hello.protocol +
        ", expected " +
        HELPER_PROTOCOL_VERSION +
        ".",
    );
  if (hello.bundleId !== expectedBundleId)
    return refuse(
      "bundle_mismatch",
      "GOAT Computer Use is " + hello.bundleId + ", expected " + expectedBundleId + ".",
    );

  let next = 0;
  const request = async (
    method: string,
    params: object = {},
    watchChange?: { readonly to: string | undefined },
  ): Promise<unknown> => {
    if (gone) throw new ComputerUseHelperError("helper_exited", "The helper exited.");
    const id = String(++next);
    const reply = new Promise<typeof Reply.Type>((resolve) => pending.set(id, resolve));
    if (watchChange) watchChanges.set(id, watchChange.to);
    process.stdin.write(JSON.stringify({ id, method, params }) + "\n");
    const answer = await Promise.race([reply, timeout(REQUEST_TIMEOUT_MS)]);
    if (answer === "timeout") {
      pending.delete(id);
      // A late answer must not switch the watch: the caller treats this one as failed.
      watchChanges.delete(id);
      throw new ComputerUseHelperError(
        "timeout",
        "GOAT Computer Use did not answer " + method + ".",
      );
    }
    if (answer.error) throw new ComputerUseHelperError(answer.error.code, answer.error.message);
    return answer.result;
  };

  return {
    pid: hello.pid,
    bundleId: hello.bundleId,
    request,
    permissions: async (prompt) => decodeGrants(await request("permissions", { prompt })),
    start: async (params) => decodeStarted(await request("start", params)),
    stop: async () => {
      await request("stop");
    },
    canWatch: hello.features?.includes("watch") === true,
    reportsInput: hello.features?.includes("humanInput") === true,
    watch: async (watchId) => {
      await request("watch", { watchId, targets: [] }, { to: watchId });
    },
    unwatch: async () => {
      // No watchId: the helper stops any watch it runs, one this session never saw answered too.
      await request("unwatch", {}, { to: undefined });
    },
    onEvent: (listener) => {
      eventListeners.add(listener);
      return () => eventListeners.delete(listener);
    },
    canFrame: hello.features?.includes("frames") === true,
    canCheckCapture: hello.features?.includes("captureCheck") === true,
    frames: async (framesId, targets) => {
      // In force as it is sent: an older request's frames still in the pipe are dropped.
      framing = framesId;
      await request("frames", { framesId, targets });
    },
    onFrame: (listener) => {
      frameListeners.add(listener);
      return () => frameListeners.delete(listener);
    },
    close,
    ended,
    canHostSessions: hello.features?.includes("sessions") === true,
    openSession: async (params) => decodeOpenedSession(await request("openSession", params)),
    stopSession: async (sessionId) => {
      await request("stopSession", { sessionId });
    },
    closeSession: async (sessionId) => {
      await request("closeSession", { sessionId });
    },
  };
}

/** Reads a helper's own grants from a fresh process: macOS caches TCC answers per process. */
/** The apps the helper's driver lists, run inside the helper after its seal check (#1241). */
export async function listHelperApplications(
  process: HelperProcess,
  expectedBundleId: string,
  signal?: AbortSignal,
): Promise<ReadonlyArray<CuaDriverListedApp>> {
  const session = await openHelperSession(process, expectedBundleId, signal);
  try {
    const listed = session.request("listApps");
    return decodeListedApps(await (signal ? unlessAborted(listed, signal) : listed)).apps;
  } finally {
    // Cancelled, it is killed with the driver it runs: nothing waits for its apps any more.
    await session.close({ force: signal?.aborted === true });
  }
}

export async function probeHelperGrants(
  process: HelperProcess,
  expectedBundleId: string,
  prompt: boolean,
  signal?: AbortSignal,
): Promise<typeof HelperGrants.Type & { readonly features: HelperFeatures }> {
  const session = await openHelperSession(process, expectedBundleId, signal);
  try {
    const granted = session.permissions(prompt);
    return {
      ...(await (signal ? unlessAborted(granted, signal) : granted)),
      features: helperFeatures(session),
    };
  } finally {
    await session.close({ force: signal?.aborted === true });
  }
}

/** What a helper said in its hello it can do, beyond protocol 1's first set. */
export type HelperFeatures = Pick<
  HelperSession,
  "canWatch" | "reportsInput" | "canFrame" | "canCheckCapture"
>;
export const helperFeatures = (session: HelperFeatures): HelperFeatures => ({
  canWatch: session.canWatch,
  reportsInput: session.reportsInput,
  canFrame: session.canFrame,
  canCheckCapture: session.canCheckCapture,
});

export type CaptureCheckOutcome =
  | { readonly kind: "pictured"; readonly width: number; readonly height: number }
  | { readonly kind: "failed"; readonly reason: string };
const decodeCaptureSize = Schema.decodeUnknownOption(
  Schema.Struct({ width: Schema.Int, height: Schema.Int }),
);

/**
 * Captures one of GOAT's own windows in a fresh helper, through the lookup and capture every live
 * picture uses, and reads only its size. A helper whose capture aborts its process (the
 * CGS_REQUIRE_INIT crash, exit 134) fails here instead of on the first live picture.
 */
export async function checkHelperCapture(
  process: HelperProcess,
  expectedBundleId: string,
  target: { readonly pid: number; readonly windowId: number },
  signal?: AbortSignal,
): Promise<CaptureCheckOutcome> {
  let session: HelperSession;
  try {
    session = await openHelperSession(process, expectedBundleId, signal);
  } catch (error) {
    return { kind: "failed", reason: helperFailure(error) };
  }
  try {
    const captured = session.request("captureCheck", target);
    const size = decodeCaptureSize(await (signal ? unlessAborted(captured, signal) : captured));
    return size._tag === "Some"
      ? { kind: "pictured", ...size.value }
      : { kind: "failed", reason: "it answered without a picture" };
  } catch (error) {
    // The service process died mid-capture: say how it ended, as the proxy would see it.
    const code = await Promise.race([
      process.exitCode ?? Promise.resolve("unknown" as const),
      timeout(1_000),
    ]);
    return {
      kind: "failed",
      reason:
        typeof code === "number" || code === null
          ? `it exited while capturing (${code === null ? "a signal" : "code " + code})`
          : helperFailure(error),
    };
  } finally {
    // Cancelled, it is killed with the driver it runs.
    await session.close({ force: signal?.aborted === true });
  }
}

const helperFailure = (error: unknown) =>
  error instanceof ComputerUseHelperError ? error.message : String(error);

export interface HelperBundle {
  readonly bundlePath: string;
  readonly executable: string;
  readonly driverPath: string;
  readonly bundleId: string;
}

/**
 * Whether a helper bundle is at a path. absent only when nothing is there, not even a link, and
 * the caller did not insist on it; anything else that does not resolve to a bundle with its
 * executable is unusable, so a broken install never silently becomes "no helper".
 */
export async function classifyHelperBundle(
  candidate: string,
  required: boolean,
  executableOf: (bundlePath: string) => string = (path) => helperBundle(path, "").executable,
): Promise<
  | { readonly kind: "found"; readonly path: string }
  | { readonly kind: "absent" }
  | { readonly kind: "unusable"; readonly message: string }
> {
  const unusable = (error: unknown) => ({
    kind: "unusable" as const,
    message:
      COMPUTER_USE_HELPER_NAME +
      " at " +
      candidate +
      " cannot be used (" +
      ((error as NodeJS.ErrnoException).code ?? "unknown error") +
      ").",
  });
  try {
    await NodeFSP.lstat(candidate);
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "ENOENT" && !required
      ? { kind: "absent" }
      : unusable(error);
  }
  try {
    const path = await NodeFSP.realpath(candidate);
    await NodeFSP.access(executableOf(path), NodeFSP.constants.X_OK);
    return { kind: "found", path };
  } catch (error) {
    return unusable(error);
  }
}

// A macOS bundle's paths are POSIX wherever this module is tested.
export const helperBundle = (bundlePath: string, bundleId: string): HelperBundle => ({
  bundlePath,
  executable: NodePath.posix.join(bundlePath, "Contents", "MacOS", COMPUTER_USE_HELPER_NAME),
  driverPath: NodePath.posix.join(bundlePath, "Contents", "Resources", "cua-driver", "cua-driver"),
  bundleId,
});

/** What the daemon says about itself, read over its socket before anyone else connects. */
export interface DaemonMetadata {
  readonly driverVersion: string;
  readonly contractVersion: string;
  readonly mcpProtocolVersion: string;
  readonly pid: number;
  readonly embedded: boolean;
  readonly hostBundleId?: string | undefined;
}

/** Why a daemon the helper started is not the one GOAT expects, or undefined when it is. */
export function daemonMismatch(
  metadata: DaemonMetadata,
  expected: { readonly pid: number; readonly bundleId: string; readonly driverVersion: string },
): string | undefined {
  if (metadata.pid !== expected.pid)
    return (
      "The driver socket belongs to pid " +
      metadata.pid +
      ", not the driver the helper started (" +
      expected.pid +
      ")."
    );
  if (!metadata.embedded) return "The driver is not running embedded in GOAT Computer Use.";
  if (metadata.hostBundleId !== expected.bundleId)
    return (
      "The driver reports host " +
      (metadata.hostBundleId ?? "none") +
      ", expected " +
      expected.bundleId +
      "."
    );
  if (metadata.driverVersion !== expected.driverVersion)
    return (
      "The helper bundles Cua Driver " +
      metadata.driverVersion +
      ", expected " +
      expected.driverVersion +
      "."
    );
  return undefined;
}

/**
 * The SDK's embedded host lifecycle (start, stop, waitForExit) backed by the helper, so the
 * desktop driver owns either engine the same way. One helper process per generation.
 */
export interface HelperHostOptions {
  readonly onStartStage?: (stage: "driver_start" | "pipe_connect" | "metadata_verify") => void;
  readonly bundle: HelperBundle;
  readonly driverVersion: string;
  readonly capabilityManifestPath: string;
  readonly environment: ReadonlyArray<{ readonly name: string; readonly value: string }>;
  readonly spawn: (executable: string) => HelperProcess;
  readonly readMetadata: (socketPath: string) => Promise<DaemonMetadata>;
  /**
   * Agent connections: start no daemon. Each connection's proxy runs the helper itself with
   * --mcp, which runs the driver as its direct child on stdio, so no socket exists (#1210).
   * macOS readiness uses its own MCP pair through McpHelperHost.
   */
  readonly direct?: boolean;
  /**
   * The Windows generation's named pipe. macOS creates no socket directory.
   */
  readonly socket?: () => Promise<{ readonly path: string; readonly release: () => Promise<void> }>;
  /**
   * Agents reach the driver through the helper's MCP relay instead of the driver binary. Windows
   * sets it: the relay keeps screenshots of covered windows from showing what covers them (#1329).
   */
  readonly mcpThroughHelper?: boolean;
  /**
   * The channel's shared helper service (direct mode). Hosts of one channel claim the same
   * service; without one, this host gets a manager of its own.
   */
  readonly service?: HelperServiceManager;
}

/** A channel's helper service manager, opening each service through its launcher. */
export const makeHelperService = (
  bundleId: string,
  spawn: (executable: string) => HelperProcess,
): HelperServiceManager =>
  makeHelperServiceManager({
    open: (executable, signal) => openHelperSession(spawn(executable), bundleId, signal),
  });

/** One start of a host and everything it opened, released together. */
interface HelperRun {
  readonly abort: AbortController;
  starting?: Promise<EmbeddedDriverConnection>;
  connection?: EmbeddedDriverConnection | undefined;
  session?: HelperSession | undefined;
  claim?: HelperServiceClaim | undefined;
  releaseSocket?: (() => Promise<void>) | undefined;
}

export function makeHelperHost(options: HelperHostOptions) {
  let run: HelperRun | undefined;
  let generation = 0;
  const service = options.direct
    ? (options.service ?? makeHelperService(options.bundle.bundleId, options.spawn))
    : undefined;

  /**
   * Idempotent: what a run opened is taken from it before it is released. A run stopped before it
   * started is killed outright, as is one whose release a stop overtakes: its helper may be busy
   * starting and unable to answer a stop request.
   */
  const release = async (current: HelperRun) => {
    const { session, claim, releaseSocket } = current;
    const signal = current.abort.signal;
    const cancelled = signal.aborted && current.connection === undefined;
    current.session = undefined;
    current.claim = undefined;
    current.releaseSocket = undefined;
    current.connection = undefined;
    if (claim) await claim.release();
    else if (session) {
      if (!cancelled) await unlessAborted(session.stop(), signal).catch(() => undefined);
      await session.close({ force: signal.aborted });
    }
    await releaseSocket?.();
  };

  const begin = async (current: HelperRun): Promise<EmbeddedDriverConnection> => {
    const signal = current.abort.signal;
    if (service) {
      const held = await service.claim(options.bundle.executable, "desktop", {
        observe: true,
        signal,
      });
      current.claim = held;
      current.session = held.service.session;
      return {
        socketPath: "",
        pid: held.service.pid,
        generation: String(held.service.generation),
        driverVersion: options.driverVersion,
        contractVersion: "",
        mcpProtocolVersion: "",
        mcp: {
          command: options.bundle.executable,
          args: ["--mcp", "--capability-manifest", options.capabilityManifestPath],
          environment: [...options.environment],
        },
      };
    }
    const opened = await openHelperSession(
      options.spawn(options.bundle.executable),
      options.bundle.bundleId,
      signal,
    );
    current.session = opened;
    if (!options.socket)
      throw new ComputerUseHelperError("missing_pipe", "The Windows helper needs a named pipe.");
    const socket = await unlessAborted(options.socket(), signal);
    current.releaseSocket = socket.release;
    options.onStartStage?.("driver_start");
    const started = await unlessAborted(
      opened.start({
        socketPath: socket.path,
        capabilityManifestPath: options.capabilityManifestPath,
        environment: options.environment,
        noOverlay: false,
      }),
      signal,
    );
    options.onStartStage?.("pipe_connect");
    const metadata = await unlessAborted(options.readMetadata(started.socketPath), signal);
    const mismatch = daemonMismatch(metadata, {
      pid: started.driverPid,
      bundleId: options.bundle.bundleId,
      driverVersion: options.driverVersion,
    });
    if (mismatch) throw new ComputerUseHelperError("incompatible_daemon", mismatch);
    return {
      socketPath: started.socketPath,
      pid: started.driverPid,
      generation: String(++generation),
      driverVersion: metadata.driverVersion,
      contractVersion: metadata.contractVersion,
      mcpProtocolVersion: metadata.mcpProtocolVersion,
      // The same proxy invocation the SDK host hands out: arguments carry the whole route.
      mcp: {
        command: options.mcpThroughHelper ? options.bundle.executable : options.bundle.driverPath,
        args: [
          "mcp",
          "--embedded",
          "--socket",
          started.socketPath,
          "--host-bundle-id",
          options.bundle.bundleId,
        ],
        environment: [],
      },
    };
  };

  return {
    servicePid: () => run?.session?.pid,
    /** The running generation's helper session, for its watch; undefined between generations. */
    session: () => run?.session,
    start: (): Promise<EmbeddedDriverConnection> => {
      if (run?.connection) return Promise.resolve(run.connection);
      // Racing starts share one launch.
      if (run?.starting) return run.starting;
      const current: HelperRun = { abort: new AbortController() };
      run = current;
      current.starting = begin(current).then(
        (connection) => (current.connection = connection),
        async (error: unknown) => {
          // Still the run while it is released, so a stop can overtake that release.
          await release(current);
          if (run === current) run = undefined;
          throw error;
        },
      );
      return current.starting;
    },
    /**
     * Cancels a start still running or failing, so a stop never waits out its deadlines, and
     * releases what it opened. A later start launches its own run.
     */
    stop: async () => {
      const current = run;
      run = undefined;
      if (!current) return;
      if (!current.connection)
        current.abort.abort(
          new ComputerUseHelperError("aborted", "Computer use stopped while it was starting."),
        );
      await current.starting?.catch(() => undefined);
      await release(current);
    },
    waitForExit: async (_generation: string, opts?: { readonly signal?: AbortSignal }) => {
      const ended = run?.session?.ended ?? Promise.resolve();
      await new Promise<void>((resolve, reject) => {
        const abort = () => reject(new ComputerUseHelperError("aborted", "Stopped waiting."));
        if (opts?.signal?.aborted) return abort();
        opts?.signal?.addEventListener("abort", abort, { once: true });
        void ended.then(() => {
          opts?.signal?.removeEventListener("abort", abort);
          resolve();
        });
      });
    },
    uniffiDestroy: () => undefined,
  };
}
