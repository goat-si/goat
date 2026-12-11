// Host-owned cross-surface notification settings and mobile client presence over the GOAT 2 phone socket: the
// method names, result shapes and presence frame the phone and the session share. Paired phones may read
// `subscribe_settings` and write ONLY `{ notifications, goatBotAlerts }` via `update_settings` when holding
// `settings:write` (crates/goat2-host-ws/src/ws/phone.rs). The session's methods are in @goat2/client-runtime
// (goat2/notificationsMethods.ts).
import type { ClientFrame, GoatBotAlerts, GoatBotAlertsKnown, HostNotificationSettings } from "@goat2/contracts-rs";

export type {
  GoatBotAlerts,
  GoatBotAlertsKnown,
  HostNotificationSettings,
  NotificationDismissReason,
  TurnCompleteNotificationMode,
} from "@goat2/contracts-rs";

/** The host's notification settings when its settings frame carries none. */
export const DEFAULT_HOST_NOTIFICATION_SETTINGS: HostNotificationSettings = {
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

/** The set_client_presence frame of a phone; `seq` orders the frames of one socket. */
export function mobilePresenceFrame(seq: number, input: Goat2MobilePresenceInput): Extract<ClientFrame, { type: "set_client_presence" }> {
  return {
    type: "set_client_presence",
    seq,
    deviceKind: "mobile",
    focused: input.focused,
    visible: input.visible,
    mode: input.viewingInbox ? "inbox" : "threads",
    activeThreadIds: [...input.activeThreadIds],
    ...(input.selectedInboxRequestId !== undefined ? { selectedInboxRequestId: input.selectedInboxRequestId } : {}),
    voiceActive: input.voiceActive === true,
    bannersDeliverable: input.bannersDeliverable === true,
  };
}
