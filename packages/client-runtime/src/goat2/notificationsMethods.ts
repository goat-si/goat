// Host-owned cross-surface notification settings and mobile client presence over the GOAT 2 phone socket: the
// session's goat2.notifications.* methods. The method names, result shapes and presence frame are
// @goat2/client/notifications. Only fields allowed by the paired host's phone policy are forwarded
// (crates/goat2-host-ws/src/ws/phone_policy.rs).
import { encodeDefaultExecutionMachine, parseDefaultExecutionMachine } from "@goat2/client";
import {
  DEFAULT_HOST_NOTIFICATION_SETTINGS,
  GOAT2_NOTIFICATIONS_METHODS,
  mobilePresenceFrame,
  type Goat2MobilePresenceInput,
  type Goat2NotificationSettingsPatch,
  type Goat2NotificationSettingsReadResult,
  type Goat2NotificationSettingsUpdateResult,
} from "@goat2/client/notifications";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import type { HostSettings } from "@goat2/contracts-rs";
import type { HostFrame } from "./frames.ts";
import { goat2ModelFavoriteChanges } from "./phonePolicy.ts";
import type { Goat2Wire } from "./threadRegistry.ts";
import { Goat2WireError } from "./wire.ts";

const presenceSeqByWire = new WeakMap<object, number>();

function nextPresenceSeq(wire: object): number {
  const next = (presenceSeqByWire.get(wire) ?? 0) + 1;
  presenceSeqByWire.set(wire, next);
  return next;
}

/** Both live routing and command readback must distinguish an old host from a failed read. */
export function executionSettingsFromFrame(frame: Extract<HostFrame, { type: "settings" }>, canWrite: boolean) {
  const issue = frame.settingsReadIssue;
  if (issue != null && issue.kind !== "mcp_servers") {
    return { canWrite: false, executionMachineReadFailed: true as const };
  }
  const value = frame.settings.defaultExecutionMachine;
  return {
    canWrite: canWrite && issue == null,
    ...(value !== undefined ? { defaultExecutionMachine: value } : {}),
  };
}

export function readGoat2NotificationSettings(
  wire: Goat2Wire,
): Effect.Effect<Goat2NotificationSettingsReadResult> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    const canWrite = hello.scopes === undefined || hello.scopes.includes("settings:write");
    const first = yield* wire
      .subscribe({ type: "subscribe_settings" })
      .pipe(
        Stream.filter((frame) => frame.type === "settings"),
        Stream.take(1),
        Stream.runHead,
        Effect.timeoutOption("5 seconds"),
      );
    if (Option.isNone(first) || Option.isNone(first.value)) {
      const result: Goat2NotificationSettingsReadResult = {
        ok: false,
        message: "The computer did not return notification settings.",
      };
      return result;
    }
    const frame = first.value.value;
    if (frame.type !== "settings") {
      const result: Goat2NotificationSettingsReadResult = {
        ok: false,
        message: "The computer did not return notification settings.",
      };
      return result;
    }
    const result: Goat2NotificationSettingsReadResult = {
      ok: true,
      notifications: frame.settings.notifications ?? DEFAULT_HOST_NOTIFICATION_SETTINGS,
      goatBotAlerts: frame.settings.goatBotAlerts,
      promptSuggestions: frame.settings.promptSuggestions ?? true,
      ...executionSettingsFromFrame(frame, canWrite),
    };
    return result;
  }).pipe(
    Effect.catch((error: unknown): Effect.Effect<Goat2NotificationSettingsReadResult> => {
      const e = error as { message?: unknown };
      return Effect.succeed({
        ok: false,
        message:
          typeof e?.message === "string" && e.message.trim().length > 0
            ? e.message
            : "Could not read notification settings from the computer.",
      });
    }),
  );
}

