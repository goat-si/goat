import {
  createMobileSocketGovernor,
  type GovernedMachineRef,
  type MobileMachineInterestLevel,
  type MobileSocketGovernor,
  type MobileSocketRole,
} from "./mobile-socket-governor";

export interface MobileGovernorCommandSink {
  readonly onOpenMachine?: (machine: GovernedMachineRef) => void;
  readonly onMachineInterest?: (
    machine: GovernedMachineRef,
    level: MobileMachineInterestLevel,
  ) => void;
  readonly onSocketEvicted?: (info: {
    readonly slot: MobileSocketRole;
    readonly socketId: string;
    readonly nodeId: string;
    readonly reason: "replaced" | "idle" | "switch-grace" | "background";
  }) => void;
}

let commandSink: MobileGovernorCommandSink = {};

export function setMobileGovernorCommandSink(sink: MobileGovernorCommandSink): void {
  commandSink = sink;
}

/**
 * Shared mobile socket governor leaf singleton enforcing `MAX_ACTIVE_MOBILE_SOCKETS = 2`
 * (Socket #1 Home/Hub + <= 1 ephemeral Direct Pen 2 upgrade) without creating circular
 * imports between `platform.ts` and `runtime.ts`.
 */
export const mobileSocketGovernor: MobileSocketGovernor = createMobileSocketGovernor({
  onOpenMachine: (machine) => {
    commandSink.onOpenMachine?.(machine);
  },
  onMachineInterest: (machine, level) => {
    commandSink.onMachineInterest?.(machine, level);
  },
  onSocketEvicted: (info) => {
    commandSink.onSocketEvicted?.(info);
  },
});
