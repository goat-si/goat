// Web shim over @goat2/client computerUsePermissions (the reply check and HostCapabilityFeed live there); Web
// reports a malformed computer_use_permissions reply on the console.
import {
  installComputerUseDriver as installComputerUseDriverChecked,
  readComputerUsePermissions as readComputerUsePermissionsChecked,
} from "@goat2/client";
import type { ComputerUseDriverInstall, ComputerUsePermissions, MachineRef } from "@goat2/contracts-rs";
import type { CommandBody, CommandResult } from "./wire.ts";

export type { ComputerUseHelperSource, ComputerUsePermissions } from "@goat2/contracts-rs";
export {
  ComputerUseDriverInstallError,
  HostCapabilityFeed,
  type ComputerUseDisplayServer,
  type ComputerUseDriverInstall,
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

/** Each install gets a fresh key and never enables computer use.
 * Remote installs require remoteComputerUse over Pen 2 and failures carry the host message. */
export function installComputerUseDriver(
  client: { command(body: CommandBody, clientRequestId?: string): Promise<CommandResult> },
  machine?: MachineRef | null,
): Promise<ComputerUseDriverInstall> {
  return installComputerUseDriverChecked((body, clientRequestId) => client.command(body, clientRequestId), {
    machine: machine ?? null,
  });
}
