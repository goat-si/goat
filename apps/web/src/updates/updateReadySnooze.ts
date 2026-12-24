import type { Goat2DesktopBridge } from "../env.d.ts";

type Snooze = { readonly version: string; readonly untilMs: number } | null;
let snapshot: Snooze | undefined;
let revision = 0;
let timer: ReturnType<typeof setTimeout> | undefined;
let initialized = false;
const listeners = new Set<() => void>();
const bridge = (): Goat2DesktopBridge | undefined => typeof window === "undefined" ? undefined : window.goat2Desktop;

function publish(value: Snooze) {
  revision++;
  snapshot = value;
  if (timer !== undefined) clearTimeout(timer);
  timer = undefined;
  if (value && !bridge()?.onUpdateReadySnooze) {
    timer = setTimeout(() => publish(null), Math.max(0, value.untilMs - Date.now()));
  }
  for (const listener of listeners) listener();
}

export const updateReadySnooze = {
  getSnapshot: (): Snooze | undefined => !initialized && !bridge()?.getUpdateReadySnooze ? null : snapshot,
  subscribe(listener: () => void): () => void {
    listeners.add(listener);
    if (!initialized) {
      initialized = true;
      const desktop = bridge();
      desktop?.onUpdateReadySnooze?.(publish);
      if (desktop?.getUpdateReadySnooze) {
        const read = desktop.getUpdateReadySnooze;
        const load = () => {
          const atRequest = revision;
          void read().then((value) => { if (atRequest === revision) publish(value); }).catch((error: unknown) => {
            console.error("Could not read update snooze state; retrying.", error);
            if (atRequest === revision) setTimeout(load, 5000);
          });
        };
        load();
      } else snapshot = null;
    }
    return () => { listeners.delete(listener); };
  },
  async snooze(version: string): Promise<void> {
    const desktop = bridge();
    if (desktop?.snoozeUpdateReady) {
      const atRequest = revision;
      const result = await desktop.snoozeUpdateReady(version);
      if (atRequest === revision) publish(result);
    } else publish({ version, untilMs: Date.now() + 86_400_000 });
  },
};
