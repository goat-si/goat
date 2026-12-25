// Per-device notification delivery mode, sound presets, thread alert scope, and host-backed bot alerts.
import { agentAlertScopeOf, DEFAULT_HOST_NOTIFICATION_SETTINGS, type AgentAlertScope } from "@goat2/client";
import type { HostNotificationSettings } from "@goat2/contracts-rs";
import type { BotAlerts, ThreadAlerts } from "./cards.ts";
import type { CommandResult, HostSettings } from "../host/wire.ts";
import { webT } from "../i18n/index.ts";

export type NotificationDeliveryMode = "off" | "notification" | "sound" | "both";
export type ClientNotificationMode = "off" | "notifications" | "sound" | "notifications-and-sound";
export type NotificationSoundPreset = "chime" | "subtle" | "bell" | "ping" | "none";
export type NotificationSoundKind = "completed" | "needs-input";

export interface NotificationSoundPresets {
  readonly completed: NotificationSoundPreset;
  readonly needsInput: NotificationSoundPreset;
}

export const DEFAULT_NOTIFICATION_DELIVERY_MODE: NotificationDeliveryMode = "notification";
export const NOTIFICATION_DELIVERY_MODES: readonly NotificationDeliveryMode[] = [
  "off",
  "notification",
  "sound",
  "both",
];
export const NOTIFICATION_SOUND_PRESETS: readonly NotificationSoundPreset[] = [
  "chime",
  "subtle",
  "bell",
  "ping",
  "none",
];
export const DEFAULT_NOTIFICATION_SOUND_PRESETS: NotificationSoundPresets = {
  completed: "chime",
  needsInput: "bell",
};

const DELIVERY_MODES = new Set<string>(NOTIFICATION_DELIVERY_MODES);
const SOUND_PRESETS = new Set<string>(NOTIFICATION_SOUND_PRESETS);

export function isNotificationDeliveryMode(value: unknown): value is NotificationDeliveryMode {
  return typeof value === "string" && DELIVERY_MODES.has(value);
}

export function isNotificationSoundPreset(value: unknown): value is NotificationSoundPreset {
  return typeof value === "string" && SOUND_PRESETS.has(value);
}

export function deliveryModeToClientMode(mode: NotificationDeliveryMode): ClientNotificationMode {
  switch (mode) {
    case "off":
      return "off";
    case "notification":
      return "notifications";
    case "sound":
      return "sound";
    case "both":
      return "notifications-and-sound";
  }
}

export function clientModeToDeliveryMode(mode: ClientNotificationMode): NotificationDeliveryMode {
  switch (mode) {
    case "off":
      return "off";
    case "notifications":
      return "notification";
    case "sound":
      return "sound";
    case "notifications-and-sound":
      return "both";
  }
}

interface StoredSoundPresets {
  completed?: NotificationSoundPreset;
  needsInput?: NotificationSoundPreset;
}

interface Stored {
  threadAlerts?: ThreadAlerts;
  botAlerts?: BotAlerts;
  mode?: NotificationDeliveryMode;
  soundPresets?: StoredSoundPresets;
}

export interface PrefsStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

/** The host client calls these prefs need (HostClient structurally). */
export interface PrefsHost {
  watchSettings(cb: (settings: HostSettings | null) => void): () => void;
  command(
    body:
      | { type: "update_settings"; goatBotAlerts: BotAlerts }
      | { type: "update_settings"; notifications: HostNotificationSettings },
  ): Promise<CommandResult>;
}

export const NOTIFICATION_PREFS_STORAGE_KEY = "goat2:notifications.v1";
const THREAD_ALERTS = new Set<string>(["needs_you", "needs_you_and_results"]);
const BOT_ALERTS = new Set<string>(["needs_you", "needs_you_and_results", "off"]);

