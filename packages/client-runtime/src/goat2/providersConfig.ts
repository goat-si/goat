import {
  ServerProvider,
  type ServerConfigStreamProviderStatusesEvent,
  type ServerProvider as ServerProviderType,
} from "@goat2/contracts";
import type { ProviderCapabilities, ServerProviderEntry } from "@goat2/contracts-rs";
import {
  droppedProviderFieldsWarning,
  formatProviderInstanceIdForLog,
  isProviderRecord as isRecord,
  providerSchemaErrorField,
  sanitizeNullableString,
  sanitizeOptionalString,
  sanitizeProviderAuthFields,
  sanitizeProviderCli,
  sanitizeProviderList,
  sanitizeProviderModel,
  sanitizeProviderSetup,
  sanitizeProviderSkill,
  sanitizeProviderSlashCommand,
  sanitizeProviderWorkspaceSnapshot,
} from "@goat2/client";
import { providerUsageToV1Limits } from "@goat2/usage-model";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import type { HostFrame } from "./frames.ts";
import { Goat2SubscriptionError, type makeGoat2Wire } from "./wire.ts";

export type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

export interface Goat2ProvidersState {
  readonly providerHandoff: boolean;
  readonly entriesByInstanceId: ReadonlyMap<string, ServerProviderEntry>;
}

const wireProvidersState = new WeakMap<Wire, Goat2ProvidersState>();
const wireProvidersListeners = new WeakMap<Wire, Set<() => void>>();

/**
 * Calls listener after each providers frame of this wire is applied. A thread stream projected
 * before the first providers frame read no handoff flag and no capabilities; it listens so its
 * provider-switch lock is computed again instead of sticking until the thread changes.
 */
export function onGoat2ProvidersStateChange(wire: Wire, listener: () => void): () => void {
  let listeners = wireProvidersListeners.get(wire);
  if (listeners === undefined) {
    listeners = new Set();
    wireProvidersListeners.set(wire, listeners);
  }
  listeners.add(listener);
  return () => {
    wireProvidersListeners.get(wire)?.delete(listener);
  };
}

/** What a thread projection's provider-switch decision reads from the providers state. */
export function goat2ProviderSwitchKey(wire: Wire): string {
  const state = wireProvidersState.get(wire);
  if (state === undefined) return "unloaded";
  const supports = [...state.entriesByInstanceId.entries()]
    .map(
      ([instanceId, entry]) =>
        instanceId + ":" + String(entry.capabilities?.sessions?.supportsProviderSwitchingViaHandoff === true),
    )
    .sort();
  return String(state.providerHandoff) + "|" + supports.join(",");
}

export function getGoat2ProvidersState(wire: Wire): Goat2ProvidersState | undefined {
  return wireProvidersState.get(wire);
}

export function getGoat2ProviderHandoff(wire: Wire): boolean {
  return wireProvidersState.get(wire)?.providerHandoff === true;
}

export function supportsGoat2PlanMode(wire: Wire, instanceId: string | undefined): boolean {
  return instanceId !== undefined && wireProvidersState.get(wire)?.entriesByInstanceId.get(instanceId)?.planMode?.supported === true;
}

export function getGoat2ProviderCapabilities(
  wire: Wire,
  instanceId: string,
): ProviderCapabilities | undefined {
  return wireProvidersState.get(wire)?.entriesByInstanceId.get(instanceId)?.capabilities;
}

const decodeServerProvider = Schema.decodeUnknownSync(ServerProvider);

/**
 * Convert a GOAT 2 wire `ServerProviderEntry` into a validated v1 `ServerProvider`,
 * including `usageLimits` mapped via `@goat2/usage-model` when present.
 */
