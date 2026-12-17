import {
  expectedOwner as expectedPoolOwner,
  mobilePoolRoute,
  poolOwnerSnapshot,
  poolProfiles,
  routeStillLive,
  subscribePoolOwners,
  type MobilePoolRoute,
} from "./mobilePoolOwner";
export { threadBotChat } from "./mobilePoolOwner";
export {
  expectedPoolOwner,
  poolOwnerSnapshot,
  poolProfiles,
  routeStillLive,
  subscribePoolOwners,
  type MobilePoolRoute,
};
import {
  pickGoatBotEnvironment,
  resolveGoatBotHomeSelection,
  type GoatBotEnvironmentInput,
} from "@goat2/client-runtime/goatBot";
import type { ChannelBotRef, EnvironmentId, GoatBotHomeClaim } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";

export type MobileHomeMode = "thread" | "bot";

/**
 * The saved bot once this device's preferences have loaded (null when none is saved); undefined
 * until then, while the Bots switch cannot change mode.
 */
export function loadedMobileGoatBotRef(
  preferences: AsyncResult.AsyncResult<
    { readonly goatBotRef?: ChannelBotRef | undefined },
    unknown
  >,
): ChannelBotRef | null | undefined {
  return AsyncResult.isSuccess(preferences) ? (preferences.value.goatBotRef ?? null) : undefined;
}

export interface MobileGoatBotSelection {
  /** The saved bot, unless the person switched this device to another computer since. */
  readonly botRef: ChannelBotRef | null;
  /** The computer picked by hand where no bot is confirmed yet; null once its bot is saved. */
  readonly pickedEnvironmentId: EnvironmentId | null;
}

/**
 * The saved bot and the hand-picked computer as the pickers read them. A pick on another
 * computer hides the saved bot (its chat stays on its own computer, never shown as the new
 * one's); the pick ends once that computer's bot is confirmed and saved.
 */
export function mobileGoatBotSelection(preferences: {
  readonly goatBotRef?: ChannelBotRef | undefined;
  readonly goatBotEnvironmentId?: EnvironmentId | undefined;
}): MobileGoatBotSelection {
  const botRef = preferences.goatBotRef ?? null;
  const picked = preferences.goatBotEnvironmentId ?? null;
  if (picked === null || botRef?.environmentId === picked) {
    return { botRef, pickedEnvironmentId: null };
  }
  return { botRef: null, pickedEnvironmentId: picked };
}

/** mobileGoatBotSelection once preferences have loaded; undefined until then. */
export function loadedMobileGoatBotSelection(
  preferences: AsyncResult.AsyncResult<
    {
      readonly goatBotRef?: ChannelBotRef | undefined;
      readonly goatBotEnvironmentId?: EnvironmentId | undefined;
    },
    unknown
  >,
): MobileGoatBotSelection | undefined {
  return AsyncResult.isSuccess(preferences) ? mobileGoatBotSelection(preferences.value) : undefined;
}

/** Whether a bot's Home sheet can show its task list on its computer; a member also needs members. */
export function mobileBotHomeListShown(input: {
  readonly connected: boolean;
  readonly capabilities:
    | { readonly goatBotTaskThreads?: boolean; readonly goatBotMembers?: boolean }
    | undefined;
  readonly member: boolean;
}): boolean {
  return (
    input.connected &&
    input.capabilities?.goatBotTaskThreads === true &&
    (!input.member || input.capabilities.goatBotMembers === true)
  );
}

export function mobileGoatBotKnown(
  environments: ReadonlyArray<Pick<GoatBotEnvironmentInput, "supportsChannelLedger">>,
  botRef: ChannelBotRef | null,
  homeClaim: GoatBotHomeClaim | null = null,
): boolean {
  return (
    homeClaim !== null ||
    botRef !== null ||
    environments.some((environment) => environment.supportsChannelLedger)
  );
}

export function effectiveHomeMode(
  preference: MobileHomeMode | undefined,
  botKnown: boolean,
): MobileHomeMode {
  return botKnown && preference === "bot" ? "bot" : "thread";
}

/**
 * A saved legacy bot owns its environment even while that computer is unavailable, and so does
 * a computer picked by hand. Only an explicit pick moves the bot: nothing here switches by itself.
 */
