// A bot or thread that alerts ten times within a minute gets a one-click mute (AlertBurstBanner.tsx). The coordinator
// records what it really delivered and asks isMuted before it delivers more. A mute ends by itself after an hour and holds
// for this browser only: the Inbox, badges, phones and other devices know nothing of it.
import { asRecord } from "../lib/records.ts";
import { createStoredValue } from "../lib/storedValue.ts";

export const ALERT_BURST_COUNT = 10;
export const ALERT_BURST_WINDOW_MS = 60_000;
export const MUTE_MS = 3_600_000;
const DISMISSED_MS = 600_000;

/** Who alerts: a bot with its workers, or one thread. The key names the machine too. */
export interface AlertSource {
  readonly key: string;
  readonly name: string;
}

export const botAlertSource = (botId: string, name: string, machine?: string): AlertSource => ({ key: `bot:${machine ?? ""}:${botId}`, name });
export const threadAlertSource = (threadKey: string, name: string): AlertSource => ({ key: `thread:${threadKey}`, name });

export interface AlertBurst {
  readonly source: AlertSource;
  /** When the mute ends; null while the source is not muted. */
  readonly mutedUntil: number | null;
}

type MutedAlerts = Readonly<Record<string, { readonly name: string; readonly until: number }>>;

export function parseMutedAlerts(raw: unknown): MutedAlerts {
  const muted: Record<string, { readonly name: string; readonly until: number }> = {};
  for (const [key, value] of Object.entries(asRecord(raw) ?? {})) {
    const { name, until } = asRecord(value) ?? {};
    if (typeof name === "string" && typeof until === "number" && Number.isFinite(until)) muted[key] = { name, until };
  }
  return muted;
}

export const mutedAlertStore = createStoredValue<MutedAlerts>("goat2.notifications.muted.v1", parseMutedAlerts);

/** A stored end further away than a mute lasts is not one this app wrote (a changed clock): it does not hold. */
const holds = (until: number, now: number) => until > now && until <= now + MUTE_MS;

/** The mutes that hold now, by source key. */
export function activeMutes(muted: MutedAlerts, now: number): ReadonlyArray<AlertSource & { readonly until: number }> {
  return Object.entries(muted).filter(([, mute]) => holds(mute.until, now)).map(([key, mute]) => ({ key, ...mute }));
}

export function unmuteAlerts(key: string): void {
  mutedAlertStore.update((muted) => Object.fromEntries(Object.entries(muted).filter(([other]) => other !== key)));
}

export class AlertBursts {
  private readonly times = new Map<string, number[]>();
  private readonly dismissed = new Map<string, number>();
  private readonly listeners = new Set<() => void>();
  private shown: AlertBurst | null = null;
  private expiry: ReturnType<typeof setTimeout> | undefined;

  readonly get = (): AlertBurst | null => this.shown;
  readonly subscribe = (onChange: () => void): (() => void) => {
    this.listeners.add(onChange);
    return () => this.listeners.delete(onChange);
  };

  isMuted(key: string, now: number): boolean {
    const mute = mutedAlertStore.get()[key];
    return mute !== undefined && holds(mute.until, now);
  }

  /** One alert the person really got: a sound, a banner or both. */
  record(source: AlertSource, now: number): void {
    const oldest = now - ALERT_BURST_WINDOW_MS;
    // Sources that went quiet leave the map, so it holds the last minute only.
    for (const [key, times] of this.times) if ((times.at(-1) ?? 0) <= oldest) this.times.delete(key);
    const recent = [...(this.times.get(source.key) ?? []).filter((at) => at > oldest), now].slice(-ALERT_BURST_COUNT);
    this.times.set(source.key, recent);
    // An offer waits for its answer; a banner that only says a mute holds makes way.
    const offering = this.shown !== null && this.shown.mutedUntil === null;
    if (recent.length < ALERT_BURST_COUNT || offering || (this.dismissed.get(source.key) ?? 0) > now) return;
    this.show({ source, mutedUntil: null });
  }

  mute(source: AlertSource, now: number): void {
    const until = now + MUTE_MS;
    mutedAlertStore.update((muted) => ({
      ...Object.fromEntries(Object.entries(muted).filter(([, mute]) => holds(mute.until, now))),
      [source.key]: { name: source.name, until },
    }));
    this.times.delete(source.key);
    this.show({ source, mutedUntil: until });
    // The banner says until when; it does not outlive that.
    this.expiry = setTimeout(() => this.show(null), MUTE_MS);
  }

  unmute(key: string): void {
    unmuteAlerts(key);
    if (this.shown?.source.key === key) this.show(null);
  }

  /** Hides the banner. A mute it announced stays. */
  dismiss(now: number): void {
    if (this.shown === null) return;
    this.dismissed.set(this.shown.source.key, now + DISMISSED_MS);
    this.show(null);
  }

  private show(next: AlertBurst | null): void {
    clearTimeout(this.expiry);
    this.shown = next;
    for (const listener of [...this.listeners]) listener();
  }
}

/** The page's bursts: the coordinator records into it and the banner shows it. */
export const alertBursts = new AlertBursts();
