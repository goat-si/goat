import {
  ServerProvider,
  type ServerConfigStreamProviderStatusesEvent,
  type ServerProvider as ServerProviderType,
} from "@goat/contracts";
import type {
  ProviderCapabilities,
  ProviderOptionDescriptor,
  ServerProviderEntry,
  ServerProviderSkill as Goat2ServerProviderSkill,
  ServerProviderSlashCommand as Goat2ServerProviderSlashCommand,
  ServerProviderWorkspaceSnapshot as Goat2ServerProviderWorkspaceSnapshot,
} from "@goat2/contracts-rs";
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

const trimNonEmpty = (value: string | null | undefined): string | undefined => {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : undefined;
};

const sanitizeSetup = (setup: ServerProviderEntry["setup"]) => {
  if (setup === undefined) return undefined;
  const documentationUrl = trimNonEmpty(setup.documentationUrl);
  return {
    canAuthenticate: setup.canAuthenticate,
    canInstall: setup.canInstall,
    ...(documentationUrl !== undefined ? { documentationUrl } : {}),
  };
};

const sanitizeAuthAction = (action: ServerProviderEntry["probe"]["auth"]["action"]) => {
  if (action === undefined) return undefined;
  const elicitationId = trimNonEmpty(action.elicitationId);
  if (elicitationId === undefined) return undefined;
  const createdAt = trimNonEmpty(action.createdAt);
  const expiresAt = trimNonEmpty(action.expiresAt);
  return {
    elicitationId,
    url: action.url,
    message: action.message,
    ...(createdAt !== undefined ? { createdAt } : {}),
    ...(expiresAt !== undefined ? { expiresAt } : {}),
  };
};

const sanitizeAuth = (auth: ServerProviderEntry["probe"]["auth"]) => {
  const type = trimNonEmpty(auth.type);
  const label = trimNonEmpty(auth.label);
  const email = trimNonEmpty(auth.email);
  const profileId = trimNonEmpty(auth.profileId);
  const workspaceId = trimNonEmpty(auth.workspaceId);
  const endpoint = trimNonEmpty(auth.endpoint);
  const action = sanitizeAuthAction(auth.action);
  return {
    status: auth.status,
    ...(type !== undefined ? { type } : {}),
    ...(label !== undefined ? { label } : {}),
    ...(email !== undefined ? { email } : {}),
    ...(action !== undefined ? { action } : {}),
    ...(auth.canLogout !== undefined ? { canLogout: auth.canLogout } : {}),
    ...(auth.subscriptionSharing !== undefined
      ? { subscriptionSharing: auth.subscriptionSharing }
      : {}),
    ...(profileId !== undefined ? { profileId } : {}),
    ...(workspaceId !== undefined ? { workspaceId } : {}),
    ...(endpoint !== undefined ? { endpoint } : {}),
  };
};

const sanitizeOptionDescriptor = (descriptor: ProviderOptionDescriptor) => {
  const description = trimNonEmpty(descriptor.description);
  if (descriptor.type === "boolean") {
    return {
      type: "boolean" as const,
      id: descriptor.id,
      label: descriptor.label,
      ...(description !== undefined ? { description } : {}),
      ...(descriptor.currentValue !== undefined ? { currentValue: descriptor.currentValue } : {}),
    };
  }
  const currentValue = trimNonEmpty(descriptor.currentValue);
  const promptInjectedValues = descriptor.promptInjectedValues
    ?.map(trimNonEmpty)
    .filter((value): value is string => value !== undefined);
  return {
    type: "select" as const,
    id: descriptor.id,
    label: descriptor.label,
    ...(description !== undefined ? { description } : {}),
    options: descriptor.options.map((choice) => {
      const choiceDescription = trimNonEmpty(choice.description);
      return {
        id: choice.id,
        label: choice.label,
        ...(choiceDescription !== undefined ? { description: choiceDescription } : {}),
        ...(choice.isDefault !== undefined ? { isDefault: choice.isDefault } : {}),
      };
    }),
    ...(currentValue !== undefined ? { currentValue } : {}),
    ...(promptInjectedValues !== undefined && promptInjectedValues.length > 0
      ? { promptInjectedValues }
      : {}),
    ...(descriptor.role !== undefined ? { role: descriptor.role } : {}),
  };
};

const sanitizeModel = (model: ServerProviderEntry["probe"]["models"][number]) => {
  const shortName = trimNonEmpty(model.shortName);
  const subProvider = trimNonEmpty(model.subProvider);
  const aliases = model.aliases
    ?.map(trimNonEmpty)
    .filter((alias): alias is string => alias !== undefined);
  const capabilities =
    model.capabilities === null
      ? null
      : {
          ...(model.capabilities.optionDescriptors !== undefined
            ? {
                optionDescriptors:
                  model.capabilities.optionDescriptors.map(sanitizeOptionDescriptor),
              }
            : {}),
        };
  return {
    slug: model.slug,
    name: model.name,
    ...(shortName !== undefined ? { shortName } : {}),
    ...(subProvider !== undefined ? { subProvider } : {}),
    ...(aliases !== undefined && aliases.length > 0 ? { aliases } : {}),
    ...(model.badge !== undefined ? { badge: model.badge } : {}),
    isCustom: model.isCustom,
    ...(model.isDefault !== undefined ? { isDefault: model.isDefault } : {}),
    ...(model.isLegacy !== undefined ? { isLegacy: model.isLegacy } : {}),
    ...(model.supportsTextGeneration !== undefined
      ? { supportsTextGeneration: model.supportsTextGeneration }
      : {}),
    capabilities,
  };
};