function readStored(storage: PrefsStorage | null): Stored {
  let saved: Record<string, unknown> = {};
  try {
    const raw = storage?.getItem(NOTIFICATION_PREFS_STORAGE_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : {};
    if (typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)) {
      saved = parsed as Record<string, unknown>;
    }
  } catch {
    saved = {};
  }

  const rawPresets = saved.soundPresets;
  let soundPresets: StoredSoundPresets | undefined;
  if (typeof rawPresets === "object" && rawPresets !== null && !Array.isArray(rawPresets)) {
    const record = rawPresets as Record<string, unknown>;
    const completed = isNotificationSoundPreset(record.completed) ? record.completed : undefined;
    const needsInput = isNotificationSoundPreset(record.needsInput) ? record.needsInput : undefined;
    if (completed !== undefined || needsInput !== undefined) {
      soundPresets = {
        ...(completed !== undefined ? { completed } : {}),
        ...(needsInput !== undefined ? { needsInput } : {}),
      };
    }
  }

  return {
    ...(typeof saved.threadAlerts === "string" && THREAD_ALERTS.has(saved.threadAlerts)
      ? { threadAlerts: saved.threadAlerts as ThreadAlerts }
      : {}),
    ...(typeof saved.botAlerts === "string" && BOT_ALERTS.has(saved.botAlerts)
      ? { botAlerts: saved.botAlerts as BotAlerts }
      : {}),
    ...(isNotificationDeliveryMode(saved.mode) ? { mode: saved.mode } : {}),
    ...(soundPresets !== undefined ? { soundPresets } : {}),
  };
}

export interface NotificationPrefsSnapshot {
  readonly threadAlerts: ThreadAlerts;
  readonly botAlerts: BotAlerts;
  /** The host keeps the bot alerts choice (it serves settings). */
  readonly botAlertsOnHost: boolean;
  readonly hostNotifications: HostNotificationSettings;
  readonly hostNotificationsOnHost: boolean;
  readonly mode: NotificationDeliveryMode;
  /** True when this device stored an explicit delivery-mode choice rather than only using the default. */
  readonly modeIsExplicit: boolean;
  readonly soundPresets: NotificationSoundPresets;
}

/** External delivery-mode source (e.g., client settings) kept in sync with NotificationPrefs.mode(). */
export interface NotificationModeSource {
  readonly get: () => NotificationDeliveryMode;
  readonly set?: (mode: NotificationDeliveryMode) => void;
  readonly subscribe: (listener: () => void) => () => void;
}

export class NotificationPrefs {
  private stored: Stored;
  private host: BotAlerts | null = null;
  private hostNotif: HostNotificationSettings | null = null;
  private modeSource: NotificationModeSource | null = null;
  private stopModeSource: (() => void) | null = null;
  private snapshot: NotificationPrefsSnapshot;
  private listeners = new Set<() => void>();

  private readonly storage: PrefsStorage | null;

  constructor(storage: PrefsStorage | null) {
    this.storage = storage;
    this.stored = readStored(storage);
    this.snapshot = this.compute();
  }

