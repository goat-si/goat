// Settings pages with a list beside a detail (Providers, Machines). UX audit R4 / R10, coordinator decision
// 2026-12-07: when the list and the detail share less than ~900 px the page drills down: the list takes the full
// width, picking a row opens the detail with a Back control, and the selection lives in settingsSearch, so the
// browser's history keeps it. Inside a detail narrower than ~520 px each label sits above its value. The layout is pure
// CSS container queries in app.css ([data-settings-list-detail]); this component carries the open state and moves
// focus when a drill-down hides the element that had it.
import type { MouseEvent, ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";

const LIST = "[data-settings-ld-list]";
const BACK = "[data-settings-ld-back]";
const PICKED = '[aria-current="page"], [aria-current="true"], [aria-pressed="true"]';

const shown = (el: Element | null): el is HTMLElement =>
  el instanceof HTMLElement && el.getClientRects().length > 0;

/** The page's list/detail container. `open`: a row was picked (or a detail view such as the catalog is open).
 * Picking a row or pressing Back hides the element that had focus when the page is drilled down; after that click the
 * next frame moves focus to Back, or back to the picked row. Side by side nothing is hidden and focus stays put. */
export function SettingsListDetail({ open, children, compact = false }: {
  readonly open: boolean;
  readonly children: ReactNode;
  /** A list/detail card inside a page (the Memory browser): drills down under ~600 px instead of ~900 px. */
  readonly compact?: boolean;
}) {
  const keepFocus = (event: MouseEvent<HTMLDivElement>) => {
    const root = event.currentTarget;
    requestAnimationFrame(() => {
      const active = document.activeElement;
      if (active !== null && active !== document.body && (!root.contains(active) || shown(active))) return;
      const target = root.dataset.settingsDetailOpen === "true"
        ? root.querySelector(BACK)
        : root.querySelector(LIST)?.querySelector(PICKED) ?? null;
      if (shown(target)) target.focus();
    });
  };
  return (
    <div
      data-settings-list-detail={compact ? "compact" : ""}
      data-settings-detail-open={open ? "true" : "false"}
      onClick={keepFocus}
      style={{ display: "flex", flex: "1 1 0%", minHeight: 0, minWidth: 0 }}
    >
      {children}
    </div>
  );
}

/** Back to the list, shown only while the page is drilled down (app.css). `list` is the list's visible name;
 * `padInline` lines the control up with a detail that pads itself (Providers) instead of its scroll column (Machines). */
export function SettingsBackToList({ list, onBack, padInline, maxWidth }: {
  readonly list: string;
  readonly onBack: () => void;
  readonly padInline?: number;
  readonly maxWidth?: number;
}) {
  const webT = useWebT();
  return (
    <div
      data-settings-ld-back-bar=""
      {...(padInline === undefined ? {} : { "data-settings-ld-pad": "" })}
      style={{
        boxSizing: "border-box",
        flexShrink: 0,
        width: "100%",
        ...(maxWidth === undefined ? {} : { maxWidth }),
        ...(padInline === undefined ? { marginBottom: 12 } : { paddingInline: padInline, paddingTop: 16 }),
      }}
    >
      <button type="button" data-settings-ld-back="" aria-label={webT("settings.listDetail.backTo", { list })} onClick={onBack}>
        <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true">
          <path d="m15 18-6-6 6-6" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <span>{list}</span>
      </button>
    </div>
  );
}
