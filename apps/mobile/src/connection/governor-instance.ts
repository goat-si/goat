import {
  MAX_ACTIVE_MOBILE_SOCKETS,
  createMobileSocketGovernor,
  type GovernedMachineRef,
  type MobileMachineInterestLevel,
  type MobileSocketGovernor,
  type MobileSocketRole,
} from "./mobile-socket-governor";
import { MOBILE_ONE_HOP_DEMAND_ENABLED } from "./one-hop-demand";

export function isMobileHybridSocketCapEnabled(
  env: Readonly<Record<string, string | undefined>> = typeof process !== "undefined"
    ? process.env
    : {},
): boolean {
  return env.EXPO_PUBLIC_GOAT_MOBILE_HYBRID_SOCKET_CAP === "1";
}

/**
 * Single source of truth for bounded `<= 2` active connections on mobile:
 * stays off by default until the host fleet-summary + machine-routed remote inbox channel lands
 * so 3+ machine approvals and decision feeds remain live without governor/registry fighting.
 */
export const MOBILE_HYBRID_SOCKET_CAP_ENABLED: boolean = isMobileHybridSocketCapEnabled();

/**
 * The registry's demand cap: on with the 1-hop policy (default) or the hybrid socket switch,
 * so the registry dials only demanded environments (entry host + <= 1 on-demand peer).
 * Off only when both are off, which restores the dial-every-saved-machine boot.
 */
export function resolveMobileMaxConcurrentConnections(
  capEnabled: boolean = MOBILE_HYBRID_SOCKET_CAP_ENABLED,
  oneHopEnabled: boolean = MOBILE_ONE_HOP_DEMAND_ENABLED,
): number | undefined {
  return capEnabled || oneHopEnabled ? MAX_ACTIVE_MOBILE_SOCKETS : undefined;
}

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
