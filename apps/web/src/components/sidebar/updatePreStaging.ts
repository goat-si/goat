import { useAtomValue } from "@effect/atom-react";
import { gtFallback } from "gt-react";
import {
  connectionRoutes,
  penRouteOwner,
  type ConnectionCatalogEntry,
} from "@goat/client-runtime/connection";
import type { ServerUpdateState } from "@goat/client-runtime/state/server";
import type { DesktopSshEnvironmentTarget, EnvironmentId, ServerConfig } from "@goat/contracts";
import { cliReleaseChannelOf } from "@goat/shared/cliRelease";
import * as Option from "effect/Option";
import { Atom, AtomRegistry } from "effect/reactivity";
import { useEffect } from "react";

import { isDesktopLocalConnectionTarget } from "~/connection/desktopLocal";
import { isElectron } from "~/env";
import { appAtomRegistry } from "~/rpc/atomRegistry";
import { environmentIdsKey } from "~/state/environmentAtomList";
import { useEnvironments } from "~/state/environments";
import { useCliReleasePublished } from "~/state/npmRelease";
import { environmentUpdateStatesAtom, serverEnvironment } from "~/state/server";
import { environmentSessionStatesAtom } from "~/state/session";
import { resolveServerSelfUpdateCapability, resolveVersionMismatch } from "~/versionSkew";
import type { DesktopUpdateTranslate } from "../desktopUpdate.logic";
import { canUpdateServer } from "../ServerUpdateAction";
import { savedConnectionSshRoute } from "../settings/ConnectionsSettings.logic";

export interface PreStageCandidateMachine {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly serverConfig: {
    readonly environment: ServerConfig["environment"];
  } | null;
  readonly connected: boolean;
  readonly hostedByThisApp: boolean;
  readonly canMaintain: boolean;
  readonly updateState: ServerUpdateState;
  readonly entry?: ConnectionCatalogEntry;
  readonly sshTarget?: DesktopSshEnvironmentTarget | null;
}

export interface PreStageTarget {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly targetVersion: string;
  readonly canonicalKey: string;
}

export type PreStageHostStatus = "in-flight" | "prepared" | "failed";

export interface UpdatePreStagingProgress {
  readonly version: string;
  readonly total: number;
  readonly prepared: number;
  readonly failed: number;
  readonly inFlight: number;
}

const PEN_EXACT_ALIAS_PATTERN = /^pen-([a-z2-7]{26})$/iu;

function penNodeFromSshTarget(
  target: DesktopSshEnvironmentTarget | null | undefined,
): string | null {
  if (!target) return null;
  for (const candidate of [target.alias, target.hostname]) {
    const match = PEN_EXACT_ALIAS_PATTERN.exec(candidate.trim());
    if (match?.[1] !== undefined) {
      return match[1].toLowerCase();
    }
  }
  return null;
}

function sshEndpointKey(target: DesktopSshEnvironmentTarget): string {
  const username = target.username?.trim().toLowerCase() ?? "";
  const hostname = target.hostname.trim().toLowerCase();
  const port = target.port ?? 22;
  return `ssh:${username}@${hostname}:${port}`;
}

/**
 * Resolves a stable host identity across Pen-discovered routes, manual `pen-<nodeId>` SSH
 * aliases, and duplicate SSH aliases pointing to the same `(username, hostname, port)`.
 */
function resolveCanonicalHostKey(machine: PreStageCandidateMachine): string {
  let firstSshTarget: DesktopSshEnvironmentTarget | null = null;
  if (machine.entry !== undefined) {
    for (const route of connectionRoutes(machine.entry)) {
      if (route.target._tag === "SshConnectionTarget") {
        const owner = penRouteOwner(route.target.connectionId);
        if (owner !== null) {
          return `pen:${owner.nodeId.toLowerCase()}`;
        }
      }
      if (Option.isSome(route.profile) && route.profile.value._tag === "SshConnectionProfile") {
        const penNode = penNodeFromSshTarget(route.profile.value.target);
        if (penNode !== null) {
          return `pen:${penNode}`;
        }
        firstSshTarget ??= route.profile.value.target;
      }
    }
  }
  const directPenNode = penNodeFromSshTarget(machine.sshTarget);
  if (directPenNode !== null) {
    return `pen:${directPenNode}`;
  }
  const sshTarget = machine.sshTarget ?? firstSshTarget;
  if (sshTarget !== null && sshTarget !== undefined) {
    return sshEndpointKey(sshTarget);
  }
  return `env:${machine.environmentId}`;
}

