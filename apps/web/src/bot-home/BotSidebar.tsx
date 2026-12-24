// The bot sidebar (PRD v3 A1, A3, D3/D4): inline search (with Cmd+K palette shortcut) and icon-only New bot action,
// a bounded grid of pinned bot faces (two rows, then Show more), the bot roster and the Connect Hub at the bottom.
// Only bots are listed: no Now strip, no thread rows and no second "Needs you" list (threads that need the person
// live in Inbox and Threads). Every bot can be pinned or unpinned with a visible-on-hover, keyboard-reachable button;
// dragging and right-click stay as shortcuts, never the only way.
// A bot made with New bot gets a one-click, undoable pin offer instead of being pinned silently.
import { useId, useRef, useState, type DragEvent, type KeyboardEvent, type ReactNode } from "react";
import { useHostContext } from "../host/HostProvider.tsx";
import { ProactiveDot } from "./proactiveAttention.tsx";
import { botThreadKey } from "../host/cardSelectors.ts";
import type { BotRowData } from "../host/store.ts";
import { shortTime } from "../lib/format.ts";
import * as P from "../paper/parts.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { pin, unpin, type UiState } from "../ui-state/uiState.ts";
import { PinChromeIcon, SearchChromeIcon, WorkingPulseIcon } from "./BotChromeChips.tsx";
import { fillCopy } from "./copy.ts";
import { Face } from "./Face.tsx";
import { PINNED_GAP_PX, PINNED_TILE_MIN_PX, pinnedColumns, pinnedTiles, rosterRows } from "./pinnedBots.ts";
import { observeResize } from "../lib/observeResize.ts";
import { useBotSidebarCopy, type BotSidebarCopy } from "./sidebarCopy.ts";
import "./botHome.css";
import "./botSidebarHeader.css";
import "../motion/microMotion.css";
import { HintTooltip } from "../HintTooltip.tsx";
import { usePerceivedPerfPrewarmList } from "../hooks/usePerceivedPerfPrewarm.ts";

const DRAG_TYPE = "text/x-goat2-bot";
/** About three rows of 44 px tiles with their names and gaps. */
export const PINNED_EXPANDED_MAX_HEIGHT = 240;
const MUTED = "var(--goat2-muted, #5D5D5D)";

type SetUi = (patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => void;

export interface BotSidebarProps {
  readonly rows: readonly BotRowData[];
  readonly ui: UiState;
  readonly setUi: SetUi;
  /** The host link: an empty roster says whether bots are loading or the host is out of reach. */
  readonly connection: string;
  readonly onNewBot: () => void;
  readonly onOpenPalette: () => void;
  readonly onPrewarm?: ((target: string) => void) | undefined;
  readonly onSelectBot?: (() => void) | undefined;
  /** The Connect Hub, pinned under the roster (HostConnectHub in the app). */
  readonly connectHub: ReactNode;
  /** The main bot has a proactive update this window has not shown yet (proactiveAttention.tsx). */
  readonly proactiveUnread?: boolean | undefined;
}

function stateText(r: BotRowData, copy: BotSidebarCopy): string | null {
  return r.state === "needs-you" ? copy.statusNeedsYou : r.state === "working" ? copy.statusWorking : null;
}

/** A row's or tile's accessible name: the bot, then its state in words (WCAG 1.4.1: never the dot or motion alone). */
function botLabel(r: BotRowData, copy: BotSidebarCopy, proactive: boolean): string {
  return [r.name, stateText(r, copy), proactive ? copy.proactiveUnread : null].filter(Boolean).join(", ");
}

const isMac = () => typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);

function onActivate(handler: () => void) {
  return {
    onClick: handler,
    onKeyDown: (e: KeyboardEvent) => {
      if (isImeComposingEvent(e)) return;
      if (e.key === "Enter" || e.key === " ") { e.preventDefault(); handler(); }
    },
  };
}

function PinGlyph({ off }: { readonly off: boolean }) {
  return <PinChromeIcon off={off} size={12} />;
}

function ComposeBotIcon({ size = 15 }: { readonly size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.6} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" focusable="false" style={{ display: "block", flexShrink: 0 }}>
      <path d="M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7" />
      <path d="M18.375 2.625a2.121 2.121 0 1 1 3 3L12 15l-4 1 1-4Z" />
    </svg>
  );
}

