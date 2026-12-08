// Settings > Bots & Channels for another machine of the fleet (host_status remoteBots): the page's bot and Slack commands
// go to that machine over Pen 2 with `machine`. A command that already names a machine (the model list of that machine)
// passes unchanged; any other command is refused here instead of running on this host. Everything else (connection
// state, host status) reads this host's client.
import type { MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "./client.ts";
import type { CommandBody, CommandResult } from "./wire.ts";

const REMOTE_BOT_COMMAND_TYPES: ReadonlySet<string> = new Set([
  "list_bots",
  "create_bot",
  "update_bot",
  "archive_bot",
  "restore_bot",
  "delete_bot",
  "slack_channel",
]);

const label = (machine: MachineRef) => machine.name.trim() || machine.nodeId;

/** A client for one machine's Settings > Bots & Channels; `onChanged` runs after a successful change there. */
export function remoteBotsClient(base: HostClient, machine: MachineRef, onChanged: () => void): HostClient {
  const command = async (body: CommandBody, ...rest: unknown[]): Promise<CommandResult> => {
    const scoped = REMOTE_BOT_COMMAND_TYPES.has(body.type);
    if (!scoped && (body as { machine?: MachineRef }).machine === undefined) {
      return {
        type: "command_result",
        reqId: "",
        ok: false,
        error: {
          code: "unavailable",
          reason: "not_available",
          message: "This step is done on " + label(machine) + " itself.",
          retryable: false,
        },
      } as CommandResult;
    }
    const send = base.command.bind(base) as (body: CommandBody, ...rest: unknown[]) => Promise<CommandResult>;
    const result = await send(scoped ? ({ ...body, machine } as CommandBody) : body, ...rest);
    if (result.ok && scoped && body.type !== "list_bots") onChanged();
    return result;
  };
  const bound = new Map<PropertyKey, unknown>();
  return new Proxy(base, {
    get(target, prop) {
      if (prop === "command") return command;
      const value: unknown = Reflect.get(target, prop, target);
      if (typeof value !== "function") return value;
      // One bound function per member, so subscribe keeps its identity across renders.
      if (!bound.has(prop)) bound.set(prop, (value as (...args: unknown[]) => unknown).bind(target));
      return bound.get(prop);
    },
  });
}
