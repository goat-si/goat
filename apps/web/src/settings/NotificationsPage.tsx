// Settings › Notifications (P5-N): v1's notification rows (seam goat2/NotificationSettingsScreen.tsx) inside the v1
// boundary, wired to GOAT 2's notification preferences (notifications/prefs.ts).
import { useLayoutEffect, useState, useSyncExternalStore } from "react";
import { NotificationSettingsScreen, setV1Location, V1Boundary } from "@v1/surfaces";
import { useClient } from "../host/HostProvider.tsx";
import { notificationPrefs } from "../notifications/prefs.ts";

export const SETTINGS_NOTIFICATIONS_PATH = "/settings/notifications";

export function NotificationsSettingsMain() {
  const client = useClient();
  const prefs = useSyncExternalStore(notificationPrefs.subscribe, notificationPrefs.get, notificationPrefs.get);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hostSaving, setHostSaving] = useState(false);
  const [hostError, setHostError] = useState<string | null>(null);
  // The lifted settings page reads its path from the router seam (SettingsPageLead, search targets); the seam's default
  // path is Providers, which would show the Providers lead here.
  useLayoutEffect(() => {
    setV1Location({ pathname: SETTINGS_NOTIFICATIONS_PATH });
    return () => setV1Location({ pathname: "/settings/providers" });
  }, []);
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
        hostNotifications={prefs.hostNotifications}
        hostNotificationsSaving={hostSaving}
        hostNotificationsStatus={hostError}
        onHostNotificationsChange={(value) => {
          setHostSaving(true);
          setHostError(null);
          void notificationPrefs.setHostNotifications(client, value).then((message) => {
            setHostSaving(false);
            setHostError(message);
          });
        }}
      />
    </V1Boundary>
  );
}
