// Another machine's bots (Settings > Bots & Channels, host_status remoteBots) and routines (Routines, host_status
// remoteRoutines): the page's own commands go to that machine over Pen 2 with `machine`. A command that already names a
// machine (the model list of that machine) passes unchanged; any other command is refused here instead of running on this
// host. Everything else (connection state, host status) reads this host's client.
import { REMOTE_BOT_COMMAND_TYPES, REMOTE_ROUTINE_COMMAND_TYPES } from "@goat2/client";
import type { MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "./client.ts";
import { scopedFrom } from "./scopedClients.ts";
import type { CommandBody, CommandResult } from "./wire.ts";
import { webT } from "../i18n/index.ts";

const label = (machine: MachineRef) => machine.name.trim() || machine.nodeId;

/** A client for one machine's Settings > Bots & Channels; `onChanged` runs after a successful change there. */
export function remoteBotsClient(base: HostClient, machine: MachineRef, onChanged: () => void): HostClient {
  return machineCommandsClient(base, machine, REMOTE_BOT_COMMAND_TYPES, (type) => { if (type !== "list_bots") onChanged(); });
}

/** A client for one machine's routines. */
export function remoteRoutinesClient(base: HostClient, machine: MachineRef): HostClient {
  return machineCommandsClient(base, machine, REMOTE_ROUTINE_COMMAND_TYPES);
}

function machineCommandsClient(
  base: HostClient,
  machine: MachineRef,
  types: ReadonlySet<string>,
  onDone?: (type: CommandBody["type"]) => void,
): HostClient {
  const command = async (body: CommandBody, ...rest: unknown[]): Promise<CommandResult> => {
    const scoped = types.has(body.type);
    const target = (body as { machine?: MachineRef }).machine;
    if (scoped ? target !== undefined && target.nodeId !== machine.nodeId : target === undefined) {
      return {
        type: "command_result",
        reqId: "",
        ok: false,
        error: {
          code: "unavailable",
          reason: "not_available",
          message: webT("appError.doneOnMachine", { machine: label(machine) }),
          retryable: false,
        },
      } as CommandResult;
    }
    const send = base.command.bind(base) as (body: CommandBody, ...rest: unknown[]) => Promise<CommandResult>;
    const result = await send(scoped ? ({ ...body, machine } as CommandBody) : body, ...rest);
    if (result.ok && scoped) onDone?.(body.type);
    return result;
  };
  const bound = new Map<PropertyKey, unknown>();
  return scopedFrom(base, new Proxy(base, {
    get(target, prop) {
      if (prop === "command") return command;
      const value: unknown = Reflect.get(target, prop, target);
      if (typeof value !== "function") return value;
      // One bound function per member, so subscribe keeps its identity across renders.
      if (!bound.has(prop)) bound.set(prop, (value as (...args: unknown[]) => unknown).bind(target));
      return bound.get(prop);
    },
  }));
}
