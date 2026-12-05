// GOAT 2 seam (G23 Item D / Issue #5): unified left-rail `•••` popover combining:
//  1. Hidden destinations (quick-jump without forcing un-hide; shown only when >= 1 destination is hidden),
//  2. Bots on rail (filter + pin/unpin toggle; main bot clearly marked locked "Always on rail"),
//  3. Customize rail (all 7 destinations with show/hide switch, Up/Down reorder, and Reset to defaults).
// Uses ONLY semantic theme tokens (`--goat2-popover`, `--goat2-ink`, `--goat2-muted`, `--goat2-border`, etc.)
// so it adapts cleanly to Light, Dark, and High Contrast themes.
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import type { Goat2RailDestinationId } from "./railPrefs.ts";
import { isImeComposingEvent } from "../../../../ui-state/ime.ts";
import { GOAT2_POPUP_TEXT, popupRoot } from "../../../../popup/popupRoot.ts";
import { useWebT } from "../../../../i18n/index.ts";

export interface RailMoreBotEntry {
  readonly botId: string;
  readonly name: string;
  readonly line: string;
  readonly role: string;
  readonly face: ReactNode;
}

export interface RailMoreDestinationEntry {
  readonly id: Goat2RailDestinationId;
  readonly label: string;
  readonly shown: boolean;
  readonly live: boolean;
  readonly badgeCount?: number;
  readonly icon: ReactNode;
  readonly onOpen: () => void;
}

export interface RailMorePopoverProps {
  readonly bots: ReadonlyArray<RailMoreBotEntry>;
  readonly railBots: ReadonlyArray<string>;
  readonly onPinBot: (botId: string) => void;
  readonly onUnpinBot: (botId: string) => void;
  readonly destinations: ReadonlyArray<RailMoreDestinationEntry>;
  readonly onToggleDestination: (id: Goat2RailDestinationId, shown: boolean) => void;
  readonly onMoveDestination: (id: Goat2RailDestinationId, delta: -1 | 1) => void;
  readonly onResetDestinations: () => void;
  readonly isCustomized: boolean;
  readonly anchorRef?: { readonly current: HTMLElement | null } | undefined;
  readonly onClose: () => void;
}

const POPOVER_WIDTH = 300;
const VIEWPORT_MARGIN = 8;
const MAX_POPOVER_HEIGHT = 720;

interface PopoverGeometry {
  readonly left: number;
  readonly top: number;
  readonly maxHeight: number;
}

function computePopoverGeometry(anchor: HTMLElement | null): PopoverGeometry {
  if (typeof window === "undefined") {
    return { left: 50, top: 64, maxHeight: MAX_POPOVER_HEIGHT };
  }
  const viewportWidth = window.innerWidth || 1440;
  const viewportHeight = window.innerHeight || 900;
  const rect = anchor?.getBoundingClientRect();
  const rawLeft = rect && rect.width > 0 ? rect.right + 6 : 50;
  const left = Math.max(VIEWPORT_MARGIN, Math.min(viewportWidth - POPOVER_WIDTH - VIEWPORT_MARGIN, rawLeft));
  const preferredTop = rect && rect.height > 0 ? Math.max(VIEWPORT_MARGIN, rect.top - 12) : 64;
  const availableBelow = viewportHeight - preferredTop - VIEWPORT_MARGIN;
  if (availableBelow >= 320 || availableBelow >= viewportHeight - VIEWPORT_MARGIN * 2) {
    return {
      left,
      top: preferredTop,
      maxHeight: Math.max(160, Math.min(MAX_POPOVER_HEIGHT, availableBelow)),
    };
  }
  const maxHeight = Math.max(160, Math.min(MAX_POPOVER_HEIGHT, viewportHeight - VIEWPORT_MARGIN * 2));
  const top = Math.max(VIEWPORT_MARGIN, viewportHeight - maxHeight - VIEWPORT_MARGIN);
  return { left, top, maxHeight };
}

