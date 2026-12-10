import { englishFleetText, type FleetText } from "./fleetText.ts";
import { BOAT_MACHINE_STATUS_LABEL, type BoatMachineIdentity } from "./cloudMachines.ts";

/** A host's hardware shape, as packages/v1/contracts/src/environment.ts (EnvironmentMachineKind) lists them. */
export type FleetMachineKind =
  | "server"
  | "cloud"
  | "linux"
  | "desktop"
  | "laptop"
  | "mac-mini"
  | "mac-studio";

/** A host's OS (ExecutionEnvironmentPlatformOs). */
export type FleetMachineOs = "darwin" | "linux" | "windows" | "unknown";

/** The fields of a Fleet machine that name it. */
export interface FleetMachineIdentityInput {
  readonly os: FleetMachineOs | null;
  readonly machineKind: FleetMachineKind | null;
  readonly subtitle: string | null;
  readonly boat: BoatMachineIdentity | null;
  readonly viaLabel?: string | null | undefined;
}

/** The work counts of a Fleet machine. */
export interface FleetMachineWorkInput {
  readonly running: number;
  readonly attention: number;
  readonly reported: number;
}

const MAC_MODELS: Partial<Record<FleetMachineKind, string>> = {
  laptop: "MacBook",
  "mac-mini": "Mac mini",
  "mac-studio": "Mac Studio",
  desktop: "iMac",
};

const KIND_NOUNS: Record<FleetMachineKind, string | null> = {
  laptop: "laptop",
  desktop: "desktop",
  server: "server",
  cloud: "cloud VM",
  linux: null,
  "mac-mini": "mini PC",
  "mac-studio": "workstation",
};

const OS_NAMES: Partial<Record<FleetMachineOs, string>> = {
  darwin: "Mac",
  linux: "Linux",
  windows: "Windows",
};

/**
 * Names a host by its OS and hardware shape, such as "MacBook", "Mac Studio", "Linux
 * server" or "Windows laptop". Null when the server has reported neither.
 */
function describeMachine(
  os: FleetMachineOs | null,
  kind: FleetMachineKind | null,
  gt: FleetText,
): string | null {
  if (os === "darwin") return (kind && MAC_MODELS[kind]) ?? "Mac";
  const osName = os === null ? null : (OS_NAMES[os] ?? null);
  const noun = kind === null ? null : KIND_NOUNS[kind];
  if (osName !== null && noun !== null) return gt("{os} {kind}", { os: osName, kind: gt(noun) });
  if (osName !== null) return osName;
  if (kind === "linux") return "Linux";
  if (noun === null) return null;
  const label = gt(noun);
  return label.charAt(0).toLocaleUpperCase() + label.slice(1);
}

/** "Boat · Stopped · via Mac", "MacBook", or null when nothing is known about the host. */
export function fleetMachineSubtitle(
  machine: FleetMachineIdentityInput,
  gt: FleetText = englishFleetText,
): string | null {
  const boat =
    machine.boat === null
      ? null
      : machine.boat.status === "unknown"
        ? "Boat"
        : "Boat · " + gt(BOAT_MACHINE_STATUS_LABEL[machine.boat.status]);
  const parts = [
    boat,
    describeMachine(machine.os, machine.machineKind, gt),
    machine.viaLabel == null ? machine.subtitle : gt("via {host}", { host: machine.viaLabel }),
  ].filter((part) => part !== null);
  return parts.length === 0 ? null : parts.join(" · ");
}

/** "2 running · 1 need you", or "Idle" when nothing runs there. */
export function fleetMachineWork(
  machine: FleetMachineWorkInput,
  gt: FleetText = englishFleetText,
  separator = " · ",
): string {
  const parts = [
    machine.running > 0 ? gt("{count} running", { count: machine.running }) : null,
    machine.attention > 0 ? gt("{count} need you", { count: machine.attention }) : null,
    machine.reported > 0 ? gt("{count} reported", { count: machine.reported }) : null,
  ].filter((part) => part !== null);
  return parts.length === 0 ? gt("Idle") : parts.join(separator);
}

export const isFleetMachineBusy = (machine: FleetMachineWorkInput) =>
  machine.running + machine.attention + machine.reported > 0;

/** What a running Boat machine with nothing on it says: Boat bills it, and who can stop it. */
export const fleetIdleBillingLabel = (ownerLabel: string) =>
  "Billing while idle · stop it from " + ownerLabel;
