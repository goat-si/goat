import {
  compareGoatBotHomeClaims,
  type ChannelListBotsInput,
  type EnvironmentId,
  type ExecutionEnvironmentCapabilities,
  type ThreadId,
} from "@goat2/contracts";
import { decodeRemoteMachineThreadId } from "@goat2/client/remote-thread-identity";
import { SESSION_ENDED_STEP } from "../connection/diagnosis.ts";
import {
  pickGoatBotHomeCandidate,
  resolveGoatBotHome,
  type GoatBotFixedHome,
  type GoatBotHomeResolution,
  type GoatBotHomeTarget,
} from "./home.ts";

export const BOT_CHAT_UNAVAILABLE =
  "The Hub or its bot list changed or is unavailable. Reopen the chat before sending.";

type OverrideOwnerReading = ChannelListBotsInput["expectedPoolOwner"] | null;

// Refused replies keep their request ID across reconnects and dock remounts.
// Keep only the first reading, never the held text, a session or a route callback.
const overrideOwners = new Map<string, OverrideOwnerReading>();

export const replyOverrideClientRequestId = (runId: string) => "bot-model-override:" + runId;

// A relayed thread and a direct Hub pairing can reach the very same refusal.
// The dock's clientRequestId is stable even when the request.opened line is paged out.
export function replyOverrideKey(threadId: string, clientRequestId: string): string {
  return JSON.stringify([decodeRemoteMachineThreadId(threadId)?.threadId ?? threadId, clientRequestId]);
}

export function retireReplyOverrideOwner(threadId: string, clientRequestId: string): void {
  overrideOwners.delete(replyOverrideKey(threadId, clientRequestId));
}

export function pinReplyOverrideOwner(
  threadId: string,
  clientRequestId: string,
  read: () => OverrideOwnerReading,
): OverrideOwnerReading {
  const key = replyOverrideKey(threadId, clientRequestId);
  // undefined (standalone) and null (unavailable) are both captured readings.
  if (!overrideOwners.has(key)) overrideOwners.set(key, read());
  return overrideOwners.get(key);
}

/** One machine as GOAT Bot sees it. */
export interface GoatBotEnvironmentInput {
  readonly environmentId: EnvironmentId;
  readonly connected: boolean;
  /** Transport is actively connecting or reconnecting (not settled offline/error). */
  readonly connecting?: boolean;
  readonly supportsChannelLedger: boolean;
  /** Answers `channel.getBotStatus`; older servers are paged with `listTasks`. */
  readonly supportsBotStatus?: boolean;
  readonly primary: boolean;
  readonly label?: string;
  readonly homeTarget?: GoatBotHomeTarget;
  readonly settingsSnapshot?: object | null;
  /**
   * Listed, and refused this device: its connection was blocked for authentication or permission,
   * or this client's own check said its session is gone. Absent: not known to be refused. Only an
   * offline result reads it.
   */
  readonly refused?: boolean;
  /** Refused because this browser's own server ended its cookie session; reloading leads back in. */
  readonly sessionEnded?: boolean;
}

export interface GoatBotRef {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
}

/** Where asking the server for its bot stands on the current connection. */
export type GoatBotEnsureState =
  | { readonly state: "idle" }
  | { readonly state: "pending" }
  | { readonly state: "confirmed"; readonly bot: GoatBotRef }
  | { readonly state: "legacy_active" }
  | { readonly state: "failed"; readonly message?: string };

export type GoatBotAvailability =
  | { readonly kind: "unsupported" }
  | {
      readonly kind: "offline";
      readonly environmentId: EnvironmentId;
      readonly refused?: undefined;
    }
  | {
      readonly kind: "offline";
      readonly environmentId: EnvironmentId;
      readonly refused: true;
      readonly label: string;
      readonly sessionEnded?: true;
    }
  | {
      readonly kind: "home_offline";
      readonly known: boolean;
      readonly environmentId: EnvironmentId;
      readonly label: string;
      readonly refused?: true;
      readonly sessionEnded?: true;
    }
  | { readonly kind: "connecting"; readonly environmentId: EnvironmentId }
  | { readonly kind: "legacy_active"; readonly environmentId: EnvironmentId }
  | { readonly kind: "error"; readonly environmentId: EnvironmentId; readonly message?: string }
  | { readonly kind: "ready"; readonly bot: GoatBotRef };

/** The name of the listed computer GOAT Bot waits on when it refused this device; otherwise null. */
export function goatBotRefusedBy(availability: GoatBotAvailability): string | null {
  return (availability.kind === "offline" || availability.kind === "home_offline") &&
    availability.refused === true
    ? availability.label
    : null;
}

/** The way back from a refusal, when this browser can take it itself; otherwise null. */
export function goatBotRefusalStep(availability: GoatBotAvailability): string | null {
  return goatBotRefusedBy(availability) !== null &&
    "sessionEnded" in availability &&
    availability.sessionEnded === true
    ? SESSION_ENDED_STEP
    : null;
}

