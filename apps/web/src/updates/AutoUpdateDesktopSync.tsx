// The host can pause desktop installs, but re-enabling updates preserves the user's install choice.
// Keep dialog and settings imports out of the rail's initial bundle.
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
