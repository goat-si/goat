// @effect-diagnostics globalFetch:off globalTimers:off - This browser transport runs without an Effect runtime.
// Still pictures of a simulator or emulator from the hub's screenshot route, shown while live video is out (stream.ts).

import type { DeviceCurtain } from "./physicalStreamErrors.ts";

const REQUEST_TIMEOUT_MS = 10_000;
const IDLE_DELAYS_MS = [1_500, 2_500, 4_000] as const;
const FAILURE_DELAYS_MS = [3_000, 5_000, 10_000] as const;
const WITHHELD_DELAY_MS = 3_000;
const AFTER_INPUT_DELAY_MS = 250;

/** The hub refuses the picture because the screen itself must not be shown. */
const WITHHELD_CODES: ReadonlyMap<unknown, DeviceCurtain> = new Map<unknown, DeviceCurtain>([
  ["device_locked", "locked"],
  ["secure_screen_active", "privacy"],
  ["privacy_curtain_active", "privacy"],
  ["lock_state_unknown", "lock_unknown"],
]);

export interface DeviceSnapshotPollerOptions {
  readonly url: string;
  readonly credentials: RequestCredentials;
  readonly present: (picture: ImageBitmap) => boolean;
  readonly onAnswer: (status: number) => void;
  readonly onShown: () => void;
  /** The screen is protected or locked: the picture on screen has to go. */
  readonly onWithheld: (curtain: DeviceCurtain) => void;
  readonly onFailed: () => void;
  readonly onUnauthorized: () => void;
}

export interface DeviceSnapshotPoller {
  readonly start: () => void;
  /** Aborts the request in flight; nothing it still returns is shown. */
  readonly stop: () => void;
  /** The person did something: the next picture comes soon. */
  readonly refreshSoon: () => void;
}

const curtainOf = (body: unknown): DeviceCurtain | undefined => {
  if (typeof body !== "object" || body === null) return undefined;
  return (
    ("code" in body ? WITHHELD_CODES.get(body.code) : undefined) ??
    ("reason" in body ? WITHHELD_CODES.get(body.reason) : undefined)
  );
};

/** One request at a time. The owner stops it while the tab is hidden and starts it again after. */
export function createDeviceSnapshotPoller(options: DeviceSnapshotPollerOptions): DeviceSnapshotPoller {
  let active = false;
  let run = 0;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let request: AbortController | null = null;
  let shownInARow = 0;
  let failedInARow = 0;
  let soon = false;

  const step = (delays: readonly number[], count: number) =>
    delays[Math.min(count, delays.length) - 1] ?? WITHHELD_DELAY_MS;

  const failed = (report: () => void): number => {
    shownInARow = 0;
    failedInARow++;
    report();
    return step(FAILURE_DELAYS_MS, failedInARow);
  };

  const withheld = (curtain: DeviceCurtain): number => {
    shownInARow = 0;
    failedInARow = 0;
    options.onWithheld(curtain);
    return WITHHELD_DELAY_MS;
  };

  /** Shows one picture and returns the wait before the next one. */
  const take = async (signal: AbortSignal, isCurrent: () => boolean): Promise<number> => {
    const response = await fetch(options.url, { signal, cache: "no-store", credentials: options.credentials });
    if (!isCurrent()) return 0;
    options.onAnswer(response.status);
    // 423 says "locked" by itself, so the old picture goes before the body arrives.
    if (response.status === 423) return withheld("locked");
    if (!response.ok) {
      const body: unknown = await response.json().catch(() => null);
      if (!isCurrent()) return 0;
      const curtain = curtainOf(body);
      if (curtain) return withheld(curtain);
      const refused = response.status === 401 || response.status === 403;
      return failed(refused ? options.onUnauthorized : options.onFailed);
    }
    const picture = await createImageBitmap(await response.blob());
    try {
      if (!isCurrent()) return 0;
      if (!options.present(picture)) return failed(options.onFailed);
    } finally {
      picture.close();
    }
    failedInARow = 0;
    shownInARow++;
    options.onShown();
    return step(IDLE_DELAYS_MS, shownInARow);
  };

  const poll = async () => {
    const own = ++run;
    const isCurrent = () => active && run === own;
    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), REQUEST_TIMEOUT_MS);
    request = controller;
    soon = false;
    let delay = 0;
    try {
      delay = await take(controller.signal, isCurrent);
    } catch {
      if (isCurrent()) delay = failed(options.onFailed);
    } finally {
      clearTimeout(timeout);
    }
    if (!isCurrent()) return;
    request = null;
    schedule(soon ? AFTER_INPUT_DELAY_MS : delay);
  };

  const schedule = (delay: number) => {
    if (timer !== null) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = null;
      void poll();
    }, delay);
  };

  return {
    start() {
      if (active) return;
      active = true;
      shownInARow = 0;
      failedInARow = 0;
      void poll();
    },
    stop() {
      active = false;
      run++;
      soon = false;
      if (timer !== null) clearTimeout(timer);
      timer = null;
      request?.abort();
      request = null;
    },
    refreshSoon() {
      if (!active) return;
      shownInARow = 0;
      if (soon) return;
      soon = true;
      if (request === null) schedule(AFTER_INPUT_DELAY_MS);
    },
  };
}
