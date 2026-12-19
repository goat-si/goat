/**
 * Shared pure Hub (Home) onboarding, eligibility, sleep-prone classification, and Mobile recovery policy.
 * Zero DOM, React, Electron, or React Native imports (ratchet `goat2-client-impure-imports` = 0).
 */
import type { FleetControlPlane, FleetHome, FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";

export type MachineFormFactor = "laptop" | "desktop" | "server" | "unknown";

const LAPTOP_PATTERN =
  /\b(macbook|laptop|notebook|thinkpad|xps|ultrabook|surface\s*laptop|chromebook|zenbook|gram)\b/i;
const DESKTOP_PATTERN =
  /\b(mac\s*studio|mac\s*mini|mac\s*pro|imac|desktop|workstation|studio)\b/i;
const SERVER_PATTERN =
  /\b(server|linux|ubuntu|debian|fedora|arch|nixos|vm|vps|cloud|node|box|rack|homelab|nas|docker|lidge|pen-cc)\b/i;

/**
 * Classifies a machine's form factor from an optional platform machine kind (`"laptop"` / `"desktop"` / `"server"`)
 * and its human-readable name. Conservative: returns `"unknown"` when ambiguous.
 */
export function classifyMachineFormFactor(
  name: string,
  machineKind?: string | null,
): MachineFormFactor {
  const normalizedKind = (machineKind ?? "").trim().toLowerCase();
  if (normalizedKind === "laptop") return "laptop";
  if (normalizedKind === "desktop" || normalizedKind === "imac" || normalizedKind === "studio" || normalizedKind === "mini") {
    return "desktop";
  }
  if (normalizedKind === "server" || normalizedKind === "linux" || normalizedKind === "cloud" || normalizedKind === "vm") {
    return "server";
  }
  const trimmed = name.trim();
  if (LAPTOP_PATTERN.test(trimmed)) return "laptop";
  if (DESKTOP_PATTERN.test(trimmed)) return "desktop";
  if (SERVER_PATTERN.test(trimmed)) return "server";
  return "unknown";
}

/** True when promoting this machine to Hub should warn that laptops sleep when closed. */
export function isSleepProneMachine(name: string, machineKind?: string | null): boolean {
  return classifyMachineFormFactor(name, machineKind) === "laptop";
}

export type HubDisabledReason =
  | "already_hub"
  | "single_machine"
  | "reconnecting"
  | "control_plane_disabled"
  | "control_plane_superseded"
  | "quorum_lost"
  | "no_leader"
  | "control_plane_failed"
  | "not_a_voter"
  | "not_ready"
  | "offline"
  | "switched_off"
  | "outdated"
  | "low_disk"
  | "host_controls_unavailable";

export type HubPromotionWarning =
  | "sleep_prone"
  | "disk_elevated"
  | "relay_only_path"
  | "active_threads_on_current_hub";

export type HubPromotionMode = "initial" | "switch" | "takeover";

export interface WebHubCandidateEvaluation {
  readonly isCurrentHub: boolean;
  readonly isVoter: boolean;
  readonly canSetAsHub: boolean;
  /** Only an explicitly advertised online migration skips the confirmation panel. */
  readonly oneClickSwitch: boolean;
  readonly mode: HubPromotionMode;
  readonly disabledReason: HubDisabledReason | null;
  readonly warnings: ReadonlyArray<HubPromotionWarning>;
  readonly sleepProne: boolean;
  readonly currentHubId: string | null;
  readonly currentHubName: string | null;
  readonly currentHubOnline: boolean;
  readonly currentHubActiveThreads: number;
}

export interface FleetHubOverview {
  /** True when only 1 machine exists and no multi-machine control-plane Hub is active. */
  readonly singleMachineQuiet: boolean;
  readonly controlPlanePresent: boolean;
  readonly coordinated: boolean;
  readonly controlPlaneState: string | null;
  readonly superseded: boolean;
  readonly quorumLost: boolean;
  readonly noLeader: boolean;
  readonly hubNodeId: string | null;
  readonly hubName: string | null;
  readonly hubOnline: boolean;
  readonly hubActiveThreads: number;
  readonly voterNodeIds: ReadonlyArray<string>;
  readonly learnerNodeIds: ReadonlyArray<string>;
}

function machineIsSwitchedOff(machine: FleetMachine): boolean {
  return machine.status.enabled === false || machine.status.state === "goat_off";
}

function machineIsOnline(machine: FleetMachine): boolean {
  return !machineIsSwitchedOff(machine) && machine.status.state === "online";
}

/** Summarizes the fleet's Hub & control-plane state without ever inventing synthetic quorum. */
export function summarizeFleetHub(
  snapshot: FleetSnapshot | null,
  live: boolean,
): FleetHubOverview {
  const machines = snapshot?.machines ?? [];
  const cp: FleetControlPlane | undefined = snapshot?.controlPlane;
  const home: FleetHome | undefined = snapshot?.home;
  const controlPlanePresent = cp != null && typeof cp === "object";
  const controlPlaneState = cp?.state ?? null;
  const superseded = cp?.superseded === true || cp?.state === "superseded";
  const quorumLost = cp?.state === "quorum_lost" || cp?.hasQuorum === false;
  const noLeader = cp?.state === "no_leader";

  const hubNodeId = home?.nodeId ?? cp?.homeNodeId ?? null;
  const hubMachine = hubNodeId !== null ? machines.find((m) => m.status.machine.nodeId === hubNodeId) ?? null : null;
  const hubName =
    hubMachine?.status.machine.name.trim() ||
    ((home as (FleetHome & { readonly name?: unknown }) | undefined)?.name &&
    typeof (home as FleetHome & { readonly name?: unknown }).name === "string"
      ? ((home as FleetHome & { readonly name?: string }).name ?? "").trim()
      : "") ||
    hubNodeId;

  const hubOnline = live && hubMachine !== null ? machineIsOnline(hubMachine) : false;
  const hubActiveThreads =
    hubMachine?.work !== undefined
      ? hubMachine.work.running + hubMachine.work.attention
      : hubMachine?.sample?.admission.running ?? 0;

  // An empty list is authoritative. Neither Home nor switch eligibility grants a vote.
  const voterNodeIds = cp?.voterNodeIds ?? home?.voterNodeIds ?? [];
  const learnerNodeIds = cp?.learnerNodeIds ?? [];

  const singleMachineQuiet = machines.length <= 1 && !controlPlanePresent;

  return {
    singleMachineQuiet,
    controlPlanePresent,
    coordinated: controlPlanePresent && "switchableNodeIds" in cp,
    controlPlaneState,
    superseded,
    quorumLost,
    noLeader,
    hubNodeId,
    hubName,
    hubOnline,
    hubActiveThreads,
    voterNodeIds,
    learnerNodeIds,
  };
}

/**
 * Evaluates whether `machine` can be promoted to Hub (Home), why it is disabled if not,
 * what confirmation mode applies (`initial` / `switch` / `takeover`), and what warnings to show.
 */
export function evaluateWebHubCandidate(input: {
  readonly machine: FleetMachine;
  readonly snapshot: FleetSnapshot | null;
  readonly live: boolean;
  readonly hostControlsAvailable: boolean;
}): WebHubCandidateEvaluation {
  const { machine, snapshot, live, hostControlsAvailable } = input;
  const overview = summarizeFleetHub(snapshot, live);
  const nodeId = machine.status.machine.nodeId;
  const isCurrentHub = overview.hubNodeId !== null && overview.hubNodeId === nodeId;
  const isVoter = overview.voterNodeIds.includes(nodeId);
  const cp = snapshot?.controlPlane;
  const targets = cp && typeof cp === "object" && "switchableNodeIds" in cp ? cp.switchableNodeIds : undefined;
  const sleepProne = isSleepProneMachine(machine.status.machine.name);

  const mode: HubPromotionMode =
    overview.hubNodeId === null
      ? "initial"
      : overview.hubOnline
        ? "switch"
        : "takeover";

  const warnings: HubPromotionWarning[] = [];
  if (sleepProne) warnings.push("sleep_prone");
  if (machine.sample?.disk.level === "elevated" || machine.sample?.pressure.level === "elevated") {
    warnings.push("disk_elevated");
  }
  if (machine.status.path === "relay") {
    warnings.push("relay_only_path");
  }
  if (mode === "switch" && overview.hubActiveThreads > 0) {
    warnings.push("active_threads_on_current_hub");
  }

  let disabledReason: HubDisabledReason | null = null;
  if (isCurrentHub) {
    disabledReason = "already_hub";
  } else if (overview.singleMachineQuiet) {
    disabledReason = "single_machine";
  } else if (!live) {
    disabledReason = "reconnecting";
  } else if (!overview.controlPlanePresent) {
    disabledReason = "control_plane_disabled";
  } else if (overview.superseded) {
    disabledReason = "control_plane_superseded";
  } else if (overview.quorumLost) {
    disabledReason = "quorum_lost";
  } else if (overview.noLeader) {
    disabledReason = "no_leader";
  } else if (overview.controlPlaneState === "failed") {
    disabledReason = "control_plane_failed";
  } else if (overview.controlPlaneState !== "healthy" || cp?.raftServiceHealthy === false) {
    disabledReason = "reconnecting";
  } else if (!isVoter && (!overview.coordinated || mode !== "switch")) {
    disabledReason = "not_a_voter";
  } else if (machineIsSwitchedOff(machine)) {
    disabledReason = "switched_off";
  } else if (machine.status.state === "update_needed") {
    disabledReason = "outdated";
  } else if (machine.status.state !== "online") {
    disabledReason = "offline";
  } else if (
    machine.sample?.disk.level === "critical" ||
    machine.sample?.pressure.level === "critical"
  ) {
    disabledReason = "low_disk";
  } else if (!hostControlsAvailable) {
    disabledReason = "host_controls_unavailable";
  } else if (
    overview.coordinated &&
    (mode === "initial" ||
      !Array.isArray(targets) ||
      !targets.every((id) => typeof id === "string" && id.length > 0) ||
      !targets.includes(nodeId))
  ) {
    disabledReason = "not_ready";
  }

  return {
    isCurrentHub,
    isVoter,
    canSetAsHub: disabledReason === null,
    oneClickSwitch: disabledReason === null && overview.coordinated && mode === "switch",
    mode,
    disabledReason,
    warnings,
    sleepProne,
    currentHubId: overview.hubNodeId,
    currentHubName: overview.hubName,
    currentHubOnline: overview.hubOnline,
    currentHubActiveThreads: overview.hubActiveThreads,
  };
}

/**
 * Shared predicate for whether the current Hub machine can cleanly step down.
 * Refuses offline or switched-off Hubs (`enabled === false` even when raw state is "online"),
 * unhealthy quorum states (`quorum_lost`, `no_leader`, `superseded`, `failed`), solo/2-voter
 * clusters, and fleets with no healthy online standby voter.
 */
export function canStepDownWebHub(input: {
  readonly machine: FleetMachine | null;
  readonly snapshot: FleetSnapshot | null;
  readonly live: boolean;
  readonly stepDownAvailable: boolean;
}): boolean {
  const { machine, snapshot, live, stepDownAvailable } = input;
  if (!live || !stepDownAvailable || machine === null) return false;
  const overview = summarizeFleetHub(snapshot, live);
  if (
    !overview.controlPlanePresent ||
    overview.superseded ||
    overview.quorumLost ||
    overview.noLeader ||
    overview.controlPlaneState !== "healthy" ||
    snapshot?.controlPlane?.raftServiceHealthy === false ||
    overview.coordinated
  ) {
    return false;
  }
  const nodeId = machine.status.machine.nodeId;
  if (overview.hubNodeId === null || overview.hubNodeId !== nodeId) return false;
  if (!machineIsOnline(machine)) return false;
  if (overview.voterNodeIds.length < 3) return false;
  const machines = snapshot?.machines ?? [];
  return machines.some(
    (m) =>
      m.status.machine.nodeId !== nodeId &&
      overview.voterNodeIds.includes(m.status.machine.nodeId) &&
      machineIsOnline(m) &&
      m.sample?.disk.level !== "critical" &&
      m.sample?.pressure.level !== "critical",
  );
}

export type VoterPlanDisabledReason =
  | "reconnecting"
  | "control_plane_disabled"
  | "control_plane_superseded"
  | "quorum_lost"
  | "no_leader"
  | "control_plane_failed"
  | "host_controls_unavailable"
  | "invalid_voter_count"
  | "home_must_vote"
  | "voter_offline"
  | "voter_switched_off"
  | "voter_outdated"
  | "voter_low_disk"
  | "no_changes";

export interface FleetVoterPlanEvaluation {
  readonly valid: boolean;
  readonly isShrink: boolean;
  readonly disabledReason: VoterPlanDisabledReason | null;
  readonly demotedNodeIds: ReadonlyArray<string>;
  readonly promotedNodeIds: ReadonlyArray<string>;
  readonly sleepProneVoterIds: ReadonlyArray<string>;
}

/**
 * Validates a target Raft voter set (1, 3, or 5 machines) before sending `POST /api/fleet/voters`.
 * Preserves odd quorum, keeps Home voting, refuses offline/unhealthy targets, and flags sleep-prone voters.
 */
export function evaluateFleetVoterPlan(input: {
  readonly snapshot: FleetSnapshot | null;
  readonly live: boolean;
  readonly desiredVoterIds: ReadonlyArray<string>;
  readonly hostControlsAvailable: boolean;
}): FleetVoterPlanEvaluation {
  const { snapshot, live, desiredVoterIds, hostControlsAvailable } = input;
  const overview = summarizeFleetHub(snapshot, live);
  const currentSet = new Set(overview.voterNodeIds);
  const desiredSet = new Set(desiredVoterIds.map((id) => id.trim()).filter((id) => id.length > 0));
  const desired = [...desiredSet].sort();
  const demotedNodeIds = overview.voterNodeIds.filter((id) => !desiredSet.has(id));
  const promotedNodeIds = desired.filter((id) => !currentSet.has(id));
  const isShrink = desired.length < overview.voterNodeIds.length;

  const byId = new Map((snapshot?.machines ?? []).map((m) => [m.status.machine.nodeId, m]));
  const sleepProneVoterIds = desired.filter((id) => {
    const m = byId.get(id);
    if (!m) return false;
    return m.sample?.availability === "sleeps" || isSleepProneMachine(m.status.machine.name);
  });

  const cp = snapshot?.controlPlane;
  let disabledReason: VoterPlanDisabledReason | null = null;
  if (!live) {
    disabledReason = "reconnecting";
  } else if (!overview.controlPlanePresent) {
    disabledReason = "control_plane_disabled";
  } else if (overview.superseded) {
    disabledReason = "control_plane_superseded";
  } else if (overview.quorumLost) {
    disabledReason = "quorum_lost";
  } else if (overview.noLeader) {
    disabledReason = "no_leader";
  } else if (overview.controlPlaneState === "failed") {
    disabledReason = "control_plane_failed";
  } else if (overview.controlPlaneState !== "healthy" || cp?.raftServiceHealthy === false) {
    disabledReason = "reconnecting";
  } else if (!hostControlsAvailable) {
    disabledReason = "host_controls_unavailable";
  } else if (desired.length !== 1 && desired.length !== 3 && desired.length !== 5) {
    disabledReason = "invalid_voter_count";
  } else if (overview.hubNodeId !== null && !desiredSet.has(overview.hubNodeId)) {
    disabledReason = "home_must_vote";
  } else if (demotedNodeIds.length === 0 && promotedNodeIds.length === 0) {
    disabledReason = "no_changes";
  } else {
    for (const id of desired) {
      const m = byId.get(id);
      if (!m) {
        disabledReason = "voter_offline";
        break;
      }
      if (machineIsSwitchedOff(m)) {
        disabledReason = "voter_switched_off";
        break;
      }
      if (m.status.state === "update_needed") {
        disabledReason = "voter_outdated";
        break;
      }
      if (m.status.state !== "online") {
        disabledReason = "voter_offline";
        break;
      }
      if (m.sample?.disk.level === "critical" || m.sample?.pressure.level === "critical") {
        disabledReason = "voter_low_disk";
        break;
      }
    }
  }

  return {
    valid: disabledReason === null,
    isShrink,
    disabledReason,
    demotedNodeIds,
    promotedNodeIds,
    sleepProneVoterIds,
  };
}

export interface MobileHubEnvironmentInput {
  readonly environmentId: string;
  readonly label: string;
  readonly connectionState: string;
  readonly isEnabled: boolean;
  readonly machineKind?: string | null;
  readonly serverUpdateRequired?: boolean;
}

export type MobileHubDisabledReason =
  | "already_hub"
  | "disabled"
  | "outdated"
  | "offline";

export interface MobileHubCandidateEvaluation {
  readonly isCurrentHub: boolean;
  readonly canSetAsHub: boolean;
  readonly disabledReason: MobileHubDisabledReason | null;
  readonly sleepProne: boolean;
  readonly requiresHandoffConfirm: boolean;
  readonly currentHubOffline: boolean;
}

export type MobileOfflineHubRecoveryKind =
  | "none"
  | "failed_over_to_standby"
  | "hub_offline_standby_available"
  | "hub_offline_no_standby";

export interface MobileOfflineHubRecovery {
  readonly kind: MobileOfflineHubRecoveryKind;
  readonly offlineHubId: string | null;
  readonly offlineHubLabel: string | null;
  readonly activeStandby: MobileHubEnvironmentInput | null;
  readonly recommendedStandby: MobileHubEnvironmentInput | null;
  readonly onlineAlternatives: ReadonlyArray<MobileHubEnvironmentInput>;
}

/** Evaluates whether a saved Mobile environment can be promoted to this phone's Hub. */
export function evaluateMobileHubCandidate(input: {
  readonly target: MobileHubEnvironmentInput;
  readonly currentHub: MobileHubEnvironmentInput | null;
}): MobileHubCandidateEvaluation {
  const { target, currentHub } = input;
  const isCurrentHub = currentHub !== null && currentHub.environmentId === target.environmentId;
  const sleepProne = isSleepProneMachine(target.label, target.machineKind);
  const currentHubOffline =
    currentHub !== null &&
    (!currentHub.isEnabled || currentHub.connectionState !== "connected");

  let disabledReason: MobileHubDisabledReason | null = null;
  if (isCurrentHub) {
    disabledReason = "already_hub";
  } else if (!target.isEnabled) {
    disabledReason = "disabled";
  } else if (target.serverUpdateRequired === true || target.connectionState === "unsupported") {
    disabledReason = "outdated";
  } else if (target.connectionState !== "connected") {
    disabledReason = "offline";
  }

  return {
    isCurrentHub,
    canSetAsHub: disabledReason === null,
    disabledReason,
    sleepProne,
    requiresHandoffConfirm: currentHub !== null && !isCurrentHub,
    currentHubOffline,
  };
}

/**
 * Computes Mobile offline-Hub recovery state so UI can offer 1-tap switch or 1-tap promote
 * without ever firing when the phone itself is offline or before catalog hydration completes.
 */
export function evaluateMobileOfflineHubRecovery(input: {
  readonly catalogReady: boolean;
  readonly environments: ReadonlyArray<MobileHubEnvironmentInput>;
  readonly preferredHubId: string | null;
  readonly activeHubId: string | null;
  readonly failedOver: boolean;
}): MobileOfflineHubRecovery {
  const none: MobileOfflineHubRecovery = {
    kind: "none",
    offlineHubId: null,
    offlineHubLabel: null,
    activeStandby: null,
    recommendedStandby: null,
    onlineAlternatives: [],
  };
  if (!input.catalogReady || input.environments.length === 0) return none;

  const preferred =
    input.environments.find((e) => e.environmentId === input.preferredHubId) ??
    input.environments[0] ??
    null;
  if (preferred === null) return none;

  // If the phone itself is offline (all connections report "offline"), no machine is at fault.
  const phoneOffline = input.environments.every((e) => e.connectionState === "offline");
  if (phoneOffline) return none;

  const preferredOnline = preferred.isEnabled && preferred.connectionState === "connected";
  if (preferredOnline && !input.failedOver) return none;

  const onlineAlternatives = input.environments.filter(
    (e) =>
      e.environmentId !== preferred.environmentId &&
      e.isEnabled &&
      e.connectionState === "connected" &&
      e.serverUpdateRequired !== true,
  );

  // Prefer desktop/server over laptop for the recommended standby.
  const sortedStandbys = [...onlineAlternatives].sort((a, b) => {
    const aLaptop = isSleepProneMachine(a.label, a.machineKind) ? 1 : 0;
    const bLaptop = isSleepProneMachine(b.label, b.machineKind) ? 1 : 0;
    return aLaptop - bLaptop;
  });

  const activeStandby =
    input.failedOver && input.activeHubId !== null && input.activeHubId !== preferred.environmentId
      ? onlineAlternatives.find((e) => e.environmentId === input.activeHubId) ?? null
      : null;

  if (activeStandby !== null) {
    return {
      kind: "failed_over_to_standby",
      offlineHubId: preferred.environmentId,
      offlineHubLabel: preferred.label,
      activeStandby,
      recommendedStandby: activeStandby,
      onlineAlternatives: sortedStandbys,
    };
  }

  if (sortedStandbys.length > 0) {
    return {
      kind: "hub_offline_standby_available",
      offlineHubId: preferred.environmentId,
      offlineHubLabel: preferred.label,
      activeStandby: null,
      recommendedStandby: sortedStandbys[0] ?? null,
      onlineAlternatives: sortedStandbys,
    };
  }

  return {
    kind: "hub_offline_no_standby",
    offlineHubId: preferred.environmentId,
    offlineHubLabel: preferred.label,
    activeStandby: null,
    recommendedStandby: null,
    onlineAlternatives: [],
  };
}