/** The one sentence Connections, the Status card, Profile and the chat use for a refusal. */
export const goatBotRefusedText = (label: string) => `GOAT on ${label} did not accept this device`;

const environmentLabel = (entry: GoatBotEnvironmentInput) => entry.label ?? entry.environmentId;

/** A listed computer that isn't connected; marked when it refused this device. */
function offlineOn(entry: GoatBotEnvironmentInput): GoatBotAvailability {
  return entry.refused === true
    ? {
        kind: "offline",
        environmentId: entry.environmentId,
        refused: true,
        label: environmentLabel(entry),
        ...(entry.sessionEnded === true ? { sessionEnded: true as const } : {}),
      }
    : { kind: "offline", environmentId: entry.environmentId };
}

/** Resolve home before selecting an environment; absent capabilities preserve old-server behavior. */
export function resolveGoatBotHomeSelection(
  environments: ReadonlyArray<GoatBotEnvironmentInput>,
  botRef: GoatBotRef | null,
) {
  const targets = environments.flatMap((entry) => (entry.homeTarget ? [entry.homeTarget] : []));
  const resolution = resolveGoatBotHome({ targets });
  const primary = environments.find((entry) => entry.primary);
  const candidateId = pickGoatBotHomeCandidate({
    targets,
    knownBotEnvironmentId: botRef?.environmentId ?? null,
    primaryEnvironmentId: primary?.environmentId ?? null,
  });
  // A primary that runs the bot but predates home claims keeps it while nothing is claimed;
  // a newer remote must not take the bot over, nor leave it unavailable.
  const legacyPrimary =
    resolution.state !== "claimed" &&
    candidateId === null &&
    primary?.supportsChannelLedger === true &&
    primary.homeTarget?.supportsHome !== true;
  const supported = !legacyPrimary && targets.some((target) => target.supportsHome);
  return { targets, supported, resolution, candidateId };
}

/** A machine whose server config has not arrived yet may still turn out to support the bot. */
export function goatBotSupportUnknown(environment: GoatBotEnvironmentInput | null): boolean {
  return environment?.homeTarget !== undefined && !environment.homeTarget.settingsLoaded;
}

/**
 * The home a status line describes: the claim resolution where machines take Home claims, else
 * the machine the bot was picked on (`pickGoatBotEnvironment`), which a GOAT 2 host always is,
 * or, when none is picked (nothing connected and no saved bot), the first listed machine known
 * to run the bot. Without this a machine that takes no claims reads as "unclaimed" forever.
 */
export function goatBotDiagnosticsHome(
  selection: Pick<ReturnType<typeof resolveGoatBotHomeSelection>, "supported" | "resolution">,
  picked: GoatBotEnvironmentInput | null,
  environments: ReadonlyArray<GoatBotEnvironmentInput> = [],
): GoatBotHomeResolution | GoatBotFixedHome {
  if (selection.supported) return selection.resolution;
  const environment =
    picked ??
    environments.find((entry) => entry.supportsChannelLedger || entry.homeTarget?.supportsBot === true) ??
    null;
  if (environment === null) return selection.resolution;
  if (environment.connected && goatBotSupportUnknown(environment)) return { state: "unknown" };
  return {
    state: "fixed",
    environmentId: environment.environmentId,
    homeConnected: environment.connected,
    homeSupportsBot: environment.supportsChannelLedger,
  };
}

/**
 * Whether the home server itself holds the winning claim. Another server can publish the claim
 * first; until the home reads it back, an ensure there would pass its unset-home gate.
 */
export function goatBotHomeReadBack(
  selection: Pick<ReturnType<typeof resolveGoatBotHomeSelection>, "targets" | "resolution">,
): boolean {
  const { resolution } = selection;
  if (resolution.state !== "claimed") return false;
  const home = selection.targets.find(
    (target) => target.environmentId === resolution.claim.environmentId,
  )?.home;
  return (
    home != null &&
    home.environmentId === resolution.claim.environmentId &&
    compareGoatBotHomeClaims(home, resolution.claim) === 0
  );
}

/**
 * The machine GOAT Bot lives on: the one a known bot belongs to, else the
 * primary machine. Only a client with no primary takes the first machine that
 * supports the bot, so the bot never lands on a remote by itself.
 */
export function pickGoatBotEnvironment(
  environments: ReadonlyArray<GoatBotEnvironmentInput>,
  botRef: GoatBotRef | null,
): GoatBotEnvironmentInput | null {
  const { supported, resolution, candidateId } = resolveGoatBotHomeSelection(environments, botRef);
  if (supported) {
    const environmentId =
      resolution.state === "claimed" ? resolution.claim.environmentId : candidateId;
    return environments.find((entry) => entry.environmentId === environmentId) ?? null;
  }
  if (botRef !== null) {
    const known = environments.find((entry) => entry.environmentId === botRef.environmentId);
    if (known) return known;
  }
  return (
    environments.find((entry) => entry.primary) ??
    environments.find((entry) => entry.supportsChannelLedger) ??
    null
  );
}