export function toV1ServerProvider(
  entry: ServerProviderEntry,
  options?: { readonly providerHandoff?: boolean },
): ServerProviderType {
  if (!isRecord(entry) || !isRecord(entry.probe)) {
    throw new Error('Invalid provider entry at ["probe"]');
  }
  const { probe } = entry;
  const dropped: string[] = [];
  const displayName = sanitizeOptionalString(entry.displayName, "displayName", dropped);
  const setup = sanitizeProviderSetup(entry.setup, dropped);
  const version = sanitizeNullableString(probe.version, "version", dropped);
  const installedVersion =
    probe.installedVersion !== undefined
      ? sanitizeNullableString(probe.installedVersion, "installedVersion", dropped)
      : undefined;
  const message = sanitizeOptionalString(probe.message, "message", dropped);
  const cli = sanitizeProviderCli(probe.cli, dropped);
  const catalogDigest = sanitizeOptionalString(entry.catalogDigest, "catalogDigest", dropped);
  const usageLimits = providerUsageToV1Limits(entry);
  const caps = entry.capabilities as Partial<ProviderCapabilities> | undefined;
  const supportsConversationRollback =
    typeof caps?.checkpointing?.providerCanRollbackConversation === "boolean"
      ? caps.checkpointing.providerCanRollbackConversation
      : undefined;
  const requiresNewThreadForModelChange =
    typeof caps?.sessions?.supportsModelSwitchInSession === "boolean"
      ? !caps.sessions.supportsModelSwitchInSession
      : undefined;
  const supportsHandoff =
    options?.providerHandoff === true &&
    caps?.sessions?.supportsProviderSwitchingViaHandoff === true;
  const auth = isRecord(probe.auth)
    ? { status: probe.auth.status, ...sanitizeProviderAuthFields(probe.auth, dropped) }
    : probe.auth;
  const slashCommands = Array.isArray(probe.slashCommands)
    ? sanitizeProviderList(probe.slashCommands, sanitizeProviderSlashCommand, dropped)
    : [];
  const skills = Array.isArray(probe.skills)
    ? sanitizeProviderList(probe.skills, sanitizeProviderSkill, dropped)
    : [];
  const workspaceSnapshots = Array.isArray(entry.workspaceSnapshots)
    ? sanitizeProviderList(entry.workspaceSnapshots, sanitizeProviderWorkspaceSnapshot, dropped)
    : undefined;
  const models = Array.isArray(probe.models)
    ? sanitizeProviderList(probe.models, sanitizeProviderModel, dropped)
    : probe.models;

  const warning = droppedProviderFieldsWarning(entry.instanceId, dropped);
  if (warning !== null) console.warn(warning);

  return decodeServerProvider({
    executionLocation: "local",
    instanceId: entry.instanceId,
    driver: entry.driver,
    ...(displayName !== undefined ? { displayName } : {}),
    ...(supportsHandoff ? { continuation: { groupKey: "goat2-handoff" } } : {}),
    ...(entry.showInteractionModeToggle !== undefined
      ? { showInteractionModeToggle: entry.showInteractionModeToggle }
      : {}),
    ...(supportsConversationRollback !== undefined ? { supportsConversationRollback } : {}),
    ...(requiresNewThreadForModelChange !== undefined ? { requiresNewThreadForModelChange } : {}),
    ...(setup !== undefined ? { setup } : {}),
    enabled: entry.enabled,
    showInteractionModeToggle: entry.planMode?.supported === true,
    installed: probe.installed,
    version,
    ...(installedVersion !== undefined ? { installedVersion } : {}),
    status: probe.status,
    auth,
    checkedAt: probe.checkedAt,
    ...(message !== undefined ? { message } : {}),
    ...(cli !== undefined ? { cli, cliCheckedAt: probe.checkedAt } : {}),
    models,
    slashCommands,
    skills,
    // A GOAT 2 frame carries the digest's full lists, so they are loaded: without this the v1
    // projection would hold the first frame's lists for good (withHeldProviderCatalogs).
    ...(catalogDigest !== undefined ? { catalogDigest, loadedCatalogDigest: catalogDigest } : {}),
    ...(workspaceSnapshots !== undefined ? { workspaceSnapshots } : {}),
    ...(usageLimits !== null ? { usageLimits } : {}),
  });
}

