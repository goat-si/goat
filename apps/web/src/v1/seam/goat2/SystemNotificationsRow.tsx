// Settings › Notifications › System notifications (N-3): what the OS allows for GOAT, read from the desktop app, and a
// button to the OS notification settings. Shown only in a desktop app that answers; re-read when the window regains focus
// (the person comes back from System Settings).
import { useState, useSyncExternalStore } from "react";
import { useWebT } from "../../../i18n/index.ts";
import {
  osNotificationDescriptionKey,
  osNotificationLabelKey,
  parseOsNotificationStatus,
  type OsNotificationStatus,
} from "../../../notifications/osNotificationStatus.ts";
import { SettingsRow } from "../../components/settings/settingsLayout";
import { Badge } from "../../components/ui/badge";
import { Button } from "../../components/ui/button";

type Read = "checking" | "failed" | OsNotificationStatus;

function desktopBridge() {
  const bridge = typeof window === "undefined" ? undefined : window.goat2Desktop;
  return bridge?.getNotificationStatus && bridge.openNotificationSettings ? bridge : null;
}

// One read shared by the mounted rows: asked when the first row mounts and whenever the window regains focus.
let current: Read = "checking";
let generation = 0;
const listeners = new Set<() => void>();
function refresh() {
  const get = desktopBridge()?.getNotificationStatus;
  if (!get) return;
  const asked = ++generation;
  const settle = (next: Read) => {
    if (asked !== generation || listeners.size === 0) return;
    current = next;
    for (const listener of listeners) listener();
  };
  void get().then(
    (raw) => settle(parseOsNotificationStatus(raw) ?? "failed"),
    () => settle("failed"),
  );
}
function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (listeners.size === 1) {
    current = "checking";
    window.addEventListener("focus", refresh);
    refresh();
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) window.removeEventListener("focus", refresh);
  };
}
const snapshot = (): Read => current;
const serverSnapshot = (): Read => "checking";

export function SystemNotificationsRow() {
  const bridge = desktopBridge();
  if (!bridge) return null;
  return <SystemNotificationsRowBody />;
}

function SystemNotificationsRowBody() {
  const t = useWebT();
  const read = useSyncExternalStore(subscribe, snapshot, serverSnapshot);
  const [openFailed, setOpenFailed] = useState(false);
  const status = typeof read === "string" ? null : read;
  const description =
    read === "checking"
      ? t("settings.notifications.os.checking")
      : read === "failed"
        ? t("settings.notifications.os.readFailed")
        : t(osNotificationDescriptionKey(read));
  const canOpen = status === null ? read === "failed" : status.canOpenSettings;
  return (
    <SettingsRow
      id="system-notifications"
      title={t("settings.notifications.os.title")}
      description={description}
      status={openFailed ? t("settings.notifications.os.openFailed") : null}
      control={
        <div
          className="flex flex-wrap items-center justify-end gap-2"
          data-os-notification-state={status?.state ?? read}
        >
          {status ? (
            <Badge variant="outline" size="sm">
              {t(osNotificationLabelKey(status))}
            </Badge>
          ) : null}
          {canOpen ? (
            <Button
              variant="outline"
              size="sm"
              onClick={() => {
                setOpenFailed(false);
                const open = desktopBridge()?.openNotificationSettings;
                if (!open) return;
                void open().then(
                  (opened) => setOpenFailed(!opened),
                  () => setOpenFailed(true),
                );
              }}
            >
              {t("settings.notifications.os.openSettings")}
            </Button>
          ) : null}
        </div>
      }
    />
  );
}
