// Bot chat tab bar (#4246): the bot's chats above its conversation. The first tab is the bot's session thread and never
// closes; New chat opens another chat of the same bot (same identity, memory and tools) on the bot's default model, and
// each tab then keeps its own model through the composer's model chip. Double-click (or F2) renames a tab; closing keeps
// its thread so Reopen brings the last closed chat back, and so does a middle click. A 36px bar shared with the Terminals
// tabs and the pane strip: flat tabs, the active one raised (DESIGN.md KEYCAP-DEPTH-01); pure CSS hover.
// A single chat whose title the top bar already shows draws no strip (PHIL-02): New chat and Reopen stay in the corner, and
// the strip is back with a second chat, a title of its own, a thread open beside it, or while that title is edited (F2, or
// Rename chat in the inspector's settings).
// The botTab.* keybindings (#6310: Cmd/Ctrl+T, Cmd/Ctrl+W, F2, Ctrl+Tab, ...) reach the mounted bar through
// ui-state/botTabCommands.ts and act on the active tab without clicking it first.
import { useRef, useState, type ComponentProps, type KeyboardEvent } from "react";
import type { BotChatTabRow } from "./botChatTabs.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { openContextMenuFromKeyboard } from "../contextMenuSource.ts";
import type { BotTabColor } from "./botChatTabColors.ts";
import type { BotTabMenuTarget } from "./BotChatTabMenu.tsx";
import { BotChatTabMenu } from "./deferredBotChatTools.ts";
import { withShortcut } from "../split/paneChords.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { registerBotTabCommands, type BotTabCommand } from "../ui-state/botTabCommands.ts";
import { useStableCallback } from "../lib/useLatest.ts";
import "./botChatTabs.css";

export interface BotChatTabBarProps {
  readonly tabs: readonly BotChatTabRow[];
  readonly activeThreadId: string;
  readonly canReopen: boolean;
  readonly busy: boolean;
  readonly labels: { readonly newChat: string; readonly close: string; readonly reopen: string; readonly rename: string; readonly tabs: string; readonly closedChats?: string };
  /** The name shown above the chat; a single tab with this title is not drawn. Undefined always draws the strip. */
  readonly shownTitle?: string | undefined;
  /** The live chords of New chat and Reopen, null when unbound. */
  readonly shortcuts?: { readonly newChat: string | null; readonly reopen: string | null } | undefined;
  readonly onSelect: (threadId: string) => void;
  readonly onNew: () => void;
  readonly onClose: (threadId: string) => void;
  readonly onReopen: () => void;
  readonly onRename: (threadId: string, title: string) => void;
  /** The colour of a tab and the name read with its title. */
  readonly colorOf?: ((threadId: string) => { readonly color: BotTabColor; readonly label: (title: string) => string } | null) | undefined;
  /** With both, a tab has a menu. */
  readonly onColor?: ((threadId: string, color: BotTabColor | null) => void) | undefined;
  readonly onExport?: ((threadId: string) => void) | undefined;
  /** Opens the closed chats list under its button; absent while Reopen alone reaches every closed chat. */
  readonly onClosedChats?: ((button: HTMLElement) => void) | undefined;
  readonly closedChatsOpen?: boolean | undefined;
}

