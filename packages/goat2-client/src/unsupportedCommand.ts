// The answer a client gives itself for a command an older host refused as a frame it does not know (an anonymous
// `bad_frame` / `unknown_frame` error with no reqId), and the parsing that ties that error to the command it names.
// Used by Web (apps/web/src/host/client/frames.ts).
import type { CommandResult } from "./wire.ts";

export const UNSUPPORTED_COMMAND_MESSAGE = "Unsupported command on this host.";

/** A failed command_result: unavailable / unsupported, not retryable, with the host's message when it gave one. */
export function unsupportedCommandResult(reqId: string, message: string | undefined): CommandResult {
  return {
    type: "command_result",
    reqId,
    ok: false,
    error: { code: "unavailable", reason: "unsupported", message: message || UNSUPPORTED_COMMAND_MESSAGE, retryable: false },
  };
}

/** The frame type serde named in "not a valid <type> frame" or "unknown variant \`<type>\`", if any. */
export function rejectedCommandType(message: string): string | undefined {
  return /not a valid ([a-z_]+) frame/.exec(message)?.[1] ?? /unknown variant [`'"]([a-z_]+)[`'"]/.exec(message)?.[1];
}

const escapeRegExp = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** True when the refusal names one of `types` (a prefix match after serde's lead-in). */
export function namesRejectedCommand(message: string | undefined, types: ReadonlyArray<string>): boolean {
  if (!message || types.length === 0) return false;
  return new RegExp(`(?:not a valid |unknown variant [\`'"])(?:${types.map(escapeRegExp).join("|")})`).test(message);
}
