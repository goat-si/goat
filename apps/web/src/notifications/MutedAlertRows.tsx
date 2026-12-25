// Settings > Notifications: the bots and threads muted from the alert offer (alertBurst.ts), each with Unmute. Without a mute
// there are no rows.
import "../i18n/groups/alertBurst.ts";
import { useSyncExternalStore } from "react";
import { SettingsRow } from "../components/settings/settingsLayout";
import { Button } from "../components/ui/button";
import { useOptionalHostNow } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { uiDateTimeFormat } from "../uiDateTime.ts";
import { activeMutes, alertBursts, mutedAlertStore } from "./alertBurst.ts";

export function MutedAlertRows() {
  const t = useWebT();
  const now = useOptionalHostNow();
  const muted = useSyncExternalStore(mutedAlertStore.subscribe, mutedAlertStore.get, mutedAlertStore.get);
  return activeMutes(muted, now().getTime()).map(({ key, name, until }) => (
    <SettingsRow
      key={key}
      title={t("settings.notifications.mutedTitle")}
      description={t("settings.notifications.mutedDescription", { name, time: uiDateTimeFormat({ timeStyle: "short" }).format(until) })}
      control={<Button size="xs" variant="outline" data-muted-alert={key} aria-label={`${t("alertBurst.unmute")} ${name}`} onClick={() => alertBursts.unmute(key)}>{t("alertBurst.unmute")}</Button>}
    />
  ));
}