  get = (): NotificationPrefsSnapshot => this.snapshot;
  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };
  threadAlerts = (): ThreadAlerts => this.snapshot.threadAlerts;
  botAlerts = (): BotAlerts => this.snapshot.botAlerts;
  hostNotifications = (): HostNotificationSettings => this.snapshot.hostNotifications;
  /** "Only my agents" (host setting agentScope), for whoever alerts from this window. */
  agentAlertScope = (): AgentAlertScope => agentAlertScopeOf(this.snapshot.hostNotifications);
  mode = (): NotificationDeliveryMode => this.snapshot.mode;
  soundPresets = (): NotificationSoundPresets => this.snapshot.soundPresets;

  /** Binds `mode` to an external delivery-mode store so the two never drift apart. */
  attachModeSource(source: NotificationModeSource): () => void {
    this.stopModeSource?.();
    this.modeSource = source;
    const stop = source.subscribe(() => {
      this.changed();
    });
    this.stopModeSource = stop;
    this.changed();
    return () => {
      if (this.modeSource !== source) return;
      stop();
      this.modeSource = null;
      this.stopModeSource = null;
      this.changed();
    };
  }

  setMode(value: NotificationDeliveryMode): void {
    if (!isNotificationDeliveryMode(value)) return;
    if (this.modeSource) {
      if (this.modeSource.get() !== value) {
        this.modeSource.set?.(value);
        if (this.modeSource.get() !== value) {
          this.changed();
          return;
        }
      }
    }
    this.stored = { ...this.stored, mode: value };
    this.persist();
    this.changed();
  }

  setSoundPreset(kind: NotificationSoundKind, preset: NotificationSoundPreset): void {
    if (!isNotificationSoundPreset(preset)) return;
    const prev = this.stored.soundPresets ?? {};
    const next: StoredSoundPresets =
      kind === "completed"
        ? { ...prev, completed: preset }
        : { ...prev, needsInput: preset };
    this.stored = { ...this.stored, soundPresets: next };
    this.persist();
    this.changed();
  }

  setThreadAlerts(value: ThreadAlerts): void {
    this.stored = { ...this.stored, threadAlerts: value };
    this.persist();
    this.changed();
  }

  /** Reloads persisted preferences from storage and resets transient host state (used in tests). */
  reload(): void {
    this.stored = readStored(this.storage);
    this.host = null;
    this.hostNotif = null;
    this.changed();
  }

  /** Follows the host's settings feed while attached; returns the detach. */
  attach(host: PrefsHost): () => void {
    const stop = host.watchSettings((settings) => {
      const value = settings?.goatBotAlerts;
      this.host = value && BOT_ALERTS.has(value) ? (value as BotAlerts) : null;
      this.hostNotif = settings?.notifications ?? null;
      this.changed();
    });
    return () => {
      stop();
      this.host = null;
      this.hostNotif = null;
      this.changed();
    };
  }

  /** Saves host-owned cross-surface notification settings (quiet hours, turn completion, away/hold). */
  async setHostNotifications(host: PrefsHost, value: HostNotificationSettings): Promise<string | null> {
    if (this.hostNotif === null && this.host === null) {
      this.hostNotif = value;
      this.changed();
      return null;
    }
    const result = await host.command({ type: "update_settings", notifications: value });
    return result.ok ? null : (result.error?.message ?? webT("common.notificationsSaveErrorFallback"));
  }

  /** Saves the bot alerts choice: on the host while it keeps it (the feed then sends the new value), else here.
   * Resolves with an error message when the host refused or did not answer. */
  async setBotAlerts(host: PrefsHost, value: BotAlerts): Promise<string | null> {
    if (this.host === null) {
      this.stored = { ...this.stored, botAlerts: value };
      this.persist();
      this.changed();
      return null;
    }
    const result = await host.command({ type: "update_settings", goatBotAlerts: value });
    return result.ok ? null : (result.error?.message ?? webT("common.notificationsSaveErrorFallback"));
  }

  private compute(): NotificationPrefsSnapshot {
    const syncedMode = this.modeSource ? this.modeSource.get() : null;
    const mode =
      syncedMode && isNotificationDeliveryMode(syncedMode)
        ? syncedMode
        : (this.stored.mode ?? DEFAULT_NOTIFICATION_DELIVERY_MODE);
    return {
      threadAlerts: this.stored.threadAlerts ?? "needs_you",
      botAlerts: this.host ?? this.stored.botAlerts ?? "needs_you",
      botAlertsOnHost: this.host !== null,
      hostNotifications: this.hostNotif ?? DEFAULT_HOST_NOTIFICATION_SETTINGS,
      hostNotificationsOnHost: this.hostNotif !== null || this.host !== null,
      mode,
      modeIsExplicit: this.stored.mode !== undefined,
      soundPresets: {
        completed: this.stored.soundPresets?.completed ?? DEFAULT_NOTIFICATION_SOUND_PRESETS.completed,
        needsInput: this.stored.soundPresets?.needsInput ?? DEFAULT_NOTIFICATION_SOUND_PRESETS.needsInput,
      },
    };
  }
  private changed() {
    const next = this.compute();
    const prev = this.snapshot;
    if (
      next.threadAlerts === prev.threadAlerts &&
      next.botAlerts === prev.botAlerts &&
      next.botAlertsOnHost === prev.botAlertsOnHost &&
      next.hostNotificationsOnHost === prev.hostNotificationsOnHost &&
      JSON.stringify(next.hostNotifications) === JSON.stringify(prev.hostNotifications) &&
      next.mode === prev.mode &&
      next.modeIsExplicit === prev.modeIsExplicit &&
      next.soundPresets.completed === prev.soundPresets.completed &&
      next.soundPresets.needsInput === prev.soundPresets.needsInput
    ) {
      return;
    }
    this.snapshot = next;
    for (const listener of this.listeners) listener();
  }
  private persist() {
    try {
      this.storage?.setItem(NOTIFICATION_PREFS_STORAGE_KEY, JSON.stringify(this.stored));
    } catch {
      // A full or blocked storage keeps the choice for this session.
    }
  }
}

export const notificationPrefs = new NotificationPrefs(typeof localStorage === "undefined" ? null : localStorage);
