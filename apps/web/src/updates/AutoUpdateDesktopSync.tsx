// Keeps the desktop app's own updater under the host's automatic-update switch wherever it was
// changed (the Update dialog, `goat2 settings`, another client): while the switch is off the app's
// installs stay paused. Turning it on leaves the person's install choice (About) as it is.
// Kept separate from AutoUpdateParts.tsx so the rail trigger does not pull dialog UI or
// generalSettingsHost.ts into the first-frame entry bundle.
import { useEffect } from "react";
import { useDesktopUpdates } from "../desktop/desktopUpdates.ts";
import { useHostSettingsFeed } from "../hostSettingsFeed.ts";

export function AutoUpdateDesktopSync() {
  const host = useHostSettingsFeed({ localOnly: true });
  const desktop = useDesktopUpdates();
  const off = host.status === "live" && host.liveSettings?.automaticServerUpdates === false;
  const app = desktop.state !== null && desktop.state.enabled ? desktop.state : null;
  const needsPause = off && app !== null && app.installPolicy !== "paused";
  const { setInstallPolicy } = desktop;
  // ratchet-allow react-effect-hooks -- Synchronize the external desktop updater's install policy with the host setting.
  useEffect(() => {
    if (needsPause) void setInstallPolicy("paused");
  }, [needsPause, setInstallPolicy]);
  return null;
}