export function RailMorePopover({
  bots,
  railBots,
  onPinBot,
  onUnpinBot,
  destinations,
  onToggleDestination,
  onMoveDestination,
  onResetDestinations,
  isCustomized,
  anchorRef,
  onClose,
}: RailMorePopoverProps) {
  const [query, setQuery] = useState("");
  const t = useWebT();
  const ref = useRef<HTMLDivElement>(null);
  const [geometry, setGeometry] = useState<PopoverGeometry>(() => computePopoverGeometry(anchorRef?.current ?? null));

  useLayoutEffect(() => {
    const update = () => setGeometry(computePopoverGeometry(anchorRef?.current ?? null));
    update();
    window.addEventListener("resize", update);
    window.addEventListener("scroll", update, true);
    return () => {
      window.removeEventListener("resize", update);
      window.removeEventListener("scroll", update, true);
    };
  }, [anchorRef]);

  useEffect(() => {
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (ref.current?.contains(target)) return;
      if (anchorRef?.current?.contains(target)) return;
      onClose();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (isImeComposingEvent(event)) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        onClose();
        const trigger =
          anchorRef?.current?.querySelector<HTMLElement>('[role="button"], button') ?? anchorRef?.current;
        trigger?.focus();
      }
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [anchorRef, onClose]);

  const hiddenDestinations = destinations.filter((dest) => !dest.shown);
  const trimmed = query.trim().toLowerCase();
  const filteredBots = trimmed
    ? bots.filter((bot) => bot.name.toLowerCase().includes(trimmed) || bot.line.toLowerCase().includes(trimmed))
    : bots;

  const content = (
    <div
      ref={ref}
      role="dialog"
      aria-label={t("rail.more.dialogAria")}
      data-rail-more-popover=""
      data-rail-search=""
      style={{
        ...GOAT2_POPUP_TEXT,
        backgroundColor: "var(--goat2-popover)",
        border: "1px solid var(--goat2-border-strong)",
        borderRadius: 12,
        boxShadow: "var(--goat2-shadow-popover)",
        boxSizing: "border-box",
        color: "var(--goat2-ink)",
        display: "flex",
        flexDirection: "column",
        fontFamily: '"SF Pro", system-ui, sans-serif',
        gap: 6,
        left: geometry.left,
        maxHeight: geometry.maxHeight,
        overflowY: "auto",
        padding: 10,
        position: "fixed",
        top: geometry.top,
        width: POPOVER_WIDTH,
        zIndex: 60,
      }}
    >
      {/* Section 1: Hidden destinations (quick-jump without un-hiding) */}
      {hiddenDestinations.length > 0 ? (
        <section aria-label={t("rail.more.hiddenDestinations")} data-rail-section="hidden">
          <div
            style={{
              color: "var(--goat2-faint)",
              fontSize: 11,
              fontWeight: 600,
              letterSpacing: "0.02em",
              lineHeight: "16px",
              padding: "2px 6px 4px",
              textTransform: "uppercase",
            }}
          >
            {t("rail.more.hiddenDestinations")}
          </div>
          <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
            {hiddenDestinations.map((dest) => (
              <button
                key={dest.id}
                type="button"
                data-rail-hidden-jump={dest.id}
                aria-disabled={!dest.live ? "true" : undefined}
                onClick={() => {
                  if (!dest.live) return;
                  dest.onOpen();
                  onClose();
                }}
                style={{
                  all: "unset",
                  alignItems: "center",
                  borderRadius: 8,
                  boxSizing: "border-box",
                  color: dest.live ? "var(--goat2-ink)" : "var(--goat2-muted)",
                  cursor: dest.live ? "pointer" : "default",
                  display: "flex",
                  gap: 8,
                  height: 32,
                  paddingInline: 8,
                  width: "100%",
                }}
                onPointerEnter={(e) => {
                  if (dest.live) e.currentTarget.style.backgroundColor = "var(--goat2-surface-muted)";
                }}
                onPointerLeave={(e) => {
                  e.currentTarget.style.backgroundColor = "transparent";
                }}
              >
                <span style={{ alignItems: "center", display: "inline-flex", flexShrink: 0 }}>{dest.icon}</span>
                <span style={{ flex: 1, fontSize: 13, lineHeight: "16px", minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                  {dest.label}
                </span>
                {dest.badgeCount && dest.badgeCount > 0 ? (
                  <span
                    style={{
                      backgroundColor: "var(--goat2-ink)",
                      borderRadius: 9999,
                      color: "var(--goat2-primary-ink)",
                      fontSize: 10,
                      fontWeight: 600,
                      lineHeight: "16px",
                      minWidth: 16,
                      paddingInline: 5,
                      textAlign: "center",
                    }}
                  >
                    {dest.badgeCount}
                  </span>
                ) : !dest.live ? (
                  <span style={{ color: "var(--goat2-faint)", fontSize: 11 }}>{t("rail.more.planned")}</span>
                ) : null}
              </button>
            ))}
          </div>
          <div style={{ backgroundColor: "var(--goat2-border)", height: 1, margin: "6px 2px 2px" }} />
        </section>
      ) : null}

      {/* Section 2: Bots on rail (filter + pin/unpin; main bot locked) */}
      <section aria-label={t("rail.more.botsOnRail")} data-rail-section="bots">
        <div
          style={{
            color: "var(--goat2-faint)",
            fontSize: 11,
            fontWeight: 600,
            letterSpacing: "0.02em",
            lineHeight: "16px",
            padding: "2px 6px 6px",
            textTransform: "uppercase",
          }}
        >
          {t("rail.more.botsOnRail")}
        </div>
        <div
          style={{
            alignItems: "center",
            backgroundColor: "var(--goat2-input-bg)",
            border: "1px solid var(--goat2-border)",
            borderRadius: 8,
            boxSizing: "border-box",
            display: "flex",
            gap: 8,
            height: 32,
            marginBottom: 6,
            paddingInline: 9,
          }}
        >
          <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
            <circle cx="11.5" cy="11.5" r="9.5" fill="none" stroke="var(--goat2-muted)" strokeWidth="1.75" strokeLinecap="round" />
            <path d="M18.217 18.218L22 22" fill="none" stroke="var(--goat2-muted)" strokeWidth="1.75" strokeLinecap="round" />
          </svg>
          <input
            autoFocus
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            aria-label={t("rail.more.searchBots")}
            placeholder={t("rail.more.filterBots")}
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
        <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          {filteredBots.map((bot) => {
            const isMain = bot.role === "main";
            const onRail = isMain || railBots.includes(bot.botId);
            return (
              <button
                key={bot.botId}
                type="button"
                data-rail-option={bot.botId}
                data-bot-pinned={onRail ? "true" : "false"}
                aria-pressed={onRail}
                disabled={isMain}
                aria-label={
                  isMain
                    ? t("rail.more.botAlwaysAria", { name: bot.name })
                    : onRail
                      ? t("rail.more.unpinBotAria", { name: bot.name })
                      : t("rail.more.pinBotAria", { name: bot.name })
                }
                onClick={() => {
                  if (isMain) return;
                  if (onRail) onUnpinBot(bot.botId);
                  else onPinBot(bot.botId);
                }}
                style={{
                  all: "unset",
                  alignItems: "center",
                  borderRadius: 8,
                  boxSizing: "border-box",
                  cursor: isMain ? "default" : "pointer",
                  display: "flex",
                  gap: 10,
                  minHeight: 40,
                  padding: "4px 8px",
                  width: "100%",
                }}
                onPointerEnter={(e) => {
                  if (!isMain) e.currentTarget.style.backgroundColor = "var(--goat2-surface-muted)";
                }}
                onPointerLeave={(e) => {
                  e.currentTarget.style.backgroundColor = "transparent";
                }}
              >
                <span style={{ alignItems: "center", display: "inline-flex", flexShrink: 0 }}>{bot.face}</span>
                <span style={{ flex: 1, minWidth: 0, textAlign: "left" }}>
                  <span style={{ color: "var(--goat2-ink)", display: "block", fontSize: 13, fontWeight: 500, lineHeight: "16px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                    {bot.name}
                  </span>
                  <span style={{ color: "var(--goat2-faint)", display: "block", fontSize: 11.5, lineHeight: "15px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                    {isMain ? t("rail.more.alwaysOnRail") : bot.line}
                  </span>
                </span>
                {isMain ? (
                  <span
                    data-rail-bot-locked=""
                    title={t("rail.more.alwaysOnRail")}
                    style={{
                      alignItems: "center",
                      color: "var(--goat2-faint)",
                      display: "inline-flex",
                      flexShrink: 0,
                      gap: 4,
                      fontSize: 11,
                    }}
                  >
                    <svg width="12" height="12" viewBox="0 0 24 24" aria-hidden="true">
                      <rect x="4" y="11" width="16" height="10" rx="2" fill="none" stroke="currentColor" strokeWidth="2" />
                      <path d="M8 11V7a4 4 0 0 1 8 0v4" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
                    </svg>
                  </span>
                ) : onRail ? (
                  <span
                    style={{
                      alignItems: "center",
                      backgroundColor: "var(--goat2-surface-muted)",
                      border: "1px solid var(--goat2-border-strong)",
                      borderRadius: 6,
                      color: "var(--goat2-ink)",
                      display: "inline-flex",
                      flexShrink: 0,
                      fontSize: 11,
                      gap: 4,
                      padding: "2px 6px",
                    }}
                  >
                    <svg width="11" height="11" viewBox="0 0 24 24" aria-hidden="true">
                      <path d="M5 12l5 5L20 7" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" />
                    </svg>
                    {t("rail.more.pinned")}
                  </span>
                ) : (
                  <span
                    style={{
                      alignItems: "center",
                      color: "var(--goat2-muted)",
                      display: "inline-flex",
                      flexShrink: 0,
                      fontSize: 11,
                      gap: 3,
                      padding: "2px 6px",
                    }}
                  >
                    <svg width="11" height="11" viewBox="0 0 24 24" aria-hidden="true">
                      <path d="M12 5v14M5 12h14" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
                    </svg>
                    {t("rail.more.pin")}
                  </span>
                )}
              </button>
            );
          })}
          {filteredBots.length === 0 ? (
            <div style={{ color: "var(--goat2-faint)", fontSize: 12, padding: "6px 8px" }}>{t("rail.more.noMatchingBots")}</div>
          ) : null}
        </div>
      </section>

      <div style={{ backgroundColor: "var(--goat2-border)", height: 1, margin: "2px 2px" }} />

      {/* Section 3: Customize rail (all 7 destinations: toggle + ↑/↓ + Reset) */}
      <section aria-label={t("rail.more.customize")} data-rail-section="customize">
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
              fontSize: 11,
              fontWeight: 600,
              letterSpacing: "0.02em",
              lineHeight: "16px",
              textTransform: "uppercase",
            }}
          >
            {t("rail.more.customize")}
          </span>
          <button
            type="button"
            data-rail-reset=""
            disabled={!isCustomized}
            onClick={onResetDestinations}
            style={{
              all: "unset",
              borderRadius: 6,
              color: isCustomized ? "var(--goat2-accent-blue)" : "var(--goat2-faint)",
              cursor: isCustomized ? "pointer" : "default",
              fontSize: 11.5,
              fontWeight: 500,
              lineHeight: "16px",
              opacity: isCustomized ? 1 : 0.6,
              padding: "2px 6px",
            }}
          >
            {t("rail.more.resetDefaults")}
          </button>
        </div>
        <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          {destinations.map((dest, index) => {
            const isFirst = index === 0;
            const isLast = index === destinations.length - 1;
            return (
              <div
                key={dest.id}
                data-rail-customize-row={dest.id}
                style={{
                  alignItems: "center",
                  borderRadius: 8,
                  boxSizing: "border-box",
                  display: "flex",
                  gap: 8,
                  height: 32,
                  paddingInline: 6,
                }}
              >
                <button
                  type="button"
                  role="switch"
                  aria-checked={dest.shown}
                  aria-label={t("rail.more.showOnRailAria", { name: dest.label })}
                  data-rail-toggle={dest.id}
                  onClick={() => onToggleDestination(dest.id, !dest.shown)}
                  style={{
                    all: "unset",
                    alignItems: "center",
                    backgroundColor: dest.shown ? "var(--goat2-accent-blue)" : "var(--goat2-toggle-off)",
                    borderRadius: 9999,
                    boxSizing: "border-box",
                    cursor: "pointer",
                    display: "inline-flex",
                    flexShrink: 0,
                    height: 16,
                    justifyContent: dest.shown ? "flex-end" : "flex-start",
                    padding: 2,
                    width: 28,
                  }}
                >
                  <span
                    aria-hidden="true"
                    style={{
                      backgroundColor: "var(--goat2-primary-ink)",
                      borderRadius: 9999,
                      display: "block",
                      height: 12,
                      width: 12,
                    }}
                  />
                </button>
                <span style={{ alignItems: "center", display: "inline-flex", flexShrink: 0, opacity: dest.shown ? 1 : 0.55 }}>
                  {dest.icon}
                </span>
                <span
                  style={{
                    color: dest.shown ? "var(--goat2-ink)" : "var(--goat2-muted)",
                    flex: 1,
                    fontSize: 13,
                    lineHeight: "16px",
                    minWidth: 0,
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                >
                  {dest.label}
                </span>
                <div style={{ alignItems: "center", display: "inline-flex", flexShrink: 0, gap: 2 }}>
                  <button
                    type="button"
                    data-rail-move-up={dest.id}
                    aria-label={t("rail.more.moveUpAria", { name: dest.label })}
                    disabled={isFirst}
                    onClick={() => onMoveDestination(dest.id, -1)}
                    style={{
                      all: "unset",
                      alignItems: "center",
                      borderRadius: 6,
                      color: isFirst ? "var(--goat2-disabled-icon)" : "var(--goat2-muted)",
                      cursor: isFirst ? "default" : "pointer",
                      display: "inline-flex",
                      height: 22,
                      justifyContent: "center",
                      width: 22,
                    }}
                    onPointerEnter={(e) => {
                      if (!isFirst) e.currentTarget.style.backgroundColor = "var(--goat2-surface-muted)";
                    }}
                    onPointerLeave={(e) => {
                      e.currentTarget.style.backgroundColor = "transparent";
                    }}
                  >
                    <svg width="12" height="12" viewBox="0 0 24 24" aria-hidden="true">
                      <path d="M12 19V5M5 12l7-7 7 7" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
                    </svg>
                  </button>
                  <button
                    type="button"
                    data-rail-move-down={dest.id}
                    aria-label={t("rail.more.moveDownAria", { name: dest.label })}
                    disabled={isLast}
                    onClick={() => onMoveDestination(dest.id, 1)}
                    style={{
                      all: "unset",
                      alignItems: "center",
                      borderRadius: 6,
                      color: isLast ? "var(--goat2-disabled-icon)" : "var(--goat2-muted)",
                      cursor: isLast ? "default" : "pointer",
                      display: "inline-flex",
                      height: 22,
                      justifyContent: "center",
                      width: 22,
                    }}
                    onPointerEnter={(e) => {
                      if (!isLast) e.currentTarget.style.backgroundColor = "var(--goat2-surface-muted)";
                    }}
                    onPointerLeave={(e) => {
                      e.currentTarget.style.backgroundColor = "transparent";
                    }}
                  >
                    <svg width="12" height="12" viewBox="0 0 24 24" aria-hidden="true">
                      <path d="M12 5v14M19 12l-7 7-7-7" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
                    </svg>
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      </section>
    </div>
  );

  // Gap G33: the one popup root every popup shares (src/popup/popupRoot.ts), on its z-index scale, not a second layer on <body>.
  return typeof document !== "undefined" ? createPortal(content, popupRoot()) : content;
}
