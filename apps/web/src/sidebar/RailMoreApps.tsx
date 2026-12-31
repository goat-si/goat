// The Apps section of the rail's More popover: filter, open and pin installed apps, or go to the Apps hub.
import { useState, type ReactNode } from "react";
import { SearchIcon } from "../components/solar/index.tsx";
import "../i18n/groups/railMore.ts";
import { useWebT } from "../i18n/index.ts";
import { RailPinBadge } from "./RailPinBadge.tsx";

export interface RailMoreAppEntry {
  readonly sidebarPin?: ReactNode;
  readonly appId: string;
  readonly name: string;
  readonly description: string;
  readonly level: 1 | 2;
  readonly defaultSlot: "right_dock" | "tab";
  readonly active: boolean;
  readonly icon: ReactNode;
}

export interface RailMoreAppsProps {
  readonly apps?: ReadonlyArray<RailMoreAppEntry> | undefined;
  readonly railApps?: ReadonlyArray<string> | undefined;
  readonly onPinApp?: ((appId: string) => void) | undefined;
  readonly onUnpinApp?: ((appId: string) => void) | undefined;
  readonly onOpenApp?: ((appId: string, slot: "right_dock" | "tab") => void) | undefined;
  readonly onBrowseApps?: (() => void) | undefined;
}

export function RailMoreApps({
  apps = [],
  railApps = [],
  onPinApp,
  onUnpinApp,
  onOpenApp,
  onBrowseApps,
  onClose,
}: RailMoreAppsProps & { readonly onClose: () => void }) {
  const t = useWebT();
  const [appQuery, setAppQuery] = useState("");
  if (!onBrowseApps) return null;
  const trimmedApp = appQuery.trim().toLowerCase();
  const filteredApps = trimmedApp
    ? apps.filter(
        (app) =>
          app.name.toLowerCase().includes(trimmedApp) ||
          app.appId.toLowerCase().includes(trimmedApp) ||
          app.description.toLowerCase().includes(trimmedApp),
      )
    : apps;

  return (
    <section aria-label={t("rail.more.appsOnRail")} data-rail-section="apps">
      <div
        style={{
          alignItems: "center",
          display: "flex",
          justifyContent: "space-between",
          padding: "2px 6px 6px",
        }}
      >
        <span
          style={{
            color: "var(--goat2-faint)",
            fontSize: 12,
            fontWeight: 600,
            letterSpacing: "0.02em",
            lineHeight: "16px",
            textTransform: "uppercase",
          }}
        >
          {t("rail.more.appsOnRail")}
        </span>
        {onBrowseApps ? (
          <button
            type="button"
            data-rail-browse-apps=""
            data-rail-more-item=""
            onClick={() => {
              onBrowseApps();
              onClose();
            }}
            style={{
              appearance: "none",
              background: "transparent",
              border: 0,
              borderRadius: "var(--radius-mark)",
              color: "var(--fg-primary, var(--goat2-ink))",
              cursor: "pointer",
              font: "inherit",
              fontSize: 12,
              fontWeight: 500,
              lineHeight: "16px",
              padding: "2px 6px",
            }}
          >
            {t("rail.more.browseAndInstallApps")}
          </button>
        ) : null}
      </div>
      {apps.length > 0 ? (
        <div
          data-rail-app-search-wrap=""
          style={{
            alignItems: "center",
            backgroundColor: "var(--goat2-input-bg)",
            border: "var(--hairline-width, 1px) solid var(--goat2-overlay-border, var(--goat2-border))",
            borderRadius: "var(--radius-control)",
            boxSizing: "border-box",
            display: "flex",
            gap: 8,
            height: 30,
            marginBottom: 6,
            paddingInline: 9,
          }}
        >
          <SearchIcon aria-hidden="true" style={{ width: 13, height: 13, flexShrink: 0, color: "var(--goat2-muted)" }} />
          <input
            value={appQuery}
            onChange={(event) => setAppQuery(event.target.value)}
            aria-label={t("rail.more.searchApps")}
            placeholder={t("rail.more.filterApps")}
            style={{
              all: "unset",
              color: "var(--goat2-ink)",
              flex: 1,
              fontSize: 13,
              lineHeight: "18px",
              minWidth: 0,
            }}
          />
        </div>
      ) : null}
      <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
        {filteredApps.map((app) => {
          const pinned = railApps.includes(app.appId);
          return (
            <RailMoreAppRow
              key={app.appId}
              app={app}
              pinned={pinned}
              onOpen={() => {
                onOpenApp?.(app.appId, app.defaultSlot);
                onClose();
              }}
              onTogglePin={() => (pinned ? onUnpinApp : onPinApp)?.(app.appId)}
            />
          );
        })}
        {filteredApps.length === 0 ? (
          <div style={{ color: "var(--goat2-faint)", fontSize: 12, padding: "6px 8px" }}>
            {apps.length === 0 ? t("rail.more.noInstalledApps") : t("rail.more.noMatchingApps")}
          </div>
        ) : null}
      </div>
    </section>
  );
}

