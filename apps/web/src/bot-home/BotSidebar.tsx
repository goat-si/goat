// The bot sidebar (PRD v3 A1, A3, D3/D4): search (Cmd+K) and New, a bounded grid of pinned bot faces (two rows, then
// Show more), the bot roster and the Connect Hub at the bottom. Only bots are listed: no Now strip, no thread rows and no
// second "Needs you" list (threads that need the person live in Inbox and Threads). Every bot can be pinned or unpinned
// with a visible-on-hover, keyboard-reachable button; dragging and right-click stay as shortcuts, never the only way.
// A bot made with New bot gets a one-click, undoable pin offer instead of being pinned silently.
import { useId, useState, type DragEvent, type KeyboardEvent, type ReactNode } from "react";
import { useHostContext } from "../host/HostProvider.tsx";
import type { BotRowData } from "../host/store.ts";
import { shortTime } from "../lib/format.ts";
import * as P from "../paper/parts.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { pin, unpin, type UiState } from "../ui-state/uiState.ts";
import { fillCopy } from "./copy.ts";
import { Face } from "./Face.tsx";
import { PINNED_COLUMNS, pinnedTiles, rosterRows } from "./pinnedBots.ts";
import { useBotSidebarCopy, type BotSidebarCopy } from "./sidebarCopy.ts";
import "./botHome.css";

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
  readonly onSelectBot?: (() => void) | undefined;
  /** The Connect Hub, pinned under the roster (HostConnectHub in the app). */
  readonly connectHub: ReactNode;
}

function stateText(r: BotRowData, copy: BotSidebarCopy): string | null {
  return r.state === "needs-you" ? copy.statusNeedsYou : r.state === "working" ? copy.statusWorking : null;
}