/**
 * Everything availability checks before the ensure: either the final answer, or the machine
 * whose ensure on this connection decides it.
 */
export function resolveGoatBotAvailabilityBeforeEnsure(input: {
  readonly environments: ReadonlyArray<GoatBotEnvironmentInput>;
  readonly botRef: GoatBotRef | null;
}): GoatBotAvailability | { readonly kind: "ensure"; readonly environmentId: EnvironmentId } {
  const { supported, resolution, candidateId } = resolveGoatBotHomeSelection(
    input.environments,
    input.botRef,
  );
  if (supported) {
    if (resolution.state === "claimed" && !resolution.homeConnected) {
      const environmentId = resolution.claim.environmentId;
      const home = resolution.homeKnown
        ? input.environments.find((entry) => entry.environmentId === environmentId)
        : undefined;
      return {
        kind: "home_offline",
        known: resolution.homeKnown,
        environmentId,
        label: home
          ? environmentLabel(home)
          : resolution.homeKnown
            ? environmentId
            : environmentId.slice(0, 8),
        ...(home?.refused === true ? { refused: true as const } : {}),
        ...(home?.refused === true && home.sessionEnded === true
          ? { sessionEnded: true as const }
          : {}),
      };
    }
    if (resolution.state !== "claimed") {
      const primary = input.environments.find((entry) => entry.primary);
      // A loaded primary that cannot be home leaves nothing to claim; Settings can pick a remote.
      if (candidateId === null && primary?.connected && primary.homeTarget?.settingsLoaded)
        return { kind: "unsupported" };
      const environmentId =
        candidateId ??
        primary?.environmentId ??
        input.environments.find((entry) => entry.homeTarget?.supportsHome)?.environmentId;
      if (environmentId === undefined) return { kind: "unsupported" };
      const waitingOn = input.environments.find((entry) => entry.environmentId === environmentId);
      return waitingOn?.connected === false
        ? offlineOn(waitingOn)
        : { kind: "connecting", environmentId };
    }
  }
  const environment = pickGoatBotEnvironment(input.environments, input.botRef);
  if (environment === null) return { kind: "unsupported" };
  const { environmentId } = environment;
  if (!environment.supportsChannelLedger) {
    if (!goatBotSupportUnknown(environment)) return { kind: "unsupported" };
    return environment.connected ? { kind: "connecting", environmentId } : offlineOn(environment);
  }
  if (!environment.connected) return offlineOn(environment);
  return { kind: "ensure", environmentId };
}

/**
 * Whether GOAT Bot can take messages right now. A remembered bot is not
 * enough: the server must support channels and have confirmed the bot on
 * this connection. Running work never makes the bot unavailable.
 */
export function resolveGoatBotAvailability(input: {
  readonly environments: ReadonlyArray<GoatBotEnvironmentInput>;
  readonly botRef: GoatBotRef | null;
  readonly ensure: GoatBotEnsureState;
}): GoatBotAvailability {
  const before = resolveGoatBotAvailabilityBeforeEnsure(input);
  if (before.kind !== "ensure") return before;
  const { environmentId } = before;
  switch (input.ensure.state) {
    case "legacy_active":
      return { kind: "legacy_active", environmentId };
    case "failed":
      return {
        kind: "error",
        environmentId,
        ...(input.ensure.message === undefined ? {} : { message: input.ensure.message }),
      };
    case "confirmed":
      return input.ensure.bot.environmentId === environmentId
        ? { kind: "ready", bot: input.ensure.bot }
        : { kind: "connecting", environmentId };
    default:
      return { kind: "connecting", environmentId };
  }
}

export function canSendToGoatBot(availability: GoatBotAvailability, canOperate: boolean): boolean {
  return availability.kind === "ready" && canOperate;
}

/** Servers from before GOAT Bot do not advertise channel support. */
export function environmentSupportsChannelLedger(
  capabilities: ExecutionEnvironmentCapabilities | undefined,
): boolean {
  return capabilities?.channelLedger === true;
}

/** How the bot thread on screen was taken away, if it was. */
/** "unchecked" means the archived-thread check failed, so the chat may or may not still be the bot. */
export type GoatBotRemoval = "archived" | "deleted" | "unchecked" | null;

/**
 * An archived bot is still the bot and comes back by unarchiving it. A deleted one is replaced by
 * the server on the next ensure. Active shells disappear for both removals, so wait for the
 * archived snapshot before distinguishing them. An unseen shell may still be on its way.
 */
export function resolveGoatBotRemoval(input: {
  readonly shell: object | null;
  readonly shellSeen: boolean;
  /** null until the archived snapshot has loaded successfully. */
  readonly archived: boolean | null;
  readonly bootstrapped: boolean;
  readonly confirmedHere: boolean;
}): GoatBotRemoval {
  if (
    input.shell !== null ||
    !input.bootstrapped ||
    !input.confirmedHere ||
    input.archived === null
  )
    return null;
  if (input.archived) return "archived";
  return input.shellSeen ? "deleted" : null;
}
