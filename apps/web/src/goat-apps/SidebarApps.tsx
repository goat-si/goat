import { scopedThreadKey } from "@goat2/client/scoped-refs";
import { useId, useState } from "react";
import { PlusIcon } from "../components/solar/index.tsx";
import { HintTooltip } from "../HintTooltip.tsx";
import "../i18n/groups/railMore.ts";
import { useWebT } from "../i18n/index.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { goatAppSurfaceId } from "../rightPanelContentTabs.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { APPS_PAGE } from "./appPages.ts";
import { callAppsRpc } from "./appsApi.ts";
import { AppKindIcon, RefreshGlyph } from "./GoatAppsIcons.tsx";
import { goatAppsStore, useGoatAppsState } from "./GoatAppsStore.ts";
import { openGoatAppInRightPanel, openGoatAppsHub } from "./navigation.ts";
import { SidebarPanel } from "./SidebarPanel.tsx";
import { sidebarDeclaration, sidebarItems } from "./sidebarItems.ts";
import type { InstalledGoatApp, SidebarItem } from "./types.ts";
import "../i18n/groups/goatApps.ts";
import "./sidebarApps.css";

function AppAction({ app }: { app: InstalledGoatApp }) {
  const t = useWebT();
  const [state, setState] = useState<"idle" | "busy" | "failed">("idle");
  const spec = sidebarDeclaration(app);
  const action = spec?.mode !== "micro_frame" && spec?.action;
  if (!action || !action.tool || typeof action.label !== "string" || !action.label.trim()
    || !app.manifest.mcp.tools.some(tool => tool.name === action.tool)) return null;
  const label = t("goatApps.sidebar.action", { label: action.label, name: app.manifest.name });
  return <HintTooltip label={state === "failed" ? t("rail.more.sidebar.error") : label}>
    <button type="button" className="goat-sidebar-action" aria-label={label} disabled={state === "busy"}
      aria-invalid={state === "failed"} onClick={async () => {
        setState("busy");
        const result = await callAppsRpc("call_tool", { appId: app.manifest.id, tool: action.tool, args: {} },
          json => json.ok === true || (json.ok !== false && "result" in json) ? true : undefined);
        setState(result.ok ? "idle" : "failed");
      }}>
      {action.icon === "refresh" ? <RefreshGlyph /> : action.icon === "plus" ? <PlusIcon size={14} /> : <AppKindIcon icon={action.icon} size={14} />}
    </button>
  </HintTooltip>;
}

export function SidebarApps({ threadId, dismiss, overlay }: { overlay?: boolean; threadId: string | null; dismiss?: (() => void) | undefined }) {
  const { installed, selection } = useGoatAppsState();
  const t = useWebT();
  const id = useId();
  const [expanded, setExpanded] = useState(false);
  const [all, setAll] = useState(false);
  const active = useRightPanelStore(s => {
    const panel = selectThreadRightPanelState(s.byThreadKey, rightPanelThreadRef(threadId));
    return panel.isOpen ? panel.activeSurfaceId : null;
  });
  const groups = installed.flatMap(app => {
    const spec = sidebarDeclaration(app);
    if (app.sidebarPinned !== true || !spec) return [];
    const items = spec.mode === "micro_frame" ? [] : sidebarItems(app.sidebarItems ?? spec.items) ?? [];
    return items.length || spec.mode === "micro_frame" ? [{ app, spec, items }] : [];
  });
  if (!groups.length) return null;

  function open(app: InstalledGoatApp, item: SidebarItem) {
    const { id: appId, name, ui } = app.manifest;
    const slot = item.openSlot ?? (ui?.defaultSlot === "tab" ? "tab" : "right_dock");
    goatAppsStore.selectItem(appId, slot === "tab" ? APPS_PAGE : scopedThreadKey(rightPanelThreadRef(threadId)), item);
    if (slot === "tab") {
      goatAppsStore.openTab(appId);
      openGoatAppsHub(appId);
    } else openGoatAppInRightPanel(threadId, { appId, title: name });
    if (overlay) dismiss?.();
  }

  return <section className="goat-sidebar-apps" data-sidebar-apps="">
    <button type="button" className="goat-sidebar-toggle" aria-expanded={expanded} aria-controls={expanded ? id : undefined}
      onClick={() => setExpanded(!expanded)}>
      <svg width="12" height="12" viewBox="0 0 16 16" aria-hidden="true">
        <path d={expanded ? "M4 6l4 4 4-4" : "M6 4l4 4-4 4"} fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
      {t("nav.apps")}
    </button>
    {expanded && <div id={id} className="goat-sidebar-content">
      {groups.slice(0, all ? undefined : 5).map(({ app, spec, items }) => {
        const { id: appId, name, ui } = app.manifest;
        if (spec.mode === "micro_frame") return <SidebarPanel key={JSON.stringify([appId, app.bundleId, app.source.commitSha, spec.entry])} app={app} spec={spec} />;
        return <div key={appId} role="group" aria-label={name}>
          {items.map((item, i) => {
            const current = active === goatAppSurfaceId(appId) && selection?.appId === appId && selection.item.id === item.id;
            return <div key={item.id} className="goat-sidebar-line">
              <button type="button" className="goat-sidebar-item" aria-current={current || item.active === true ? "true" : undefined}
                data-sidebar-item={item.id} onClick={() => open(app, item)}>
                <AppKindIcon icon={ui?.icon ?? "apps"} size={14} />
                <span className="goat-sidebar-copy"><span>{item.title}</span>{item.subtitle && <small>{item.subtitle}</small>}</span>
                {item.timestamp && <time>{item.timestamp}</time>}
                <span className="goat-sidebar-count">{item.dotColor && <i data-dot={item.dotColor} />}
                  {item.badgeCount ? <span>{item.badgeCount > 99 ? "99+" : item.badgeCount}</span> : null}</span>
              </button>
              {i === 0 && <AppAction app={app} />}
            </div>;
          })}
        </div>;
      })}
      {groups.length > 5 && <button type="button" className="goat-sidebar-toggle" aria-expanded={all} onClick={() => setAll(!all)}>
        {t(all ? "goatApps.sidebar.less" : "goatApps.sidebar.more")}
      </button>}
    </div>}
  </section>;
}