export function collectPreStageTargets(
  machines: ReadonlyArray<PreStageCandidateMachine>,
  targetVersion: string,
): ReadonlyArray<PreStageTarget> {
  const seenEnvironmentIds = new Set<EnvironmentId>();
  const seenCanonicalKeys = new Set<string>();
  const targets: PreStageTarget[] = [];

  for (const machine of machines) {
    if (machine.hostedByThisApp) continue;
    const config = machine.serverConfig;
    if (!machine.connected || config === null) continue;
    if (!machine.canMaintain) continue;
    if (machine.updateState.status === "running") continue;

    const serverVersion = config.environment.serverVersion;
    if (resolveVersionMismatch(serverVersion, targetVersion) === null) continue;
    if (resolveServerSelfUpdateCapability(config) === "desktop-managed") continue;
    if (cliReleaseChannelOf(serverVersion) !== cliReleaseChannelOf(targetVersion)) continue;
    if (config.environment.capabilities.serverUpdateStaging !== true) continue;

    if (seenEnvironmentIds.has(machine.environmentId)) continue;
    const canonicalKey = resolveCanonicalHostKey(machine);
    if (seenCanonicalKeys.has(canonicalKey)) continue;

    seenEnvironmentIds.add(machine.environmentId);
    seenCanonicalKeys.add(canonicalKey);
    targets.push({
      environmentId: machine.environmentId,
      label: machine.label,
      targetVersion,
      canonicalKey,
    });
  }

  return targets;
}

export function formatPreStageProgress(
  progress: UpdatePreStagingProgress | null,
  gt: DesktopUpdateTranslate = gtFallback,
): string | null {
  if (progress === null || progress.total === 0) return null;
  const base =
    progress.total === 1
      ? gt("{prepared}/{total} host prepared", {
          prepared: progress.prepared,
          total: progress.total,
        })
      : gt("{prepared}/{total} hosts prepared", {
          prepared: progress.prepared,
          total: progress.total,
        });
  if (progress.failed > 0 && progress.inFlight === 0) {
    return gt("{base} ({failed} failed)", { base, failed: progress.failed });
  }
  return base;
}

interface PreStageHostRecord {
  readonly environmentId: EnvironmentId;
  readonly status: PreStageHostStatus;
}

interface PreStagingState {
  readonly version: string | null;
  readonly hosts: ReadonlyMap<string, PreStageHostRecord>;
}

const EMPTY_STATE: PreStagingState = {
  version: null,
  hosts: new Map(),
};

export interface UpdatePreStagingController {
  readonly progressAtom: Atom.Atom<UpdatePreStagingProgress | null>;
  readonly getProgress: () => UpdatePreStagingProgress | null;
  readonly reconcile: (
    targetVersion: string | null,
    targets: ReadonlyArray<PreStageTarget>,
  ) => void;
  readonly isPrepared: (environmentId: EnvironmentId, targetVersion: string) => boolean;
  readonly waitForInFlight: (environmentId: EnvironmentId, targetVersion: string) => Promise<void>;
  readonly reset: () => void;
}

export function createUpdatePreStagingController(options: {
  readonly stage: (input: {
    readonly environmentId: EnvironmentId;
    readonly targetVersion: string;
  }) => Promise<boolean>;
  readonly registry?: AtomRegistry.AtomRegistry;
}): UpdatePreStagingController {
  const registry = options.registry ?? AtomRegistry.make();
  const inFlightPromises = new Map<string, Promise<void>>();
  const stateAtom = Atom.make<PreStagingState>(EMPTY_STATE).pipe(
    Atom.keepAlive,
    Atom.withLabel("update-pre-staging-state"),
  );
  const progressAtom = Atom.make((get): UpdatePreStagingProgress | null => {
    const state = get(stateAtom);
    if (state.version === null) return null;
    let prepared = 0;
    let failed = 0;
    let inFlight = 0;
    for (const host of state.hosts.values()) {
      if (host.status === "prepared") prepared += 1;
      else if (host.status === "failed") failed += 1;
      else inFlight += 1;
    }
    return {
      version: state.version,
      total: state.hosts.size,
      prepared,
      failed,
      inFlight,
    };
  }).pipe(Atom.keepAlive, Atom.withLabel("update-pre-staging-progress"));

  const settle = (version: string, canonicalKey: string, status: "prepared" | "failed") => {
    registry.update(stateAtom, (current) => {
      if (current.version !== version) return current;
      const existing = current.hosts.get(canonicalKey);
      if (existing === undefined || existing.status === status) return current;
      const nextHosts = new Map(current.hosts);
      nextHosts.set(canonicalKey, { ...existing, status });
      return { version: current.version, hosts: nextHosts };
    });
  };

  const reconcile = (targetVersion: string | null, targets: ReadonlyArray<PreStageTarget>) => {
    if (targetVersion === null) {
      registry.update(stateAtom, (current) =>
        current.version === null && current.hosts.size === 0 ? current : EMPTY_STATE,
      );
      return;
    }

    const toLaunch: PreStageTarget[] = [];
    registry.update(stateAtom, (current) => {
      const baseHosts =
        current.version === targetVersion ? current.hosts : new Map<string, PreStageHostRecord>();
      let nextHosts: Map<string, PreStageHostRecord> | null =
        current.version === targetVersion ? null : new Map<string, PreStageHostRecord>();

      for (const target of targets) {
        if (baseHosts.has(target.canonicalKey) || nextHosts?.has(target.canonicalKey)) continue;
        nextHosts ??= new Map(baseHosts);
        nextHosts.set(target.canonicalKey, {
          environmentId: target.environmentId,
          status: "in-flight",
        });
        toLaunch.push(target);
      }

      if (nextHosts === null) return current;
      return { version: targetVersion, hosts: nextHosts };
    });

    for (const target of toLaunch) {
      let pending: Promise<boolean>;
      try {
        pending = options.stage({ environmentId: target.environmentId, targetVersion });
      } catch {
        settle(targetVersion, target.canonicalKey, "failed");
        continue;
      }
      const inFlightKey = `${targetVersion}\0${target.environmentId}`;
      const tracked = pending
        .then(
          (ok) => settle(targetVersion, target.canonicalKey, ok ? "prepared" : "failed"),
          () => settle(targetVersion, target.canonicalKey, "failed"),
        )
        .finally(() => {
          if (inFlightPromises.get(inFlightKey) === tracked) {
            inFlightPromises.delete(inFlightKey);
          }
        });
      inFlightPromises.set(inFlightKey, tracked);
    }
  };

  const isPrepared = (environmentId: EnvironmentId, targetVersion: string): boolean => {
    const state = registry.get(stateAtom);
    if (state.version !== targetVersion) return false;
    for (const host of state.hosts.values()) {
      if (host.environmentId === environmentId && host.status === "prepared") {
        return true;
      }
    }
    return false;
  };

  const waitForInFlight = (environmentId: EnvironmentId, targetVersion: string): Promise<void> =>
    inFlightPromises.get(`${targetVersion}\0${environmentId}`) ?? Promise.resolve();

  return {
    progressAtom,
    getProgress: () => registry.get(progressAtom),
    reconcile,
    isPrepared,
    waitForInFlight,
    reset: () => {
      inFlightPromises.clear();
      registry.set(stateAtom, EMPTY_STATE);
    },
  };
}

