// The browser tab a CAPTCHA handoff is about: how this window shows it, and who has it. The host takes Done only after the
// person gave the tab back.
import { ThreadId } from "@goat2/contracts";
import type { MachineRef } from "@goat2/contracts-rs";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { extractRuntimeTabId, threadKey, threadKeyParts } from "@goat2/client";
import {
  clearDesktopExplicitHumanTakeover,
  noteExplicitBrowserTakeover,
  setDesktopExplicitHumanTakeover,
} from "../browser/personHold.ts";
import { goat2RuntimeTabId } from "../browser/browserRuntimeTabId.ts";
import { readGoat2PreviewBridge } from "../components/preview/previewBridge.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { readGoat2ThreadBrowser } from "../previewStateStore.ts";
import { openPanelTab } from "../rightPanel/openPanelTab.ts";
import type { Goat2DockHandoffEntry } from "./requests.ts";

/** Ids of tabs in the person's own Chrome: a number, or chrome, a profile and a number. */
const OWN_CHROME_TAB = /^(?:chrome:.*)?\d+$/;

export interface CaptchaTab {
  /** The thread as its own host names it. */
  readonly threadId: string;
  readonly machine: MachineRef | undefined;
  readonly tabId: string;
  /** panel: a tab this window draws. live: a picture of the tab from its host. chrome: only in the person's Chrome. */
  readonly place: "panel" | "live" | "chrome";
}

const panelRef = (threadId: string, machine: MachineRef | undefined) =>
  scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(machine ? threadKey(threadId, machine) : threadId));

/** Null when this window has no such tab to show. */
export function captchaTab(entry: Goat2DockHandoffEntry, thread: string, machine: MachineRef | undefined): CaptchaTab | null {
  const target = entry.handoff.target;
  if (!("tabId" in target) || typeof target.tabId !== "string") return null;
  const threadId = threadKeyParts(thread)?.threadId ?? thread;
  const tabId = extractRuntimeTabId(target.tabId) ?? target.tabId;
  const tab = { threadId, machine, tabId };
  if (OWN_CHROME_TAB.test(tabId)) return { ...tab, place: "chrome" };
  if (machine || readGoat2PreviewBridge() === null) return { ...tab, place: "live" };
  return readGoat2ThreadBrowser(panelRef(threadId, machine)).tabs[tabId] ? { ...tab, place: "panel" } : null;
}

const runtimeIdOf = ({ threadId, machine, tabId }: CaptchaTab): string => {
  const ref = panelRef(threadId, machine);
  return readGoat2ThreadBrowser(ref).tabs[tabId]?.runtimeTabId ?? goat2RuntimeTabId(ref, tabId);
};

/** Shows the tab as it is. Nothing loads again, because that would replace the CAPTCHA. */
export async function showCaptchaTab(tab: CaptchaTab): Promise<void> {
  const ref = panelRef(tab.threadId, tab.machine);
  openPanelTab(ref, (store) => store.openBrowser(ref, tab.tabId));
  if (tab.place !== "panel") return;
  const runtimeTabId = runtimeIdOf(tab);
  noteExplicitBrowserTakeover(tab.threadId, runtimeTabId, true);
  await setDesktopExplicitHumanTakeover(runtimeTabId, true);
}

export async function giveBackCaptchaTab(tab: CaptchaTab): Promise<void> {
  if (tab.place !== "panel") return;
  const runtimeTabId = runtimeIdOf(tab);
  noteExplicitBrowserTakeover(tab.threadId, runtimeTabId, false);
  await clearDesktopExplicitHumanTakeover(runtimeTabId);
}
