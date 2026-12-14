import { decodeRemoteMachineThreadId, readyPoolOwner, type HostStatus, type OutboxTarget } from "@goat2/client";
import type { GoatBotEnvironmentInput } from "@goat2/client-runtime/goatBot";
import type { BotProfile, ChannelBotRef, EnvironmentId } from "@goat2/contracts";

export type ExpectedPoolOwner = NonNullable<OutboxTarget["expectedPoolOwner"]>;
type ReadyOwner = NonNullable<HostStatus["poolOwner"]>;
export interface MobilePoolRoute {
  readonly environmentId: EnvironmentId;
  readonly sourceId: EnvironmentId;
  readonly owner: ReadyOwner;
  readonly mainId?: string;
}
type Status = { readonly owner: ReadyOwner; readonly mainId?: string; readonly remoteBots?: boolean } | null | undefined;

export function expectedOwner({
  clusterId,
  generation,
  rosterRevision,
  nodeId,
}: ExpectedPoolOwner) {
  return { clusterId, generation, rosterRevision, nodeId };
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

// phone_machine returns MachineRef.nodeId as phone_hello.environmentId. Pen's transport node id is unrelated.
function status(environmentId: string, frame: HostStatus): Status {
  const owner = readyPoolOwner(frame);
  if (owner === null) return undefined;
  if (owner === "waiting") return null;
  const main = frame.poolMain;
  if (environmentId === owner.nodeId) return main === undefined ? { owner } : null;
  return main ? { owner, mainId: main.botId, remoteBots: frame.remoteBots === true } : null;
}

type Readings = ReadonlyMap<string, { readonly socket: number; readonly value: Status }>;
let readings: Readings = new Map();
const listeners = new Set<() => void>();
let serial = 0;
export function subscribePoolOwners(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
export const poolOwnerSnapshot = () => readings;
function changed() {
  for (const notify of listeners) notify();
}

// Observe the existing Pen session. No second connection or host_status subscription.
export function mobilePoolObserver(expectedId?: string | null) {
  const socket = ++serial;
  let environmentId: string | null = null;
  let pooled = false;
  let subscription: string | undefined;
  function publish(value: Status) {
    if (!environmentId) return;
    const prior = readings.get(environmentId);
    if (prior && prior.socket > socket) return;
    if (prior?.socket === socket && JSON.stringify(prior.value) === JSON.stringify(value)) return;
    readings = new Map(readings).set(environmentId, { socket, value });
    changed();
  }
  return {
    hello(actual: unknown) {
      if (typeof actual !== "string" || !actual || (expectedId && actual !== expectedId)) return;
      environmentId = actual;
      // An auxiliary dial must not replace the live session until it receives its own status.
      if (!readings.has(actual)) publish(null);
    },
    status(frame: HostStatus) {
      if (!environmentId) return;
      subscription = frame.subId;
      const next = status(environmentId, frame);
      // A partial status after an applied owner cannot turn this connection into
      // a standalone writer. A new session may legitimately advertise opt-out.
      pooled ||= "poolOwner" in frame;
      publish(pooled && next === undefined ? null : next);
    },
    failure(subId: unknown) {
      if (subscription && subId === subscription) publish(null);
    },
    close() {
      if (environmentId && readings.get(environmentId)?.socket === socket) {
        // A disconnected standalone still has its own offline summaries. A known
        // Pool member stays fenced until the new session supplies fresh status.
        if (readings.get(environmentId)?.value !== undefined) publish(null);
      }
      environmentId = null;
    },
  };
}

/** undefined means a legacy selection. null means wait, with no local fallback. */
export function mobilePoolRoute(
  entries: readonly GoatBotEnvironmentInput[],
  source: GoatBotEnvironmentInput | null,
  snapshot: Readings = readings,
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
  if (
    !applied ||
    applied.mainId ||
    !sameOwner(owner, applied.owner) ||
    Object.keys(owner.roster).length !== Object.keys(applied.owner.roster).length ||
    Object.entries(owner.roster).some(([key, value]) => applied.owner.roster[key] !== value)
  )
    return null;
  return { ...status, sourceId: source.environmentId, environmentId: target.environmentId };
}

export function logicalBot(owner: ReadyOwner, physicalId: string) {
  return Object.keys(owner.roster).find((key) => owner.roster[key] === physicalId);
}

/** Bot commands without a machine field can only run on a direct connection. */
export function localBotCommandsAllowed(environmentId: string) {
  const status = readings.get(environmentId)?.value;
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
  const local = readings.get(destination);
  if (!route) return local?.value === undefined;
  const source = readings.get(route.sourceId);
  return (
    local?.value != null &&
    source?.value != null &&
    (route.owner.nodeId === destination ||
      (source.value.remoteBots === true && source.value.mainId === route.mainId)) &&
    sameOwner(local.value.owner, route.owner) &&
    sameOwner(source.value.owner, route.owner)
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
