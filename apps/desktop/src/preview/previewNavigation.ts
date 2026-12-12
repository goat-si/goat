// GOAT v1 apps/desktop/src/preview/previewNavigation.ts:1-48 @ 916b5ccc1b2, adapted: beforeNavigation is a Promise
// (Effect.timeoutOption(1_000) became a 1 s timer race); names, probe and nav-status rules unchanged.
import type { PreviewNavStatus } from "./TabLife.ts";
import { stripPreviewUrlUserinfo } from "./previewUrl.ts";

const PROBE_TIMEOUT_MS = 1_000;

export const makeNavigationProbe = (debuggee: Pick<Electron.Debugger, "sendCommand">) => {
  let dialog = false;
  let attached = true;
  return {
    close() {
      attached = false;
    },
    observe(method: string) {
      if (method === "Page.javascriptDialogOpening") dialog = true;
      if (method === "Page.javascriptDialogClosed") dialog = false;
    },
    /**
     * v1 PreviewManager.leaveBusyPage: a page that does not answer within 1 s has its script terminated. mayAct
     * (P3-S): false once the caller's deadline has passed, and then the page is left alone.
     */
    async beforeNavigation(isCurrent: () => boolean, mayAct: () => boolean = () => true): Promise<void> {
      if (!attached || dialog || !isCurrent()) return;
      let timer: ReturnType<typeof setTimeout> | undefined;
      const answered = await Promise.race([
        (async () => {
          try {
            await debuggee.sendCommand("Runtime.evaluate", { expression: "0" });
          } catch {
            // A protocol error answers the probe as promptly as a result.
          }
          return true;
        })(),
        new Promise<false>((resolve) => {
          timer = setTimeout(() => resolve(false), PROBE_TIMEOUT_MS);
        }),
      ]);
      if (timer !== undefined) clearTimeout(timer);
      if (!answered && attached && !dialog && isCurrent() && mayAct()) {
        const terminate = async () => debuggee.sendCommand("Runtime.terminateExecution");
        void terminate().catch(() => undefined);
      }
    },
  };
};

export const needsNavigationProbe = (operation: string) =>
  operation === "goBack" ||
  operation === "goForward" ||
  operation === "refresh" ||
  operation === "hardReload";

export const computeNavStatus = (wc: Electron.WebContents): PreviewNavStatus => {
  const url = stripPreviewUrlUserinfo(wc.getURL());
  const title = wc.getTitle();
  if (url === "" || url === "about:blank") return { kind: "Idle" };
  // isLoading() includes late iframes whose completion may never clear the tab's loading bar.
  if (wc.isLoadingMainFrame()) return { kind: "Loading", url, title };
  return { kind: "Success", url, title };
};