export function updateGoat2NotificationSettings(
  wire: Goat2Wire,
  patch: Goat2NotificationSettingsPatch,
): Effect.Effect<Goat2NotificationSettingsUpdateResult> {
  return Effect.gen(function* () {
    if (
      patch.notifications === undefined &&
      patch.goatBotAlerts === undefined &&
      patch.promptSuggestions === undefined &&
      patch.defaultExecutionMachine === undefined
    ) {
      const result: Goat2NotificationSettingsUpdateResult = {
        ok: false,
        message: "No notification settings were provided.",
      };
      return result;
    }
    const choice = patch.defaultExecutionMachine === undefined
      ? undefined
      : parseDefaultExecutionMachine(patch.defaultExecutionMachine);
    if (choice === null) {
      return { ok: false as const, message: "Choose a valid default machine." };
    }
    yield* wire.command({
      type: "update_settings",
      ...(patch.notifications !== undefined ? { notifications: patch.notifications } : {}),
      ...(patch.goatBotAlerts !== undefined ? { goatBotAlerts: patch.goatBotAlerts } : {}),
      ...(patch.promptSuggestions !== undefined ? { promptSuggestions: patch.promptSuggestions } : {}),
      ...(choice !== undefined
        ? { defaultExecutionMachine: encodeDefaultExecutionMachine(choice) }
        : {}),
    });
    if (patch.defaultExecutionMachine !== undefined) {
      // An older destination can acknowledge the patch while dropping the key.
      const saved = yield* readGoat2NotificationSettings(wire);
      if (!saved.ok) return saved;
      if (saved.executionMachineReadFailed) {
        return { ok: false as const, message: "The computer could not read its settings." };
      }
      if (saved.defaultExecutionMachine === undefined) {
        return { ok: false as const, message: "Update this computer to choose a default machine." };
      }
      if (saved.defaultExecutionMachine !== patch.defaultExecutionMachine) {
        return { ok: false as const, message: "The computer did not save the default machine." };
      }
      return saved;
    }
    const result: Goat2NotificationSettingsUpdateResult = {
      ok: true,
      notifications: patch.notifications ?? DEFAULT_HOST_NOTIFICATION_SETTINGS,
      ...(patch.goatBotAlerts !== undefined ? { goatBotAlerts: patch.goatBotAlerts } : {}),
      ...(patch.promptSuggestions !== undefined ? { promptSuggestions: patch.promptSuggestions } : {}),
    };
    return result;
  }).pipe(
    Effect.catch((error: unknown): Effect.Effect<Goat2NotificationSettingsUpdateResult> => {
      const e = error as { message?: unknown };
      return Effect.succeed({
        ok: false,
        message:
          typeof e?.message === "string" && e.message.trim().length > 0
            ? e.message
            : "The computer did not save the notification setting.",
      });
    }),
  );
}

export function sendGoat2ClientPresence(
  wire: Goat2Wire,
  input: Goat2MobilePresenceInput,
): Effect.Effect<void> {
  const seq = nextPresenceSeq(wire);
  return wire
    .send(mobilePresenceFrame(seq, input))
    .pipe(Effect.catch(() => Effect.void));
}

/**
 * The host's phone alerts on this socket (capability phone_alerts/1, HostFrame phone_alert). Its own method name:
 * GOAT2_NOTIFICATIONS_METHODS (@goat2/client/notifications) names the settings, presence and dismissal methods.
 */
export const GOAT2_PHONE_ALERTS_METHOD = "goat2.notifications.subscribePhoneAlerts";
/** Whether the host decides phone alerts and sends them on the socket. */
export const GOAT2_PHONE_ALERTS_SUPPORTED_METHOD = "goat2.notifications.phoneAlertsSupported";
export const GOAT2_PHONE_ALERTS_CAPABILITY = "phone_alerts/1";

export const registerGoat2NotificationsMethods = () => ({
  [GOAT2_NOTIFICATIONS_METHODS.get]: (wire: Goat2Wire) => readGoat2NotificationSettings(wire),
  [GOAT2_NOTIFICATIONS_METHODS.update]: (wire: Goat2Wire, input: unknown) =>
    updateGoat2NotificationSettings(wire, (input ?? {}) as Goat2NotificationSettingsPatch),
  [GOAT2_NOTIFICATIONS_METHODS.setPresence]: (wire: Goat2Wire, input: unknown) =>
    sendGoat2ClientPresence(wire, input as Goat2MobilePresenceInput),
  [GOAT2_NOTIFICATIONS_METHODS.subscribeDismissals]: (wire: Goat2Wire) =>
    wire.notificationDismissals,
  [GOAT2_NOTIFICATIONS_METHODS.consumeDismissalsOverflow]: (wire: Goat2Wire) =>
    Effect.sync(() => wire.consumeNotificationDismissalsOverflow()),
  [GOAT2_PHONE_ALERTS_METHOD]: (wire: Goat2Wire) => wire.phoneAlerts,
  [GOAT2_PHONE_ALERTS_SUPPORTED_METHOD]: (wire: Goat2Wire) =>
    wire.hello.pipe(
      Effect.map((hello) => hello.hello.capabilities.includes(GOAT2_PHONE_ALERTS_CAPABILITY)),
      Effect.orElseSucceed(() => false),
    ),
});