const sanitizeSlashCommand = (command: Goat2ServerProviderSlashCommand) => {
  const name = trimNonEmpty(command.name);
  if (name === undefined) return null;
  const description = trimNonEmpty(command.description);
  const inputHint = trimNonEmpty(command.input?.hint);
  return {
    name,
    ...(description !== undefined ? { description } : {}),
    ...(inputHint !== undefined ? { input: { hint: inputHint } } : {}),
  };
};

const sanitizeSkill = (skill: Goat2ServerProviderSkill) => {
  const name = trimNonEmpty(skill.name);
  const path = trimNonEmpty(skill.path);
  if (name === undefined || path === undefined) return null;
  const description = trimNonEmpty(skill.description);
  const scope = trimNonEmpty(skill.scope);
  const displayName = trimNonEmpty(skill.displayName);
  const shortDescription = trimNonEmpty(skill.shortDescription);
  return {
    name,
    path,
    enabled: skill.enabled,
    ...(description !== undefined ? { description } : {}),
    ...(scope !== undefined ? { scope } : {}),
    ...(displayName !== undefined ? { displayName } : {}),
    ...(shortDescription !== undefined ? { shortDescription } : {}),
    ...(skill.userInvocationOnly !== undefined
      ? { userInvocationOnly: skill.userInvocationOnly }
      : {}),
    ...(skill.userInvocable !== undefined ? { userInvocable: skill.userInvocable } : {}),
  };
};

const sanitizeWorkspaceSnapshot = (snapshot: Goat2ServerProviderWorkspaceSnapshot) => {
  const cwd = trimNonEmpty(snapshot.cwd);
  if (cwd === undefined) return null;
  const slashCommands = Array.isArray(snapshot.slashCommands)
    ? snapshot.slashCommands
        .map(sanitizeSlashCommand)
        .filter((entry): entry is NonNullable<typeof entry> => entry !== null)
    : [];
  const skills = Array.isArray(snapshot.skills)
    ? snapshot.skills
        .map(sanitizeSkill)
        .filter((entry): entry is NonNullable<typeof entry> => entry !== null)
    : [];
  return {
    cwd,
    checkedAt: snapshot.checkedAt,
    slashCommands,
    ...(snapshot.slashCommandsPending !== undefined
      ? { slashCommandsPending: snapshot.slashCommandsPending }
      : {}),
    skills,
  };
};

/**
 * Convert a GOAT 2 wire `ServerProviderEntry` into a validated v1 `ServerProvider`,
 * including `usageLimits` mapped via `@goat2/usage-model` when present.
 */
export function toV1ServerProvider(
  entry: ServerProviderEntry,
  options?: { readonly providerHandoff?: boolean },
): ServerProviderType {
  const { probe } = entry;
  const displayName = trimNonEmpty(entry.displayName);
  const setup = sanitizeSetup(entry.setup);
  const message = trimNonEmpty(probe.message);
  const catalogDigest = trimNonEmpty(entry.catalogDigest);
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
  const slashCommands = Array.isArray(probe.slashCommands)
    ? probe.slashCommands
        .map(sanitizeSlashCommand)
        .filter((item): item is NonNullable<typeof item> => item !== null)
    : [];
  const skills = Array.isArray(probe.skills)
    ? probe.skills
        .map(sanitizeSkill)
        .filter((item): item is NonNullable<typeof item> => item !== null)
    : [];
  const workspaceSnapshots = Array.isArray(entry.workspaceSnapshots)
    ? entry.workspaceSnapshots
        .map(sanitizeWorkspaceSnapshot)
        .filter((item): item is NonNullable<typeof item> => item !== null)
    : undefined;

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
    version: trimNonEmpty(probe.version) ?? null,
    ...(probe.installedVersion !== undefined
      ? { installedVersion: trimNonEmpty(probe.installedVersion) ?? null }
      : {}),
    status: probe.status,
    auth: sanitizeAuth(probe.auth),
    checkedAt: probe.checkedAt,
    ...(message !== undefined ? { message } : {}),
    ...(probe.cli !== undefined ? { cli: probe.cli, cliCheckedAt: probe.checkedAt } : {}),
    models: Array.isArray(probe.models) ? probe.models.map(sanitizeModel) : probe.models,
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

/**
 * Stream v1 `providerStatuses` config events together with the host's `providerHandoff` flag.
 */
export function subscribeGoat2ProviderUpdates(
  wire: Wire,
): Stream.Stream<Goat2ProviderStatusUpdate, never> {
  return wire.subscribe({ type: "subscribe_providers" }).pipe(
    Stream.filter(
      (frame): frame is Extract<HostFrame, { type: "providers" }> => frame.type === "providers",
    ),
    Stream.mapEffect((frame) =>
      Effect.gen(function* () {
        const providerHandoff = frame.providerHandoff === true;
        const providers: ServerProviderType[] = [];
        const entriesByInstanceId = new Map<string, ServerProviderEntry>();
        for (const entry of frame.providers) {
          try {
            providers.push(toV1ServerProvider(entry, { providerHandoff }));
            entriesByInstanceId.set(entry.instanceId, entry);
          } catch (error) {
            yield* Effect.logWarning("Ignoring malformed GOAT 2 provider entry", {
              instanceId:
                entry && typeof entry === "object" ? entry.instanceId : undefined,
              driver: entry && typeof entry === "object" ? entry.driver : undefined,
              error: error instanceof Error ? error.message : String(error),
            });
          }
        }
        wireProvidersState.set(wire, { providerHandoff, entriesByInstanceId });
        for (const listener of wireProvidersListeners.get(wire) ?? []) listener();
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
              Effect.as({
                providerHandoff: false,
                event: {
                  version: 1 as const,
                  type: "providerStatuses" as const,
                  payload: { providers: [] },
                },
              }),
            ),
          )
        : Stream.empty,
    ),
  );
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