/** A row's or tile's accessible name: the bot, then its state in words (WCAG 1.4.1: never the dot or motion alone). */
function botLabel(r: BotRowData, copy: BotSidebarCopy): string {
  const state = stateText(r, copy);
  return state ? r.name + ", " + state : r.name;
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
  return (
    <svg width="11" height="11" viewBox="0 0 24 24" aria-hidden="true">
      <path d="M12 17v5M9 3h6l-1 6 4 4H6l4-4-1-6Z" fill="none" stroke="currentColor" strokeWidth="2" strokeLinejoin="round" strokeLinecap="round" />
      {off ? <path d="m3 3 18 18" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" /> : null}
    </svg>
  );
}

export function BotSidebar({ rows, ui, setUi, connection, onNewBot, onOpenPalette, onSelectBot, connectHub }: BotSidebarProps) {
  const copy = useBotSidebarCopy();
  const { now } = useHostContext();
  const rosterTitleId = useId();
  const [pinnedOpen, setPinnedOpen] = useState(false);
  const [dragging, setDragging] = useState<string | null>(null);
  const [justPinned, setJustPinned] = useState<string | null>(null);
  const tiles = pinnedTiles(rows, ui.pinned, pinnedOpen);
  const pinnedCount = tiles.shown.length + tiles.hidden;
  const roster = rosterRows(rows, ui.pinned);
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
    return (
      <div key={r.botId} role="listitem" className="bh-tile">
        <div
          role="button"
          tabIndex={0}
          className="bh-tile-main bh-focus"
          aria-label={botLabel(r, copy)}
          {...(selected ? { "aria-current": "true" as const } : {})}
          data-tile={r.botId}
          data-selected={selected}
          data-bot-state={r.state}
          {...onActivate(() => select(r.botId))}
          onContextMenu={(e) => { e.preventDefault(); unpinBot(r.botId); }}
          {...dragFrom(r.botId)}
          {...dropOnTiles(index)}
        >
          <span className="bh-tile-face"><Face bot={r} size={44} /></span>
          <span className="bh-tile-name">{r.name}</span>
        </div>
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
    const state = stateText(r, copy);
    const meta = r.state === "needs-you" ? (
      <span className="bh-row-meta" data-tone="strong"><span role="img" aria-label={copy.needsYouDot} className="bh-dot" data-bot-needs-you-dot="" />{state}</span>
    ) : r.state === "working" ? (
      <span className="bh-row-meta" data-tone="strong" data-bot-status="">{state}</span>
    ) : (
      <span className="bh-row-meta">{shortTime(r.updatedAt, now())}</span>
    );
    return (
      <div key={r.botId} role="listitem" className="bh-row" data-selected={selected}>
        <div
          role="button"
          tabIndex={0}
          className="bh-row-main bh-focus"
          aria-label={botLabel(r, copy)}
          {...(selected ? { "aria-current": "true" as const } : {})}
          data-bot-row={r.botId}
          data-selected={selected}
          data-bot-state={r.state}
          {...onActivate(() => select(r.botId))}
          {...dragFrom(r.botId)}
        >
          <span style={{ flexShrink: 0, height: 36, width: 36 }}><Face bot={r} size={36} /></span>
          <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
            <span className="bh-row-name">{r.name}</span>
            <span className="bh-row-line">{r.line}</span>
          </span>
          {meta}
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
      <div data-bot-sidebar="" className="bh-font" style={{ display: "contents" }}>
      <div style={{ alignItems: "center", display: "flex", gap: 6, paddingBottom: 8 }}>
        <button type="button" className="bh-search bh-focus" aria-label={copy.searchLabel} aria-keyshortcuts={isMac() ? "Meta+K" : "Control+K"} data-command-palette-trigger="" onClick={onOpenPalette}>
          <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
            <circle cx="11.5" cy="11.5" r="8.5" fill="none" stroke={MUTED} strokeWidth="1.9" />
            <path d="m18 18 4 4" fill="none" stroke={MUTED} strokeWidth="1.9" strokeLinecap="round" />
          </svg>
          <span>{copy.search}</span>
          <kbd className="bh-kbd bh-font" aria-hidden="true">{isMac() ? "⌘K" : "Ctrl K"}</kbd>
        </button>
        <button type="button" className="bh-button" data-variant="outline" data-new-bot-button="" aria-label={copy.newBotLabel} onClick={onNewBot} style={{ height: 30, padding: "0 10px" }}>
          <svg width="12" height="12" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" /></svg>
          {copy.newBot}
        </button>
      </div>
      {pinOffer}
      {pinnedCount > 0 ? (
        <div style={{ flexShrink: 0, paddingBottom: 6 }}>
          <div role="list" aria-label={copy.pinnedLabel} data-pinned-grid="" data-pinned-count={pinnedCount} {...dropOnTiles()}
            style={{ display: "grid", gap: 4, gridTemplateColumns: "repeat(" + PINNED_COLUMNS + ", minmax(0, 1fr))", paddingTop: 2,
              // Expanded, the tiles scroll inside about three rows, so Show less, the roster and the Connect Hub stay reachable.
              ...(pinnedOpen ? { maxHeight: PINNED_EXPANDED_MAX_HEIGHT, overflowY: "auto" as const } : {}) }}>
            {tiles.shown.map(tile)}
          </div>
          {tiles.hidden > 0 || pinnedOpen ? (
            <button type="button" className="bh-button" data-variant="quiet" data-pinned-toggle="" aria-expanded={pinnedOpen} onClick={() => setPinnedOpen((v) => !v)} style={{ marginTop: 2, width: "100%" }}>
              {pinnedOpen ? copy.pinnedShowLess : fillCopy(copy.pinnedShowMore, { count: tiles.hidden })}
            </button>
          ) : null}
        </div>
      ) : showDropSlot ? (
        <div {...dropOnTiles()} data-pin-slot="" style={{ alignItems: "center", background: "var(--goat2-input-bg, #EDEDED)", borderRadius: 12, color: "var(--goat2-faint, #8F8F8F)", display: "flex", fontSize: 12, height: 44, justifyContent: "center", margin: "2px 0 8px" }}>
          {copy.pinDropHere}
        </div>
      ) : null}
      <div {...dropOnRoster} data-bot-roster="" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, overflowY: "auto" }}>
        <h2 id={rosterTitleId} style={{ color: "var(--goat2-ink, #0D0D0D)", fontSize: 12, fontWeight: 500, lineHeight: "16px", margin: 0, padding: "8px 10px 4px" }}>{copy.botsHeader}</h2>
        {rows.length === 0 ? (
          <div role="status" data-bot-roster-state={connection === "open" || connection === "connecting" ? "loading" : "offline"} style={{ color: MUTED, fontSize: 12, lineHeight: "16px", padding: "6px 10px" }}>
            {connection === "open" || connection === "connecting" ? copy.botsLoading : copy.botsOffline}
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
