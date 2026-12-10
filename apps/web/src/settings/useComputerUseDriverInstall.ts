// Settings > Computer use > Install driver: the install's state for the machine Settings shows, kept apart per
// machine so a result never shows on another machine's page.
import { useState } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { installComputerUseDriver } from "../host/computerUsePermissions.ts";
import type { CommandBody, CommandResult } from "../host/wire.ts";

export type DriverInstallPhase =
  | { readonly kind: "idle" }
  | { readonly kind: "installing" }
  | { readonly kind: "installed"; readonly version: string }
  | { readonly kind: "failed"; readonly message: string };

const IDLE: DriverInstallPhase = { kind: "idle" };

export interface ComputerUseDriverInstallState {
  readonly phase: DriverInstallPhase;
  readonly install: () => void;
}

/**
 * Runs one install at a time for `machine` (null: this host) and calls `onInstalled` once it is in place, so the
 * page checks the permissions again. A failure keeps the host's own message for the person.
 */
export function useComputerUseDriverInstall(input: {
  readonly client: { command(body: CommandBody, clientRequestId?: string): Promise<CommandResult> };
  readonly machine: MachineRef | null;
  readonly onInstalled: () => void;
  readonly fallbackError: string;
}): ComputerUseDriverInstallState {
  const scope = input.machine?.nodeId ?? "local";
  const [state, setState] = useState<{ readonly scope: string; readonly phase: DriverInstallPhase }>({
    scope,
    phase: IDLE,
  });
  const phase = state.scope === scope ? state.phase : IDLE;
  const install = () => {
    if (phase.kind === "installing") return;
    const { client, machine, onInstalled, fallbackError } = input;
    setState({ scope, phase: { kind: "installing" } });
    const settle = (next: DriverInstallPhase) =>
      setState((current) => (current.scope === scope ? { scope, phase: next } : current));
    void installComputerUseDriver(client, machine)
      .then((installed) => {
        settle({ kind: "installed", version: installed.driverVersion });
        onInstalled();
      })
      .catch((err: unknown) => {
        settle({ kind: "failed", message: err instanceof Error && err.message.trim() ? err.message : fallbackError });
      });
  };
  return { phase, install };
}
