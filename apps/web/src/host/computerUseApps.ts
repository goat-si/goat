// Web shim over @goat2/client computerUseApps (the C5-47 reply check and list/revoke commands live there); Web
// reports a malformed computer_use_apps reply on the console.
import {
  readComputerUseApps as readComputerUseAppsChecked,
  revokeComputerUseApp as revokeComputerUseAppChecked,
  type ComputerUseAppsReport,
} from "@goat2/client";
import type { ComputerUseApps, ThreadId } from "@goat2/contracts-rs";
import type { CommandBody, CommandResult } from "./wire.ts";

export type { ComputerUseApp, ComputerUseApps } from "@goat2/contracts-rs";
export { ComputerUseAppsError, isRetryableComputerUseAppsError, parseComputerUseApps } from "@goat2/client";

type Command = (body: CommandBody, clientRequestId?: string) => Promise<CommandResult>;

const consoleReport: ComputerUseAppsReport = (message, detail) => console.error(message, detail);

/** Lists always-allowed apps for `threadId`; sent only while `host_status.computerUseApps` is true. */
export function readComputerUseApps(enabled: boolean, threadId: ThreadId, command: Command): Promise<ComputerUseApps | null> {
  return readComputerUseAppsChecked(enabled, threadId, command, consoleReport);
}

/** Revokes `Always allow` for one app in `threadId`; sent only while `host_status.computerUseApps` is true. */
export function revokeComputerUseApp(
  enabled: boolean,
  threadId: ThreadId,
  app: string,
  command: Command,
  clientRequestId?: string,
): Promise<ComputerUseApps> {
  return revokeComputerUseAppChecked(enabled, threadId, app, command, consoleReport, clientRequestId);
}
