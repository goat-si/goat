import { type EnvironmentId, type GoatBotHomeClaim } from "@goat2/contracts";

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

export interface GoatBotHomeAttempt {
  readonly failures: number;
  readonly lastAttemptAt: number;
}
export type GoatBotHomeAttempts = ReadonlyMap<string, GoatBotHomeAttempt>;