// Model picker stars (goat-si/goat#6330): a phone's v1 `server.updateSettings` that changes only model favorites
// becomes one `update_settings { setModelFavorites }`, a phone-safe field under `settings:write`. The settings feed
// then carries the saved list back as HostSettings.modelFavorites, which the session projects to v1 `settings.favorites`.
/** Shown when the computer's GOAT predates HostSettings.modelFavorites and cannot keep stars. */
export const GOAT2_MODEL_FAVORITES_OUTDATED_MESSAGE =
  "Update GOAT on this computer to save favorite models from your phone.";

/** Shown for any other settings change: those stay on the computer's own GOAT window. */
export const GOAT2_SETTINGS_LOCAL_ONLY_MESSAGE = "This action is only available on the host desktop app.";

/** The host's current settings, from the first frame of its settings feed. */
function readHostSettings(wire: Goat2Wire): Effect.Effect<HostSettings, Goat2WireError> {
  return wire.subscribe({ type: "subscribe_settings" }).pipe(
    Stream.filter((frame) => frame.type === "settings"),
    Stream.take(1),
    Stream.runHead,
    Effect.timeoutOption("5 seconds"),
    Effect.mapError(
      (error: unknown) =>
        new Goat2WireError({
          message:
            typeof (error as { message?: unknown })?.message === "string"
              ? (error as { message: string }).message
              : "The computer did not return its settings.",
        }),
    ),
    Effect.flatMap((first) => {
      const frame = Option.flatten(first);
      return Option.isSome(frame) && frame.value.type === "settings"
        ? Effect.succeed(frame.value.settings)
        : Effect.fail(new Goat2WireError({ message: "The computer did not return its settings." }));
    }),
  );
}

/**
 * `server.updateSettings` on a GOAT 2 host: stars and unstars models, refuses everything else. Answers the
 * settings the host had before the change projected by `project` (the session's v1 shape) with the change
 * applied, as v1 answered the updated settings; the feed brings the host's own copy right after.
 */
export function updateGoat2ModelFavorites<A>(
  wire: Goat2Wire,
  input: unknown,
  project: (settings: HostSettings) => A,
): Effect.Effect<A, Goat2WireError | unknown> {
  return Effect.gen(function* () {
    const changes = goat2ModelFavoriteChanges(input);
    if (changes === null) {
      return yield* Effect.fail(new Goat2WireError({ message: GOAT2_SETTINGS_LOCAL_ONLY_MESSAGE }));
    }
    const current = yield* readHostSettings(wire);
    // Nothing to send: a v1 migration of phone-kept stars has nothing to move, the host's list is the record.
    if (changes.length === 0) return project(current);
    if (current.modelFavorites === undefined) {
      return yield* Effect.fail(new Goat2WireError({ message: GOAT2_MODEL_FAVORITES_OUTDATED_MESSAGE }));
    }
    yield* wire.command({
      type: "update_settings",
      setModelFavorites: changes.map(({ provider, model, favorite }) => ({ provider, model, favorite })),
    });
    let favorites = [...current.modelFavorites];
    for (const change of changes) {
      const listed = favorites.some((f) => f.provider === change.provider && f.model === change.model);
      if (change.favorite && !listed) favorites.push({ provider: change.provider, model: change.model });
      if (!change.favorite) favorites = favorites.filter((f) => f.provider !== change.provider || f.model !== change.model);
    }
    return project({ ...current, modelFavorites: favorites });
  });
}
