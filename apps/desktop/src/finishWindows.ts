// A window that goes, closed or in a quit or an update, ends only when the apps in it stored what was done in them last (appPages.ts).
import type { BrowserWindow, WebContents } from "electron";
import { staysInPopups } from "./preview/leavePopups.ts";

/** Longer than a window waits for its apps. */
const ANSWER_MS = 4_500;

/** An update asks several times. A window that did not answer once is not waited for again right after it. */
const AGAIN_MS = 15_000;
/** macOS takes less to bring a window back from full screen. */
const FULL_SCREEN_MS = 1_500;
type AppContents = Pick<WebContents, "isDestroyed" | "executeJavaScript">;
type AppWindow = Pick<BrowserWindow, "isDestroyed" | "isVisible" | "isFullScreen" | "setFullScreen" | "hide" | "show" | "close" | "on" | "once"> & {
  readonly webContents: AppContents & Pick<WebContents, "setBackgroundThrottling" | "once">;
};
const silentSince = new WeakMap<AppContents, number>();
/** They go with GOAT, whoever shows or closes one of them meanwhile. */
const quitting = new WeakSet<AppContents>();
/** Hidden before that, a full screen window leaves an empty space behind on macOS. */
const leavingFullScreen = new WeakSet<AppWindow>();
/** Somebody showed one of these after it was closed. A quit can have put it away once more before its own look at it. */
const shownAgain = new WeakSet<AppWindow>();
/** Only being shown again keeps one of these. An update that does not come after all does not. */
const closing = new WeakSet<AppContents>();

const BEFORE_CLOSE = `(async () => {
  const waits = [];
  window.dispatchEvent(new CustomEvent("goat2:before-close", { detail: { waits } }));
  await Promise.all(waits);
})()`;

async function atMost(ms: number, done: Promise<unknown>, late?: () => void): Promise<void> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  await Promise.race([done, new Promise<void>((resolve) => { timer = setTimeout(() => { late?.(); resolve(); }, ms); })]);
  clearTimeout(timer);
}

async function finish(contents: AppContents, over?: Promise<void>): Promise<void> {
  if (contents.isDestroyed()) return;
  const answer = contents.executeJavaScript(BEFORE_CLOSE).catch(() => undefined);
  await atMost(ANSWER_MS, over ? Promise.race([answer, over]) : answer, () => silentSince.set(contents, Date.now()));
}
const isSilent = (contents: AppContents) => Date.now() - (silentSince.get(contents) ?? -Infinity) < AGAIN_MS;

/**
 * Tells the apps that nobody sees them any more, which many wait for before they store an open text field, and waits for
 * them. A window that does not answer, or has nothing to wait for, never holds an update for longer.
 */
export async function finishWindows(contents: readonly AppContents[]): Promise<void> {
  await Promise.all(contents.map((one) => (isSilent(one) ? undefined : finish(one))));
}

/** The window stays after all. */
export function goesOn(contents: AppContents): void {
  if (contents.isDestroyed() || quitting.has(contents) || closing.has(contents)) return;
  silentSince.delete(contents);
  void contents.executeJavaScript('window.dispatchEvent(new Event("goat2:shown-again"))').catch(() => undefined);
}

const ended = (win: AppWindow) => new Promise<void>((resolve) => { win.webContents.once("destroyed", () => resolve()); });

async function putAway(win: AppWindow, canComeBack: boolean): Promise<void> {
  let isHidden = false, watch: ReturnType<typeof setInterval> | undefined;
  const shown = new Promise<void>((resolve) => {
    // The system does not always say that a window is shown again, and can say it while this one still leaves full screen.
    if (canComeBack) watch = setInterval(() => {
      if (!isHidden || win.isDestroyed()) return;
      if (win.isVisible()) shownAgain.add(win);
      if (shownAgain.has(win)) resolve();
    }, 50);
  });
  // Without this the page of a window that an agent works in would go on as if it was seen.
  win.webContents.setBackgroundThrottling(true);
  const done = finish(win.webContents, Promise.race([ended(win), shown]));
  // One that was closed just before a quit can be on its way out of full screen already.
  if (win.isFullScreen() || leavingFullScreen.has(win)) {
    leavingFullScreen.add(win);
    await atMost(FULL_SCREEN_MS, new Promise<void>((resolve) => {
      win.once("leave-full-screen", () => resolve());
      win.setFullScreen(false);
    }));
    leavingFullScreen.delete(win);
  }
  if (!win.isDestroyed()) win.hide();
  isHidden = true;
  await done;
  clearInterval(watch);
}

/**
 * For a quit that nobody can stop any more, except an error. The answer then brings the windows back. Until GOAT ends, no
 * window stays on screen, whether the Dock, a link or the system shows it: what is typed there would be lost.
 */
export async function putWindowsAway(windows: () => readonly AppWindow[]): Promise<() => void> {
  const live = windows().filter((win) => !win.isDestroyed() && !win.webContents.isDestroyed());
  const seen = new Set(live.filter((win) => win.isVisible()));
  for (const win of live) quitting.add(win.webContents);
  // One that nobody sees, as a minimized one, stays as it is.
  const wait = Promise.all(live.map((win) => (isSilent(win.webContents) ? win.hide() : seen.has(win) ? putAway(win, false) : finish(win.webContents, ended(win)))));
  const watch = setInterval(() => {
    for (const win of windows()) {
      if (win.isDestroyed() || !win.isVisible() || leavingFullScreen.has(win)) continue;
      seen.add(win);
      shownAgain.add(win);
      win.hide();
    }
  }, 50);
  watch.unref();
  await wait;
  return () => {
    clearInterval(watch);
    staysInPopups();
    for (const win of new Set([...live, ...seen])) {
      if (win.isDestroyed()) continue;
      quitting.delete(win.webContents);
      if (seen.has(win)) win.show();
      goesOn(win.webContents);
    }
  };
}

/** A window that is closed is gone for the person at once, and ends when its apps are done. Shown again before that, it goes on. */
export function closeWhenStored(win: AppWindow, { hasWaited, onAway }: { readonly hasWaited: () => boolean; readonly onAway: () => void }): void {
  let state: "open" | "away" | "done" = "open";
  win.on("close", (event) => {
    // At the end of a quit a window that stayed would end the quit.
    if (state === "done" || hasWaited() || win.webContents.isDestroyed()) return;
    event.preventDefault();
    if (state === "away") return;
    state = "away";
    closing.add(win.webContents);
    shownAgain.delete(win);
    onAway();
    void putAway(win, true).then(() => {
      if (win.isDestroyed()) return;
      state = shownAgain.has(win) || win.isVisible() ? "open" : "done";
      if (state === "done") return win.close();
      closing.delete(win.webContents);
      goesOn(win.webContents);
    });
  });
}