export interface Goat2ProviderStatusUpdate {
  readonly event: ServerConfigStreamProviderStatusesEvent;
  readonly providerHandoff: boolean;
}

/** Structural equality of decoded JSON frame values. */
function sameFrameValue(previous: unknown, next: unknown): boolean {
  if (previous === next) return true;
  if (typeof previous !== "object" || typeof next !== "object" || previous === null || next === null) {
    return false;
  }
  if (Array.isArray(previous) || Array.isArray(next)) {
    if (!Array.isArray(previous) || !Array.isArray(next) || previous.length !== next.length) return false;
    for (let index = 0; index < previous.length; index += 1) {
      if (!sameFrameValue(previous[index], next[index])) return false;
    }
    return true;
  }
  const before = previous as Record<string, unknown>;
  const after = next as Record<string, unknown>;
  let count = 0;
  for (const key in after) {
    if (!Object.hasOwn(after, key)) continue;
    count += 1;
    if (!Object.hasOwn(before, key) || !sameFrameValue(before[key], after[key])) return false;
  }
  for (const key in before) if (Object.hasOwn(before, key)) count -= 1;
  return count === 0;
}

/**
 * The same row apart from `probe.checkedAt`, which every probe rewrites. No client screen reads it from this feed
 * (the v1 `checkedAt` and `cliCheckedAt` come from it), so such a row needs no new provider.
 */
export function sameProviderEntryExceptCheckStamp(previous: unknown, next: unknown): boolean {
  if (previous === next) return true;
  if (!isRecord(previous) || !isRecord(next) || !isRecord(previous.probe) || !isRecord(next.probe)) {
    return sameFrameValue(previous, next);
  }
  const { probe: previousProbe, ...previousRest } = previous;
  const { probe: nextProbe, ...nextRest } = next;
  const { checkedAt: previousCheckedAt, ...previousProbeRest } = previousProbe;
  const { checkedAt: nextCheckedAt, ...nextProbeRest } = nextProbe;
  // A stamp that is not a string is a malformed row: only an equal row is the same.
  if (typeof previousCheckedAt !== "string" || typeof nextCheckedAt !== "string") {
    return sameFrameValue(previous, next);
  }
  return sameFrameValue(previousRest, nextRest) && sameFrameValue(previousProbeRest, nextProbeRest);
}

const EMPTY_PROVIDER_STATUS_UPDATE: Goat2ProviderStatusUpdate = {
  providerHandoff: false,
  event: {
    version: 1,
    type: "providerStatuses",
    payload: { providers: [] },
  },
};

/**
 * Stream v1 `providerStatuses` config events together with the host's `providerHandoff` flag.
 *
 * A frame whose rows differ from the previous frame's only in `probe.checkedAt` (a re-check) emits nothing:
 * each such frame used to rebuild and schema-decode every provider and rewrite the cached server config.
 * Rows that did not change keep their previous provider objects.
 */