function RailMoreAppRow({ app, pinned, onOpen, onTogglePin }: {
  readonly app: RailMoreAppEntry;
  readonly pinned: boolean;
  readonly onOpen: () => void;
  readonly onTogglePin: () => void;
}) {
  const t = useWebT();
  return (
    <div
      data-rail-app-row={app.appId}
      data-app-pinned={pinned ? "true" : "false"}
      style={{
        alignItems: "center",
        borderRadius: "var(--radius-control)",
        display: "flex",
        gap: 4,
        minHeight: 38,
        padding: "2px 4px",
      }}
    >
      <button
        type="button"
        data-rail-app-launch={app.appId}
        data-rail-more-item=""
        aria-label={t("rail.more.openAppAria", { name: app.name })}
        onClick={onOpen}
        style={{
          alignItems: "center",
          appearance: "none",
          background: "transparent",
          border: 0,
          borderRadius: "var(--radius-control)",
          color: "var(--goat2-ink)",
          cursor: "pointer",
          display: "flex",
          flex: 1,
          font: "inherit",
          gap: 8,
          minHeight: 34,
          minWidth: 0,
          padding: "4px 6px",
          textAlign: "left",
        }}
      >
        <span style={{ alignItems: "center", color: "var(--goat2-muted)", display: "inline-flex", flexShrink: 0, position: "relative" }}>
          {app.icon}
          {app.active ? (
            <span
              data-rail-app-active-dot=""
              aria-hidden="true"
              style={{
                backgroundColor: "var(--fg-primary, var(--goat2-ink))",
                borderRadius: 9999,
                bottom: -2,
                height: 4,
                position: "absolute",
                right: -2,
                width: 4,
              }}
            />
          ) : null}
        </span>
        <span style={{ flex: 1, minWidth: 0 }}>
          <span style={{ alignItems: "center", display: "flex", gap: 6 }}>
            <span style={{ fontSize: 13, fontWeight: 500, lineHeight: "16px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
              {app.name}
            </span>
            <span style={{ color: "var(--goat2-faint)", flexShrink: 0, fontSize: 12, lineHeight: "16px" }}>
              {app.level === 2 ? "L2" : "L1"}
            </span>
          </span>
          <span style={{ color: "var(--goat2-faint)", display: "block", fontSize: 12, lineHeight: "16px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
            {app.description}
          </span>
        </span>
      </button>
      {app.sidebarPin}
      <button
        type="button"
        data-rail-app-pin={app.appId}
        data-rail-more-item=""
        aria-pressed={pinned}
        aria-label={pinned ? t("rail.more.unpinAppAria", { name: app.name }) : t("rail.more.pinAppAria", { name: app.name })}
        onClick={onTogglePin}
        style={{
          appearance: "none",
          background: "transparent",
          border: 0,
          borderRadius: "var(--radius-mark)",
          cursor: "pointer",
          display: "inline-flex",
          flexShrink: 0,
          padding: 0,
        }}
      >
        <RailPinBadge pinned={pinned} pinnedLabel={t("rail.more.pinned")} pinLabel={t("rail.more.pin")} />
      </button>
    </div>
  );
}
