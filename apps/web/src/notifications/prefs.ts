// P5-N: what notifications cover, kept per person. Thread alerts (GOAT 2's results choice, PRD part6/health.md 알림) stay in
// this browser like v1's client setting notificationMode. Bot alerts are a host setting (HostSettings.goatBotAlerts, v1
// goatBotAlerts on the server, default needs_you, owner O-5): the host's value wins while it serves the settings feed;
// until a host does (today's goat2-host refuses subscribe_settings, docs/structure/71 I-2), the choice is kept here.
import type { BotAlerts, ThreadAlerts } from "./cards.ts";
import type { CommandResult, HostSettings } from "../host/wire.ts";

interface Stored {
  threadAlerts?: ThreadAlerts;
  botAlerts?: BotAlerts;
}

export interface PrefsStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

/** The host client calls these prefs need (HostClient structurally). */
export interface PrefsHost {
  watchSettings(cb: (settings: HostSettings | null) => void): () => void;
  command(body: { type: "update_settings"; goatBotAlerts: BotAlerts }): Promise<CommandResult>;
}

const KEY = "goat2:notifications.v1";
const THREAD_ALERTS = new Set<string>(["needs_you", "needs_you_and_results"]);
const BOT_ALERTS = new Set<string>(["needs_you", "needs_you_and_results", "off"]);

export interface NotificationPrefsSnapshot {
  readonly threadAlerts: ThreadAlerts;
  readonly botAlerts: BotAlerts;
  /** The host keeps the bot alerts choice (it serves settings). */
  readonly botAlertsOnHost: boolean;
}

export class NotificationPrefs {
  private stored: Stored;
  private host: BotAlerts | null = null;
  private snapshot: NotificationPrefsSnapshot;
  private listeners = new Set<() => void>();

  private readonly storage: PrefsStorage | null;

  constructor(storage: PrefsStorage | null) {
    this.storage = storage;
    let saved: Stored = {};
    try {
      const raw = storage?.getItem(KEY);
      const parsed: unknown = raw ? JSON.parse(raw) : {};
      if (typeof parsed === "object" && parsed !== null) saved = parsed as Stored;
    } catch {
      saved = {};
    }
    this.stored = {
      ...(saved.threadAlerts && THREAD_ALERTS.has(saved.threadAlerts) ? { threadAlerts: saved.threadAlerts } : {}),
      ...(saved.botAlerts && BOT_ALERTS.has(saved.botAlerts) ? { botAlerts: saved.botAlerts } : {}),
    };
    this.snapshot = this.compute();
  }

  get = (): NotificationPrefsSnapshot => this.snapshot;
  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };
  threadAlerts = (): ThreadAlerts => this.snapshot.threadAlerts;
  botAlerts = (): BotAlerts => this.snapshot.botAlerts;

  setThreadAlerts(value: ThreadAlerts): void {
    this.stored = { ...this.stored, threadAlerts: value };
    this.persist();
    this.changed();
  }

  /** Follows the host's settings feed while attached; returns the detach. */
  attach(host: PrefsHost): () => void {
    const stop = host.watchSettings((settings) => {
      const value = settings?.goatBotAlerts;
      this.host = value && BOT_ALERTS.has(value) ? (value as BotAlerts) : null;
      this.changed();
    });
    return () => {
      stop();
      this.host = null;
      this.changed();
    };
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
    return result.ok ? null : (result.error?.message ?? "The host did not save the setting.");
  }

  private compute(): NotificationPrefsSnapshot {
    return {
      threadAlerts: this.stored.threadAlerts ?? "needs_you",
      botAlerts: this.host ?? this.stored.botAlerts ?? "needs_you",
      botAlertsOnHost: this.host !== null,
    };
  }
  private changed() {
    const next = this.compute();
    const prev = this.snapshot;
    if (next.threadAlerts === prev.threadAlerts && next.botAlerts === prev.botAlerts && next.botAlertsOnHost === prev.botAlertsOnHost) return;
    this.snapshot = next;
    for (const listener of this.listeners) listener();
  }
  private persist() {
    try {
      this.storage?.setItem(KEY, JSON.stringify(this.stored));
    } catch {
      // A full or blocked storage keeps the choice for this session.
    }
  }
}

export const notificationPrefs = new NotificationPrefs(typeof localStorage === "undefined" ? null : localStorage);
