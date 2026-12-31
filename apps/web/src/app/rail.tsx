// The workspace rail: its button props helpers and the destination table (labels, icons, badges, rail items).
import { type ReactNode } from "react";
import * as P from "../paper/parts.tsx";
import { RailBadge } from "../shell/RailBadge.tsx";
import { RailArtifacts } from "../artifacts/RailArtifacts.tsx";
import { ArtifactsIcon } from "../artifacts/ArtifactIcons.tsx";
import { RailMedia } from "../media-gen/RailMedia.tsx";
import { GalleryIcon } from "../media-gen/GalleryIcon.tsx";
import { type BotRowData } from "../host/store.ts";
import { useUi, type UiState, type UiStore } from "../ui-state/uiState.ts";
import { RAIL_REORDER_KEYS } from "../ui-state/workspaceRailOrder.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { cardNeedsYouCount } from "../requests/needsYouCount.ts";
import { mergeProps } from "@base-ui/react/merge-props";
import { useV1InboxSummary } from "../surfaces.shell.ts";
import { appsMark } from "../goat-apps/appsGridMark.tsx";
import type { Goat2RailDestinationId } from "../surfaces.types.ts";
import { t as webTForLocale, useWebLocale } from "../i18n/index.ts";
import { modShortcutLabel } from "../ui-state/shortcuts.ts";
import { SETTINGS_FLEET_PATH, SETTINGS_MEMORY_PATH, withPreservedScope } from "../settings/SettingsMode.tsx";

export const btn = (label: string, onClick: () => void, extra: P.El = {}): P.El => ({
  role: "button", tabIndex: 0, "aria-label": label, onClick, onKeyDown: (e) => { if (isImeComposingEvent(e)) return; if (e.key === "Enter" || e.key === " ") { e.preventDefault(); onClick(); } }, ...extra,
});

export function railTrigger(original: P.El, trigger: P.El): P.El {
  return mergeProps<"div">(trigger, { "aria-keyshortcuts": RAIL_REORDER_KEYS, role: "button", tabIndex: 0, ...original }) as P.El;
}

/** The Terminals workspace's mark (lane T2): a terminal window with a prompt, 1.75px monochrome stroke. Plain functions,
 * not components, so the entry carries no memo slots for them. */
const terminalsMark = (size: number, active = false) => (
  <svg width={size} height={size} viewBox="0 0 20 20" aria-hidden="true" fill="none" stroke={active ? "var(--fg-primary)" : "var(--fg-muted)"} strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" style={RAIL_MARK_STYLE}>
    <rect x="2.5" y="3.5" width="15" height="13" rx="2.5" />
    <path d="M6 8.25 8.5 10.5 6 12.75" />
    <path d="M10.5 12.75h3.5" />
  </svg>
);
const RAIL_MARK_STYLE = { flexShrink: 0 } as const;
/** Drawn like the Paper rail items: 30x30 with a 15px mark. */
const RAIL_ITEM_STYLE = { alignItems: "center", borderRadius: "calc(var(--radius-control) - 2px)", boxSizing: "border-box", display: "flex", flexShrink: 0, height: 30, justifyContent: "center", width: 30 } as const;
const RAIL_ITEM_ACTIVE_STYLE = { ...RAIL_ITEM_STYLE, backgroundColor: "var(--surface-row-selected)" } as const;

const RAIL_ACTIVE: P.El = { "data-active": true, "aria-current": "page" };
const RAIL_IDLE: P.El = { "data-active": false };

/** Terminals and GOAT Apps, built outside the hook so their rail items cost the entry no memo slots. */
function workspaceDestinations(uiMode: UiState["mode"], setUi: UiStore["set"], locale: ReturnType<typeof useWebLocale>) {
  const destination = (mode: "terminals" | "apps", mark: (size: number, active?: boolean) => ReactNode, marker: P.El) => {
    const active = uiMode === mode;
    const label = webTForLocale(mode === "apps" ? "nav.apps" : "nav.terminals", undefined, locale);
    const onOpen = () => setUi({ mode });
    return {
      label,
      live: true,
      icon: mark(14),
      onOpen,
      renderRailItem: (trigger: P.El) => <div key={mode} {...railTrigger(btn(label, onOpen, active ? RAIL_ACTIVE : RAIL_IDLE), trigger)} {...marker} style={active ? RAIL_ITEM_ACTIVE_STYLE : RAIL_ITEM_STYLE}>{mark(15, active)}</div>,
    };
  };
  return { terminals: destination("terminals", terminalsMark, { "data-rail-terminals": "" }), apps: destination("apps", (size, active) => appsMark(size, active ? "var(--fg-primary)" : "var(--fg-muted)"), { "data-rail-apps": "" }) };
}

