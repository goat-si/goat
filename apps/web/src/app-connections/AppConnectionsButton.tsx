// The two ways into App Connections from Bot Home: the icon beside New bot and the button in the bottom dock. Both open
// the same dialog and both carry the same mark when an app the person had connected needs a new sign-in.
import { HintTooltip } from "../HintTooltip.tsx";
import { useHostSelector } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import "../i18n/groups/appConnections.ts";
import { appEntries, needsLoginAgain } from "./appConnectionsModel.ts";
import { openAppConnections, useAppConnectionsData, useAppConnectionsState } from "./appConnectionsStore.ts";
import { AppsIcon } from "./icons.tsx";
import "./appConnections.css";

export function AppConnectionsButton({ place }: { readonly place: "header" | "dock" }) {
  const t = useWebT();
  const live = useHostSelector((s) => s.connection === "open", Object.is);
  const { open, flows } = useAppConnectionsState();
  const { connectors, oauth } = useAppConnectionsData(live);
  const attention = needsLoginAgain(appEntries(connectors.data, oauth.connections, flows));
  const label = t("appConnections.title");
  const button = (
    <button type="button" className={place === "header" ? "bh-icon-btn ac-entry" : "ac-entry ac-entry-dock"} data-app-connections-open={place}
      aria-haspopup="dialog" aria-expanded={open} aria-label={attention ? t("appConnections.entryNeedsLogin") : label} onClick={() => openAppConnections()}>
      <AppsIcon size={place === "header" ? 16 : 18} />
      {attention ? <span className="ac-entry-dot" data-app-needs-login="" aria-hidden="true" /> : null}
    </button>
  );
  return <HintTooltip label={attention ? t("appConnections.entryNeedsLogin") : label}>{button}</HintTooltip>;
}