export function subscribeGoat2ProviderUpdates(
  wire: Wire,
): Stream.Stream<Goat2ProviderStatusUpdate, never> {
  return Stream.suspend(() => {
    let emitted = false;
    /** The last frame emitted whose every row converted: only such a frame can make a later one redundant. */
    let previousFrame: { readonly handoff: boolean; readonly entries: ReadonlyArray<unknown> } | undefined;
    const previousRows = new Map<
      string,
      { readonly entry: unknown; readonly handoff: boolean; readonly provider: ServerProviderType }
    >();
    return wire.subscribe({ type: "subscribe_providers" }).pipe(
      Stream.filter(
        (frame): frame is Extract<HostFrame, { type: "providers" }> => frame.type === "providers",
      ),
      // Compare, convert and remember in one step per frame, in order: a separate filter ahead of this saw a whole
      // burst against the frame before it and dropped a revert that followed a change.
      Stream.mapEffect((frame) =>
        Effect.sync((): Goat2ProviderStatusUpdate | undefined => {
          const providerHandoff = frame.providerHandoff === true;
          const previous = previousFrame;
          if (
            previous !== undefined &&
            Array.isArray(frame.providers) &&
            previous.handoff === providerHandoff &&
            previous.entries.length === frame.providers.length &&
            frame.providers.every((entry, index) => sameProviderEntryExceptCheckStamp(previous.entries[index], entry))
          ) {
            return undefined;
          }
          emitted = true;
          const providers: ServerProviderType[] = [];
          const entriesByInstanceId = new Map<string, ServerProviderEntry>();
          const rawProviders = Array.isArray(frame.providers) ? frame.providers : [];
          if (!Array.isArray(frame.providers)) {
            console.warn("[goat2] Ignoring malformed providers frame (providers)");
          }
          const rows = new Map(previousRows);
          previousRows.clear();
          let converted = Array.isArray(frame.providers);
          for (const entry of rawProviders) {
            try {
              const kept = isRecord(entry) ? rows.get(entry.instanceId) : undefined;
              const provider =
                kept !== undefined &&
                kept.handoff === providerHandoff &&
                sameProviderEntryExceptCheckStamp(kept.entry, entry)
                  ? kept.provider
                  : toV1ServerProvider(entry, { providerHandoff });
              providers.push(provider);
              previousRows.set(entry.instanceId, { entry, handoff: providerHandoff, provider });
              entriesByInstanceId.set(entry.instanceId, entry);
            } catch (error) {
              converted = false;
              const instanceId = formatProviderInstanceIdForLog(
                isRecord(entry) ? entry.instanceId : undefined,
              );
              const field = providerSchemaErrorField(error);
              console.warn(
                `[goat2] Skipping malformed provider entry ${instanceId} (${field})`,
              );
            }
          }
          previousFrame = converted ? { handoff: providerHandoff, entries: rawProviders } : undefined;
          wireProvidersState.set(wire, { providerHandoff, entriesByInstanceId });
          const listeners = wireProvidersListeners.get(wire);
          if (listeners !== undefined) {
            for (const listener of [...listeners]) {
              if (!listeners.has(listener)) continue;
              try {
                listener();
              } catch {
                console.warn("[goat2] providers state listener failed");
              }
            }
          }
          return {
            providerHandoff,
            event: {
              version: 1 as const,
              type: "providerStatuses" as const,
              payload: { providers },
            },
          };
        }),
      ),
      Stream.filter((update): update is Goat2ProviderStatusUpdate => update !== undefined),
      Stream.catch((error) =>
        error instanceof Goat2SubscriptionError
          ? Stream.fromEffect(
              Effect.logWarning("GOAT 2 providers subscription refused", {
                code: error.code,
                message: error.message,
              }).pipe(
                Effect.map(() => {
                  emitted = true;
                  return EMPTY_PROVIDER_STATUS_UPDATE;
                }),
              ),
            )
          : Stream.empty,
      ),
      Stream.concat(
        Stream.suspend(() => (emitted ? Stream.empty : Stream.succeed(EMPTY_PROVIDER_STATUS_UPDATE))),
      ),
    );
  });
}

/**
 * Stream v1 `providerStatuses` config events from the GOAT 2 `subscribe_providers` feed.
 * Refused subscriptions log a warning, emit an empty provider list, and end cleanly so the
 * server config stream remains alive; transport errors end cleanly so `session.closed` owns
 * reporting disconnect failures.
 */
export function subscribeGoat2ProviderStatuses(
  wire: Wire,
): Stream.Stream<ServerConfigStreamProviderStatusesEvent, never> {
  return subscribeGoat2ProviderUpdates(wire).pipe(Stream.map((update) => update.event));
}
