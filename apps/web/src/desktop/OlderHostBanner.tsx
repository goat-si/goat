import { useSyncExternalStore } from "react";
import { desktopHostEndpoint, subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { V1Alert, V1AlertDescription } from "../surfaces.shell.ts";
import { useWebT } from "../i18n/index.ts";
import { useDesktopUpdates } from "./desktopUpdates.ts";
import { olderHostWarning } from "./olderHostWarning.ts";

const subscribe = (notify: () => void) => subscribeDesktopHostEndpoint(notify);
const getServiceVersion = () => desktopHostEndpoint()?.serviceVersion;

export function OlderHostBanner() {
  const host = useSyncExternalStore(subscribe, getServiceVersion, getServiceVersion);
  const { state } = useDesktopUpdates();
  const t = useWebT();
  const app = state?.currentVersion;
  if (!host || !app || !olderHostWarning(host, app, "service")) return null;
  return <div data-v1><V1Alert><V1AlertDescription>{t("desktop.olderHostService", { host: host.replace(/^(?:goat2-)?v/, ""), app: app.replace(/^(?:goat2-)?v/, "") })}</V1AlertDescription></V1Alert></div>;
}
