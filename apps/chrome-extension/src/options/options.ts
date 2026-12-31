import { getBrowserApi } from "../browserRuntime.ts";
import { toErrorMessage, type BridgeUiSnapshot, type UiMessage } from "../protocol.ts";
import { getEl, sendUiMessage } from "../ui/bridgeUi.ts";

function setFeedback(text: string): void {
  getEl("status-feedback").textContent = text;
}

function render(snapshot: BridgeUiSnapshot): void {
  const profileLabel = getEl<HTMLInputElement>("profile-label-input");
  if (document.activeElement !== profileLabel) profileLabel.value = snapshot.profileLabel;
  getEl<HTMLButtonElement>("detach-all-btn").disabled = !snapshot.controlledTabs.some((tab) => tab.attached);
  getEl<HTMLInputElement>("toggle-downloads").checked = snapshot.downloadsPermissionGranted;
  getEl("downloads-row").hidden = snapshot.downloadsApiAvailable === false;
  getEl<HTMLInputElement>("toggle-notifications").checked = snapshot.notificationsPermissionGranted;

  const facts: ReadonlyArray<readonly [string, string]> = [
    ["Connection status", snapshot.status],
    ["Native host", snapshot.nativeHostName],
    ["Protocol version", String(snapshot.protocolVersion)],
    ["Extension version", snapshot.extensionVersion],
    ["Host version", snapshot.hostVersion ?? "Not connected"],
    ["Profile label", snapshot.profileLabel],
    ["Profile key", snapshot.profileKey ?? "Pending handshake"],
    ["Host epoch", snapshot.epoch ?? "None"],
    ["Attached tabs", String(snapshot.controlledTabs.filter((tab) => tab.attached).length)],
    ["File URL access", snapshot.fileSchemeAccessAllowed ? "Enabled" : "Disabled"],
    ...(snapshot.lastErrorCode
      ? ([["Last error", `${snapshot.lastErrorCode}: ${snapshot.lastErrorMessage ?? ""}`]] as const)
      : []),
  ];
  getEl("diagnostics-list").replaceChildren(
    ...facts.flatMap(([label, value]) => {
      const term = document.createElement("dt");
      const detail = document.createElement("dd");
      term.textContent = label;
      detail.textContent = value;
      return [term, detail];
    }),
  );
}

async function send(message: UiMessage): Promise<BridgeUiSnapshot | null> {
  const snapshot = await sendUiMessage(message);
  if (snapshot) render(snapshot);
  return snapshot;
}

/** Whether the permission is granted afterwards. */
async function setOptionalPermission(permission: "downloads" | "notifications", desired: boolean): Promise<boolean> {
  const api = getBrowserApi();
  if (!api) return false;
  if (desired) return api.permissions.request({ permissions: [permission] });
  return !(await api.permissions.remove({ permissions: [permission] }));
}

function initPermissionToggle(permission: "downloads" | "notifications", name: string): void {
  const toggle = getEl<HTMLInputElement>(`toggle-${permission}`);
  toggle.addEventListener("change", () => {
    const desired = toggle.checked;
    void setOptionalPermission(permission, desired)
      .then((granted) => {
        toggle.checked = granted;
        setFeedback(`${name} ${granted ? "enabled" : "disabled"}.`);
        return send({ type: "goat.ui.get_status" });
      })
      .catch((err: unknown) => {
        toggle.checked = !desired;
        setFeedback(`Could not update ${permission} permission: ${toErrorMessage(err)}`);
      });
  });
}

function initOptions(): void {
  initPermissionToggle("downloads", "Downloads guard");
  initPermissionToggle("notifications", "Notifications");

  getEl("profile-form").addEventListener("submit", (event) => {
    event.preventDefault();
    const profileLabel = getEl<HTMLInputElement>("profile-label-input").value;
    void send({ type: "goat.ui.set_profile_label", profileLabel }).then((snapshot) =>
      setFeedback(snapshot ? `Profile label saved: ${snapshot.profileLabel}` : "Could not save the profile label."),
    );
  });
  getEl("detach-all-btn").addEventListener("click", () => {
    void send({ type: "goat.ui.detach_all" }).then((snapshot) =>
      setFeedback(snapshot ? "GOAT is detached from all tabs." : "Could not detach the tabs."),
    );
  });
  getEl("diag-reconnect-btn").addEventListener("click", () => {
    setFeedback("Reconnecting to local GOAT host...");
    void send({ type: "goat.ui.reconnect" }).then((snapshot) =>
      setFeedback(snapshot ? `Status: ${snapshot.status}` : "The extension did not answer."),
    );
  });

  void send({ type: "goat.ui.get_status" });
}

initOptions();
