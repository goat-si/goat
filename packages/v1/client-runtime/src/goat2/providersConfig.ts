import {
  ServerProvider,
  type ServerConfigStreamProviderStatusesEvent,
  type ServerProvider as ServerProviderType,
} from "@goat/contracts";
import type { ProviderCapabilities, ServerProviderEntry } from "@goat2/contracts-rs";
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

const VALID_CLI_STATES = new Set(["present", "missing", "none"]);

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const trimNonEmpty = (value: unknown): string | undefined => {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : undefined;
};

const formatInstanceIdForLog = (raw: unknown): string => {
  const trimmed = trimNonEmpty(raw);
  if (trimmed === undefined) return "<unknown>";
  const cleaned = trimmed.replace(/[\u0000-\u001f\u007f]+/g, " ");
  return cleaned.length > 64 ? `${cleaned.slice(0, 64)}…` : cleaned;
};

const extractSchemaField = (error: unknown): string => {
  const message = error instanceof Error ? error.message : String(error);
  const pathMatch = /at\s+\[([^\]]+)\]/.exec(message);
  if (pathMatch?.[1]) {
    const cleaned = pathMatch[1]
      .split(",")
      .map((part) => part.trim().replace(/^["']|["']$/g, ""))
      .filter((part) => part.length > 0)
      .join(".");
    if (cleaned.length > 0) return cleaned;
  }
  return "entry";
};

const sanitizeNullableString = (
  value: unknown,
  field: string,
  dropped: string[],
): string | null => {
  if (value === null || value === undefined) return null;
  if (typeof value !== "string") {
    dropped.push(field);
    return null;
  }
  const trimmed = value.trim();
  if (trimmed.length === 0) {
    dropped.push(field);
    return null;
  }
  return trimmed;
};

const sanitizeOptionalString = (
  value: unknown,
  field: string,
  dropped: string[],
): string | undefined => {
  if (value === undefined) return undefined;
  if (typeof value !== "string") {
    dropped.push(field);
    return undefined;
  }
  const trimmed = value.trim();
  if (trimmed.length === 0) {
    dropped.push(field);
    return undefined;
  }
  return trimmed;
};

const sanitizeSetup = (setup: unknown, dropped: string[]) => {
  if (setup === undefined) return undefined;
  if (
    !isRecord(setup) ||
    typeof setup.canAuthenticate !== "boolean" ||
    typeof setup.canInstall !== "boolean"
  ) {
    dropped.push("setup");
    return undefined;
  }
  const documentationUrl = sanitizeOptionalString(
    setup.documentationUrl,
    "setup.documentationUrl",
    dropped,
  );
  return {
    canAuthenticate: setup.canAuthenticate,
    canInstall: setup.canInstall,
    ...(documentationUrl !== undefined ? { documentationUrl } : {}),
  };
};

const sanitizeAuthAction = (action: unknown, dropped: string[]) => {
  if (action === undefined) return undefined;
  if (!isRecord(action)) {
    dropped.push("auth.action");
    return undefined;
  }
  const elicitationId = trimNonEmpty(action.elicitationId);
  const url = trimNonEmpty(action.url);
  const message = trimNonEmpty(action.message);
  if (elicitationId === undefined || url === undefined || message === undefined) {
    dropped.push("auth.action");
    return undefined;
  }
  const createdAt = sanitizeOptionalString(action.createdAt, "auth.action.createdAt", dropped);
  const expiresAt = sanitizeOptionalString(action.expiresAt, "auth.action.expiresAt", dropped);
  return {
    elicitationId,
    url,
    message,
    ...(createdAt !== undefined ? { createdAt } : {}),
    ...(expiresAt !== undefined ? { expiresAt } : {}),
  };
};

const sanitizeAuth = (auth: unknown, dropped: string[]) => {
  if (!isRecord(auth)) return auth;
  const type = sanitizeOptionalString(auth.type, "auth.type", dropped);
  const label = sanitizeOptionalString(auth.label, "auth.label", dropped);
  const email = sanitizeOptionalString(auth.email, "auth.email", dropped);
  const profileId = sanitizeOptionalString(auth.profileId, "auth.profileId", dropped);
  const workspaceId = sanitizeOptionalString(auth.workspaceId, "auth.workspaceId", dropped);
  const endpoint = sanitizeOptionalString(auth.endpoint, "auth.endpoint", dropped);
  const action = sanitizeAuthAction(auth.action, dropped);
  const canLogout =
    auth.canLogout === undefined
      ? undefined
      : typeof auth.canLogout === "boolean"
        ? auth.canLogout
        : (dropped.push("auth.canLogout"), undefined);
  const subscriptionSharing =
    auth.subscriptionSharing === undefined
      ? undefined
      : typeof auth.subscriptionSharing === "boolean"
        ? auth.subscriptionSharing
        : (dropped.push("auth.subscriptionSharing"), undefined);
  return {
    status: auth.status,
    ...(type !== undefined ? { type } : {}),
    ...(label !== undefined ? { label } : {}),
    ...(email !== undefined ? { email } : {}),
    ...(action !== undefined ? { action } : {}),
    ...(canLogout !== undefined ? { canLogout } : {}),
    ...(subscriptionSharing !== undefined ? { subscriptionSharing } : {}),
    ...(profileId !== undefined ? { profileId } : {}),
    ...(workspaceId !== undefined ? { workspaceId } : {}),
    ...(endpoint !== undefined ? { endpoint } : {}),
  };
};

const sanitizeOptionDescriptor = (descriptor: unknown, dropped: string[]) => {
  if (!isRecord(descriptor)) {
    dropped.push("models.capabilities.optionDescriptors");
    return null;
  }
  const id = trimNonEmpty(descriptor.id);
  const label = trimNonEmpty(descriptor.label);
  if (id === undefined || label === undefined) {
    dropped.push("models.capabilities.optionDescriptors");
    return null;
  }
  const description = sanitizeOptionalString(
    descriptor.description,
    "models.capabilities.optionDescriptors.description",
    dropped,
  );
  if (descriptor.type === "boolean") {
    const currentValue =
      descriptor.currentValue === undefined
        ? undefined
        : typeof descriptor.currentValue === "boolean"
          ? descriptor.currentValue
          : (dropped.push("models.capabilities.optionDescriptors.currentValue"), undefined);
    return {
      type: "boolean" as const,
      id,
      label,
      ...(description !== undefined ? { description } : {}),
      ...(currentValue !== undefined ? { currentValue } : {}),
    };
  }
  if (descriptor.type !== "select" || !Array.isArray(descriptor.options)) {
    dropped.push("models.capabilities.optionDescriptors");
    return null;
  }
  const options = [];
  for (const choice of descriptor.options) {
    if (!isRecord(choice)) {
      dropped.push("models.capabilities.optionDescriptors.options");
      continue;
    }
    const choiceId = trimNonEmpty(choice.id);
    const choiceLabel = trimNonEmpty(choice.label);
    if (choiceId === undefined || choiceLabel === undefined) {
      dropped.push("models.capabilities.optionDescriptors.options");
      continue;
    }
    const choiceDescription = sanitizeOptionalString(
      choice.description,
      "models.capabilities.optionDescriptors.options.description",
      dropped,
    );
    options.push({
      id: choiceId,
      label: choiceLabel,
      ...(choiceDescription !== undefined ? { description: choiceDescription } : {}),
      ...(typeof choice.isDefault === "boolean" ? { isDefault: choice.isDefault } : {}),
    });
  }
  const currentValue = sanitizeOptionalString(
    descriptor.currentValue,
    "models.capabilities.optionDescriptors.currentValue",
    dropped,
  );
  let promptInjectedValues: string[] | undefined;
  if (descriptor.promptInjectedValues !== undefined) {
    if (Array.isArray(descriptor.promptInjectedValues)) {
      const cleaned = descriptor.promptInjectedValues
        .map(trimNonEmpty)
        .filter((value): value is string => value !== undefined);
      if (cleaned.length !== descriptor.promptInjectedValues.length) {
        dropped.push("models.capabilities.optionDescriptors.promptInjectedValues");
      }
      if (cleaned.length > 0) promptInjectedValues = cleaned;
    } else {
      dropped.push("models.capabilities.optionDescriptors.promptInjectedValues");
    }
  }
  return {
    type: "select" as const,
    id,
    label,
    ...(description !== undefined ? { description } : {}),
    options,
    ...(currentValue !== undefined ? { currentValue } : {}),
    ...(promptInjectedValues !== undefined ? { promptInjectedValues } : {}),
    ...(descriptor.role === "reasoning" ? { role: "reasoning" as const } : {}),
  };
};

const sanitizeModel = (model: unknown, dropped: string[]) => {
  if (!isRecord(model)) {
    dropped.push("models");
    return null;
  }
  const slug = trimNonEmpty(model.slug);
  if (slug === undefined) {
    dropped.push("models.slug");
    return null;
  }
  if (typeof model.isCustom !== "boolean") {
    dropped.push("models.isCustom");
    return null;
  }
  const trimmedName = trimNonEmpty(model.name);
  if (trimmedName === undefined) dropped.push("models.name");
  const name = trimmedName ?? slug;
  const shortName = sanitizeOptionalString(model.shortName, "models.shortName", dropped);
  const subProvider = sanitizeOptionalString(model.subProvider, "models.subProvider", dropped);
  let aliases: string[] | undefined;
  if (model.aliases !== undefined) {
    if (Array.isArray(model.aliases)) {
      const cleaned = model.aliases
        .map(trimNonEmpty)
        .filter((alias): alias is string => alias !== undefined);
      if (cleaned.length !== model.aliases.length) {
        dropped.push("models.aliases");
      }
      if (cleaned.length > 0) aliases = cleaned;
    } else {
      dropped.push("models.aliases");
    }
  }
  let capabilities: { optionDescriptors?: ReturnType<typeof sanitizeOptionDescriptor>[] } | null =
    null;
  if (model.capabilities !== null && model.capabilities !== undefined) {
    if (isRecord(model.capabilities)) {
      if (model.capabilities.optionDescriptors !== undefined) {
        if (Array.isArray(model.capabilities.optionDescriptors)) {
          capabilities = {
            optionDescriptors: model.capabilities.optionDescriptors
              .map((item) => sanitizeOptionDescriptor(item, dropped))
              .filter((item): item is NonNullable<typeof item> => item !== null),
          };
        } else {
          dropped.push("models.capabilities.optionDescriptors");
          capabilities = {};
        }
      } else {
        capabilities = {};
      }
    } else {
      dropped.push("models.capabilities");
    }
  }
  return {
    slug,
    name,
    ...(shortName !== undefined ? { shortName } : {}),
    ...(subProvider !== undefined ? { subProvider } : {}),
    ...(aliases !== undefined ? { aliases } : {}),
    ...(model.badge === "new" ? { badge: "new" as const } : {}),
    isCustom: model.isCustom,
    ...(typeof model.isDefault === "boolean" ? { isDefault: model.isDefault } : {}),
    ...(typeof model.isLegacy === "boolean" ? { isLegacy: model.isLegacy } : {}),
    ...(typeof model.supportsTextGeneration === "boolean"
      ? { supportsTextGeneration: model.supportsTextGeneration }
      : {}),
    capabilities,
  };
};

const sanitizeSlashCommand = (command: unknown, dropped: string[]) => {
  if (!isRecord(command)) {
    dropped.push("slashCommands");
    return null;
  }
  const name = trimNonEmpty(command.name);
  if (name === undefined) {
    dropped.push("slashCommands.name");
    return null;
  }
  const description = sanitizeOptionalString(
    command.description,
    "slashCommands.description",
    dropped,
  );
  let input: { readonly hint: string } | undefined;
  if (command.input !== undefined) {
    if (isRecord(command.input)) {
      const hint = sanitizeOptionalString(command.input.hint, "slashCommands.input.hint", dropped);
      if (hint !== undefined) input = { hint };
    } else {
      dropped.push("slashCommands.input");
    }
  }
  return {
    name,
    ...(description !== undefined ? { description } : {}),
    ...(input !== undefined ? { input } : {}),
  };
};

const sanitizeSkill = (skill: unknown, dropped: string[]) => {
  if (!isRecord(skill)) {
    dropped.push("skills");
    return null;
  }
  const name = trimNonEmpty(skill.name);
  const path = trimNonEmpty(skill.path);
  if (name === undefined || path === undefined) {
    dropped.push("skills");
    return null;
  }
  if (typeof skill.enabled !== "boolean") {
    dropped.push("skills.enabled");
    return null;
  }
  const description = sanitizeOptionalString(skill.description, "skills.description", dropped);
  const scope = sanitizeOptionalString(skill.scope, "skills.scope", dropped);
  const displayName = sanitizeOptionalString(skill.displayName, "skills.displayName", dropped);
  const shortDescription = sanitizeOptionalString(
    skill.shortDescription,
    "skills.shortDescription",
    dropped,
  );
  return {
    name,
    path,
    enabled: skill.enabled,
    ...(description !== undefined ? { description } : {}),
    ...(scope !== undefined ? { scope } : {}),
    ...(displayName !== undefined ? { displayName } : {}),
    ...(shortDescription !== undefined ? { shortDescription } : {}),
    ...(typeof skill.userInvocationOnly === "boolean"
      ? { userInvocationOnly: skill.userInvocationOnly }
      : {}),
    ...(typeof skill.userInvocable === "boolean" ? { userInvocable: skill.userInvocable } : {}),
  };
};

const sanitizeWorkspaceSnapshot = (snapshot: unknown, dropped: string[]) => {
  if (!isRecord(snapshot)) {
    dropped.push("workspaceSnapshots");
    return null;
  }
  const cwd = trimNonEmpty(snapshot.cwd);
  const checkedAt = trimNonEmpty(snapshot.checkedAt);
  if (cwd === undefined || checkedAt === undefined) {
    dropped.push("workspaceSnapshots");
    return null;
  }
  const slashCommands = Array.isArray(snapshot.slashCommands)
    ? snapshot.slashCommands
        .map((item) => sanitizeSlashCommand(item, dropped))
        .filter((entry): entry is NonNullable<typeof entry> => entry !== null)
    : [];
  const skills = Array.isArray(snapshot.skills)
    ? snapshot.skills
        .map((item) => sanitizeSkill(item, dropped))
        .filter((entry): entry is NonNullable<typeof entry> => entry !== null)
    : [];
  return {
    cwd,
    checkedAt,
    slashCommands,
    ...(typeof snapshot.slashCommandsPending === "boolean"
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
  if (!isRecord(entry) || !isRecord(entry.probe)) {
    throw new Error('Invalid provider entry at ["probe"]');
  }
  const { probe } = entry;
  const dropped: string[] = [];
  const displayName = sanitizeOptionalString(entry.displayName, "displayName", dropped);
  const setup = sanitizeSetup(entry.setup, dropped);
  const version = sanitizeNullableString(probe.version, "version", dropped);
  const installedVersion =
    probe.installedVersion !== undefined
      ? sanitizeNullableString(probe.installedVersion, "installedVersion", dropped)
      : undefined;
  const message = sanitizeOptionalString(probe.message, "message", dropped);
  const cli =
    probe.cli === undefined
      ? undefined
      : typeof probe.cli === "string" && VALID_CLI_STATES.has(probe.cli)
        ? probe.cli
        : (dropped.push("cli"), undefined);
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
  const auth = sanitizeAuth(probe.auth, dropped);
  const slashCommands = Array.isArray(probe.slashCommands)
    ? probe.slashCommands
        .map((item) => sanitizeSlashCommand(item, dropped))
        .filter((item): item is NonNullable<typeof item> => item !== null)
    : [];
  const skills = Array.isArray(probe.skills)
    ? probe.skills
        .map((item) => sanitizeSkill(item, dropped))
        .filter((item): item is NonNullable<typeof item> => item !== null)
    : [];
  const workspaceSnapshots = Array.isArray(entry.workspaceSnapshots)
    ? entry.workspaceSnapshots
        .map((item) => sanitizeWorkspaceSnapshot(item, dropped))
        .filter((item): item is NonNullable<typeof item> => item !== null)
    : undefined;
  const models = Array.isArray(probe.models)
    ? probe.models
        .map((model) => sanitizeModel(model, dropped))
        .filter((item): item is NonNullable<typeof item> => item !== null)
    : probe.models;

  if (dropped.length > 0) {
    const label = formatInstanceIdForLog(entry.instanceId);
    console.warn(
      `[goat2] Dropped invalid optional field(s) on provider ${label} (${[...new Set(dropped)].join(", ")})`,
    );
  }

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
      Effect.sync(() => {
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
            const instanceId = formatInstanceIdForLog(
              isRecord(entry) ? entry.instanceId : undefined,
            );
            const field = extractSchemaField(error);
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
