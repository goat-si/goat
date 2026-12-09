// Host-owned cross-surface notification settings & mobile client presence over GOAT 2 phone WS.
// Paired phones may read `subscribe_settings` and write ONLY `{ notifications, goatBotAlerts }` via
// `update_settings` when holding `settings:write` (crates/goat2-host-ws/src/ws/phone.rs).
import type { GoatBotAlerts, GoatBotAlertsKnown, HostNotificationSettings } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import type { Goat2Wire } from "./threadRegistry.ts";
import type { NotificationDismissedFrame } from "./wire.ts";

export type {
  GoatBotAlerts,
  GoatBotAlertsKnown,
  HostNotificationSettings,
  NotificationDismissReason,
  TurnCompleteNotificationMode,
} from "@goat2/contracts-rs";
export type { NotificationDismissedFrame };

const DEFAULT_NOTIFICATION_SETTINGS: HostNotificationSettings = {
  turnCompleteMode: "unfocused",
  phoneOnlyWhenAway: true,
  awayAfterSecs: 60,
  heldEscalationSecs: 30,
  muteExemptNeedsYou: true,
};

export const GOAT2_NOTIFICATIONS_METHODS = {
  get: "goat2.notifications.get",
  update: "goat2.notifications.update",
  setPresence: "goat2.notifications.setPresence",
  subscribeDismissals: "goat2.notifications.subscribeDismissals",
  consumeDismissalsOverflow: "goat2.notifications.consumeDismissalsOverflow",
} as const;

export type Goat2NotificationSettingsReadResult =
  | {
      readonly ok: true;
      readonly notifications: HostNotificationSettings;
      readonly goatBotAlerts: GoatBotAlerts;
      readonly canWrite: boolean;
    }
  | {
      readonly ok: false;
      readonly message: string;
    };

export interface Goat2NotificationSettingsPatch {
  readonly notifications?: HostNotificationSettings;
  readonly goatBotAlerts?: GoatBotAlertsKnown;
}

export type Goat2NotificationSettingsUpdateResult =
  | {
      readonly ok: true;
      readonly notifications: HostNotificationSettings;
      readonly goatBotAlerts?: GoatBotAlerts;
    }
  | {
      readonly ok: false;
      readonly message: string;
    };

export interface Goat2MobilePresenceInput {
  readonly focused: boolean;
  readonly visible: boolean;
  readonly activeThreadIds: ReadonlyArray<string>;
  readonly viewingInbox: boolean;
  readonly selectedInboxRequestId?: string;
  readonly voiceActive?: boolean;
  readonly bannersDeliverable?: boolean;
}

const presenceSeqByWire = new WeakMap<object, number>();

function nextPresenceSeq(wire: object): number {
  const next = (presenceSeqByWire.get(wire) ?? 0) + 1;
  presenceSeqByWire.set(wire, next);
  return next;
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
      notifications: frame.settings.notifications ?? DEFAULT_NOTIFICATION_SETTINGS,
      goatBotAlerts: frame.settings.goatBotAlerts,
      canWrite,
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
    if (patch.notifications === undefined && patch.goatBotAlerts === undefined) {
      const result: Goat2NotificationSettingsUpdateResult = {
        ok: false,
        message: "No notification settings were provided.",
      };
      return result;
    }
    yield* wire.command({
      type: "update_settings",
      ...(patch.notifications !== undefined ? { notifications: patch.notifications } : {}),
      ...(patch.goatBotAlerts !== undefined ? { goatBotAlerts: patch.goatBotAlerts } : {}),
    });
    const result: Goat2NotificationSettingsUpdateResult = {
      ok: true,
      notifications: patch.notifications ?? DEFAULT_NOTIFICATION_SETTINGS,
      ...(patch.goatBotAlerts !== undefined ? { goatBotAlerts: patch.goatBotAlerts } : {}),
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
    .send({
      type: "set_client_presence",
      seq,
      deviceKind: "mobile",
      focused: input.focused,
      visible: input.visible,
      mode: input.viewingInbox ? "inbox" : "threads",
      activeThreadIds: [...input.activeThreadIds],
      ...(input.selectedInboxRequestId !== undefined
        ? { selectedInboxRequestId: input.selectedInboxRequestId }
        : {}),
      voiceActive: input.voiceActive === true,
      bannersDeliverable: input.bannersDeliverable === true,
    })
    .pipe(Effect.catch(() => Effect.void));
}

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
});
