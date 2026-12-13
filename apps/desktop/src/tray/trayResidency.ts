// Port of apps/desktop/src/tray/trayResidency.ts:1-120 @ 916b5ccc1b2; bus connection supplied by caller.
import {
  decideWindowCloseResidency,
  markFirstCloseNoticeShown,
  type ResidencyLocale,
  type ResidencyNoticeState,
} from "../residencyNotice.ts";

/** What closing the main window does while GOAT has a tray icon. */
export type CloseOutcome = "close" | "hide" | "probe";

export interface CloseContext {
  readonly platform: NodeJS.Platform;
  readonly iconShown: boolean;
  readonly quitting: boolean;
  /** Windows committed to logging off or shutting down. */
  readonly sessionEnding: boolean;
  /**
   * Optional user preference for menu-bar/tray residency on window close.
   * When omitted, preserves platform defaults (darwin closes, win32 hides, linux probes).
   */
  readonly menuBarResidencyEnabled?: boolean | undefined;
}

// macOS keeps running windowless unless menu-bar residency is explicitly enabled to hide the window
// while keeping goat2-host alive. Linux needs a panel that draws the icon, or the hidden window
// would have no way back, so it asks the session bus first.
export function closeOutcome(context: CloseContext): CloseOutcome {
  if (!context.iconShown || context.quitting || context.sessionEnding) return "close";
  if (context.menuBarResidencyEnabled === false) return "close";
  if (context.platform === "darwin") {
    return context.menuBarResidencyEnabled === true ? "hide" : "close";
  }
  return context.platform === "linux" ? "probe" : "hide";
}

export interface ClosableWindow {
  readonly on: (event: "close", listener: (event: { preventDefault(): void }) => void) => unknown;
  readonly isDestroyed: () => boolean;
  readonly hide: () => void;
  readonly close: () => void;
}

export interface FirstCloseNoticeEvent {
  readonly noticeText: string;
}

export interface TrayResidencyNoticeHook {
  readonly getState: () => ResidencyNoticeState;
  readonly setState: (next: ResidencyNoticeState) => void;
  readonly isHostOwnedLive?: (() => boolean) | undefined;
  readonly locale?:
    | (() => ResidencyLocale | string | null | undefined)
    | ResidencyLocale
    | string
    | null
    | undefined;
  readonly onFirstCloseNotice: (event: FirstCloseNoticeEvent) => void;
}

export interface AttachCloseToTrayOptions {
  readonly context: () => CloseContext;
  readonly hostAvailable: () => Promise<boolean>;
  readonly onHideToMenuBar?: (() => void) | undefined;
  readonly residencyNotice?: TrayResidencyNoticeHook | undefined;
}

/** Turns closing `window` into hiding it while the tray can bring it back. */
export function attachCloseToTray(
  window: ClosableWindow,
  options: AttachCloseToTrayOptions,
): void {
  let allowOnce = false;
  let probing = false;
  const closeForReal = () => {
    allowOnce = true;
    window.close();
  };
  const hideToTray = (context: CloseContext) => {
    window.hide();
    options.onHideToMenuBar?.();
    const noticeHook = options.residencyNotice;
    if (!noticeHook) return;
    const state = noticeHook.getState();
    const locale =
      typeof noticeHook.locale === "function" ? noticeHook.locale() : noticeHook.locale;
    const decision = decideWindowCloseResidency({
      residencyEnabled: context.menuBarResidencyEnabled ?? state.residencyEnabled,
      firstCloseNoticeShown: state.firstCloseNoticeShown,
      hostOwnedLive: noticeHook.isHostOwnedLive?.() ?? true,
      locale,
    });
    if (decision.action === "hide_to_menu_bar" && decision.showFirstCloseNotice) {
      noticeHook.setState(markFirstCloseNoticeShown(state));
      noticeHook.onFirstCloseNotice({ noticeText: decision.noticeText });
    }
  };
  window.on("close", (event) => {
    if (allowOnce) {
      allowOnce = false;
      return;
    }
    const currentContext = options.context();
    const outcome = closeOutcome(currentContext);
    if (outcome === "close") return;
    event.preventDefault();
    if (outcome === "hide") {
      hideToTray(currentContext);
      return;
    }
    if (probing) return;
    probing = true;
    const finishProbe = (available: boolean) => {
      probing = false;
      if (window.isDestroyed()) return;
      // A quit that began while the bus answered closes the window itself.
      const latestContext = options.context();
      if (closeOutcome(latestContext) === "close") return;
      if (available) hideToTray(latestContext);
      else closeForReal();
    };
    try {
      void options.hostAvailable().then(finishProbe, () => finishProbe(false));
    } catch {
      finishProbe(false);
    }
  });
}

export interface WatcherBus {
  readonly onError: (listener: (cause: unknown) => void) => void;
  /** The raw IsStatusNotifierHostRegistered property value. */
  readonly hostRegistered: () => Promise<unknown>;
  readonly disconnect: () => void;
}

const PROBE_DEADLINE_MS = 750;

/**
 * Whether a panel on the session bus draws StatusNotifier icons. Stock GNOME has the watcher
 * only with the AppIndicator extension; any failure counts as no.
 */
export async function statusNotifierHostAvailable(
  openBus: () => Promise<WatcherBus>,
  deadlineMs = PROBE_DEADLINE_MS,
): Promise<boolean> {
  let bus: WatcherBus | null = null;
  let settled = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await new Promise<boolean>((resolve) => {
      // @effect-diagnostics-next-line globalTimers:off - Plain promise code around dbus-next.
      timer = setTimeout(() => resolve(false), deadlineMs);
      openBus().then(
        (opened) => {
          // A bus that connects after the deadline is closed unused.
          if (settled) {
            disconnectQuietly(opened);
            return;
          }
          bus = opened;
          opened.onError(() => resolve(false));
          opened.hostRegistered().then(
            (value) => resolve(value === true),
            () => resolve(false),
          );
        },
        () => resolve(false),
      );
    });
  } finally {
    settled = true;
    clearTimeout(timer);
    const opened = bus as WatcherBus | null;
    if (opened !== null) disconnectQuietly(opened);
  }
}

function disconnectQuietly(bus: WatcherBus): void {
  try {
    bus.disconnect();
  } catch {
    // The connection already failed.
  }
}

