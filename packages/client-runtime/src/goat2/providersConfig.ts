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
 */
export function subscribeGoat2ProviderUpdates(
  wire: Wire,
): Stream.Stream<Goat2ProviderStatusUpdate, never> {
  return Stream.suspend(() => {
    let emitted = false;
    return wire.subscribe({ type: "subscribe_providers" }).pipe(
      Stream.filter(
        (frame): frame is Extract<HostFrame, { type: "providers" }> => frame.type === "providers",
      ),
      Stream.mapEffect((frame) =>
        Effect.sync(() => {
          emitted = true;
          const providerHandoff = frame.providerHandoff === true;
          const providers: ServerProviderType[] = [];
          const entriesByInstanceId = new Map<string, ServerProviderEntry>();
          const rawProviders = Array.isArray(frame.providers) ? frame.providers : [];
          if (!Array.isArray(frame.providers)) {
            console.warn("[goat2] Ignoring malformed providers frame (providers)");
          }
          for (const entry of rawProviders) {
            try {
              providers.push(toV1ServerProvider(entry, { providerHandoff }));
              entriesByInstanceId.set(entry.instanceId, entry);
            } catch (error) {
              const instanceId = formatProviderInstanceIdForLog(
                isRecord(entry) ? entry.instanceId : undefined,
              );
              const field = providerSchemaErrorField(error);
              console.warn(
                `[goat2] Skipping malformed provider entry ${instanceId} (${field})`,
              );
            }
          }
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
