// Bot Home's left side: the main and pinned bots, conversations, and one fixed bottom dock for the computer,
// search, App Connections and New bot. A wide window shows the list beside the chat, a narrow one shows a sheet.
// Threads never show here: those that need the person live in Inbox and Threads. Pinning has a visible button; dragging
// and right-click are shortcuts for it, never the only way. Pins are the host's (botPins.ts), so every device shows them.
// A bot made with New bot gets an undoable pin offer instead of being pinned silently.
import { useEffect, useId, useRef, useState, type DragEvent, type ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { Button } from "../components/ui/button.tsx";
import { toastManager } from "../components/ui/toast.tsx";
import { useClient, useHostContext, useHostSelector } from "../host/HostProvider.tsx";
import { botThreadKey } from "../host/cardSelectors.ts";
import type { BotRowData } from "../host/store.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { V1Boundary } from "../V1Boundary.tsx";
import { usePerceivedPerfPrewarmList } from "../hooks/usePerceivedPerfPrewarm.ts";
import * as P from "../paper/parts.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import type { UiState } from "../ui-state/uiState.ts";
import { SearchChromeIcon } from "./BotChromeChips.tsx";
import { homeItems, moreBotChats, pinnedBotIds, roomCards, roomItems, sameCards, sameChats, searchHome, SHELF_MAX, shelfRows, unreadBotIds, type HomeItem } from "./botHomeModel.ts";
import { HomeRow, ShelfTile, PinGlyph } from "./BotHomeRows.tsx";
import { pinBot, unpinBot, useMovePinsToHost } from "./botPins.ts";
import { useBotRooms } from "./botRooms.ts";
import { rememberBotChat } from "./botChatTabs.ts";
import { fillCopy } from "./copy.ts";
import { Face } from "./Face.tsx";
import { useBotSidebarCopy } from "./sidebarCopy.ts";
import { useBotManagementController, type BotManagementController } from "./BotManagementMenu.tsx";
import "./botHome.css";
import "./botSidebar.css";
import "../motion/microMotion.css";

const DRAG_TYPE = "text/x-goat2-bot";

type SetUi = (patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => void;

export interface BotSidebarProps {
  readonly rows: readonly BotRowData[];
  readonly ui: UiState;
  readonly setUi: SetUi;
  /** The host link: an empty list says whether bots are loading or the host is out of reach. */
  readonly connection: string;
  readonly onNewBot: () => void;
  readonly onOpenPalette: () => void;
  readonly onPrewarm?: ((target: string) => void) | undefined;
  readonly onSelectBot?: (() => void) | undefined;
  /** Opens a conversation several bots share: its thread, with the shared board beside it. */
  readonly onOpenRoom: (threadId: string) => void;
  /** Whose home this is and whether its computers answer (BotHomeOwner in the app). */
  readonly owner: ReactNode;
  /** The deferred App Connections launcher in the bottom dock. */
  readonly appConnections?: ReactNode;
  /** The main bot has a proactive update this window has not shown yet (proactiveAttention.tsx). */
  readonly proactiveUnread?: boolean | undefined;
  readonly botManagement?: BotManagementController;
}

const isMac = () => typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);

function rowMachineKey(row: BotRowData): string {
  return row.card?.machine?.nodeId ?? row.avatarMachineId ?? "local";
}

function PlusIcon() {
  return (
    <svg width={16} height={16} viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={1.75} strokeLinecap="round" aria-hidden="true" focusable="false">
      <path d="M8 3v10M3 8h10" />
    </svg>
  );
}

function ClearIcon() {
  return (
    <svg width={12} height={12} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" aria-hidden="true" focusable="false">
      <path d="M18 6 6 18M6 6l12 12" />
    </svg>
  );
}

export function BotSidebar({ rows, ui, setUi, connection, onNewBot, onOpenPalette, onPrewarm, onSelectBot, onOpenRoom, owner, appConnections, proactiveUnread = false, botManagement }: BotSidebarProps) {
  const copy = useBotSidebarCopy();
  const client = useClient();
  const rowsRef = useRef(rows);
  useEffect(() => {
    rowsRef.current = rows;
  }, [rows]);
  const localBotManagement = useBotManagementController({
    onOpenSettings: () => {},
    onDeleted: () => {},
    resolveCurrentBot: (botId: string, machine: MachineRef | null) => rowsRef.current.find((row) => row.botId === botId && rowMachineKey(row) === (machine?.nodeId ?? "local")) ?? null,
  });
  const managementController = botManagement ?? localBotManagement;
  const { now } = useHostContext();
  const listTitleId = useId();
  const searchInput = useRef<HTMLInputElement>(null);
  const rooms = useBotRooms(rows.length > 1);
  const chats = useHostSelector((s) => moreBotChats(rows, s.state.bots, s.state.cards), sameChats);
  const cards = useHostSelector((s) => roomCards(rooms, s.state.cards), sameCards);
  useMovePinsToHost(ui, setUi, rows);
  /** Proactive briefings belong to this computer's main bot. */
  const hasProactive = (r: BotRowData) => proactiveUnread && r.role === "main" && !r.card?.machine;
  const prewarm = usePerceivedPerfPrewarmList("sidebar-thread", onPrewarm);
  const [query, setQuery] = useState("");
  const [shelfOpen, setShelfOpen] = useState(false);
  const [dragging, setDragging] = useState<string | null>(null);
  const [justPinned, setJustPinned] = useState<string | null>(null);

  const unread = unreadBotIds(rows, chats);
  const shared = roomItems(rooms, rows, cards);
  const searching = query.trim() !== "";
  const shelf = searching ? [] : shelfRows(rows);
  const shownShelf = shelfOpen ? shelf : shelf.slice(0, SHELF_MAX);
  // What happens to a bot behind Show more is said on the button.
  const behind = shelf.slice(shownShelf.length);
  const behindNeeds = behind.some((r) => r.state === "needs-you");
  const behindUnread = behind.some((r) => unread.has(r.botId));
  const items = searching ? searchHome(query, rows, chats, shared) : homeItems(rows, shared);
  const pinned = pinnedBotIds(rows);

  const isSelected = (id: string) => ui.mode === "bots" && ui.botId === id;
  const select = (id: string) => { setUi({ mode: "bots", botId: id, panelThreadId: null }); onSelectBot?.(); };
  const open = (item: HomeItem) => {
    if (item.kind === "bot") return select(item.row.botId);
    if (item.kind === "chat") { rememberBotChat(item.row.botId, item.chat.threadId); return select(item.row.botId); }
    // Several bots sharing one bot's own chat is that chat.
    const host = item.members.find((row) => row.threadId === item.room.ownerThreadId);
    if (host) return select(host.botId);
    onOpenRoom(item.room.ownerThreadId);
    onSelectBot?.();
  };
  const said = (done: Promise<boolean>): Promise<boolean> => done.catch(() => false).then((ok) => {
    if (!ok) toastManager.add({ type: "error", title: copy.pinFailed });
    return ok;
  });
  const pin = (id: string, index?: number) => said(pinBot(client, rows, id, index));
  const unpin = (id: string) => said(unpinBot(client, rows, id));

  const dragFrom = (id: string) => ({
    draggable: true,
    onDragStart: (e: DragEvent) => { e.dataTransfer.setData(DRAG_TYPE, id); e.dataTransfer.effectAllowed = "move"; setDragging(id); },
    onDragEnd: () => setDragging(null),
  });
  const dropOnShelf = (index?: number) => ({
    onDragOver: (e: DragEvent) => { if (e.dataTransfer.types.includes(DRAG_TYPE)) e.preventDefault(); },
    onDrop: (e: DragEvent) => {
      const id = e.dataTransfer.getData(DRAG_TYPE);
      if (!id) return;
      e.preventDefault(); e.stopPropagation();
      setDragging(null);
      void pin(id, index);
    },
  });
  const dropOnList = {
    onDragOver: (e: DragEvent) => { if (dragging && pinned.includes(dragging)) e.preventDefault(); },
    onDrop: (e: DragEvent) => {
      const id = e.dataTransfer.getData(DRAG_TYPE);
      if (id && pinned.includes(id)) { e.preventDefault(); void unpin(id); }
      setDragging(null);
    },
  };

  // New bot pin offer: shown until the person answers it; Pin can be undone from the confirmation.
  const offered = ui.pinSuggestion ? rows.find((r) => r.botId === ui.pinSuggestion) ?? null : null;
  const confirmed = justPinned && pinned.includes(justPinned) ? rows.find((r) => r.botId === justPinned) ?? null : null;
  const pinOffer = confirmed ? (
    <div role="status" data-pin-suggestion="pinned" className="bh-offer bh-card" data-done="">
      <span className="bh-offer-text">{fillCopy(copy.suggestPinned, { name: confirmed.name })}</span>
      <V1Boundary style={{ display: "contents" }}>
        <Button size="xs" variant="outline" onClick={() => { setJustPinned(null); void unpin(confirmed.botId); }}>{copy.undo}</Button>
      </V1Boundary>
      <button type="button" className="bh-icon-btn" data-small="" aria-label={copy.close} onClick={() => setJustPinned(null)}><ClearIcon /></button>
    </div>
  ) : offered && !pinned.includes(offered.botId) ? (
    <section aria-label={fillCopy(copy.suggestPinTitle, { name: offered.name })} data-pin-suggestion="offer" className="bh-offer bh-card">
      <div className="bh-offer-head">
        <span className="bh-face" style={{ height: 32, width: 32 }}><Face bot={offered} size={32} /></span>
        <span className="bh-offer-text">
          <span className="bh-offer-title">{fillCopy(copy.suggestPinTitle, { name: offered.name })}</span>
          {copy.suggestPinBody}
        </span>
      </div>
      <V1Boundary className="bh-offer-actions">
        <Button size="xs" variant="ghost-muted" onClick={() => setUi({ pinSuggestion: null })}>{copy.suggestPinNotNow}</Button>
        <Button size="xs" variant="outline" data-pin-suggestion-accept="" onClick={() => {
          const id = offered.botId;
          void pin(id).then((ok) => { if (ok) { setUi({ pinSuggestion: null }); setJustPinned(id); } });
        }}><PinGlyph off={false} />{copy.pin}</Button>
      </V1Boundary>
    </section>
  ) : null;

  const empty = rows.length === 0;
  const loading = empty && (connection === "open" || connection === "connecting");
  return (
    <P.Sidebar>
      {/* display: contents keeps the sidebar's column layout and resizing; the font reaches every child. */}
      <div {...prewarm.containerProps} data-bot-sidebar="" className="bh-font" style={{ display: "contents" }}>
        <div className="bh-scroll" data-bot-roster="" {...dropOnList}>
          {pinOffer}
          {shelf.length > 0 ? (
            <section className="bh-shelf" aria-label={copy.pinnedLabel}>
              <div role="list" className="bh-shelf-grid" data-pinned-grid="" data-pinned-count={shelf.length} {...dropOnShelf()}>
                {shownShelf.map((r) => {
                  const thread = botThreadKey(r);
                  // The main bot leads and is not one of the pins, so a drop on it goes to the front.
                  const index = Math.max(0, pinned.indexOf(r.botId));
                  return (
                    <ShelfTile key={r.botId} row={r} selected={isSelected(r.botId)} unread={unread.has(r.botId)} proactive={hasProactive(r)}
                      onOpen={() => select(r.botId)} onUnpin={r.role === "main" ? null : () => void unpin(r.botId)}
                      management={managementController.triggerFor(r, r.role !== "main", () => { if (r.role !== "main") void unpin(r.botId); }, undefined, { allowPin: r.role !== "main" && r.card !== null })}
                      hot={{ ...(thread && !isSelected(r.botId) ? prewarm.propsFor(thread) : {}), ...(r.role === "main" ? {} : dragFrom(r.botId)), ...dropOnShelf(index) }} />
                  );
                })}
              </div>
              {shelf.length > SHELF_MAX ? (
                <button type="button" className="bh-more" data-pinned-toggle="" aria-expanded={shelfOpen} onClick={() => setShelfOpen((v) => !v)}>
                  {shelfOpen ? copy.pinnedShowLess : fillCopy(copy.pinnedShowMore, { count: shelf.length - SHELF_MAX })}
                  {behindNeeds || behindUnread ? <span className={behindNeeds ? "bh-dot" : "bh-unread"} role="img" aria-label={behindNeeds ? copy.statusNeedsYou : copy.unread} data-behind={behindNeeds ? "needs-you" : "unread"} /> : null}
                </button>
              ) : null}
              {dragging !== null && !pinned.includes(dragging) ? <p className="bh-drop" data-pin-slot="" {...dropOnShelf()}>{copy.pinDropHere}</p> : null}
            </section>
          ) : null}
          {items.length > 0 ? (
            <section aria-labelledby={listTitleId}>
              <h2 id={listTitleId} className="bh-list-title">{copy.botsHeader}</h2>
              <div role="list">
                {items.map((item) => {
                  const bot = item.kind === "room" ? null : item.row;
                  const selected = item.kind === "bot" && isSelected(item.row.botId);
                  const thread = item.kind === "bot" ? botThreadKey(item.row) : null;
                  const canPin = item.kind === "bot" && item.row.role !== "main" && item.row.card !== null && rows.length > 1;
                  const itemManagement = item.kind === "bot" && rows.length > 1
                    ? managementController.triggerFor(item.row, pinned.includes(item.row.botId), () => void (pinned.includes(item.row.botId) ? unpin(item.row.botId) : pin(item.row.botId)), undefined, { allowPin: item.row.role !== "main" && item.row.card !== null && rows.length > 1 })
                    : undefined;
                  return (
                    <HomeRow key={item.key} item={item} now={now()} selected={selected} proactive={item.kind === "bot" && hasProactive(item.row)}
                      unread={item.kind === "bot" ? unread.has(item.row.botId) : item.kind === "chat" ? item.chat.unread : item.unread}
                      onOpen={() => open(item)}
                      {...(itemManagement ? { management: itemManagement } : {})}
                      pin={!canPin || bot === null ? null : pinned.includes(bot.botId) ? { off: true, act: () => void unpin(bot.botId) } : { off: false, act: () => void pin(bot.botId) }}
                      hot={{ ...(thread && !selected ? prewarm.propsFor(thread) : {}), ...(canPin && bot !== null ? dragFrom(bot.botId) : {}) }} />
                  );
                })}
              </div>
            </section>
          ) : searching && !empty ? (
            <div role="status" data-bot-search-empty="" className="bh-message">
              <p>{copy.searchNoMatch}</p>
              <V1Boundary style={{ display: "contents" }}>
                <Button size="sm" variant="outline" data-bot-search-empty-clear="" onClick={() => { setQuery(""); searchInput.current?.focus(); }}>{copy.clearSearch}</Button>
              </V1Boundary>
            </div>
          ) : loading ? (
            <div role="status" aria-busy="true" data-bot-roster-state="loading">
              <span className="bh-sr-only">{copy.botsLoading}</span>
              <div data-goat-skeleton-delay="" aria-hidden="true">
                {["58%", "42%", "66%", "50%"].map((width) => (
                  <div key={width} className="bh-skeleton">
                    <span className="goat2-skeleton-bar bh-skeleton-face" />
                    <span className="bh-skeleton-text">
                      <span className="goat2-skeleton-bar" style={{ width: "44%" }} />
                      <span className="goat2-skeleton-bar" style={{ width }} />
                    </span>
                  </div>
                ))}
              </div>
            </div>
          ) : null}
        </div>
        {connection === "closed" ? (
          <div className="bh-offline" role="status" data-bot-sidebar-offline="" aria-description={empty ? copy.botsOffline : undefined}>
            {copy.hubHostOffline}
          </div>
        ) : null}
        <footer className="bh-dock" data-bot-home-dock="">
          {owner}
          <label className="bh-search" {...prewarm.propsFor("\0palette")}>
            <span className="bh-search-icon"><SearchChromeIcon size={15} /></span>
            <input ref={searchInput} type="search" value={query} data-bot-sidebar-search="" placeholder={copy.search} aria-label={copy.searchLabel}
              aria-keyshortcuts={isMac() ? "Meta+K" : "Control+K"}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => {
                if (isImeComposingEvent(e)) return;
                if (e.key === "Escape" && query !== "") { e.preventDefault(); e.stopPropagation(); setQuery(""); return; }
                const first = items[0];
                if (e.key === "Enter" && searching && first) { e.preventDefault(); open(first); return; }
                if ((e.metaKey || e.ctrlKey) && !e.altKey && e.key.toLowerCase() === "k") { e.preventDefault(); e.stopPropagation(); onOpenPalette(); }
              }} />
            {query !== "" ? (
              <button type="button" className="bh-icon-btn" data-small="" data-bot-sidebar-search-clear="" aria-label={copy.clearSearch} onClick={() => { setQuery(""); searchInput.current?.focus(); }}>
                <ClearIcon />
              </button>
            ) : null}
          </label>
          {appConnections ? <span className="bh-slot" {...prewarm.propsFor("\0app-connections")}>{appConnections}</span> : null}
          <HintTooltip label={copy.newBotLabel}>
            <button type="button" className="bh-icon-btn" data-new-bot-button="" aria-label={copy.newBotLabel} onClick={onNewBot} {...prewarm.propsFor("\0new-bot")}>
              <PlusIcon />
            </button>
          </HintTooltip>
        </footer>
      </div>
    </P.Sidebar>
  );
}
