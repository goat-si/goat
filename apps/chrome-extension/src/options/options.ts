import { getBrowserApi } from "../browserRuntime.ts";
import { isRecord, type BridgeUiSnapshot, type UiMessage } from "../protocol.ts";

function getEl<T extends HTMLElement>(id: string): T | null {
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

function setFeedback(text: string): void {
  const feedback = getEl<HTMLElement>("status-feedback");
  if (feedback) feedback.textContent = text;
}

function renderDiagnostics(snapshot: BridgeUiSnapshot): void {
  const downloadsToggle = getEl<HTMLInputElement>("toggle-downloads");
  const notificationsToggle = getEl<HTMLInputElement>("toggle-notifications");
  const diagList = getEl<HTMLDListElement>("diagnostics-list");

  if (downloadsToggle) {
    downloadsToggle.checked = snapshot.downloadsPermissionGranted;
    const supported = snapshot.downloadsApiAvailable !== false;
    downloadsToggle.disabled = !supported;
    const row = downloadsToggle.closest(".setting-row");
    if (row instanceof HTMLElement) {
      row.hidden = !supported;
    }
  }
  if (notificationsToggle) {
    notificationsToggle.checked = snapshot.notificationsPermissionGranted;
  }

  if (diagList) {
    diagList.replaceChildren();
    const rows: ReadonlyArray<readonly [string, string]> = [
      ["Connection status", snapshot.status],
      ["Native host", snapshot.nativeHostName],
      ["Protocol version", String(snapshot.protocolVersion)],
      ["Extension version", snapshot.extensionVersion],
      ["Host version", snapshot.hostVersion ?? "Not connected"],
      ["Profile label", snapshot.profileLabel],
      ["Profile key", snapshot.profileKey ?? "Pending handshake"],
      ["Host epoch", snapshot.epoch ?? "None"],
      ["Attached tabs", String(snapshot.controlledTabs.filter((t) => t.attached).length)],
      ["File URL access", snapshot.fileSchemeAccessAllowed ? "Enabled" : "Disabled"],
      ...(snapshot.lastErrorCode
        ? ([["Last error", `${snapshot.lastErrorCode}: ${snapshot.lastErrorMessage ?? ""}`]] as const)
        : []),
    ];

    for (const [label, value] of rows) {
      const dt = document.createElement("dt");
      dt.textContent = label;
      const dd = document.createElement("dd");
      dd.textContent = value;
      diagList.appendChild(dt);
      diagList.appendChild(dd);
    }
  }
}

async function toggleOptionalPermission(
  permission: "downloads" | "notifications",
  desired: boolean,
): Promise<boolean> {
  const api = getBrowserApi();
  if (!api) return false;
  if (desired) {
    return api.permissions.request({ permissions: [permission] });
  }
  const removed = await api.permissions.remove({ permissions: [permission] });
  return !removed;
}

function initOptions(): void {
  const downloadsToggle = getEl<HTMLInputElement>("toggle-downloads");
  downloadsToggle?.addEventListener("change", () => {
    const desired = downloadsToggle.checked;
    void toggleOptionalPermission("downloads", desired)
      .then((granted) => {
        downloadsToggle.checked = granted;
        setFeedback(granted ? "Downloads guard enabled." : "Downloads guard disabled.");
        return sendUiMessage({ type: "goat.ui.get_status" });
      })
      .then((snap) => {
        if (snap) renderDiagnostics(snap);
      })
      .catch((err: unknown) => {
        downloadsToggle.checked = !desired;
        setFeedback(
          `Could not update downloads permission: ${err instanceof Error ? err.message : String(err)}`,
        );
      });
  });

  const notificationsToggle = getEl<HTMLInputElement>("toggle-notifications");
  notificationsToggle?.addEventListener("change", () => {
    const desired = notificationsToggle.checked;
    void toggleOptionalPermission("notifications", desired)
      .then((granted) => {
        notificationsToggle.checked = granted;
        setFeedback(granted ? "Notifications enabled." : "Notifications disabled.");
        return sendUiMessage({ type: "goat.ui.get_status" });
      })
      .then((snap) => {
        if (snap) renderDiagnostics(snap);
      })
      .catch((err: unknown) => {
        notificationsToggle.checked = !desired;
        setFeedback(
          `Could not update notifications permission: ${err instanceof Error ? err.message : String(err)}`,
        );
      });
  });

  const reconnectBtn = getEl<HTMLButtonElement>("diag-reconnect-btn");
  reconnectBtn?.addEventListener("click", () => {
    setFeedback("Reconnecting to local GOAT host...");
    void sendUiMessage({ type: "goat.ui.reconnect" }).then((snap) => {
      if (snap) {
        renderDiagnostics(snap);
        setFeedback(`Status: ${snap.status}`);
      }
    });
  });

  void sendUiMessage({ type: "goat.ui.get_status" }).then((snap) => {
    if (snap) renderDiagnostics(snap);
  });
}

if (typeof document !== "undefined") {
  initOptions();
}