/** A rail bot's badge: the open items waiting on the person in its session thread (docs/structure/71 §5, per request). */
export const railCount = (r: BotRowData) => (r.card ? cardNeedsYouCount(r.card) : r.state === "needs-you" ? 1 : 0);

/** Each rail destination's label, icon, badge and rail item; Workspace builds the rail and the More popover from it. */
export function useRailDestinationMeta({ artifactsAvailable, inbox, locale, setUi, ui }: {
  artifactsAvailable: boolean;
  inbox: ReturnType<typeof useV1InboxSummary>;
  locale: ReturnType<typeof useWebLocale>;
  setUi: ReturnType<typeof useUi>[1];
  ui: ReturnType<typeof useUi>[0];
}) {
  // Read once: the rail items depend on these two fields, so a change elsewhere in ui keeps the record.
  const uiMode = ui.mode;
  const uiSettingsPath = ui.settingsPath;
  const meta: Record<Goat2RailDestinationId, {
    label: string;
    /** The rail tooltip when it says more than the label (a shortcut, a waiting count). */
    tooltip?: string;
    live: boolean;
    badgeCount?: number;
    icon: ReactNode;
    onOpen: () => void;
    renderRailItem: (trigger: P.El) => ReactNode;
  }> = {
    decisions: {
      label: webTForLocale("nav.inbox", undefined, locale),
      ...(inbox.count > 0 ? { tooltip: webTForLocale("nav.inboxWaitingTitle", { count: inbox.count }, locale) } : {}),
      live: true,
      badgeCount: inbox.count,
      icon: (
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
          <polyline points="22 12 16 12 14 15 10 15 8 12 2 12" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      ),
      onOpen: () => setUi({ mode: "inbox" }),
      renderRailItem: (trigger) => (
        <div key="decisions" style={{ position: "relative" }} data-rail-inbox="">
          <P.RailInbox button={railTrigger(btn(
            inbox.count > 0
              ? webTForLocale("nav.inboxWaitingAria", { count: inbox.count }, locale)
              : webTForLocale("nav.inbox", undefined, locale),
            () => setUi({ mode: "inbox" }),
            {
              "data-active": uiMode === "inbox",
              ...(uiMode === "inbox" ? { "aria-current": "page" as const } : {}),
            },
          ), trigger)} />
          {inbox.count > 0 ? <RailBadge count={inbox.count} /> : null}
        </div>
      ),
    },
    usage: {
      label: webTForLocale("nav.usage", undefined, locale),
      tooltip: webTForLocale("nav.usageShortcut", { shortcut: modShortcutLabel("U") }, locale),
      live: true,
      icon: (
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M5 21v-6" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M12 21V3" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M19 21V9" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      ),
      onOpen: () => setUi({ mode: "usage" }),
      renderRailItem: (trigger) => (
        <P.RailUsage
          key="usage"
          button={railTrigger(btn(
            webTForLocale("nav.usage", undefined, locale),
            () => setUi({ mode: "usage" }),
            {
              "data-active": uiMode === "usage",
              ...(uiMode === "usage" ? { "aria-current": "page" as const } : {}),
            },
          ), trigger)}
        />
      ),
    },
    pullRequests: {
      label: webTForLocale("nav.pulls", undefined, locale),
      // Always opens: on a host without forge the Pulls screen says so (pulls.unavailableDescription). The rail shows
      // the item only while host_status.forge is on (resolveGoat2RailDestinations, v1 destinationRail.logic.ts).
      live: true,
      icon: (
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
          <circle cx="18" cy="18" r="3" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <circle cx="6" cy="6" r="3" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M13 6h3a2 2 0 0 1 2 2v7" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <line x1="6" x2="6" y1="9" y2="21" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      ),
      onOpen: () => setUi({ mode: "pulls" }),
      renderRailItem: (trigger) => (
        <P.RailPulls
          key="pullRequests"
          button={railTrigger(btn(
            webTForLocale("nav.pullRequests", undefined, locale),
            () => setUi({ mode: "pulls" }),
            {
              "data-active": uiMode === "pulls",
              ...(uiMode === "pulls" ? { "aria-current": "page" as const } : {}),
            },
          ), trigger)}
        />
      ),
    },
    memory: {
      label: webTForLocale("nav.memory", undefined, locale),
      live: true,
      icon: (
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M12 18V5" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M15 13a4.17 4.17 0 0 1-3-4 4.17 4.17 0 0 1-3 4" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M17.598 6.5A3 3 0 1 0 12 5a3 3 0 1 0-5.598 1.5" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M6 18a4 4 0 0 1-2-7.464" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M18 18a4 4 0 0 0 2-7.464" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      ),
      onOpen: () => setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_MEMORY_PATH, settingsSearch: withPreservedScope(s.settingsSearch) })),
      renderRailItem: (trigger) => (
        <P.RailMemory
          key="memory"
          button={railTrigger(btn(
            webTForLocale("nav.memory", undefined, locale),
            () => setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_MEMORY_PATH, settingsSearch: withPreservedScope(s.settingsSearch) })),
            {
              "data-active": uiMode === "settings" && uiSettingsPath === SETTINGS_MEMORY_PATH,
              ...(uiMode === "settings" && uiSettingsPath === SETTINGS_MEMORY_PATH ? { "aria-current": "page" as const } : {}),
            },
          ), trigger)}
        />
      ),
    },
    scheduled: {
      label: webTForLocale("nav.routines", undefined, locale),
      live: true,
      icon: (
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M16 14v2.2l1.6 1" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M16 2v4M8 2v4M3 10h5" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M21 7.5V6a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h3.5" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <circle cx="16" cy="16" r="6" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      ),
      onOpen: () => setUi({ mode: "routines" }),
      renderRailItem: (trigger) => (
        <P.RailRoutines
          key="scheduled"
          button={railTrigger(btn(
            webTForLocale("nav.routines", undefined, locale),
            () => setUi({ mode: "routines" }),
            {
              "data-active": uiMode === "routines",
              ...(uiMode === "routines" ? { "aria-current": "page" as const } : {}),
            },
          ), trigger)}
        />
      ),
    },
    fleet: {
      label: webTForLocale("nav.fleet", undefined, locale),
      live: true,
      icon: (
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
          <rect x="2" y="3" width="20" height="8" rx="2" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <rect x="2" y="13" width="20" height="8" rx="2" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      ),
      onOpen: () => setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_FLEET_PATH, settingsSearch: withPreservedScope(s.settingsSearch) })),
      renderRailItem: (trigger) => (
        <P.RailMachines
          key="fleet"
          button={railTrigger(btn(
            webTForLocale("nav.fleet", undefined, locale),
            () => setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_FLEET_PATH, settingsSearch: withPreservedScope(s.settingsSearch) })),
            {
              "data-active": uiMode === "settings" && uiSettingsPath === SETTINGS_FLEET_PATH,
              ...(uiMode === "settings" && uiSettingsPath === SETTINGS_FLEET_PATH ? { "aria-current": "page" as const } : {}),
            },
          ), trigger)}
        />
      ),
    },
    artifacts: {
      label: webTForLocale("artifacts.nav", undefined, locale),
      live: artifactsAvailable,
      icon: <span style={{ color: "var(--goat2-muted)", display: "inline-flex" }}><ArtifactsIcon size={14} /></span>,
      onOpen: () => setUi({ mode: "artifacts" }),
      renderRailItem: (trigger) => (
        <RailArtifacts
          key="artifacts"
          button={railTrigger(btn(
            webTForLocale("artifacts.nav", undefined, locale),
            () => setUi({ mode: "artifacts" }),
            {
              "data-active": uiMode === "artifacts",
              ...(uiMode === "artifacts" ? { "aria-current": "page" as const } : {}),
            },
          ), trigger)}
        />
      ),
    },
    media: {
      label: webTForLocale("mediaGen.nav", undefined, locale),
      live: true,
      icon: <span style={{ color: "var(--goat2-muted)", display: "inline-flex" }}><GalleryIcon className="size-3.5" /></span>,
      onOpen: () => setUi({ mode: "media" }),
      renderRailItem: (trigger) => (
        <RailMedia
          key="media"
          button={railTrigger(btn(
            webTForLocale("mediaGen.nav", undefined, locale),
            () => setUi({ mode: "media" }),
            {
              "data-active": uiMode === "media",
              "data-rail-media": "",
              ...(uiMode === "media" ? { "aria-current": "page" as const } : {}),
            },
          ), trigger)}
        />
      ),
    },
    ...workspaceDestinations(uiMode, setUi, locale),
  };
  return meta;
}
