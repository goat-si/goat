import {
  ProviderInstanceId,
  ProviderSetupError,
  UsagePricing,
  UsageReadError,
  UsageSummary,
  WS_METHODS,
  type ServerProviderUpdatedPayload,
  type UsagePricing as UsagePricingType,
  type UsageSummary as UsageSummaryType,
  type UsageSummaryInput,
} from "@goat/contracts";
import type { ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import { buildSnapshotUsageSummary } from "@goat2/usage-model";
import * as Clock from "effect/Clock";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import type { CommandBody, HostFrame } from "./frames.ts";
import {
  Goat2CommandError,
  Goat2ResultUnknownError,
  Goat2SubscriptionError,
  Goat2WireClosedError,
  Goat2WireError,
  type makeGoat2Wire,
} from "./wire.ts";

export type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

export const DEFAULT_PROVIDERS_TIMEOUT_MS = 3_000;
export const DEFAULT_CARDS_TIMEOUT_MS = 5_000;

export interface Goat2UsageSummaryOptions {
  readonly providersTimeoutMs?: number;
  readonly cardsTimeoutMs?: number;
}

interface RefreshProvidersInput {
  readonly instanceId?: string;
  readonly refreshModels?: boolean;
}

const decodeUsageSummary = Schema.decodeUnknownSync(UsageSummary);
const decodeProviderInstanceIdOption = Schema.decodeUnknownOption(ProviderInstanceId);
const FALLBACK_REFRESH_INSTANCE_ID = ProviderInstanceId.make("providers");

const NOOP_USAGE_PRICING: UsagePricingType = Schema.decodeUnknownSync(UsagePricing)({
  status: "unavailable",
  source: "goat2:thread-snapshots",
  fetchedAt: null,
  knownModels: 0,
});

const trimNonEmpty = (value: string | null | undefined): string | undefined => {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : undefined;
};

const formatWireErrorDetail = (error: unknown, fallback: string): string => {
  if (error instanceof Goat2SubscriptionError) {
    return trimNonEmpty(error.message) ?? trimNonEmpty(error.code) ?? fallback;
  }
  if (error instanceof Goat2CommandError) {
    return trimNonEmpty(error.message) ?? trimNonEmpty(error.reason) ?? fallback;
  }
  if (error instanceof Goat2WireClosedError || error instanceof Goat2ResultUnknownError) {
    return trimNonEmpty(error.reason) ?? `Connection closed (${error.code})`;
  }
  if (error instanceof Goat2WireError) {
    return trimNonEmpty(error.message) ?? fallback;
  }
  if (error instanceof Error) {
    return trimNonEmpty(error.message) ?? fallback;
  }
  return fallback;
};

/**
 * One-shot snapshot of GOAT 2 `subscribe_providers`, taking the first `providers` frame up to
 * `timeoutMs` and immediately unsubscribing. Refused subscriptions degrade to `[]`; transport
 * errors propagate to the caller.
 */
export function readProvidersSnapshot(
  wire: Wire,
  timeoutMs = DEFAULT_PROVIDERS_TIMEOUT_MS,
): Effect.Effect<ReadonlyArray<ServerProviderEntry>, Goat2WireClosedError | Goat2WireError> {
  return wire.subscribe({ type: "subscribe_providers" }).pipe(
    Stream.filter(
      (frame): frame is Extract<HostFrame, { type: "providers" }> => frame.type === "providers",
    ),
    Stream.take(1),
    Stream.runHead,
    Effect.timeoutOption(Duration.millis(timeoutMs)),
    Effect.map((timed) =>
      Option.isSome(timed) && Option.isSome(timed.value) ? timed.value.value.providers : [],
    ),
    Effect.catchIf(
      (error): error is Goat2SubscriptionError => error instanceof Goat2SubscriptionError,
      (error) =>
        Effect.logWarning("GOAT 2 providers subscription refused during usage summary read", {
          code: error.code,
          message: error.message,
        }).pipe(Effect.as([] as ReadonlyArray<ServerProviderEntry>)),
    ),
  );
}

export interface LocalCardsSnapshot {
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly timedOut: boolean;
}

/**
 * One-shot fold of local GOAT 2 thread cards from `subscribe_cards` until `cards_caught_up`
 * (or `timeoutMs`), then immediately unsubscribing.
 */
export function readLocalCardsSnapshot(
  wire: Wire,
  timeoutMs = DEFAULT_CARDS_TIMEOUT_MS,
): Effect.Effect<
  LocalCardsSnapshot,
  Goat2WireClosedError | Goat2WireError | Goat2SubscriptionError
> {
  return Effect.gen(function* () {
    const cards = new Map<string, ThreadCard>();
    const consume = wire.subscribe({ type: "subscribe_cards", after: null }).pipe(
      Stream.takeUntil((frame) => frame.type === "cards_caught_up"),
      Stream.runForEach((frame) =>
        Effect.sync(() => {
          if (frame.type === "cards_reset") {
            if (!frame.machine) cards.clear();
          } else if (frame.type === "card_changed") {
            if (frame.card.machine) return;
            const previous = cards.get(frame.card.id);
            if (previous && previous.cardSeq > frame.card.cardSeq) return;
            cards.set(frame.card.id, frame.card);
          } else if (frame.type === "card_removed") {
            if (!frame.machine) cards.delete(frame.threadId);
          }
        }),
      ),
    );
    const completed = yield* consume.pipe(Effect.timeoutOption(Duration.millis(timeoutMs)));
    return { cards: Object.fromEntries(cards), timedOut: Option.isNone(completed) };
  });
}

/**
 * Implements v1 `server.getUsageSummary` over GOAT 2 by concurrently reading one-shot provider and
 * local card snapshots, then projecting them with `buildSnapshotUsageSummary`.
 */
export function getGoat2UsageSummary(
  wire: Wire,
  input: unknown,
  options: Goat2UsageSummaryOptions = {},
): Effect.Effect<UsageSummaryType, UsageReadError> {
  const typedInput =
    input && typeof input === "object" ? (input as Partial<UsageSummaryInput>) : undefined;
  const providersTimeoutMs = options.providersTimeoutMs ?? DEFAULT_PROVIDERS_TIMEOUT_MS;
  const cardsTimeoutMs = options.cardsTimeoutMs ?? DEFAULT_CARDS_TIMEOUT_MS;

  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    const [entries, cardsSnapshot] = yield* Effect.all(
      [
        readProvidersSnapshot(wire, providersTimeoutMs),
        readLocalCardsSnapshot(wire, cardsTimeoutMs),
      ],
      { concurrency: "unbounded" },
    );
    const now = yield* Clock.currentTimeMillis;
    const builtSummary = buildSnapshotUsageSummary({
      cards: cardsSnapshot.cards,
      entries,
      now,
      hostId: hello.environmentId,
      ...(typedInput?.timeZone !== undefined ? { timeZone: typedInput.timeZone } : {}),
    });
    const rawSummary = cardsSnapshot.timedOut
      ? {
          ...builtSummary,
          sources: builtSummary.sources.map((source) => ({
            ...source,
            status: "partial" as const,
            message: "Timed out waiting for all threads; totals may be incomplete.",
          })),
        }
      : builtSummary;
    return yield* Effect.try({
      try: () => decodeUsageSummary(rawSummary),
      catch: (cause) =>
        new UsageReadError({
          reason: "scanFailed",
          detail: formatWireErrorDetail(cause, "Could not decode GOAT 2 usage summary."),
          cause,
        }),
    });
  }).pipe(
    Effect.mapError((error) =>
      error instanceof UsageReadError
        ? error
        : new UsageReadError({
            reason: "scanFailed",
            detail: formatWireErrorDetail(error, "Could not read GOAT 2 usage summary."),
            cause: error,
          }),
    ),
  );
}

