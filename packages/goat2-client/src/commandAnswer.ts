// The answers a client gives itself for a command that never got a host answer (not connected, no answer in time, a
// repeated start or mutation whose first outcome is unknown, a followed cleanup run that ended badly), and the shaping
// of a host's command_result into the typed answers the UI reads (refused as unsupported, a parse error, one keyed
// value, the host's appearance settings). Used by Web (apps/web/src/host/client/).
import type { ClientAppearanceSettings, CommandError, EnvironmentThemeRecord, MachineColorRecord } from "@goat2/contracts-rs";
import type { CommandResult } from "./wire.ts";

/** A failed command_result carrying `error`. */
export function failedCommandResult(reqId: string, error: CommandError): CommandResult {
  return { type: "command_result", reqId, ok: false, error };
}

/** The client is not connected: nothing was sent, so trying again is safe. */
export function notConnectedResult(reqId: string): CommandResult {
  return failedCommandResult(reqId, { code: "unavailable", reason: "not_connected", message: "Not connected to the host.", retryable: true });
}

/** A forwarded read or fleet command the host did not answer in time; it may still run. */
export function noAnswerResult(reqId: string): CommandResult {
  return failedCommandResult(reqId, { code: "unknown_outcome", reason: "no_answer", message: "No answer from the host yet.", retryable: false });
}

/** A command the host did not answer in time: a read may be asked again, a write may still apply. */
export function commandTimeoutResult(reqId: string, readOnly: boolean): CommandResult {
  return failedCommandResult(
    reqId,
    readOnly
      ? { code: "timeout", reason: "no_answer", message: "Timed out waiting for the host to respond.", retryable: true }
      : { code: "unknown_outcome", reason: "no_answer", message: "No answer from the host yet; it may still apply. Check before trying again.", retryable: false },
  );
}

const unknownOutcome = (reqId: string, message: string): CommandResult =>
  failedCommandResult(reqId, { code: "unknown_outcome", reason: "unknown_outcome", message, retryable: false });

/** What a person reads after a thread start whose outcome is unknown. */
export function uncertainStartMessage(requestKey: string): string {
  return `This thread may have started. Check the sidebar for it. This draft cannot be started again, but you can start a different draft. Request key: ${requestKey}`;
}

/** A thread start whose outcome is unknown: the same draft is refused, because a reconnected host cannot prove whether
 * the first request applied. */
export function uncertainStartResult(reqId: string, requestKey: string): CommandResult {
  return unknownOutcome(reqId, uncertainStartMessage(requestKey));
}

/** A different draft while a thread start is still pending. */
export function pendingStartResult(reqId: string): CommandResult {
  return unknownOutcome(reqId, "The previous thread start is still pending. Wait for its result before starting another.");
}

/** The same mutation after an unknown outcome. */
export function uncertainMutationResult(reqId: string, requestKey: string): CommandResult {
  return unknownOutcome(reqId, `The previous action may have completed. Check its state before trying again. Request key: ${requestKey}`);
}

/** A failure whose effect the host may or may not have applied. */
export function isUnknownOutcome(result: CommandResult): boolean {
  return !result.ok && (result.error?.code === "unknown_outcome" || result.error?.reason === "unknown_outcome");
}

/** The cleanup feed closed before the followed run's end arrived. */
export function cleanupLostResult(reqId: string): CommandResult {
  return failedCommandResult(reqId, {
    code: "unknown_outcome",
    reason: "no_answer",
    message: "Lost the connection while cleanup ran; it may still finish. Check before trying again.",
    retryable: false,
  });
}

/** The followed cleanup run ended with an error. */
export function cleanupRunFailedResult(reqId: string, message: string): CommandResult {
  return failedCommandResult(reqId, { code: "internal", reason: "cleanup_failed", message, retryable: true });
}

/** True when the error says the host does not know the command (an older host). */
export function isUnsupportedCommandError(error: CommandError | undefined): boolean {
  if (!error) return false;
  const code = error.code.toLowerCase();
  const reason = error.reason.toLowerCase();
  const msg = error.message.toLowerCase();
  return (
    code === "not_available" ||
    code === "unknown_command" ||
    code === "bad_frame" ||
    reason === "not_available" ||
    reason === "unknown_command" ||
    reason === "unsupported" ||
    reason === "bad_frame" ||
    msg.includes("unknown variant") ||
    msg.includes("unknown command") ||
    msg.includes("not supported") ||
    msg.includes("bad_frame")
  );
}

