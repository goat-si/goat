// The browser tab a CAPTCHA handoff is about, and how this window shows it.
import { ThreadId } from "@goat2/contracts";
import type { MachineRef } from "@goat2/contracts-rs";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { extractRuntimeTabId, threadKeyParts } from "@goat2/client";
import { readGoat2PreviewBridge } from "../components/preview/previewBridge.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { readGoat2ThreadBrowser } from "../previewStateStore.ts";
import { openPanelTab } from "../rightPanel/openPanelTab.ts";
import type { Goat2DockHandoffEntry } from "./requests.ts";

/** Ids of tabs in the person's own Chrome: a number, or chrome, a profile and a number. */
const OWN_CHROME_TAB = /^(?:chrome:.*)?\d+$/;

export type CaptchaTab =
  /** This window draws the tab (panel), or a picture of it from the host (live). */
  | { readonly place: "panel" | "live"; readonly threadId: string; readonly tabId: string }
  /** In the person's Chrome, on another machine, or in a browser this window cannot show. */
  | { readonly place: "chrome" | "machine" | "hidden" };

const panelRef = (threadId: string) => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));

export function captchaTab(entry: Goat2DockHandoffEntry, thread: string, machine: MachineRef | undefined): CaptchaTab {
  // The host takes Done only from its own window and its own phones.
  if (machine) return { place: "machine" };
  const target = entry.handoff.target;
  if (!("tabId" in target) || typeof target.tabId !== "string") return { place: "hidden" };
  if (OWN_CHROME_TAB.test(target.tabId)) return { place: "chrome" };
  const threadId = threadKeyParts(thread)?.threadId ?? thread;
  // The host finds the picture of a tab by its whole id.
  if (readGoat2PreviewBridge() === null) return { place: "live", threadId, tabId: target.tabId };
  const tabId = extractRuntimeTabId(target.tabId) ?? target.tabId;
  return readGoat2ThreadBrowser(panelRef(threadId)).tabs[tabId] ? { place: "panel", threadId, tabId } : { place: "hidden" };
}

/**
 * Shows the tab as it is. Nothing loads again, because that would replace the CAPTCHA. The person gets no lasting hold on the
 * tab: the desktop app returns such a tab to the agent only when the agent claims it, and until then the host refuses Done.
 */
export function showCaptchaTab({ threadId, tabId }: { readonly threadId: string; readonly tabId: string }): void {
  const ref = panelRef(threadId);
  openPanelTab(ref, (store) => store.openBrowser(ref, tabId));
}
