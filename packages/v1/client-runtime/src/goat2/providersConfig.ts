import {
  ServerProvider,
  type ServerConfigStreamProviderStatusesEvent,
  type ServerProvider as ServerProviderType,
} from "@goat/contracts";
import type {
  ProviderOptionDescriptor,
  ServerProviderEntry,
} from "@goat2/contracts-rs";
import { providerUsageToV1Limits } from "@goat2/usage-model";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import type { HostFrame } from "./frames.ts";
import { Goat2SubscriptionError, type makeGoat2Wire } from "./wire.ts";

export type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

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

/**
 * Convert a GOAT 2 wire `ServerProviderEntry` into a validated v1 `ServerProvider`,
 * including `usageLimits` mapped via `@goat2/usage-model` when present.
 */
export function toV1ServerProvider(entry: ServerProviderEntry): ServerProviderType {
  const { probe } = entry;
  const displayName = trimNonEmpty(entry.displayName);
  const setup = sanitizeSetup(entry.setup);
  const message = trimNonEmpty(probe.message);
  const usageLimits = providerUsageToV1Limits(entry);

  return decodeServerProvider({
    executionLocation: "local",
    instanceId: entry.instanceId,
    driver: entry.driver,
    ...(displayName !== undefined ? { displayName } : {}),
    ...(setup !== undefined ? { setup } : {}),
    enabled: entry.enabled,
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
    slashCommands: [],
    skills: [],
    ...(usageLimits !== null ? { usageLimits } : {}),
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
  return wire.subscribe({ type: "subscribe_providers" }).pipe(
    Stream.filter(
      (frame): frame is Extract<HostFrame, { type: "providers" }> => frame.type === "providers",
    ),
    Stream.mapEffect((frame) =>
      Effect.gen(function* () {
        const providers: ServerProviderType[] = [];
        for (const entry of frame.providers) {
          try {
            providers.push(toV1ServerProvider(entry));
          } catch (error) {
            yield* Effect.logWarning("Ignoring malformed GOAT 2 provider entry", {
              instanceId:
                entry && typeof entry === "object" ? entry.instanceId : undefined,
              driver: entry && typeof entry === "object" ? entry.driver : undefined,
              error: error instanceof Error ? error.message : String(error),
            });
          }
        }
        return {
          version: 1 as const,
          type: "providerStatuses" as const,
          payload: { providers },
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
                version: 1 as const,
                type: "providerStatuses" as const,
                payload: { providers: [] },
              }),
            ),
          )
        : Stream.empty,
    ),
  );
}
