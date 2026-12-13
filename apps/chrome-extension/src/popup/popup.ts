import { getBrowserApi } from "../browserRuntime.ts";
import { isRecord, type BridgeConnectionStatus, type BridgeUiSnapshot, type UiMessage } from "../protocol.ts";

const STATUS_LABELS: Readonly<Record<BridgeConnectionStatus, string>> = {
  off: "Off",
  connecting: "Connecting",
  on: "Connected",
  paused: "Paused",
  error: "Error",
};

function requireElement<T extends HTMLElement>(id: string): T | null {
  const el = document.getElementById(id);
  return el ? (el as T) : null;
}

async function sendUiMessage(message: UiMessage): Promise<BridgeUiSnapshot | null> {
  const api = getBrowserApi();
  if (!api) return null;
  const raw: unknown = await api.runtime.sendMessage(message);
  if (isRecord(raw) && raw["ok"] === true && isRecord(raw["data"])) {
    return raw["data"] as unknown as BridgeUiSnapshot;
  }
  return null;
}

function renderSnapshot(snapshot: BridgeUiSnapshot): void {
  const statusBadge = requireElement<HTMLElement>("status-badge");
  const statusText = requireElement<HTMLElement>("status-text");
  const alertBox = requireElement<HTMLElement>("alert-box");
  const alertText = requireElement<HTMLElement>("alert-text");
  const profileInput = requireElement<HTMLInputElement>("profile-label-input");
  const tabsCount = requireElement<HTMLElement>("tabs-count");
  const tabsEmpty = requireElement<HTMLElement>("tabs-empty");
  const tabsList = requireElement<HTMLUListElement>("tabs-list");
  const detachAllBtn = requireElement<HTMLButtonElement>("detach-all-btn");
  const hostMeta = requireElement<HTMLElement>("host-meta");

  if (statusBadge && statusText) {
    statusBadge.dataset["status"] = snapshot.status;
    statusText.textContent = STATUS_LABELS[snapshot.status];
  }

  if (alertBox && alertText) {
    if (snapshot.status === "error" || snapshot.status === "off") {
      alertBox.hidden = false;
      alertText.textContent =
        snapshot.lastErrorMessage ??
        "Not connected to local GOAT host. Start GOAT desktop or CLI and reconnect.";
    } else {
      alertBox.hidden = true;
      alertText.textContent = "";
    }
  }

  if (profileInput && document.activeElement !== profileInput) {
    profileInput.value = snapshot.profileLabel;
  }

  if (hostMeta) {
    hostMeta.textContent = snapshot.profileKey
      ? `${snapshot.profileKey} · v${snapshot.extensionVersion}`
      : `Profile ${snapshot.instanceIdShort} · v${snapshot.extensionVersion}`;
  }

  const tabs = snapshot.controlledTabs;
  if (tabsCount) {
    tabsCount.textContent = String(tabs.length);
  }

  const hasAttached = tabs.some((t) => t.attached);
  if (detachAllBtn) {
    detachAllBtn.disabled = !hasAttached;
  }

  if (tabsEmpty && tabsList) {
    tabsList.replaceChildren();
    if (tabs.length === 0) {
      tabsEmpty.hidden = false;
      tabsList.hidden = true;
    } else {
      tabsEmpty.hidden = true;
      tabsList.hidden = false;
      for (const tab of tabs) {
        const li = document.createElement("li");
        li.className = "tab-row";

        const info = document.createElement("div");
        info.className = "tab-info";

        const title = document.createElement("div");
        title.className = "tab-title";
        title.textContent = tab.title || tab.origin;

        const meta = document.createElement("div");
        meta.className = "tab-meta";
        const stateLabel = tab.paused
          ? "Paused (You)"
          : tab.mustLookAgain
            ? "Resumed · awaiting observe"
            : tab.attached
              ? "Attached"
              : "Idle";
        meta.textContent = `${tab.origin} · ${stateLabel}`;

        info.appendChild(title);
        info.appendChild(meta);

        const actionBtn = document.createElement("button");
        actionBtn.type = "button";
        actionBtn.className = "btn btn-secondary btn-compact";
        if (tab.paused) {
          actionBtn.textContent = "Hand back";
          actionBtn.addEventListener("click", () => {
            void sendUiMessage({ type: "goat.ui.hand_back_tab", tabId: tab.tabId }).then((next) => {
              if (next) renderSnapshot(next);
            });
          });
        } else {
          actionBtn.textContent = "Take over";
          actionBtn.addEventListener("click", () => {
            void sendUiMessage({ type: "goat.ui.take_over_tab", tabId: tab.tabId }).then((next) => {
              if (next) renderSnapshot(next);
            });
          });
        }

        li.appendChild(info);
        li.appendChild(actionBtn);
        tabsList.appendChild(li);
      }
    }
  }
}

function initPopup(): void {
  const optionsBtn = requireElement<HTMLButtonElement>("open-options-btn");
  optionsBtn?.addEventListener("click", () => {
    const api = getBrowserApi();
    if (api) void api.runtime.openOptionsPage();
  });

  const reconnectBtn = requireElement<HTMLButtonElement>("reconnect-btn");
  reconnectBtn?.addEventListener("click", () => {
    void sendUiMessage({ type: "goat.ui.reconnect" }).then((next) => {
      if (next) renderSnapshot(next);
    });
  });

  const detachAllBtn = requireElement<HTMLButtonElement>("detach-all-btn");
  detachAllBtn?.addEventListener("click", () => {
    void sendUiMessage({ type: "goat.ui.detach_all" }).then((next) => {
      if (next) renderSnapshot(next);
    });
  });

  const profileForm = requireElement<HTMLFormElement>("profile-form");
  const profileInput = requireElement<HTMLInputElement>("profile-label-input");
  profileForm?.addEventListener("submit", (event) => {
    event.preventDefault();
    const label = profileInput?.value ?? "";
    void sendUiMessage({ type: "goat.ui.set_profile_label", profileLabel: label }).then((next) => {
      if (next) renderSnapshot(next);
    });
  });

  void sendUiMessage({ type: "goat.ui.get_status" }).then((snapshot) => {
    if (snapshot) renderSnapshot(snapshot);
  });
}

if (typeof document !== "undefined") {
  initPopup();
}
