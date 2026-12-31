import { useState } from "react";
import { HintTooltip } from "../HintTooltip.tsx";
import "../i18n/groups/railMore.ts";
import { useWebT } from "../i18n/index.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";
import { PanelLeftIcon } from "../components/solar/index.tsx";
import { sidebarDeclaration } from "./sidebarItems.ts";
import type { InstalledGoatApp } from "./types.ts";
import "./sidebarApps.css";

export function SidebarPin({ app, compact }: { app: InstalledGoatApp; compact?: boolean }) {
  const t = useWebT();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  if (!sidebarDeclaration(app)) return null;
  const pinned = app.sidebarPinned === true;
  const label = t(pinned ? "rail.more.sidebar.unpin" : "rail.more.sidebar.pin");
  const hint = failed ? t("rail.more.sidebar.error") : t("rail.more.sidebar.hint");
  return (
    <HintTooltip label={label + " — " + hint} describe>
      <button type="button" className="goat-sidebar-pin" data-rail-more-item={compact ? "" : undefined} data-sidebar-pin={app.manifest.id}
        aria-pressed={pinned} aria-label={t("rail.more.sidebar.pinName", { name: app.manifest.name })}
        aria-invalid={failed} disabled={busy} onClick={async () => {
          setBusy(true);
          const result = await goatAppsStore.configure(app.manifest.id, { method: "pin_rail", slot: "sidebar", pinned: !pinned });
          setFailed(!result.ok);
          setBusy(false);
        }}>
        <PanelLeftIcon size={14} aria-hidden="true" />
        {!compact && label}
        {failed && <span role="alert">{hint}</span>}
      </button>
    </HintTooltip>
  );
}
