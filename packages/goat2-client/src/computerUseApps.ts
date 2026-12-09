// C5-47 per-thread computer-use approved apps: the wire check and the list/revoke commands, shared by Web and Mobile.
// Bound 1:1 to generated `@goat2/contracts-rs` wire types:
//   - `list_computer_use_apps` -> `CommandValue.computerUseApps` (`ComputerUseApps`)
//   - `revoke_computer_use_app` -> `CommandValue.computerUseApps` (`ComputerUseApps`)
//   - `host_status.computerUseApps` capability gate
// A malformed reply goes to the caller's `report` (Web logs it on the console) before the call throws.
import type { CommandError, ComputerUseApp, ComputerUseApps, ThreadId } from "@goat2/contracts-rs";
import type { CommandBody, CommandResult } from "./wire.ts";

export type { ComputerUseApp, ComputerUseApps };

type Command = (body: CommandBody, clientRequestId?: string) => Promise<CommandResult>;

export type ComputerUseAppsReport = (message: string, detail: { readonly reqId: string } | undefined) => void;

const NON_RETRYABLE_ERROR_CODES: ReadonlySet<CommandError["code"]> = new Set([
  "invalid_request",
  "unauthenticated",
  "permission_denied",
  "not_found",
  "conflict",
  "failed_precondition",
  "expired",
  "cancelled",
]);

export class ComputerUseAppsError extends Error {
  readonly code: CommandError["code"] | "invalid_response";
  readonly reason: string | null;
  readonly retryable: boolean;

  constructor(
    message: string,
    options: {
      readonly code: CommandError["code"] | "invalid_response";
      readonly reason?: string | null;
      readonly retryable: boolean;
    },
  ) {
    super(message);
    this.name = "ComputerUseAppsError";
    this.code = options.code;
    this.reason = options.reason ?? null;
    this.retryable = options.retryable;
  }
}

export function isRetryableComputerUseAppsError(err: unknown): boolean {
  if (err instanceof ComputerUseAppsError) return err.retryable;
  return true;
}

const MAX_COMPUTER_USE_APPS = 256;
const MAX_APP_NAME_UTF16 = 256;
const CONTROL_CHAR_PATTERN = /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/u;

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function isValidAppName(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length >= 1 &&
    value.length <= MAX_APP_NAME_UTF16 &&
    value.trim() === value &&
    !CONTROL_CHAR_PATTERN.test(value)
  );
}

/**
 * Validates `CommandValue.computerUseApps` against C5-47 bounds and the expected thread scope.
 * Returns null if the reply is malformed or belongs to a different thread.
 */
export function parseComputerUseApps(value: unknown, expectedThreadId: ThreadId): ComputerUseApps | null {
  if (!isRecord(value)) return null;
  if (typeof value.threadId !== "string" || value.threadId !== expectedThreadId) return null;
  if (!Array.isArray(value.apps) || value.apps.length > MAX_COMPUTER_USE_APPS) return null;
  const seen = new Set<string>();
  const apps: ComputerUseApp[] = [];
  for (const entry of value.apps) {
    if (!isRecord(entry) || !isValidAppName(entry.app) || seen.has(entry.app)) return null;
    seen.add(entry.app);
    apps.push({ app: entry.app });
  }
  return { threadId: value.threadId, apps };
}

/**
 * Lists always-allowed apps for `threadId`.
 * Sent only while `host_status.computerUseApps` is true.
 */
export async function readComputerUseApps(
  enabled: boolean,
  threadId: ThreadId,
  command: Command,
  report: ComputerUseAppsReport,
): Promise<ComputerUseApps | null> {
  if (!enabled) return null;
  const result = await command({ type: "list_computer_use_apps", threadId });
  if (!result.ok) {
    const code = result.error?.code ?? "unavailable";
    const reason = result.error?.reason ?? null;
    const permanentlyUnavailable = code === "unavailable" && reason === "not_available";
    const retryable =
      !NON_RETRYABLE_ERROR_CODES.has(code) &&
      !permanentlyUnavailable &&
      (result.error?.retryable !== false || code === "internal" || code === "unavailable" || code === "timeout");
    throw new ComputerUseAppsError(result.error?.message ?? "Could not load approved apps.", {
      code,
      reason,
      retryable,
    });
  }
  const parsed = parseComputerUseApps(result.value?.computerUseApps, threadId);
  if (parsed === null) {
    report("Invalid computer-use apps response", result.reqId ? { reqId: result.reqId } : undefined);
    throw new ComputerUseAppsError("Could not load approved apps.", {
      code: "invalid_response",
      retryable: false,
    });
  }
  return parsed;
}

/**
 * Revokes `Always allow` for one app in `threadId` and returns the updated app list.
 * Sent only while `host_status.computerUseApps` is true.
 */
export async function revokeComputerUseApp(
  enabled: boolean,
  threadId: ThreadId,
  app: string,
  command: Command,
  report: ComputerUseAppsReport,
  clientRequestId?: string,
): Promise<ComputerUseApps> {
  if (!enabled) {
    throw new Error("Computer-use app approvals are not available on this host.");
  }
  if (!isValidAppName(app)) {
    throw new Error("Invalid app name.");
  }
  const result = await command({ type: "revoke_computer_use_app", threadId, app }, clientRequestId);
  if (!result.ok) {
    throw new Error(result.error?.message ?? "Could not revoke app access.");
  }
  const parsed = parseComputerUseApps(result.value?.computerUseApps, threadId);
  if (parsed === null) {
    report("Invalid computer-use apps response after revoke", result.reqId ? { reqId: result.reqId } : undefined);
    throw new Error("Could not verify revoked app access.");
  }
  return parsed;
}