function Icon({ d, size = 14 }: { d: string; size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d={d} stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}
/** New chat and Reopen: an icon button that names itself and its chord. */
function barButton(label: string, shortcut: string | null | undefined, d: string, props: ComponentProps<"button"> & Record<`data-${string}`, string>) {
  return (
    <HintTooltip label={withShortcut(label, shortcut)} side="bottom">
      <button type="button" className="goat2-pane-btn" aria-label={label} {...props}><Icon d={d} /></button>
    </HintTooltip>
  );
}
const PLUS = "M8 3.5v9M3.5 8h9";
const CLOSE = "M4.5 4.5l7 7M11.5 4.5l-7 7";
const REOPEN = "M3.5 8a4.5 4.5 0 1 0 1.4-3.3M3.5 3v2.6h2.6";
const LIST = "M3 4.5h10M3 8h10M3 11.5h6";

export function BotChatTabBar({ tabs, activeThreadId, canReopen, busy, labels, shownTitle, shortcuts, onSelect, onNew, onClose, onReopen, onRename, colorOf, onColor, onExport, onClosedChats, closedChatsOpen }: BotChatTabBarProps) {
  const [renaming, setRenaming] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const [menu, setMenu] = useState<BotTabMenuTarget | null>(null);
  const hasMenu = onColor !== undefined && onExport !== undefined;
  const solo = tabs.length === 1 && tabs[0]?.title === shownTitle && renaming === null;
  // Where a rename started from the keyboard returns focus (the composer) once Enter or Escape ends it.
  const returnFocus = useRef<HTMLElement | null>(null);
  // Set once a rename ends, so the blur that returning focus causes neither saves twice nor saves a cancelled one.
  const renameEnded = useRef(false);
  const bar = useRef<HTMLDivElement | null>(null);
  const scrollActiveTabIntoView = useStableCallback((node: HTMLDivElement | null) => {
    if (typeof node?.scrollIntoView === "function") node.scrollIntoView({ block: "nearest", inline: "nearest" });
  });
  const startRename = (tab: BotChatTabRow, returnTo: HTMLElement | null = null) => {
    renameEnded.current = false;
    returnFocus.current = returnTo;
    setDraft(tab.title);
    setRenaming(tab.threadId);
  };
  const restoreFocus = () => {
    const back = returnFocus.current;
    returnFocus.current = null;
    if (back?.isConnected) back.focus({ preventScroll: true });
  };
  const commit = () => {
    if (renameEnded.current) return;
    renameEnded.current = true;
    const id = renaming;
    setRenaming(null);
    const title = draft.trim();
    const before = tabs.find((t) => t.threadId === id)?.title;
    if (id && title && title !== before) onRename(id, title);
  };
  const cancelRename = () => {
    renameEnded.current = true;
    setRenaming(null);
  };
  const runCommand = useStableCallback((command: BotTabCommand): boolean => {
    const index = tabs.findIndex((t) => t.threadId === activeThreadId);
    const active = tabs[index];
    switch (command) {
      case "new":
        if (!busy) onNew();
        return true;
      case "close":
        if (!active || active.primary) return false;
        if (!busy) onClose(active.threadId);
        return true;
      case "reopen":
        if (!canReopen) return false;
        if (!busy) onReopen();
        return true;
      case "rename":
        if (!active) return false;
        startRename(active, document.activeElement instanceof HTMLElement && document.activeElement !== document.body ? document.activeElement : null);
        return true;
      case "export":
        if (!active || !onExport) return false;
        onExport(active.threadId);
        return true;
      case "next":
      case "previous": {
        if (tabs.length < 2) return false;
        const step = command === "next" ? 1 : -1;
        const target = tabs[(Math.max(index, 0) + step + tabs.length) % tabs.length];
        if (!target) return true;
        onSelect(target.threadId);
        // Keyboard focus on a tab follows the switch, so F2 or Delete there acts on the tab now showing.
        const node = bar.current;
        if (node?.contains(document.activeElement)) {
          const el = [...node.querySelectorAll<HTMLElement>("[data-bot-chat-tab]")].find((t) => t.dataset.botChatTab === target.threadId);
          el?.focus({ preventScroll: true });
        }
        return true;
      }
    }
  });
  // A ref callback with cleanup (React 19) registers the bar for its mounted lifetime; its identity never changes.
  const registerCommands = useStableCallback((node: HTMLDivElement | null) => {
    if (!node) return undefined;
    bar.current = node;
    const unregister = registerBotTabCommands(runCommand);
    return () => {
      unregister();
      bar.current = null;
    };
  });
  const onTabKey = (event: KeyboardEvent<HTMLDivElement>, tab: BotChatTabRow) => {
    if (isImeComposingEvent(event)) return;
    if (hasMenu) openContextMenuFromKeyboard(event);
    if (event.defaultPrevented) return;
    if (event.key === "F2") {
      event.preventDefault();
      startRename(tab);
    } else if ((event.key === "Delete" || event.key === "Backspace") && !tab.primary) {
      event.preventDefault();
      onClose(tab.threadId);
    } else if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      onSelect(tab.threadId);
    }
  };
  return (
    <>
    <div ref={registerCommands} className="bct-bar" role={solo ? "group" : "tablist"} aria-label={labels.tabs} data-bot-chat-tabs={activeThreadId} data-solo={solo ? "" : undefined}>
      {solo ? null : tabs.map((tab) => {
        const active = tab.threadId === activeThreadId;
        const mark = colorOf?.(tab.threadId) ?? null;
        return (
          <div
            key={tab.threadId}
            ref={active ? scrollActiveTabIntoView : undefined}
            role="tab"
            aria-selected={active}
            tabIndex={active ? 0 : -1}
            className="bct-tab"
            data-active={active ? "" : undefined}
            data-bot-chat-tab={tab.threadId}
            aria-label={mark?.label(tab.title)}
            onClick={() => onSelect(tab.threadId)}
            onDoubleClick={() => startRename(tab)}
            onMouseDown={(e) => { if (e.button === 1) e.preventDefault(); }}
            onAuxClick={(e) => { if (e.button === 1 && !tab.primary) onClose(tab.threadId); }}
            onKeyDown={(e) => onTabKey(e, tab)}
            onContextMenu={hasMenu && renaming !== tab.threadId ? (e) => {
              e.preventDefault();
              setMenu({ threadId: tab.threadId, primary: tab.primary, x: e.clientX, y: e.clientY });
            } : undefined}
          >
            {mark ? <span className="bct-mark" data-color={mark.color} aria-hidden="true" /> : null}
            {renaming === tab.threadId ? (
              <input
                autoFocus
                onFocus={(e) => e.currentTarget.select()}
                className="bct-rename"
                aria-label={labels.rename}
                value={draft}
                maxLength={200}
                onChange={(e) => setDraft(e.target.value)}
                onClick={(e) => e.stopPropagation()}
                onBlur={commit}
                onKeyDown={(e) => {
                  e.stopPropagation();
                  if (isImeComposingEvent(e)) return;
                  if (e.key === "Enter") commit();
                  else if (e.key === "Escape") cancelRename();
                  else return;
                  restoreFocus();
                }}
              />
            ) : (
              <span className="bct-title">{tab.title}</span>
            )}
            {tab.running ? <span className="bct-dot" data-state="running" aria-hidden="true" /> : tab.unread && !active ? <span className="bct-dot" data-state="unread" aria-hidden="true" /> : null}
            {tab.primary ? null : (
              <button
                type="button"
                className="goat2-pane-btn bct-close"
                data-size="micro"
                aria-label={labels.close}
                onClick={(e) => {
                  e.stopPropagation();
                  // The second click of a double-click would close the tab that slid under the pointer.
                  if (e.detail <= 1) onClose(tab.threadId);
                }}
                onDoubleClick={(e) => e.stopPropagation()}
              >
                <Icon d={CLOSE} size={12} />
              </button>
            )}
          </div>
        );
      })}
      <div className="bct-actions">
        {barButton(labels.newChat, shortcuts?.newChat, PLUS, { disabled: busy, onClick: onNew, "data-bot-chat-new": "" })}
        {canReopen ? barButton(labels.reopen, shortcuts?.reopen, REOPEN, { disabled: busy, onClick: onReopen, "data-bot-chat-reopen": "" }) : null}
        {onClosedChats && labels.closedChats ? barButton(labels.closedChats, null, LIST, { "aria-haspopup": "dialog", "aria-expanded": closedChatsOpen === true, onClick: (e) => onClosedChats(e.currentTarget), "data-bot-chat-closed": "" }) : null}
      </div>
    </div>
    {hasMenu ? (
      <BotChatTabMenu
        target={menu}
        color={menu ? (colorOf?.(menu.threadId)?.color ?? null) : null}
        labels={labels}
        onRename={(threadId) => { const tab = tabs.find((t) => t.threadId === threadId); if (tab) startRename(tab); }}
        onColor={onColor}
        onExport={onExport}
        onClose={onClose}
        onDismiss={() => setMenu(null)}
      />
    ) : null}
    </>
  );
}
