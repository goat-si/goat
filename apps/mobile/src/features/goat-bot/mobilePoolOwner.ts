import type { BotChatFence } from "@goat2/client-runtime/operations";
import { decodeRemoteMachineThreadId, readyPoolOwner, type HostStatus } from "@goat2/client";
import type { GoatBotEnvironmentInput } from "@goat2/client-runtime/goatBot";
import type { BotProfile, ChannelBotRef, EnvironmentId } from "@goat2/contracts";

import {
  expectedOwner, poolOwnerSnapshot, publishPoolReading,
  type BotPreview, type ExpectedPoolOwner, type PoolStatus as Status, type ReadyOwner,
} from "../../state/mobilePoolReadings";
export { captureThreadPoolOwner, expectedOwner, poolOwnerSnapshot, subscribePoolOwners, type ExpectedPoolOwner } from "../../state/mobilePoolReadings";

type Readings = ReturnType<typeof poolOwnerSnapshot>;
export interface MobilePoolRoute {
  readonly preview?: BotPreview;
  readonly environmentId: EnvironmentId;
  readonly sourceId: EnvironmentId;
  readonly owner: ReadyOwner;
  readonly mainId?: string;
}
export function sameOwner(a?: ExpectedPoolOwner, b?: ExpectedPoolOwner) {
  return (
    a === b ||
    (!!a &&
      !!b &&
      a.clusterId === b.clusterId &&
      a.nodeId === b.nodeId &&
      a.generation === b.generation &&
      a.rosterRevision === b.rosterRevision)
  );
}

export function sameRoster(a: ReadyOwner, b: ReadyOwner) {
  return a === b || (sameOwner(a, b) &&
    Object.keys(a.roster).length === Object.keys(b.roster).length &&
    Object.entries(a.roster).every(([key, value]) => b.roster[key] === value));
}

function sameStatus(a: Status, b: Status) {
  return a === b || (!!a && !!b && a.mainId === b.mainId &&
    a.remoteBots === b.remoteBots && sameRoster(a.owner, b.owner));
}

// phone_machine returns MachineRef.nodeId as phone_hello.environmentId. Pen's transport node id is unrelated.
function status(environmentId: string, frame: HostStatus): Status {
  const owner = readyPoolOwner(frame);
  if (owner === null) return undefined;
  if (owner === "waiting") return null;
  const main = frame.poolMain;
  if (environmentId === owner.nodeId) return main === undefined ? { owner } : null;
  return main ? { owner, mainId: main.botId, remoteBots: frame.remoteBots === true } : null;
}

// Each applied reading is immutable and replaced on any change of session, grant or
// mapping. Compare only this route's two ends so an unrelated peer cannot retire it.
export function poolReadingsCurrent(
  snapshot: Readings,
  source: string,
  target: string | null,
) {
  return poolOwnerSnapshot().get(source) === snapshot.get(source) &&
    (target === null || poolOwnerSnapshot().get(target) === snapshot.get(target));
}

// A candidate can receive several readings before its path is accepted. Stage
// only its latest decision, including a denial, until the supervisor applies it.
export function mobilePoolObserver(expectedId?: string | null) {
  const session = Symbol();
  let environmentId: string | undefined;
  let value: Status = null;
  let preview: BotPreview | undefined;
  let pooled = false;
  let applied = false;
  let retired = false;

  function publish() {
    if (!environmentId || !applied || retired) return;
    const prior = poolOwnerSnapshot().get(environmentId);
    if (prior?.session === session && sameStatus(prior.value, value)) return;
    publishPoolReading(environmentId, { session, value, ...(value && preview ? { preview } : {}) });
  }

  return {
    botPreview(store: BotPreview) { preview = store; },
    hello(actual: string) {
      if (!actual || (expectedId && actual !== expectedId) || environmentId || retired) return;
      environmentId = actual;
    },
    apply() {
      if (!environmentId || retired || applied) return;
      applied = true;
      publish();
    },
    status(frame: HostStatus | null) {
      if (!environmentId || retired || (applied && poolOwnerSnapshot().get(environmentId)?.session !== session)) return;
      if (frame) {
        // Once this session has shown Pool membership a partial reply cannot
        // authorize standalone writes. A new session can advertise opt-out.
        pooled ||= "poolOwner" in frame || "poolMain" in frame;
        const next = status(environmentId, frame);
        value = pooled && next === undefined ? null : next;
      } else {
        value = null;
      }
      publish();
    },
    close() {
      // Offline summaries remain available on a known standalone connection.
      if (environmentId && poolOwnerSnapshot().get(environmentId)?.session === session && value !== undefined) {
        value = null;
        publish();
      }
      retired = true;
    },
  };
}

