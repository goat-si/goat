// Keep the trigger mounted (including keyboard focus) while the sign-in watcher loads after the first frame.
import { useState } from "react";
import { deferredSurface } from "../deferredSurface.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebT } from "../i18n/index.ts";
import { openAppConnections, useAppConnectionsState } from "./appConnectionsOpen.ts";
import { AppsIcon } from "./appsIcon.tsx";
import "./appConnectionsEntry.css";

const DeferredAttention = deferredSurface(
  () => import("./AppConnectionsButtonLive.tsx").then((m) => m.AppConnectionsButtonLive),
  // The launcher works even when the optional sign-in watcher cannot load.
  { failed: () => null },
);

export function AppConnectionsButton() {
  const t = useWebT();
  const { open } = useAppConnectionsState();
  const [attention, setAttention] = useState(false);
  const label = attention ? t("botSidebar.appConnectionsNeedsLogin") : t("botSidebar.appConnections");
  return (
    <HintTooltip label={label}>
      <button type="button" className="bh-icon-btn ac-entry" data-app-connections-open="dock"
        aria-haspopup="dialog" aria-expanded={open} aria-label={label} onClick={() => openAppConnections()}>
        <AppsIcon size={18} />
        <DeferredAttention onChange={setAttention} />
        {attention ? <span className="ac-entry-dot" data-app-needs-login="" aria-hidden="true" /> : null}
      </button>
    </HintTooltip>
  );
}
