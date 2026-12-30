// Always target the remote machine to avoid changing a local bot with the same ID. Require remoteBots for update_bot or
// remoteThreadCommands for change_thread, and lock the picker if the remote model list is unavailable.
import type { MachineRef } from "@goat2/contracts-rs";

export interface RemoteBotModelInput {
  /** The machine the bot's session runs on; null or undefined for a bot of this host. */
  readonly machine: MachineRef | null | undefined;
  /** The chat shows one of the bot's chat tabs (change_thread on the tab), not its default model (update_bot). */
  readonly tab: boolean;
  /** host_status.remoteBots; null before a status. */
  readonly remoteBots: boolean | null;
  /** host_status.remoteThreadCommands; null before a status. */
  readonly remoteThreadCommands: boolean | null;
  /** Why that machine's model list could not be read, or null (read, or still loading). */
  readonly catalogError: string | null;
}

/** The picker's lock: null when it can change the model, else the reason it shows. */
export function remoteBotModelLock(input: RemoteBotModelInput, unsupported: (machine: MachineRef) => string): string | null {
  const { machine } = input;
  if (!machine) return null;
  const forwarded = input.tab ? input.remoteThreadCommands === true : input.remoteBots === true;
  if (!forwarded) return unsupported(machine);
  return input.catalogError;
}
