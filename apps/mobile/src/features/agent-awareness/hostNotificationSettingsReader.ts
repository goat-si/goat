// The paired computer's notification settings (goat2.notifications.get on the GOAT 2 session), read for local
// alerts and for Settings › Notifications. Cached briefly: a burst of alerts reads them once.
import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { createEnvironmentCommand, runAtomCommand } from "@goat2/client-runtime/state/runtime";
import {
  DEFAULT_HOST_NOTIFICATION_SETTINGS,
  GOAT2_NOTIFICATIONS_METHODS,
  type Goat2NotificationSettingsReadResult,
} from "@goat2/client/notifications";
import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import type { AtomRegistry } from "effect/reactivity";
import * as SubscriptionRef from "effect/SubscriptionRef";

import { connectionAtomRuntime } from "../../connection/runtime";
import type { LiveAlertSettings } from "./liveThreadAlerts";

type DynamicClient = Record<string, ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined>;

export const callGoat2NotificationsCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "host notification settings",
  execute: Effect.fn("MobileHostNotifications.call")(function* (input: {
    readonly method: string;
    readonly payload?: unknown;
  }) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) return null;
    const method = (session.value.client as unknown as DynamicClient)[input.method];
    if (typeof method !== "function") return null;
    return yield* method(input.payload).pipe(Effect.catch(() => Effect.succeed(null)));
  }),
});

/** What alerts follow when the computer does not answer: its defaults, bot results off. */
export const FALLBACK_LIVE_ALERT_SETTINGS: LiveAlertSettings = {
  notifications: DEFAULT_HOST_NOTIFICATION_SETTINGS,
  goatBotAlerts: "needs_you",
};

const CACHE_MS = 60_000;
const cache = new Map<string, { readonly at: number; readonly value: LiveAlertSettings }>();

function asReadResult(value: unknown): Goat2NotificationSettingsReadResult | null {
  return typeof value === "object" && value !== null && "ok" in value
    ? (value as Goat2NotificationSettingsReadResult)
    : null;
}

export async function readHostNotificationSettings(
  registry: AtomRegistry.AtomRegistry,
  environmentId: EnvironmentId,
): Promise<LiveAlertSettings> {
  const cached = cache.get(environmentId);
  if (cached !== undefined && Date.now() - cached.at < CACHE_MS) return cached.value;
  const response = await runAtomCommand(
    registry,
    callGoat2NotificationsCommand,
    { environmentId, input: { method: GOAT2_NOTIFICATIONS_METHODS.get } },
    { reportFailure: false },
  );
  const parsed = response._tag === "Success" ? asReadResult(response.value) : null;
  if (!parsed?.ok) return FALLBACK_LIVE_ALERT_SETTINGS;
  const value: LiveAlertSettings = { notifications: parsed.notifications, goatBotAlerts: parsed.goatBotAlerts };
  cache.set(environmentId, { at: Date.now(), value });
  return value;
}

/** Settings changed on this phone: the next alert reads them again. */
export function forgetHostNotificationSettings(environmentId: string): void {
  cache.delete(environmentId);
}
