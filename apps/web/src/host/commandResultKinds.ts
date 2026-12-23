// What a refused host command result means for a client feature: an older host without the command, or no connection.
import type { CommandResult } from "./wire.ts";

/** The host does not know the command (an older host): the feature reads as unavailable, not as failed. */
export function isUnsupportedCommand(result: CommandResult): boolean {
  const code = String(result.error?.code ?? "");
  const reason = result.error?.reason ?? "";
  const message = result.error?.message ?? "";
  return (
    code === "bad_frame" ||
    code === "unsupported" ||
    code === "unsupported_command" ||
    code === "not_available" ||
    code === "unimplemented" ||
    reason === "unsupported" ||
    reason === "unsupported_command" ||
    reason === "not_available" ||
    reason === "unimplemented" ||
    reason === "bad_frame" ||
    /not a valid [a-z0-9_]+ frame/i.test(message) ||
    /unsupported command/i.test(message) ||
    /unknown command/i.test(message) ||
    /unknown variant/i.test(message)
  );
}

/** The command did not reach the host: the client is not connected. */
export function isDisconnectedResult(result: CommandResult): boolean {
  const code = String(result.error?.code ?? "");
  const reason = result.error?.reason ?? "";
  return code === "not_connected" || code === "disconnected" || reason === "not_connected" || reason === "disconnected";
}
