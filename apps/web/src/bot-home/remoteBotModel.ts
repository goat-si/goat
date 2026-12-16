// Whether the bot chat's model picker can change the model of a bot whose session runs on another machine (a synced
// Hub bot, bot.card.machine). The bot's default model is changed with update_bot naming that machine, which this host
// forwards only when its host_status says remoteBots (the Hub refuses with remote_outdated when it is older); a chat tab
// keeps its own model through change_thread, forwarded when remoteThreadCommands. A machine whose model list cannot be
// read now (offline, unreachable, older) keeps the picker locked with that reason: nothing is ever sent without the
// machine, so this host never changes a same-id bot of its own.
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