export function pickMobileGoatBotEnvironment(
  environments: ReadonlyArray<GoatBotEnvironmentInput>,
  botRef: ChannelBotRef | null,
  pickedEnvironmentId: EnvironmentId | null = null,
): GoatBotEnvironmentInput | null {
  if (botRef !== null) {
    return (
      environments.find((environment) => environment.environmentId === botRef.environmentId) ?? null
    );
  }
  if (pickedEnvironmentId !== null) {
    return (
      environments.find((environment) => environment.environmentId === pickedEnvironmentId) ??
      null
    );
  }
  return (
    [...environments]
      .filter((environment) => environment.connected && environment.supportsChannelLedger)
      .sort(byLabel)[0] ?? null
  );
}

function byLabel(left: GoatBotEnvironmentInput, right: GoatBotEnvironmentInput): number {
  return (
    (left.label ?? left.environmentId).localeCompare(right.label ?? right.environmentId) ||
    left.environmentId.localeCompare(right.environmentId)
  );
}

/**
 * Where to offer moving the bot when its computer is offline: a connected computer that runs the
 * bot and has not refused this device, the Pool's active brain first when the fleet names one.
 * Null while the bot's computer is connected. The person decides; nothing moves by itself.
 */
export function pickMobileGoatBotFailoverTarget(
  environments: ReadonlyArray<GoatBotEnvironmentInput>,
  homeEnvironmentId: EnvironmentId | null,
  poolActiveBrainEnvironmentId: EnvironmentId | null = null,
): GoatBotEnvironmentInput | null {
  if (homeEnvironmentId === null) return null;
  const home = environments.find((environment) => environment.environmentId === homeEnvironmentId);
  if (home?.connected === true) return null;
  const targets = environments.filter(
    (environment) =>
      environment.environmentId !== homeEnvironmentId &&
      environment.connected &&
      environment.supportsChannelLedger &&
      environment.refused !== true,
  );
  return (
    targets.find((environment) => environment.environmentId === poolActiveBrainEnvironmentId) ??
    [...targets].sort(byLabel)[0] ??
    null
  );
}

/**
 * The computer whose GOAT Bot this device talks to, lists in the roster and opens Home for: with
 * Home claims, the claimed Home (or the candidate while unclaimed), as the chat sends there;
 * otherwise the saved bot or the first connected bot computer.
 */
export function mobileBotSource(
  environments: ReadonlyArray<GoatBotEnvironmentInput>,
  botRef: ChannelBotRef | null,
  pickedEnvironmentId: EnvironmentId | null = null,
): GoatBotEnvironmentInput | null {
  return resolveGoatBotHomeSelection(environments, botRef).supported
    ? pickGoatBotEnvironment(environments, botRef)
    : pickMobileGoatBotEnvironment(environments, botRef, pickedEnvironmentId);
}

/** Child detail pages still belong to the workspace stack above Home. */
export function mobileGoatBotDetailOpen(state: {
  readonly index: number;
  readonly routes: ReadonlyArray<{ readonly name: string }>;
}): boolean {
  const homeIndex = state.routes.findIndex((route) => route.name === "Home");
  return homeIndex < 0 ? state.routes[state.index] !== undefined : state.index > homeIndex;
}

/** A sheet's card descendants share its presentation envelope. */
export function mobileGoatBotWorkspaceVisible(presentations: ReadonlyArray<string | undefined>) {
  return presentations.every(
    (presentation) =>
      presentation === "formSheet" ||
      presentation === "transparentModal" ||
      presentation === "containedTransparentModal",
  );
}

export function resolveMobileGoatBotPoolRoute(
  environments: ReadonlyArray<GoatBotEnvironmentInput>,
  botRef: ChannelBotRef | null,
  pickedEnvironmentId: EnvironmentId | null = null,
  snapshot = poolOwnerSnapshot(),
): MobilePoolRoute | null | undefined {
  const source = mobileBotSource(environments, botRef, pickedEnvironmentId);
  return mobilePoolRoute(environments, source, snapshot);
}

export function pickMobileGoatBotHomeEnvironment(
  environments: ReadonlyArray<GoatBotEnvironmentInput>,
  botRef: ChannelBotRef | null,
  pickedEnvironmentId: EnvironmentId | null = null,
  snapshot = poolOwnerSnapshot(),
): GoatBotEnvironmentInput | null {
  const source = mobileBotSource(environments, botRef, pickedEnvironmentId);
  const route = mobilePoolRoute(environments, source, snapshot);
  if (route === undefined) return source;
  return route ? environments.find((entry) => entry.environmentId === route.environmentId) ?? null : null;
}
