// Web shim over @goat2/client computerUsePermissions (the reply check and HostCapabilityFeed live there); Web
// reports a malformed computer_use_permissions reply on the console.
import { readComputerUsePermissions as readComputerUsePermissionsChecked } from "@goat2/client";
import type { ComputerUsePermissions } from "@goat2/contracts-rs";
import type { CommandBody, CommandResult } from "./wire.ts";

export type { ComputerUseHelperSource, ComputerUsePermissions } from "@goat2/contracts-rs";
export {
  HostCapabilityFeed,
  type ComputerUseDisplayServer,
  type ComputerUseInputMode,
  type ComputerUsePermissionsPayload,
  type HostCapabilityField,
  type PlatformPreflightItem,
  type PlatformPreflightStatus,
} from "@goat2/client";

/** Sent only while host_status.computerUsePermissions is true (P3-U's host handler sets it). */
export function readComputerUsePermissions(
  enabled: boolean,
  command: (body: CommandBody) => Promise<CommandResult>,
): Promise<ComputerUsePermissions | null> {
  return readComputerUsePermissionsChecked(enabled, command, (message, detail) => console.error(message, detail));
}
