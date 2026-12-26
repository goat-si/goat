// One Settings page scoped to another machine of the fleet: the page's commands of the given types go to that machine over
// Pen 2 with `machine`. A command that already names a machine passes unchanged; any other command is refused here
// instead of running on this host. Everything else (connection state, host status) reads this host's client.
import type { MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "./client.ts";
import { scopedFrom } from "./scopedClients.ts";
import type { CommandBody, CommandResult } from "./wire.ts";
import { webT } from "../i18n/index.ts";

const label = (machine: MachineRef) => machine.name.trim() || machine.nodeId;

export function machineScopedClient(base: HostClient, machine: MachineRef, types: ReadonlySet<string>): HostClient {
  const send = base.command.bind(base) as (body: CommandBody, ...rest: unknown[]) => Promise<CommandResult>;
  const command = async (body: CommandBody, ...rest: unknown[]): Promise<CommandResult> => {
    const scoped = types.has(body.type);
    if (!scoped && (body as { machine?: MachineRef }).machine === undefined) {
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
    return send(scoped ? ({ ...body, machine } as CommandBody) : body, ...rest);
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
