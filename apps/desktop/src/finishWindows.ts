// Before GOAT quits, its windows let the apps store what was done in them last (appPages.ts).
import type { WebContents } from "electron";

/** Longer than a window waits for its apps. */
const ANSWER_MS = 4_500;

/** An update asks several times. A window that did not answer once is not waited for again right after it. */
const AGAIN_MS = 15_000;
type AppWindow = Pick<WebContents, "isDestroyed" | "executeJavaScript">;
const silentSince = new WeakMap<AppWindow, number>();

const SCRIPT = `(async () => {
  const waits = [];
  window.dispatchEvent(new CustomEvent("goat2:before-quit", { detail: { waits } }));
  await Promise.all(waits);
})()`;

async function finish(contents: AppWindow): Promise<void> {
  if (contents.isDestroyed() || Date.now() - (silentSince.get(contents) ?? -Infinity) < AGAIN_MS) return;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise<void>((resolve) => { timer = setTimeout(() => { silentSince.set(contents, Date.now()); resolve(); }, ANSWER_MS); });
  await Promise.race([contents.executeJavaScript(SCRIPT).catch(() => undefined), late]);
  clearTimeout(timer);
}

/** A window that does not answer, or has nothing to wait for, never holds the quit for longer. */
export async function finishWindows(contents: readonly AppWindow[]): Promise<void> {
  await Promise.all(contents.map(finish));
}
