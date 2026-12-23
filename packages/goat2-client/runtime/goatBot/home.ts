import {
  compareGoatBotHomeClaims,
  type EnvironmentId,
  type GoatBotHomeClaim,
} from "@goat2/contracts";

export { newGoatBotHomeClaim } from "@goat2/contracts";

export interface GoatBotHomeTarget {
  readonly environmentId: EnvironmentId;
  readonly supportsHome: boolean;
  readonly supportsBot: boolean;
  readonly connected: boolean;
  readonly settingsLoaded: boolean;
  readonly home: GoatBotHomeClaim | null;
}

export type GoatBotHomeResolution =
  | { readonly state: "unknown" }
  | { readonly state: "unclaimed" }
  | {
      readonly state: "claimed";
      readonly claim: GoatBotHomeClaim;
      readonly homeKnown: boolean;
      readonly homeConnected: boolean;
      readonly homeSupportsBot: boolean;
      readonly staleTargetIds: ReadonlyArray<EnvironmentId>;
    };

/**
 * Where no machine takes Home claims (a GOAT 2 host, or servers before claims), the bot lives on
 * the machine it was picked on, so the home is that machine and is never "being chosen".
 */
export interface GoatBotFixedHome {
  readonly state: "fixed";
  readonly environmentId: EnvironmentId;
  readonly homeConnected: boolean;
  readonly homeSupportsBot: boolean;
}

/** Resolve raw settings snapshots before choosing a home or planning replication. */
export function resolveGoatBotHome({
  targets,
}: {
  targets: ReadonlyArray<GoatBotHomeTarget>;
}): GoatBotHomeResolution {
  if (targets.some((target) => target.connected && target.supportsHome && !target.settingsLoaded)) {
    return { state: "unknown" };
  }

  let claim: GoatBotHomeClaim | null = null;
  for (const target of targets) {
    if (!target.supportsHome || !target.settingsLoaded || target.home === null) continue;
    if (claim === null || compareGoatBotHomeClaims(target.home, claim) > 0) claim = target.home;
  }
  if (claim === null) return { state: "unclaimed" };

  const winner = claim;
  const home = targets.find((target) => target.environmentId === winner.environmentId);
  return {
    state: "claimed",
    claim: winner,
    homeKnown: home !== undefined,
    homeConnected: home?.connected ?? false,
    homeSupportsBot: home?.supportsBot ?? false,
    staleTargetIds: targets
      .filter(
        (target) =>
          target.connected &&
          target.supportsHome &&
          target.settingsLoaded &&
          (target.home === null ||
            compareGoatBotHomeClaims(target.home, winner) !== 0 ||
            target.home.environmentId !== winner.environmentId),
      )
      .map((target) => target.environmentId),
  };
}

/**
 * Use this preference order only after resolving an unclaimed cluster. A client with a primary
 * machine never puts the bot on another machine by itself: the bot stays where it already lives,
 * else on the primary, and a remote becomes home only when the user picks it. Clients with no
 * primary (hosted web) take the first machine that supports the bot.
 */
export function pickGoatBotHomeCandidate({
  targets,
  knownBotEnvironmentId,
  primaryEnvironmentId,
}: {
  targets: ReadonlyArray<GoatBotHomeTarget>;
  knownBotEnvironmentId: EnvironmentId | null;
  primaryEnvironmentId: EnvironmentId | null;
}): EnvironmentId | null {
  const eligible = targets.filter(
    (target) => target.connected && target.supportsHome && target.supportsBot,
  );
  return (
    (
      eligible.find((target) => target.environmentId === knownBotEnvironmentId) ??
      eligible.find((target) => target.environmentId === primaryEnvironmentId) ??
      (primaryEnvironmentId === null ? eligible[0] : undefined)
    )?.environmentId ?? null
  );
}

export interface GoatBotHomeAttempt {
  readonly failures: number;
  readonly lastAttemptAt: number;
}
export type GoatBotHomeAttempts = ReadonlyMap<string, GoatBotHomeAttempt>;
