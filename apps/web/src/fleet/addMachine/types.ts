// Shared types, fleet deduplication, join-input classification, and 1.75px monochrome SVGs for Add a machine.
import type {
  CodeJoinResult,
  CodeJoinStarted,
  IdentityAccountMode,
  LanConnectionsStatus,
  MachineInvite,
  MachineJoinResult,
  SshConnectResult,
  SshForgetResult,
  SshHostList,
  SshHostSource,
  TailnetPeer,
  TailnetPeerList,
} from "@goat2/contracts-rs";

export type AddMachineAnswer<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly message: string };

/** What Add a machine needs from the host (HostClient in the app; fakes in tests). */
export interface AddMachinePort {
  readonly listHosts: () => Promise<AddMachineAnswer<SshHostList>>;
  /** Online tailnet computers (tailnet_peers_list). Absent on hosts without host_status.tailnetPeers. */
  readonly listTailnetPeers?: () => Promise<AddMachineAnswer<TailnetPeerList & { readonly needsLogin?: boolean }>>;
  readonly connect: (input: {
    readonly target: string;
    readonly user?: string;
    readonly port?: number;
    readonly trustToken?: string;
  }) => Promise<AddMachineAnswer<SshConnectResult>>;
  /** Forget a host GOAT saved (its alias and pinned key). */
  readonly forget?: (alias: string) => Promise<AddMachineAnswer<SshForgetResult>>;
  /** Take or renew (release false) or end (release true) the Add a machine lease (lan_lease). */
  readonly lease?: (leaseId: string, release: boolean) => Promise<AddMachineAnswer<LanConnectionsStatus>>;
  /** Mint a single-use Pen 2 desktop-to-desktop invite token + OS install commands (machine_invite_create). */
  readonly createInvite?: () => Promise<AddMachineAnswer<MachineInvite>>;
  /** Join another machine's Pen 2 fleet with a single-use invite token (machine_join_invite). */
  readonly joinInvite?: (input: { readonly token: string; readonly name?: string }) => Promise<AddMachineAnswer<MachineJoinResult>>;
  /** Start a 6-digit SAS code join toward a private LAN/Tailscale IP or MagicDNS address (code_join_start). */
  readonly codeJoinStart?: (input: { readonly address: string; readonly name?: string }) => Promise<AddMachineAnswer<CodeJoinStarted>>;
  /** Confirm or cancel a started 6-digit SAS code join (code_join_finish). */
  readonly codeJoinFinish?: (joinId: string, confirm: boolean) => Promise<AddMachineAnswer<CodeJoinResult>>;
}

/** A machine already in this fleet, as Add a machine matches tailnet devices against it. */
export interface AddMachineFleetMember {
  readonly nodeId: string;
  readonly name: string;
  readonly online: boolean;
  /** The Pen node this machine is bound to (FleetMachine.penNodeId): how a code join's handshake finds it. */
  readonly penNodeId?: string | null;
}

/** The fleet Add a machine adds to, and how to open one of its machines (Settings > Machines detail). */
export interface AddMachineFleet {
  readonly machines: ReadonlyArray<AddMachineFleetMember>;
  readonly open: (nodeId: string) => void;
}

/** Minimal identity facts the dialog reads to choose legal Pen 2 paths (account-bound nodes refuse code_join). */
export interface AddMachineIdentityInfo {
  readonly machines: number;
  readonly account: IdentityAccountMode;
  readonly machineName?: string | null;
}

export type AddMachineTab = "pen" | "tailscale" | "ssh";

export type SshPhase =
  | { readonly kind: "form"; readonly error?: string }
  | { readonly kind: "connecting"; readonly approving: boolean }
  | { readonly kind: "review"; readonly result: SshConnectResult }
  | { readonly kind: "failed"; readonly result: SshConnectResult }
  | { readonly kind: "connected"; readonly result: SshConnectResult };

export type CodeJoinPhase =
  | { readonly kind: "idle" }
  | { readonly kind: "starting"; readonly peerName: string }
  | { readonly kind: "verify"; readonly joinId: string; readonly code: string; readonly peerName: string; readonly peerNodeId: string }
  | { readonly kind: "waiting"; readonly joinId: string; readonly code: string; readonly peerName: string; readonly peerNodeId: string }
  | { readonly kind: "joined"; readonly machines?: number | null }
  | { readonly kind: "error"; readonly message: string; readonly peerAddress?: string; readonly peerName?: string };

export const SOURCE_KEY: Record<
  SshHostSource,
  "fleet.add.source.sshConfig" | "fleet.add.source.pen" | "fleet.add.source.goat" | "fleet.add.source.knownHosts"
> = {
  ssh_config: "fleet.add.source.sshConfig",
  pen: "fleet.add.source.pen",
  goat: "fleet.add.source.goat",
  known_hosts: "fleet.add.source.knownHosts",
};

