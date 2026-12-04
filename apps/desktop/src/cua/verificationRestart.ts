import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Result from "effect/Result";
import { ComputerUseHelperError } from "./ComputerUseHelper.ts";
import type { OwnedHost } from "./DesktopCuaOwnedHost.ts";

const stages = {
  stop: "stop the previous driver",
  prepare_manifest: "prepare the verification manifest",
  helper_start: "start the computer use helper",
  driver_start: "start the driver and wait for its named pipe",
  pipe_connect: "connect to the driver's named pipe",
  metadata_verify: "read and verify the driver identity over its named pipe",
} as const;

export type RestartStage = keyof typeof stages;

const nativeFailures = {
  driver_missing: "The bundled driver is missing.",
  driver_untrusted: "The bundled driver failed its integrity check.",
  spawn_failed: "Windows could not launch the driver.",
  already_running: "The helper already has a running driver.",
  helper_elevated: "The helper is running as administrator.",
  no_interactive_desktop: "Windows has no signed-in desktop session available.",
  exited_before_ready: "The driver exited during startup.",
  socket_in_use: "The driver's named pipe is already in use.",
  socket_untrusted: "The helper could not verify the owner of the driver's named pipe.",
  startup_timeout: "The helper timed out waiting for the driver's named pipe.",
  incompatible_daemon:
    "The driver identity did not match the helper's expected process, host or version.",
  missing_pipe: "The helper has no named pipe configured for this driver.",
  malformed_reply: "The helper sent an unreadable reply during startup.",
  no_hello: "The helper did not send a greeting.",
  helper_exited: "The helper exited before it answered.",
  protocol_mismatch: "The helper uses an incompatible protocol.",
  bundle_mismatch: "The helper's application ID did not match.",
  untrusted_parent: "The helper refused its parent application.",
  timeout: "The helper did not answer its request in time.",
  aborted: "The startup request was cancelled.",
  bad_request: "The helper rejected the startup request.",
  internal: "The helper reported an internal error.",
} as const;

// Node can reject SDK loading or a pipe connection before the helper returns a protocol error.
const systemCodes = new Set([
  "ENOENT",
  "EACCES",
  "EPERM",
  "EPIPE",
  "ETIMEDOUT",
  "ECONNREFUSED",
  "ECONNRESET",
  "MODULE_NOT_FOUND",
  "ERR_MODULE_NOT_FOUND",
  "ERR_DLOPEN_FAILED",
]);

function knownCode(code: string): code is keyof typeof nativeFailures {
  return Object.hasOwn(nativeFailures, code);
}

// The Windows helper includes these numbers in fixed messages. Other messages can contain
// local paths or command lines and must not be copied into setup or the trace.
function nativeDiagnostic(error: ComputerUseHelperError) {
  const match = /^(.*) \((\d{1,10})\)\.$/.exec(error.message);
  if (!match) return;
  const value = Number(match[2]);
  if (value > 0xffffffff) return;
  switch (error.code) {
    case "exited_before_ready":
      if (match[1] === "Cua Driver exited during startup")
        return {
          detail: `The driver exited during startup with code ${value}.`,
          driverExitCode: value,
        };
      break;
    case "spawn_failed":
      if (match[1] === "Could not start Cua Driver")
        return {
          detail: `Windows could not launch the driver (Win32 error ${value}).`,
          win32ErrorCode: value,
        };
      if (match[1] === "Could not contain Cua Driver in the helper's job")
        return {
          detail: `Windows could not assign the driver to the helper's job (Win32 error ${value}).`,
          win32ErrorCode: value,
        };
      break;
    case "socket_untrusted":
      if (match[1] === "The driver pipe could not be opened")
        return {
          detail: `The helper could not open the driver's named pipe (Win32 error ${value}).`,
          win32ErrorCode: value,
        };
  }
}

function restartFailure(stage: RestartStage, failure?: unknown) {
  const error = Cause.isUnknownError(failure) ? failure.cause : failure;
  const native = error instanceof ComputerUseHelperError ? error : undefined;
  const code = native && knownCode(native.code) ? native.code : undefined;
  const rawCode = error instanceof Error && "code" in error ? error.code : undefined;
  const systemCode =
    !native && typeof rawCode === "string" && systemCodes.has(rawCode) ? rawCode : undefined;
  if (code === "incompatible_daemon") stage = "metadata_verify";
  if (
    code === "socket_in_use" ||
    code === "socket_untrusted" ||
    code === "startup_timeout" ||
    code === "missing_pipe"
  )
    stage = "pipe_connect";
  if (code === "exited_before_ready" || code === "spawn_failed") stage = "driver_start";
  const diagnostic = native && nativeDiagnostic(native);
  const deadline = Cause.isTimeoutError(error);
  let detail = `GOAT could not ${stages[stage]}.`;
  if (diagnostic) detail = diagnostic.detail;
  else if (code) detail = nativeFailures[code];
  else if (deadline)
    detail = `The 20-second startup check timed out while trying to ${stages[stage]}.`;
  else if (systemCode) detail = `GOAT could not ${stages[stage]} (${systemCode}).`;

  const fallbackCode = deadline ? "deadline" : native ? "unknown_helper_error" : undefined;
  const restartCode = code ?? systemCode ?? fallbackCode;
  return {
    detail,
    trace: {
      restartStage: stage,
      ...(restartCode === undefined ? {} : { restartCode }),
      ...(diagnostic?.driverExitCode === undefined
        ? {}
        : { driverExitCode: diagnostic.driverExitCode }),
      ...(diagnostic?.win32ErrorCode === undefined
        ? {}
        : { win32ErrorCode: diagnostic.win32ErrorCode }),
    },
  };
}

export type RestartTrace = ReturnType<typeof restartFailure>["trace"];

export const verifyRestart = Effect.fn("desktop.cua.verifyRestart")(function* <E>(
  stopped: boolean,
  spawn: (onStage: (stage: RestartStage) => void) => Effect.Effect<OwnedHost | undefined, E>,
  own: (host: OwnedHost) => void,
) {
  if (!stopped) return Result.fail(restartFailure("stop"));
  let stage: RestartStage = "prepare_manifest";
  return yield* spawn((next) => {
    stage = next;
  }).pipe(
    Effect.flatMap((host) =>
      Effect.tryPromise(() => {
        if (!host) throw new ComputerUseHelperError("aborted", "Host closed.");
        own(host);
        return host.started;
      }),
    ),
    Effect.timeout("20 seconds"),
    Effect.mapError((error) => restartFailure(stage, error)),
    Effect.result,
  );
});
