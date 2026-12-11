// Adapter for in-page browser find across desktop preview bridges and mounted <webview> elements.
// Prefers DesktopPreviewFindBridge methods when exposed by the desktop shell and falls back to
// Electron's native <webview> findInPage / stopFindInPage / found-in-page APIs.
import type { DesktopPreviewFindResult } from "@goat2/contracts";
import type { PreviewBridge } from "../../../components/preview/previewBridge";

interface FindableWebviewElement extends HTMLElement {
  findInPage?: (text: string, options?: { readonly forward?: boolean; readonly findNext?: boolean }) => number;
  stopFindInPage?: (action: "clearSelection" | "keepSelection" | "activateSelection") => void;
}

interface WebviewFoundInPageEvent extends Event {
  readonly result?: {
    readonly activeMatchOrdinal?: number;
    readonly matches?: number;
  };
}

function escapeAttr(value: string): string {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") return CSS.escape(value);
  return value.replaceAll("\\", "\\\\").replaceAll('"', '\\"');
}

function findWebviewElement(runtimeTabId: string): FindableWebviewElement | null {
  if (typeof document === "undefined") return null;
  return document.querySelector<FindableWebviewElement>(
    `webview[data-preview-tab="${escapeAttr(runtimeTabId)}"]`,
  );
}

/** Returns keyboard focus to the mounted browser <webview> element for this runtime tab. */
export function focusBrowserWebview(runtimeTabId: string): boolean {
  const webview = findWebviewElement(runtimeTabId);
  if (!webview || typeof webview.focus !== "function") return false;
  webview.focus();
  return true;
}

export interface BrowserFindQueryInput {
  readonly text: string;
  readonly forward: boolean;
  readonly newSession: boolean;
}

export async function runBrowserFindInPage(
  bridge: PreviewBridge | null,
  runtimeTabId: string,
  input: BrowserFindQueryInput,
): Promise<void> {
  if (input.text.length === 0) return;
  if (bridge?.findInPage) {
    await bridge.findInPage({
      tabId: runtimeTabId,
      text: input.text,
      forward: input.forward,
      newSession: input.newSession,
    });
    return;
  }
  const webview = findWebviewElement(runtimeTabId);
  if (webview && typeof webview.findInPage === "function") {
    // Electron FindInPageOptions: findNext=true begins a new find session; findNext=false steps through matches.
    webview.findInPage(input.text, { forward: input.forward, findNext: input.newSession });
  }
}

export async function stopBrowserFindInPage(
  bridge: PreviewBridge | null,
  runtimeTabId: string,
): Promise<void> {
  if (bridge?.stopFindInPage) {
    await bridge.stopFindInPage(runtimeTabId);
    return;
  }
  const webview = findWebviewElement(runtimeTabId);
  if (webview && typeof webview.stopFindInPage === "function") {
    webview.stopFindInPage("clearSelection");
  }
}

export function subscribeBrowserFindResult(
  bridge: PreviewBridge | null,
  runtimeTabId: string,
  listener: (result: DesktopPreviewFindResult) => void,
): () => void {
  const cleanups: Array<() => void> = [];
  if (bridge?.onFindResult) {
    cleanups.push(
      bridge.onFindResult((event) => {
        if (event.tabId === runtimeTabId) listener(event);
      }),
    );
  }
  const webview = findWebviewElement(runtimeTabId);
  if (webview && !bridge?.onFindResult) {
    const onFound = (event: Event) => {
      const detail = (event as WebviewFoundInPageEvent).result;
      if (!detail) return;
      listener({
        tabId: runtimeTabId,
        activeMatchOrdinal: detail.activeMatchOrdinal ?? 0,
        matches: detail.matches ?? 0,
      });
    };
    webview.addEventListener("found-in-page", onFound);
    cleanups.push(() => webview.removeEventListener("found-in-page", onFound));
  }
  return () => {
    for (const cleanup of cleanups) cleanup();
  };
}