/** undefined means a legacy selection. null means wait, with no local fallback. */
export function mobilePoolRoute(
  entries: readonly GoatBotEnvironmentInput[],
  source: GoatBotEnvironmentInput | null,
  snapshot: Readings = poolOwnerSnapshot(),
): MobilePoolRoute | null | undefined {
  if (!source) return undefined;
  const status = snapshot.get(source.environmentId)?.value;
  if (status === undefined) return undefined;
  if (!status || source.refused || !source.connected || !source.supportsChannelLedger) return null;
  const { owner } = status;
  const target = entries.find((entry) => entry.environmentId === owner.nodeId);
  // A phone paired only to a secondary uses its authorized connection. An existing
  // direct pairing still has to pass its own refusal, liveness and agreement checks.
  if (!target && status.mainId && status.remoteBots) {
    return { ...status, sourceId: source.environmentId, environmentId: source.environmentId };
  }
  if (!target?.connected || target.refused || !target.supportsChannelLedger) return null;
  const applied = snapshot.get(target.environmentId)?.value;
  if (!applied || applied.mainId || !sameRoster(owner, applied.owner)) return null;
  const preview = snapshot.get(target.environmentId)?.preview;
  return { ...status, sourceId: source.environmentId, environmentId: target.environmentId,
    ...(preview ? { preview } : {}) };
}

/** Resolve from the open thread's computer, independently of the selected Bot Home. */
export function threadBotChat(
  entries: readonly GoatBotEnvironmentInput[],
  environmentId: EnvironmentId,
  threadId: string,
  captured: ExpectedPoolOwner | null | undefined,
): BotChatFence | null | undefined {
  if (captured === undefined && routeStillLive(undefined, environmentId)) return undefined;
  const source = entries.find(entry => entry.environmentId === environmentId);
  const route = mobilePoolRoute(entries, source ?? null);
  if (!captured || !route || !sameOwner(captured, route.owner)) return null;
  // Bot Home prefers a paired Hub. An open remote thread stays on its authorized
  // secondary, with both the direct pairing and the secondary checked again at dispatch.
  const scoped = route.environmentId === environmentId ? route : { ...route, environmentId };
  if (!routeStillLive(scoped, environmentId)) return null;
  return {
    expectedPoolOwner: captured,
    accepts: bots => routeStillLive(route, route.environmentId) &&
      (scoped === route || routeStillLive(scoped, environmentId)) &&
      poolProfiles(scoped, bots).some(bot =>
        bot.sessionThreadId === threadId || bot.chatTabs?.some(tab => tab.threadId === threadId)),
  };
}

export function logicalBot(owner: ReadyOwner, physicalId: string) {
  return Object.keys(owner.roster).find((key) => owner.roster[key] === physicalId);
}

/** Bot commands without a machine field can only run on a direct connection. */
export function localBotCommandsAllowed(environmentId: string) {
  const status = poolOwnerSnapshot().get(environmentId)?.value;
  return status === undefined || status?.owner.nodeId === environmentId;
}

export function poolProfiles(route: MobilePoolRoute, bots: readonly BotProfile[]) {
  const allowed = new Set(Object.values(route.owner.roster));
  const remote = route.owner.nodeId !== route.environmentId ? route.owner.nodeId : undefined;
  const matches = (id: string) => decodeRemoteMachineThreadId(id)?.nodeId === remote;
  const profiles = bots.filter(
    (bot) =>
      bot.environmentId === route.environmentId &&
      bot.state === "active" &&
      allowed.has(bot.botId) &&
      bot.sessionThreadId &&
      matches(bot.sessionThreadId) &&
      !bot.chatTabs?.some((tab) => !matches(tab.threadId)) &&
      (bot.role !== "main" || !route.mainId || route.mainId === bot.botId),
  );
  if (
    profiles.filter((bot) => bot.role === "main").length !== 1 ||
    new Set(profiles.map((bot) => bot.botId)).size !== profiles.length ||
    new Set(profiles.map((bot) => bot.sessionThreadId)).size !== profiles.length
  )
    return [];
  return profiles;
}

/** Dispatch checks both ends again after outbox persistence and attachment uploads. */
export function routeStillLive(route: MobilePoolRoute | undefined, destination: string) {
  const local = poolOwnerSnapshot().get(destination);
  if (!route) return local?.value === undefined;
  const source = poolOwnerSnapshot().get(route.sourceId);
  return (
    local?.value != null &&
    source?.value != null &&
    route.environmentId === destination &&
    source.value.mainId === route.mainId &&
    (route.owner.nodeId === destination || source.value.remoteBots === true) &&
    sameRoster(local.value.owner, route.owner) &&
    sameRoster(source.value.owner, route.owner)
  );
}

export function mainBotChat(
  route: MobilePoolRoute | null | undefined,
  saved: ChannelBotRef | null,
  main: BotProfile | null,
) {
  if (route === undefined) return saved;
  return route &&
    main &&
    main.environmentId === route.environmentId &&
    logicalBot(route.owner, main.botId)
    ? { environmentId: main.environmentId, threadId: main.sessionThreadId }
    : null;
}
