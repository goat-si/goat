// goat:// fullscreen exit (Part 4-2 2.9c). A deep link in one of the GOAT schemes means the person wants another GOAT
// surface in front: a thread, Settings, or the GOAT 1 app the OS hands goat:// to. A page in HTML fullscreen inside a
// browser tab, or a window in OS fullscreen, would keep covering it, so every fullscreen state is left first.
// Pure leaf module (no imports, ASCII only): main.ts loads it in the boot chunk.

/** The URL protocols GOAT apps answer: GOAT 1 (goat, goat-thread) and every GOAT 2 channel. */
const GOAT_DEEP_LINK_PROTOCOLS: ReadonlySet<string> = new Set(["goat:", "goat-thread:", "goat2:", "goat2-dev:", "goat2-nightly:", "goat2-preview:"]);
const CONTROL_CHARS = /[\u0000-\u001f\u007f]/gu;
/** Leaves the page's HTML fullscreen; returns undefined so no promise crosses the IPC. */
const EXIT_HTML_FULLSCREEN = "(function(){if(document.fullscreenElement&&document.exitFullscreen){document.exitFullscreen().catch(function(){});}})()";

/** Whether the URL opens a GOAT deep link: control characters are stripped, then the parsed URL's protocol decides. */
export function isGoatDeepLinkSchemeUrl(rawUrl: unknown): boolean {
  if (typeof rawUrl !== "string" || rawUrl.length > 8192) return false;
  try {
    return GOAT_DEEP_LINK_PROTOCOLS.has(new URL(rawUrl.replace(CONTROL_CHARS, "")).protocol.toLowerCase());
  } catch {
    // reason: a string that does not parse as a URL is no deep link.
    return false;
  }
}

/** The part of Electron's WebContents this module uses (a guest <webview> or a window's own page). */
export interface FullscreenContentsLike {
  isDestroyed(): boolean;
  executeJavaScript?(code: string): Promise<unknown>;
}

export interface FullscreenGuestContentsLike extends FullscreenContentsLike {
  on(event: string, listener: (...args: unknown[]) => void): unknown;
}

/** The part of Electron's BrowserWindow this module uses. */
export interface FullscreenWindowLike {
  isDestroyed(): boolean;
  isFullScreen(): boolean;
  setFullScreen(flag: boolean): void;
  isSimpleFullScreen?(): boolean;
  setSimpleFullScreen?(flag: boolean): void;
  readonly webContents?: FullscreenContentsLike;
}

export interface FullscreenExitController {
  /** Follows a guest's HTML fullscreen and leaves every fullscreen state when the guest navigates to a GOAT link. */
  trackGuestWebContents(guest: FullscreenGuestContentsLike, owner: FullscreenWindowLike): void;
  /** Leaves HTML fullscreen in every tracked guest and in the window's page, then the window's OS fullscreen. */
  exitAllFullscreen(win?: FullscreenWindowLike): void;
}

function exitHtmlFullscreen(contents: FullscreenContentsLike | undefined): void {
  if (contents === undefined || contents.isDestroyed() || typeof contents.executeJavaScript !== "function") return;
  try {
    void contents.executeJavaScript(EXIT_HTML_FULLSCREEN).catch(() => undefined);
  } catch {
    // reason: a page that is going away refuses scripts; it has no fullscreen left to leave.
  }
}

function exitWindowFullscreen(win: FullscreenWindowLike | undefined): void {
  if (win === undefined || win.isDestroyed()) return;
  exitHtmlFullscreen(win.webContents);
  if (win.isFullScreen()) win.setFullScreen(false);
  if (win.isSimpleFullScreen?.() === true) win.setSimpleFullScreen?.(false);
}

/** Electron passes (event, url); newer events and test fakes carry the url on the first argument. */
function navigationUrl(args: readonly unknown[]): unknown {
  if (typeof args[1] === "string") return args[1];
  const first = args[0];
  return first !== null && typeof first === "object" ? (first as { url?: unknown }).url : undefined;
}

export function createFullscreenExitController(): FullscreenExitController {
  const inFullscreen = new Set<FullscreenGuestContentsLike>();
  const tracked = new WeakSet<FullscreenGuestContentsLike>();
  const exitGuests = (): void => {
    for (const guest of [...inFullscreen]) {
      if (guest.isDestroyed()) inFullscreen.delete(guest);
      else exitHtmlFullscreen(guest);
    }
  };
  return {
    trackGuestWebContents(guest, owner) {
      if (tracked.has(guest)) return;
      tracked.add(guest);
      guest.on("enter-html-full-screen", () => inFullscreen.add(guest));
      guest.on("leave-html-full-screen", () => inFullscreen.delete(guest));
      guest.on("destroyed", () => inFullscreen.delete(guest));
      guest.on("will-navigate", (...args: unknown[]) => {
        if (!isGoatDeepLinkSchemeUrl(navigationUrl(args))) return;
        exitHtmlFullscreen(guest);
        exitWindowFullscreen(owner);
      });
    },
    exitAllFullscreen(win) {
      exitGuests();
      exitWindowFullscreen(win);
    },
  };
}
