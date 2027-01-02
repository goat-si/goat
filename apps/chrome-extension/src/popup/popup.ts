import { detectBrowserFamilyAndVersion } from "../auth.ts";
import { getBrowserApi } from "../browserRuntime.ts";
import type { BridgeUiSnapshot, ControlledTabUiInfo, UiMessage } from "../protocol.ts";
import { getEl, sendUiMessage } from "../ui/bridgeUi.ts";
import { createPopupSubscription, type PopupSubscription } from "./popupSubscription.ts";
import { buildPopupView, type PopupView } from "./popupView.ts";

const BROWSER_NAMES: Readonly<Record<string, string>> = {
  arc: "Arc",
  aside: "Aside",
  brave: "Brave",
  chrome: "Chrome",
  chromium: "Chromium",
  edge: "Edge",
  firefox: "Firefox",
  opera: "Opera",
  safari: "Safari",
  vivaldi: "Vivaldi",
};

const { browserFamily } = detectBrowserFamilyAndVersion(navigator.userAgent);
const browserName = BROWSER_NAMES[browserFamily] ?? browserFamily;
/** Only Chromium has the switch, on the extension's own page. */
const hasFileAccessSwitch = browserFamily !== "firefox" && browserFamily !== "safari";

interface TabRow {
  readonly item: HTMLLIElement;
  readonly title: HTMLElement;
  readonly meta: HTMLElement;
  readonly button: HTMLButtonElement;
}

const rows = new Map<number, TabRow>();
let controlledTabs: readonly ControlledTabUiInfo[] = [];
let action: PopupView["action"] = "reconnect";
let pending = 0;
let acting = false;
let subscription: PopupSubscription | null = null;
/** What went wrong with the person's last action, until they do something else. */
let notice = "";

/** Writes only a change, so a refresh is not read out again. */
function setText(el: HTMLElement, text: string): void {
  if (el.textContent !== text) el.textContent = text;
}

function tabState(tab: ControlledTabUiInfo): string {
  if (tab.paused) return "You have control";
  if (tab.mustLookAgain) return "Handed back";
  return tab.attached ? "In use" : "Idle";
}

function createRow(tabId: number): TabRow {
  const item = document.createElement("li");
  const copy = document.createElement("div");
  const title = document.createElement("div");
  const meta = document.createElement("div");
  const button = document.createElement("button");
  item.className = "row";
  copy.className = "row-copy";
  title.className = "row-title";
  meta.className = "row-meta";
  button.className = "text-btn";
  button.type = "button";
  button.addEventListener("click", (event) => {
    const paused = controlledTabs.find((tab) => tab.tabId === tabId)?.paused === true;
    void act(event, { type: paused ? "goat.ui.hand_back_tab" : "goat.ui.take_over_tab", tabId });
  });
  copy.append(title, meta);
  item.append(copy, button);
  return { item, title, meta, button };
}

function renderTabs(list: HTMLElement): void {
  for (const [tabId, row] of rows) {
    if (controlledTabs.some((tab) => tab.tabId === tabId)) continue;
    row.item.remove();
    rows.delete(tabId);
  }
  for (const tab of controlledTabs) {
    let row = rows.get(tab.tabId);
    if (!row) {
      row = createRow(tab.tabId);
      rows.set(tab.tabId, row);
      list.append(row.item);
    }
    const name = tab.title || tab.origin;
    const label = tab.paused ? "Hand back" : "Take over";
    setText(row.title, name);
    setText(row.meta, `${tab.origin} · ${tabState(tab)}`);
    setText(row.button, label);
    row.button.setAttribute("aria-label", `${label}: ${name}`);
  }
  list.hidden = controlledTabs.length === 0;
}

function render(snapshot: BridgeUiSnapshot | null): void {
  const view = buildPopupView(snapshot, browserName);
  action = view.action;
  controlledTabs = snapshot?.controlledTabs ?? [];

  getEl("hero").dataset["connection"] = view.connection;
  setText(getEl("status-title"), view.title);
  setText(getEl("status-detail"), notice || view.detail);
  const primary = getEl<HTMLButtonElement>("primary-btn");
  setText(primary, view.actionLabel);
  primary.disabled = false;

  renderTabs(getEl("tabs-list"));
  getEl("extension-id-row").hidden = !view.needsExtensionId;
  getEl("file-access-row").hidden = !hasFileAccessSwitch || snapshot?.fileSchemeAccessAllowed !== false;
  if (snapshot) setText(getEl("profile-meta"), `${snapshot.profileLabel} · v${snapshot.extensionVersion}`);
}

/** Sends the message, then shows the state after it: an older answer must not undo a newer one. */
async function run(message?: UiMessage): Promise<BridgeUiSnapshot | null> {
  pending += 1;
  let snapshot: BridgeUiSnapshot | null;
  if (message) {
    snapshot = await sendUiMessage(message);
    notice = snapshot ? "" : "That did not work. Try again.";
    if (!snapshot) snapshot = await sendUiMessage({ type: "goat.ui.get_status" });
  } else {
    snapshot = await sendUiMessage({ type: "goat.ui.get_status" });
  }
  pending -= 1;
  if (pending === 0) {
    render(snapshot);
    subscription?.syncPauseRetry(snapshot);
  }
  return snapshot;
}

/** One action at a time, and never on the second half of a double click: the button may mean the opposite by then. */
async function act(event: MouseEvent, message: UiMessage): Promise<void> {
  if (acting || event.detail > 1) return;
  acting = true;
  try {
    await run(message);
  } finally {
    acting = false;
  }
}

function runPrimaryAction(event: MouseEvent): void {
  void act(event, action === "reconnect" ? { type: "goat.ui.reconnect" } : { type: "goat.ui.set_agent_paused", paused: action === "pause" });
}

function initPopup(): void {
  const api = getBrowserApi();
  const extensionId = api?.runtime.id ?? "";
  setText(getEl("browser-name"), browserName);
  const idField = getEl<HTMLInputElement>("extension-id");
  idField.value = extensionId;
  idField.addEventListener("focus", () => idField.select());

  getEl("primary-btn").addEventListener("click", runPrimaryAction);
  getEl("open-options-btn").addEventListener("click", () => void api?.runtime.openOptionsPage());
  getEl("file-access-btn").addEventListener("click", () => {
    void api?.tabs.create({ url: `chrome://extensions/?id=${extensionId}` });
  });

  subscription = createPopupSubscription({
    api,
    onSnapshot: (snapshot) => {
      if (pending === 0) render(snapshot);
    },
    fetchSnapshot: async () => (pending === 0 ? run() : null),
  });
  subscription.start();

  const cleanup = (): void => {
    subscription?.dispose();
  };
  window.addEventListener("pagehide", cleanup, { once: true });
  window.addEventListener("unload", cleanup, { once: true });
}

initPopup();
