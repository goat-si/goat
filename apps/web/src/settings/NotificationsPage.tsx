// Settings › Notifications (P5-N): v1's notification rows (seam goat2/NotificationSettingsScreen.tsx) inside the v1
// boundary, wired to GOAT 2's notification preferences (notifications/prefs.ts).
import { useState, useSyncExternalStore } from "react";
import { NotificationSettingsScreen, V1Boundary } from "@v1/surfaces";
import { useClient } from "../host/HostProvider.tsx";
import { notificationPrefs } from "../notifications/prefs.ts";

export const SETTINGS_NOTIFICATIONS_PATH = "/settings/notifications";

export function NotificationsSettingsMain() {
  const client = useClient();
  const prefs = useSyncExternalStore(notificationPrefs.subscribe, notificationPrefs.get, notificationPrefs.get);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  return (
    <V1Boundary data-settings-page="notifications" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, minWidth: 0, height: "100%" }}>
      <NotificationSettingsScreen
        threadAlerts={prefs.threadAlerts}
        onThreadAlertsChange={(value) => notificationPrefs.setThreadAlerts(value)}
        botAlerts={prefs.botAlerts}
        botAlertsSaving={saving}
        botAlertsStatus={error}
        onBotAlertsChange={(value) => {
          setSaving(true);
          setError(null);
          void notificationPrefs.setBotAlerts(client, value).then((message) => {
            setSaving(false);
            setError(message);
          });
        }}
      />
    </V1Boundary>
  );
}

