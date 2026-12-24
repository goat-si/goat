// Puts GOAT (38%) beside the app an agent holds in front (62%), and puts both back when the agent lets go.
// Pure: windows, host calls and timers come in as ports. Never shows, raises or focuses a window.
import type { DesktopWindowBounds } from "../settings/DesktopAppSettings.ts";
import type { DisplayBounds } from "../window/DesktopWindowBounds.ts";
import { computeAutoStageLayout } from "../window/stageModeTiling.ts";

export interface ForegroundWindow {
  readonly pid: number;
  readonly windowId: number;
}

export interface StageFrame {
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
}

/** GOAT's own window while it may be moved. */
export interface GoatWindowPort {
  bounds(): DesktopWindowBounds;
  /** Also lets the window be narrower than usual; `before` is what to save and come back to. */
  stage(bounds: DesktopWindowBounds, before: DesktopWindowBounds): void;
  /** Ends that. null keeps the window where it is. */
  unstage(bounds: DesktopWindowBounds | null): void;
}

export type RestoreStatus = "restored" | "left" | "none" | "pending";

export interface AutoStageDeps {
  /** null while GOAT's window is hidden, minimized, full screen, maximized or tiled by the person. */
  readonly goatWindow: () => GoatWindowPort | null;
  readonly workAreaFor: (bounds: DesktopWindowBounds) => DisplayBounds;
  /** The frame the app's window really took, null when it was refused or the answer is unknown, "busy" when the host
   *  did not get to it and nothing moved. */
  readonly place: (target: ForegroundWindow, frame: StageFrame) => Promise<StageFrame | "busy" | null>;
  /** null when the host did not answer. */
  readonly restore: () => Promise<RestoreStatus | null>;
  readonly setTimer: (callback: () => void, delayMs: number) => unknown;
  readonly clearTimer: (handle: unknown) => void;
}

export interface AutoStageCoordinator {
  setEnabled(enabled: boolean): void;
  setForeground(target: ForegroundWindow | null): void;
  /** Settles once nothing is in progress. */
  idle(): Promise<void>;
  dispose(): void;
}

/** A window that comes to the front only for a moment moves nothing. */
export const STAGE_SETTLE_MS = 150;
/** An agent that lets go and takes the window again keeps the stage. */
export const STAGE_RELEASE_MS = 400;
const RESTORE_RETRY_MS = [2_000, 10_000] as const;
const BUSY_RETRY_MS = 1_000;
const BUSY_TRIES = 5;
/** Points an app may round its size by. */
const TOLERANCE = 8;

const keyOf = (target: ForegroundWindow) => `${target.pid}:${target.windowId}`;
const same = (a: DesktopWindowBounds, b: DesktopWindowBounds) =>
  Math.abs(a.x - b.x) <= TOLERANCE && Math.abs(a.y - b.y) <= TOLERANCE &&
  Math.abs(a.width - b.width) <= TOLERANCE && Math.abs(a.height - b.height) <= TOLERANCE;

export function createAutoStageCoordinator(deps: AutoStageDeps): AutoStageCoordinator {
  let enabled = false;
  let disposed = false;
  let foreground: ForegroundWindow | null = null;
  let staged: { key: string; window: GoatWindowPort; before: DesktopWindowBounds; ours: DesktopWindowBounds } | null = null;
  /** The app's window may still stand where GOAT put it. */
  let owed = false;
  let retries = 0;
  /** A window that could not be placed is left alone until another one is in front. */
  let refused: string | null = null;
  let busy = 0;
  let timer: unknown = null;
  let running: Promise<void> | null = null;

  const wanted = () => (enabled && !disposed ? foreground : null);

  const schedule = (delayMs: number) => {
    if (timer !== null) deps.clearTimer(timer);
    timer = deps.setTimer(() => {
      timer = null;
      void run();
    }, delayMs);
  };

  const goatBack = () => {
    if (staged === null) return;
    const { window, before, ours } = staged;
    staged = null;
    // A window the person moved meanwhile stays where they put it.
    window.unstage(same(window.bounds(), ours) ? before : null);
  };

  const undo = async () => {
    goatBack();
    if (!owed) return;
    const status = await deps.restore().catch(() => null);
    if (status !== null && status !== "pending") {
      owed = false;
      retries = 0;
      return;
    }
    const delay = RESTORE_RETRY_MS[retries];
    if (delay === undefined || disposed) return;
    retries += 1;
    schedule(delay);
  };

  const stage = async (target: ForegroundWindow) => {
    const window = deps.goatWindow();
    if (window === null) return;
    const before = window.bounds();
    const layout = computeAutoStageLayout(deps.workAreaFor(before), before);
    if (layout === null) return;
    const { x, y, width, height } = layout.target;
    owed = true;
    retries = 0;
    const taken = await deps.place(target, { x, y, w: width, h: height }).catch(() => null);
    if (taken === "busy" && ++busy < BUSY_TRIES) {
      owed = false;
      schedule(BUSY_RETRY_MS);
      return;
    }
    // An app that cannot get this narrow would cover GOAT or leave the screen. GOAT itself may have been moved,
    // tiled or made full screen while the app was placed: then it stays with the person.
    const now = deps.goatWindow();
    if (taken === null || taken === "busy" || taken.w > width + TOLERANCE || now === null || !same(now.bounds(), before)) {
      refused = keyOf(target);
      await undo();
      return;
    }
    window.stage(layout.goat, before);
    staged = { key: keyOf(target), window, before, ours: window.bounds() };
  };

  const settle = async () => {
    for (;;) {
      const target = wanted();
      const key = target === null ? null : keyOf(target);
      if (staged !== null && staged.key === key) return;
      if (staged !== null || owed) {
        await undo();
        if (owed) return;
        continue;
      }
      if (target === null || key === refused) return;
      await stage(target);
      // Another window may have come to the front meanwhile; its own timer found this pass running.
      const next = wanted();
      if (staged === null && (owed || (next === null ? null : keyOf(next)) === key)) return;
    }
  };

  const run = (): Promise<void> => {
    running ??= settle().finally(() => {
      running = null;
    });
    return running;
  };

  return {
    setEnabled(next) {
      if (enabled === next) return;
      enabled = next;
      refused = null;
      schedule(0);
    },
    setForeground(next) {
      const before = foreground === null ? null : keyOf(foreground);
      const after = next === null ? null : keyOf(next);
      foreground = next;
      if (before === after) return;
      refused = null;
      retries = 0;
      busy = 0;
      schedule(next === null ? STAGE_RELEASE_MS : STAGE_SETTLE_MS);
    },
    async idle() {
      while (running !== null) await running;
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      if (timer !== null) deps.clearTimer(timer);
      timer = null;
      goatBack();
      if (owed) void deps.restore().catch(() => null);
    },
  };
}
