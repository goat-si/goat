// Parity-Pair: crates/goat2-client-core/src/notifications/router.rs
// Host-owned cross-surface notification settings and mobile client presence over the GOAT 2 phone socket: the
// method names, result shapes and presence frame the phone and the session share. Paired phones may read
// `subscribe_settings` and write the local fields below via `update_settings` when holding
// `settings:write` (crates/goat2-host-ws/src/ws/phone_policy.rs). The session's methods are in @goat2/client-runtime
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
  hidePreviews: false,
};

export interface NotificationFatigueConfig {
  /** Window within which repeated non-urgent alerts for the same thread coalesce into one summary. */
  readonly coalesceWindowMs: number;
  /** Maximum non-urgent audible deliveries per thread within `burstWindowMs` before quiet downgrade/coalesce. */
  readonly burstCapPerThread: number;
  /** Sliding window used to evaluate `burstCapPerThread`. */
  readonly burstWindowMs: number;
  /** Delay before a quiet-held `needs_you` escalates once quietly. */
  readonly quietEscalationDelayMs: number;
  /** Bounded cap on tracked threads so mobile notification state never grows unbounded. */
  readonly maxTrackedThreads: number;
}

export type NotificationFatigueVerdict =
  | "deliver"
  | "deliver_quiet"
  | "coalesce"
  | "suppress_quiet_hours";

export const DEFAULT_NOTIFICATION_FATIGUE_CONFIG: Readonly<NotificationFatigueConfig> = {
  coalesceWindowMs: 15_000,
  burstCapPerThread: 3,
  burstWindowMs: 120_000,
  quietEscalationDelayMs: DEFAULT_HOST_NOTIFICATION_SETTINGS.heldEscalationSecs * 1_000,
  maxTrackedThreads: 128,
};

const MIN_QUIET_ESCALATION_DELAY_MS = 5_000;
const MAX_QUIET_ESCALATION_DELAY_MS = 30 * 60 * 1_000;

/** Derives a bounded notification fatigue config from host notification settings. */
export function resolveNotificationFatigueConfig(
  hostSettings?: HostNotificationSettings | null,
  overrides?: Partial<NotificationFatigueConfig>,
): NotificationFatigueConfig {
  const hostDelayMs =
    hostSettings && Number.isFinite(hostSettings.heldEscalationSecs)
      ? Math.round(hostSettings.heldEscalationSecs * 1_000)
      : DEFAULT_NOTIFICATION_FATIGUE_CONFIG.quietEscalationDelayMs;
  const clampedQuietEscalationDelayMs = Math.min(
    MAX_QUIET_ESCALATION_DELAY_MS,
    Math.max(MIN_QUIET_ESCALATION_DELAY_MS, hostDelayMs),
  );
  return {
    coalesceWindowMs: overrides?.coalesceWindowMs ?? DEFAULT_NOTIFICATION_FATIGUE_CONFIG.coalesceWindowMs,
    burstCapPerThread: overrides?.burstCapPerThread ?? DEFAULT_NOTIFICATION_FATIGUE_CONFIG.burstCapPerThread,
    burstWindowMs: overrides?.burstWindowMs ?? DEFAULT_NOTIFICATION_FATIGUE_CONFIG.burstWindowMs,
    quietEscalationDelayMs: overrides?.quietEscalationDelayMs ?? clampedQuietEscalationDelayMs,
    maxTrackedThreads: overrides?.maxTrackedThreads ?? DEFAULT_NOTIFICATION_FATIGUE_CONFIG.maxTrackedThreads,
  };
}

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
      /** The host's composer prompt suggestions switch (HostSettings.promptSuggestions, default true). */
      readonly promptSuggestions: boolean;
      /** Defaults synthesized for a damaged or newer file must never route new work. */
      readonly executionMachineReadFailed?: true;
      /** Absent on an older host. Only a reported value confirms support. */
      readonly defaultExecutionMachine?: string;
      readonly canWrite: boolean;
    }
  | {
      readonly ok: false;
      readonly message: string;
    };

export interface Goat2NotificationSettingsPatch {
  readonly notifications?: HostNotificationSettings;
  readonly goatBotAlerts?: GoatBotAlertsKnown;
  /** A phone may also switch this machine's composer prompt suggestions (phone policy: settings:write). */
  readonly promptSuggestions?: boolean;
  readonly defaultExecutionMachine?: string;
}

export type Goat2NotificationSettingsUpdateResult =
  | {
      readonly ok: true;
      readonly notifications: HostNotificationSettings;
      readonly goatBotAlerts?: GoatBotAlerts;
      readonly promptSuggestions?: boolean;
      /** Confirmed by the host's settings frame after the write. */
      readonly defaultExecutionMachine?: string;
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