/** A failed answer that says whether the host does not support the command. */
export type RefusedAnswer = { readonly ok: false; readonly unsupported: boolean; readonly error?: CommandError };

export function refusedAnswer(error: CommandError | undefined): RefusedAnswer {
  return { ok: false, unsupported: isUnsupportedCommandError(error), ...(error ? { error } : {}) };
}

/** The host answered `command` with a value this client cannot read. */
export function parseErrorAnswer(command: string): RefusedAnswer & { readonly unsupported: false; readonly error: CommandError } {
  return {
    ok: false,
    unsupported: false,
    error: { code: "internal", reason: "parse_error", message: `Host returned an unexpected ${command} response.`, retryable: false },
  };
}

/** One keyed value of a command's answer, or why there is none. */
export type ValueAnswer<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly message: string; readonly retryable: boolean };

/** `result.value[key]` of a successful result; otherwise the host's message, or `fallback` when it gave none or the
 * value is missing. The value is the host's, typed by the caller. */
export function commandValueAnswer<T>(result: CommandResult, key: string, fallback: string): ValueAnswer<T> {
  const value = (result.value as Record<string, unknown> | undefined)?.[key] as T | undefined;
  if (!result.ok || value === undefined) {
    return { ok: false, message: result.error?.message ?? fallback, retryable: result.error?.retryable === true };
  }
  return { ok: true, value };
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/** read_appearance's value (wrapped in `appearance` or bare): unknown fields default (`system`, no custom themes) and
 * the legacy `activeThemeId` stands in for `themeId`; null when it is not an object. */
export function parseAppearanceRead(value: unknown): ClientAppearanceSettings | null {
  const raw = (isRecord(value) ? value["appearance"] : undefined) ?? value;
  if (!isRecord(raw)) return null;
  const themeMode = typeof raw["themeMode"] === "string" ? raw["themeMode"] : "system";
  const themeId = typeof raw["themeId"] === "string" ? raw["themeId"] : typeof raw["activeThemeId"] === "string" ? raw["activeThemeId"] : undefined;
  const customThemes = Array.isArray(raw["customThemes"]) ? (raw["customThemes"] as EnvironmentThemeRecord[]) : [];
  const environmentTheme = raw["environmentTheme"] && typeof raw["environmentTheme"] === "object" ? (raw["environmentTheme"] as EnvironmentThemeRecord) : undefined;
  const machineColor = raw["machineColor"] && typeof raw["machineColor"] === "object" ? (raw["machineColor"] as MachineColorRecord) : undefined;
  // Layout slots, theme history and an open agent theme review (host_status.appearanceReview hosts); the appearance
  // store checks their shapes before use.
  const layout = isRecord(raw["layout"]) ? (raw["layout"] as ClientAppearanceSettings["layout"]) : undefined;
  const themeHistory = Array.isArray(raw["themeHistory"]) ? (raw["themeHistory"] as ClientAppearanceSettings["themeHistory"]) : undefined;
  const themeReview = isRecord(raw["themeReview"]) ? (raw["themeReview"] as ClientAppearanceSettings["themeReview"]) : undefined;
  const generation = typeof raw["themeReviewGeneration"] === "number" ? raw["themeReviewGeneration"] : undefined;
  return {
    themeMode,
    ...(themeId !== undefined ? { themeId } : {}),
    customThemes,
    ...(environmentTheme !== undefined ? { environmentTheme } : {}),
    ...(machineColor !== undefined ? { machineColor } : {}),
    ...(layout !== undefined ? { layout } : {}),
    ...(themeHistory !== undefined ? { themeHistory } : {}),
    ...(themeReview !== undefined ? { themeReview } : {}),
    ...(generation !== undefined ? { themeReviewGeneration: generation } : {}),
  };
}

/** update_appearance's stored settings (`value.appearance`), when the host sent them as an object. */
export function parseAppearanceUpdate(value: unknown): ClientAppearanceSettings | undefined {
  const raw = isRecord(value) ? value["appearance"] : undefined;
  return isRecord(raw) ? (raw as ClientAppearanceSettings) : undefined;
}