export const OS_LABEL: Record<string, string> = {
  linux: "Linux",
  darwin: "macOS",
  macos: "macOS",
  windows: "Windows",
};

/** A tailnet device that can run GOAT: a computer, or any device whose GOAT answers. */
export function sshCandidate(peer: TailnetPeer): boolean {
  return peer.goat || peer.os === "macos" || peer.os === "linux" || peer.os === "windows";
}

/** Normalized loose comparison key ("Jun's Mini" and "juns-mini" match). */
export function nameKey(name: string): string {
  return name
    .trim()
    .toLowerCase()
    .replace(/['\u2019]/g, "")
    .replace(/[^\p{L}\p{N}]+/gu, "-")
    .replace(/^-+|-+$/g, "");
}

function firstLabel(raw: string): string {
  return raw.trim().split(".")[0] ?? "";
}

function uniqueMemberByKey(key: string, fleet: AddMachineFleet): AddMachineFleetMember | null {
  if (key === "") return null;
  const matches = fleet.machines.filter((machine) => nameKey(machine.name) === key);
  return matches.length === 1 ? (matches[0] ?? null) : null;
}

/** Resolve which tailnet peers are already in this fleet.
 * - Authoritative `peer.fleetNodeId` (produced by the host's fail-closed 1:1 4-tier matcher) is always respected.
 * - When `authoritativeOnly` is true (host advertises `machineInvite`, meaning it already ran the host matcher),
 *   never guess by name on the client so host-cleared collisions/disagreements stay unlinked.
 * - For legacy hosts without `machineInvite`, fall back to strict 1:1 MagicDNS/HostName matching across BOTH
 *   fleet members and tailnet peers (clearing any 2-to-1 peer collision or already-claimed member). */
export function resolveLinkedMembers(
  peers: ReadonlyArray<TailnetPeer>,
  fleet: AddMachineFleet | undefined,
  authoritativeOnly = false,
): ReadonlyMap<string, AddMachineFleetMember> {
  const resolved = new Map<string, AddMachineFleetMember>();
  if (!fleet) return resolved;
  const claimedNodeIds = new Set<string>();
  for (const peer of peers) {
    if (!peer.fleetNodeId) continue;
    const exact = fleet.machines.find((machine) => machine.nodeId === peer.fleetNodeId);
    if (exact) {
      resolved.set(peer.address, exact);
      claimedNodeIds.add(exact.nodeId);
    }
  }
  if (authoritativeOnly) return resolved;

  const candidates = new Map<string, AddMachineFleetMember>();
  const peerCountsByNodeId = new Map<string, number>();
  for (const peer of peers) {
    if (resolved.has(peer.address)) continue;
    const byDns = peer.dnsName ? uniqueMemberByKey(nameKey(firstLabel(peer.dnsName)), fleet) : null;
    const byName = uniqueMemberByKey(nameKey(firstLabel(peer.name)), fleet);
    if (byDns && byName && byDns.nodeId !== byName.nodeId) continue;
    const chosen = byDns ?? byName;
    if (!chosen || claimedNodeIds.has(chosen.nodeId)) continue;
    candidates.set(peer.address, chosen);
    peerCountsByNodeId.set(chosen.nodeId, (peerCountsByNodeId.get(chosen.nodeId) ?? 0) + 1);
  }
  for (const [address, member] of candidates) {
    if (peerCountsByNodeId.get(member.nodeId) === 1) {
      resolved.set(address, member);
    }
  }
  return resolved;
}

export type JoinInputKind =
  | { readonly kind: "empty" }
  | { readonly kind: "token"; readonly token: string }
  | { readonly kind: "address"; readonly address: string };

/** Auto-detect whether a pasted/typed value is a Pen 2 invite token or a LAN/Tailscale address. */
export function classifyJoinInput(raw: string): JoinInputKind {
  const trimmed = raw.trim();
  if (trimmed === "") return { kind: "empty" };
  // Allow pasting a full CLI command that includes a goat2pen1_ / goat2devpen1_ token.
  const tokenMatch = trimmed.match(/\b(goat2(?:dev)?pen1_[A-Za-z0-9_-]{4,500})\b/);
  if (tokenMatch?.[1]) {
    return { kind: "token", token: tokenMatch[1] };
  }
  return { kind: "address", address: trimmed };
}

/** True only when identity is loaded AND this machine is standalone and not bound to an account
 * (Pen refuses op: "join.code" otherwise). Fails closed while identity is still loading. */
export function canUseCodeJoin(
  port: AddMachinePort,
  identity: AddMachineIdentityInfo | undefined,
): boolean {
  if (!port.codeJoinStart || !port.codeJoinFinish) return false;
  if (!identity) return false;
  return identity.machines <= 1 && identity.account === "anonymous";
}