function ClearSearchIcon({ size = 12 }: { readonly size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.8} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" focusable="false" style={{ display: "block", flexShrink: 0 }}>
      <path d="M18 6 6 18M6 6l12 12" />
    </svg>
  );
}

export function BotSidebar({ rows, ui, setUi, connection, onNewBot, onOpenPalette, onPrewarm, onSelectBot, connectHub, proactiveUnread = false }: BotSidebarProps) {
  const copy = useBotSidebarCopy();
  const { now } = useHostContext();
  const rosterTitleId = useId();
  const searchInputRef = useRef<HTMLInputElement>(null);
  /** Proactive briefings belong to this computer's main bot. */
  const hasProactive = (r: BotRowData) => proactiveUnread && r.role === "main" && !r.card?.machine;
  const sidebarPrewarm = usePerceivedPerfPrewarmList("sidebar-thread", onPrewarm);
  const [searchQuery, setSearchQuery] = useState("");
  const [pinnedOpen, setPinnedOpen] = useState(false);
  const [dragging, setDragging] = useState<string | null>(null);
  const [justPinned, setJustPinned] = useState<string | null>(null);
  // The pinned grid's width decides how many tiles fit a row, so a narrow sidebar still shows two rows before Show more.
  const [pinnedGridWidth, setPinnedGridWidth] = useState(0);
  const measurePinnedGrid = (element: HTMLDivElement | null) => {
    if (element === null) return;
    setPinnedGridWidth(element.clientWidth);
    return observeResize(element, () => setPinnedGridWidth(element.clientWidth));
  };
  const columns = pinnedColumns(pinnedGridWidth);
  const trimmedQuery = searchQuery.trim().toLowerCase();
  const isSearching = trimmedQuery.length > 0;
  const visibleRows = isSearching
    ? rows.filter((r) => r.name.toLowerCase().includes(trimmedQuery) || r.line.toLowerCase().includes(trimmedQuery))
    : rows;
  const tiles = pinnedTiles(visibleRows, ui.pinned, pinnedOpen || isSearching, columns);
  const pinnedCount = tiles.shown.length + tiles.hidden;
  const roster = rosterRows(visibleRows, ui.pinned);
  const select = (id: string) => { setUi({ mode: "bots", botId: id, panelThreadId: null }); onSelectBot?.(); };
  const isSelected = (id: string) => ui.mode === "bots" && ui.botId === id;
  const pinBot = (id: string) => setUi((s) => pin(s, id));
  const unpinBot = (id: string) => setUi((s) => unpin(s, id));

  const dragFrom = (id: string) => ({
    draggable: true,
    onDragStart: (e: DragEvent) => { e.dataTransfer.setData(DRAG_TYPE, id); e.dataTransfer.effectAllowed = "move"; setDragging(id); },
    onDragEnd: () => setDragging(null),
  });
  const dropOnTiles = (index?: number) => ({
    onDragOver: (e: DragEvent) => { if (e.dataTransfer.types.includes(DRAG_TYPE)) e.preventDefault(); },
    onDrop: (e: DragEvent) => {
      const id = e.dataTransfer.getData(DRAG_TYPE);
      if (!id) return;
      e.preventDefault(); e.stopPropagation();
      setUi((s) => pin(s, id, index));
      setDragging(null);
    },
  });
  const dropOnRoster = {
    onDragOver: (e: DragEvent) => { if (dragging && ui.pinned.includes(dragging)) e.preventDefault(); },
    onDrop: (e: DragEvent) => {
      const id = e.dataTransfer.getData(DRAG_TYPE);
      if (id && ui.pinned.includes(id)) { e.preventDefault(); unpinBot(id); }
      setDragging(null);
    },
  };

  // New bot pin offer (A3): shown until the person answers it; Pin can be undone from the confirmation.
  const offered = ui.pinSuggestion ? rows.find((r) => r.botId === ui.pinSuggestion) ?? null : null;
  const confirmed = justPinned ? rows.find((r) => r.botId === justPinned) ?? null : null;
  let pinOffer: ReactNode = null;
  if (confirmed && ui.pinned.includes(confirmed.botId)) {
    pinOffer = (
      <div role="status" data-pin-suggestion="pinned" className="bh-card bh-font" style={{ alignItems: "center", display: "flex", gap: 6, margin: "0 0 8px", padding: "6px 6px 6px 10px" }}>
        <span style={{ color: "var(--goat2-ink, #0D0D0D)", flex: "1 1 0%", fontSize: 12, lineHeight: "16px", minWidth: 0 }}>{fillCopy(copy.suggestPinned, { name: confirmed.name })}</span>
        <button type="button" className="bh-button" data-variant="outline" onClick={() => { unpinBot(confirmed.botId); setJustPinned(null); }}>{copy.undo}</button>
        <button type="button" className="bh-button" data-variant="quiet" aria-label={copy.close} onClick={() => setJustPinned(null)} style={{ padding: "4px 6px" }}>×</button>
      </div>
    );
  } else if (offered && !ui.pinned.includes(offered.botId)) {
    pinOffer = (
      <section aria-label={fillCopy(copy.suggestPinTitle, { name: offered.name })} data-pin-suggestion="offer" className="bh-card bh-font" style={{ display: "flex", flexDirection: "column", gap: 8, margin: "0 0 8px", padding: 10 }}>
        <div style={{ alignItems: "center", display: "flex", gap: 10 }}>
          <span style={{ flexShrink: 0, height: 28, width: 28 }}><Face bot={offered} size={28} /></span>
          <span style={{ display: "flex", flexDirection: "column", minWidth: 0 }}>
            <span style={{ color: "var(--goat2-ink, #0D0D0D)", fontSize: 13, fontWeight: 600, lineHeight: "16px" }}>{fillCopy(copy.suggestPinTitle, { name: offered.name })}</span>
            <span style={{ color: MUTED, fontSize: 12, lineHeight: "16px" }}>{copy.suggestPinBody}</span>
          </span>
        </div>
        <div style={{ display: "flex", gap: 6, justifyContent: "flex-end" }}>
          <button type="button" className="bh-button" data-variant="quiet" onClick={() => setUi({ pinSuggestion: null })}>{copy.suggestPinNotNow}</button>
          <button type="button" className="bh-button" data-variant="outline" data-pin-suggestion-accept="" onClick={() => { const id = offered.botId; setUi((s) => ({ ...pin(s, id), pinSuggestion: null })); setJustPinned(id); }}>
            <PinGlyph off={false} />{copy.pin}
          </button>
        </div>
      </section>
    );
  }

  const tile = (r: BotRowData, index: number) => {
    const selected = isSelected(r.botId);
    const thread = botThreadKey(r);
    return (
      <div key={r.botId} role="listitem" className="bh-tile">
        <div
          role="button"
          tabIndex={0}
          className="bh-tile-main bh-focus"
          aria-label={botLabel(r, copy, hasProactive(r))}
          {...(selected ? { "aria-current": "true" as const } : {})}
          data-tile={r.botId}
          data-selected={selected}
          data-bot-state={r.state}
          {...onActivate(() => select(r.botId))}
          {...(thread ? sidebarPrewarm.propsFor(thread, !selected) : {})}
          onContextMenu={(e) => { e.preventDefault(); unpinBot(r.botId); }}
          {...dragFrom(r.botId)}
          {...dropOnTiles(index)}
        >
          <span className="bh-tile-face"><Face bot={r} size={44} /></span>
          <span className="bh-tile-name">{r.name}</span>
        </div>
        {hasProactive(r) && r.state !== "needs-you" ? (
          <span style={{ pointerEvents: "none", position: "absolute", right: "calc(50% - 24px)", top: 6 }}>
            <ProactiveDot />
          </span>
        ) : null}
        {r.state === "needs-you" ? (
          <span role="img" aria-label={copy.needsYouDot} className="bh-dot" data-bot-needs-you-dot="" style={{ position: "absolute", right: "calc(50% - 24px)", top: 6 }} />
        ) : null}
        <button type="button" className="bh-pin-action" data-unpin={r.botId} aria-label={fillCopy(copy.unpinLabel, { name: r.name })} onClick={() => unpinBot(r.botId)}>
          <PinGlyph off />
        </button>
      </div>
    );
  };

  const row = (r: BotRowData) => {
    const selected = isSelected(r.botId);
    const thread = botThreadKey(r);
    const state = stateText(r, copy);
    const meta = r.state === "needs-you" ? (
      <HintTooltip label={state ?? undefined}>
        <span className="bh-row-meta" data-chrome-chip="bot-needs-you">
          <span role="img" aria-label={copy.needsYouDot} className="bh-dot" data-bot-needs-you-dot="" />
          <span className="bh-row-state">{state}</span>
        </span>
      </HintTooltip>
    ) : r.state === "working" ? (
      <HintTooltip label={state ?? undefined}>
        <span className="bh-row-meta" data-chrome-chip="bot-working" data-bot-status="">
          <WorkingPulseIcon size={12} />
          <span className="bh-row-state">{state}</span>
        </span>
      </HintTooltip>
    ) : (
      <span className="bh-row-meta bh-tabular">{shortTime(r.updatedAt, now())}</span>
    );
    return (
      <div key={r.botId} role="listitem" className="bh-row" data-selected={selected}>
        <div
          role="button"
          tabIndex={0}
          className="bh-row-main bh-focus"
          aria-label={botLabel(r, copy, hasProactive(r))}
          {...(selected ? { "aria-current": "true" as const } : {})}
          data-bot-row={r.botId}
          data-selected={selected}
          data-bot-state={r.state}
          {...onActivate(() => select(r.botId))}
          {...(thread ? sidebarPrewarm.propsFor(thread, !selected) : {})}
          {...dragFrom(r.botId)}
        >
          <span className="bh-row-face">
            <Face bot={r} size={36} />
            {r.state === "needs-you" || hasProactive(r) ? (
              <span aria-hidden="true" className="bh-row-face-marks" data-bot-row-face-marks="">
                {hasProactive(r) ? <ProactiveDot /> : null}
                {r.state === "needs-you" ? <span className="bh-dot" data-bot-row-face-needs-you="" /> : null}
              </span>
            ) : null}
          </span>
          <span className="bh-row-body">
            {hasProactive(r) ? (
              <span className="bh-row-title">
                <span className="bh-row-name">{r.name}</span>
                <ProactiveDot />
              </span>
            ) : (
              <span className="bh-row-name">{r.name}</span>
            )}
            <span className="bh-row-line" data-pin-label={copy.pin}><span className="bh-row-line-text">{r.line}</span></span>
            {meta}
          </span>
        </div>
        <button type="button" className="bh-pin-action" data-pin={r.botId} aria-label={fillCopy(copy.pinLabel, { name: r.name })} onClick={() => pinBot(r.botId)}>
          <PinGlyph off={false} />{copy.pin}
        </button>
      </div>
    );
  };

  const showDropSlot = pinnedCount === 0 && dragging !== null;
  return (
    <P.Sidebar>
      {/* display: contents keeps the Paper sidebar's column layout and resizing; the font reaches every child. */}
      <div {...sidebarPrewarm.containerProps} data-bot-sidebar="" className="bh-font" style={{ display: "contents" }}>
      <div className="bh-header-row" data-bot-sidebar-header="">
        <div className="bh-header-search" {...sidebarPrewarm.propsFor("\0palette")}>
          <span className="bh-header-search-icon"><SearchChromeIcon size={14} /></span>
          <input
            ref={searchInputRef}
            type="search"
            className="bh-header-search-input"
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            onKeyDown={(e) => {
              if (isImeComposingEvent(e)) return;
              if (e.key === "Escape" && searchQuery.length > 0) {
                e.preventDefault();
                setSearchQuery("");
                return;
              }
              if ((e.metaKey || e.ctrlKey) && !e.altKey && e.key.toLowerCase() === "k") {
                e.preventDefault();
                e.stopPropagation();
                onOpenPalette();
              }
            }}
            placeholder={copy.search}
            aria-label={copy.searchLabel}
            aria-keyshortcuts={isMac() ? "Meta+K" : "Control+K"}
            data-bot-sidebar-search=""
          />
          {searchQuery.length > 0 ? (
            <button
              type="button"
              className="bh-header-search-clear"
              data-bot-sidebar-search-clear=""
              aria-label={copy.close}
              onClick={() => {
                setSearchQuery("");
                searchInputRef.current?.focus();
              }}
            >
              <ClearSearchIcon size={12} />
            </button>
          ) : null}
        </div>
        <HintTooltip label={copy.newBotLabel}>
          <button
            type="button"
            className="bh-header-icon-btn"
            data-new-bot-button=""
            aria-label={copy.newBotLabel}
            onClick={onNewBot}
            {...sidebarPrewarm.propsFor("\0new-bot")}
          >
            <ComposeBotIcon size={16} />
          </button>
        </HintTooltip>
      </div>
      {pinOffer}
      {pinnedCount > 0 ? (
        <div className="bh-pinned-frame">
          <div ref={measurePinnedGrid} role="list" aria-label={copy.pinnedLabel} data-pinned-grid="" data-pinned-columns={columns} data-pinned-count={pinnedCount} {...dropOnTiles()}
            style={{ display: "flex", flexWrap: "wrap", gap: PINNED_GAP_PX, justifyContent: "center", paddingTop: 2,
              ["--bh-tile-min" as string]: PINNED_TILE_MIN_PX + "px",
              // Expanded (or listing every match while searching), the tiles scroll inside about three rows, so Show less,
              // the roster and the Connect Hub stay reachable.
              ...(pinnedOpen || isSearching ? { maxHeight: PINNED_EXPANDED_MAX_HEIGHT, overflowY: "auto" as const } : {}) }}>
            {tiles.shown.map(tile)}
          </div>
          {tiles.hidden > 0 || pinnedOpen ? (
            <button type="button" className="bh-button" data-variant="quiet" data-pinned-toggle="" aria-expanded={pinnedOpen} onClick={() => setPinnedOpen((v) => !v)} style={{ marginTop: 2, width: "100%" }}>
              {pinnedOpen ? copy.pinnedShowLess : fillCopy(copy.pinnedShowMore, { count: tiles.hidden })}
            </button>
          ) : null}
        </div>
      ) : showDropSlot ? (
        <div {...dropOnTiles()} data-pin-slot="" style={{ alignItems: "center", background: "var(--goat2-input-bg, #EDEDED)", borderRadius: "var(--radius-row)", color: "var(--goat2-faint, #8F8F8F)", display: "flex", fontSize: 12, height: 44, justifyContent: "center", margin: "2px 0 8px" }}>
          {copy.pinDropHere}
        </div>
      ) : null}
      <div {...dropOnRoster} data-bot-roster="" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, overflowY: "auto" }}>
        <h2 id={rosterTitleId} style={{ color: "var(--fg-muted)", fontSize: 12, fontWeight: 500, lineHeight: "16px", margin: 0, padding: "8px 10px 4px" }}>{copy.botsHeader}</h2>
        {rows.length === 0 ? (
          connection === "open" || connection === "connecting" ? (
            <div role="status" aria-busy="true" data-bot-roster-state="loading" style={{ padding: "6px 10px" }}>
              <span className="bh-sr-only">{copy.botsLoading}</span>
              <div data-goat-skeleton-delay="" aria-hidden="true" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                {[0, 1, 2].map((idx) => (
                  <div key={idx} style={{ alignItems: "center", display: "flex", gap: 10 }}>
                    <span className="goat2-skeleton-bar" style={{ borderRadius: 10, flexShrink: 0, height: 32, width: 32 }} />
                    <div style={{ display: "flex", flex: 1, flexDirection: "column", gap: 6, minWidth: 0 }}>
                      <span className="goat2-skeleton-bar" style={{ height: 12, width: idx === 0 ? "58%" : idx === 1 ? "46%" : "52%" }} />
                      <span className="goat2-skeleton-bar" style={{ height: 10, width: idx === 0 ? "82%" : idx === 1 ? "68%" : "74%" }} />
                    </div>
                  </div>
                ))}
              </div>
            </div>
          ) : (
            <div role="status" data-bot-roster-state="offline" style={{ color: MUTED, fontSize: 12, lineHeight: "16px", padding: "6px 10px" }}>
              {copy.botsOffline}
            </div>
          )
        ) : isSearching && visibleRows.length === 0 ? (
          <div
            data-bot-search-empty=""
            style={{ alignItems: "flex-start", color: MUTED, display: "flex", flexDirection: "column", gap: 8, fontSize: 12, lineHeight: "16px", padding: "10px 10px" }}
          >
            <span role="status">{copy.searchNoMatch}</span>
            <button
              type="button"
              className="bh-button"
              data-variant="outline"
              data-bot-search-empty-clear=""
              onClick={() => {
                setSearchQuery("");
                searchInputRef.current?.focus();
              }}
            >
              {copy.clearSearch}
            </button>
          </div>
        ) : (
          <div role="list" aria-labelledby={rosterTitleId} style={{ display: "flex", flexDirection: "column", gap: 2 }}>{roster.map(row)}</div>
        )}
      </div>
      {connectHub}
      </div>
    </P.Sidebar>
  );
}