const defaultUpdatePreStagingController = createUpdatePreStagingController({
  registry: appAtomRegistry,
  stage: async ({ environmentId, targetVersion }) => {
    const result = await serverEnvironment.stageServerUpdate.run(appAtomRegistry, {
      environmentId,
      input: { targetVersion, stageOnly: true },
    });
    return result._tag === "Success";
  },
});

export function isEnvironmentPreStaged(
  environmentId: EnvironmentId,
  targetVersion: string,
): boolean {
  return defaultUpdatePreStagingController.isPrepared(environmentId, targetVersion);
}

/** Waits for any in-flight background pre-stage on this environment/version so an explicit update does not race it. */
export function waitForEnvironmentPreStage(
  environmentId: EnvironmentId,
  targetVersion: string,
): Promise<void> {
  return defaultUpdatePreStagingController.waitForInFlight(environmentId, targetVersion);
}

/**
 * Automatically pre-stages eligible connected remote hosts in parallel as soon as the desktop app
 * finishes downloading an update, without blocking manual restarts.
 */
export function useUpdatePreStaging(
  downloadedVersion: string | null,
): UpdatePreStagingProgress | null {
  const { environments } = useEnvironments();
  const environmentIds = environments.map(({ environmentId }) => environmentId);
  const idsKey = environmentIdsKey(environmentIds);
  const sessionStates = useAtomValue(environmentSessionStatesAtom(idsKey));
  const updateStates = useAtomValue(environmentUpdateStatesAtom(idsKey));
  const progress = useAtomValue(defaultUpdatePreStagingController.progressAtom);

  const targets =
    downloadedVersion === null
      ? []
      : collectPreStageTargets(
          environments.map((environment, index) => {
            const sessionState = sessionStates[index];
            const updateState = updateStates[index] ?? { status: "idle" as const };
            return {
              environmentId: environment.environmentId,
              label: environment.label,
              serverConfig: environment.serverConfig,
              connected: environment.connection.phase === "connected",
              hostedByThisApp:
                isElectron &&
                (environment.entry.target._tag === "PrimaryConnectionTarget" ||
                  isDesktopLocalConnectionTarget(environment.entry.target)),
              canMaintain: sessionState !== undefined && canUpdateServer(sessionState),
              updateState,
              entry: environment.entry,
              sshTarget: isElectron ? (savedConnectionSshRoute(environment)?.target ?? null) : null,
            };
          }),
          downloadedVersion,
        );

  const cliPublished = useCliReleasePublished(targets.length > 0 ? downloadedVersion : null);

  const serializedTargets = JSON.stringify(targets);

  // oxlint-disable-next-line goat/react-effect-budget -- Fans out background stageOnly RPCs when a desktop update downloads and newly eligible remote hosts connect.
  useEffect(() => {
    if (downloadedVersion === null) {
      defaultUpdatePreStagingController.reconcile(null, []);
      return;
    }
    if (!cliPublished) return;
    defaultUpdatePreStagingController.reconcile(
      downloadedVersion,
      JSON.parse(serializedTargets) as ReadonlyArray<PreStageTarget>,
    );
  }, [downloadedVersion, cliPublished, serializedTargets]);

  return downloadedVersion !== null && progress?.version === downloadedVersion ? progress : null;
}