/**
 * Implements v1 `server.refreshProviders` by forwarding `refresh_providers` to the GOAT 2 host.
 * Updated providers arrive asynchronously via `subscribe_providers` -> `providerStatuses`.
 */
export function refreshGoat2Providers(
  wire: Wire,
  input: unknown,
): Effect.Effect<ServerProviderUpdatedPayload, ProviderSetupError> {
  const raw = input && typeof input === "object" ? (input as RefreshProvidersInput) : undefined;
  const instanceId = trimNonEmpty(raw?.instanceId);
  const refreshModels = typeof raw?.refreshModels === "boolean" ? raw.refreshModels : undefined;
  const errorInstanceId = Option.getOrElse(
    decodeProviderInstanceIdOption(instanceId),
    () => FALLBACK_REFRESH_INSTANCE_ID,
  );
  const body: CommandBody = {
    type: "refresh_providers",
    ...(instanceId !== undefined ? { instanceId } : {}),
    ...(refreshModels !== undefined ? { refreshModels } : {}),
  };

  return wire.command(body).pipe(
    Effect.as<ServerProviderUpdatedPayload>({ providers: [] }),
    Effect.mapError(
      (error) =>
        new ProviderSetupError({
          instanceId: errorInstanceId,
          operation: "refresh",
          detail: formatWireErrorDetail(error, "Could not refresh GOAT 2 providers."),
          cause: error,
        }),
    ),
  );
}

/**
 * Implements v1 `server.refreshUsageRates` as a safe no-op for GOAT 2 thread-snapshot usage.
 */
export function refreshGoat2UsageRates(): Effect.Effect<UsagePricingType, never> {
  return Effect.succeed(NOOP_USAGE_PRICING);
}

export const registerGoat2UsageMethods = () => ({
  [WS_METHODS.serverGetUsageSummary]: (wire: Wire, input: unknown) =>
    getGoat2UsageSummary(wire, input),
  [WS_METHODS.serverRefreshProviders]: (wire: Wire, input: unknown) =>
    refreshGoat2Providers(wire, input),
  [WS_METHODS.serverRefreshUsageRates]: () => refreshGoat2UsageRates(),
});
