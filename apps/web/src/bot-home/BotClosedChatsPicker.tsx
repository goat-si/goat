// A bot's past and open chats (#6599): open chats in tab order (1-click switch) and closed chats most-recently-closed
// first (1-click reopen), with instant title search and full keyboard navigation. Its own chunk, loaded on first open.
import "../i18n/groups/botChatTools.ts";
import { useId, useRef, useState, type KeyboardEvent, type RefObject } from "react";
import { Popover, PopoverPopup } from "../components/ui/popover";
import { Input } from "../components/ui/input";
import { useOptionalHostNow } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { shortTime } from "../lib/format.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import type { BotChatTabRow } from "./botChatTabs.ts";
import type { BotTabColor } from "./botChatTabColors.ts";
import { BOT_CHAT_TABS_OPEN_MAX, type ClosedBotChatRow } from "./closedBotChats.ts";

export interface BotClosedChatsPickerProps {
  /** The button the list hangs from; null while closed. */
  readonly anchor: HTMLElement | null;
  readonly openChats: readonly BotChatTabRow[];
  readonly closedChats: readonly ClosedBotChatRow[];
  readonly activeThreadId: string;
  readonly atOpenLimit?: boolean | undefined;
  readonly colorOf: (threadId: string) => BotTabColor | null;
  readonly onSelect: (threadId: string) => void;
  readonly onReopen: (threadId: string) => void;
  readonly onDismiss: () => void;
}

type PickerEntry =
  | { readonly kind: "open"; readonly chat: BotChatTabRow }
  | { readonly kind: "closed"; readonly chat: ClosedBotChatRow };

const folded = (text: string) => text.normalize("NFKC").toLowerCase();
const SEARCH_ICON = "M7.25 12a4.75 4.75 0 1 1 0-9.5 4.75 4.75 0 0 1 0 9.5ZM13.5 13.5l-2.8-2.8";
const CLEAR_ICON = "M4.5 4.5l7 7M11.5 4.5l-7 7";
const CHECK_ICON = "M3.5 8.5l3 3 6-6.5";

function PickerIcon({ d, size = 14 }: { d: string; size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d={d} stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function PickerSearchHeader({
  inputRef,
  listId,
  activeOptionId,
  query,
  onQueryChange,
  onClear,
  onKeyDown,
}: {
  inputRef: RefObject<HTMLInputElement | null>;
  listId: string;
  activeOptionId: string | undefined;
  query: string;
  onQueryChange: (value: string) => void;
  onClear: () => void;
  onKeyDown: (event: KeyboardEvent<HTMLInputElement>) => void;
}) {
  const t = useWebT();
  return (
    <div className="bct-picker-head">
      <div className="bct-picker-search">
        <span className="bct-picker-search-icon" aria-hidden="true">
          <PickerIcon d={SEARCH_ICON} size={14} />
        </span>
        <Input
          ref={inputRef}
          size="sm"
          className="bct-picker-input"
          role="combobox"
          aria-expanded="true"
          aria-autocomplete="list"
          aria-controls={listId}
          aria-activedescendant={activeOptionId}
          aria-label={t("botChatTools.searchChats")}
          placeholder={t("botChatTools.searchChats")}
          value={query}
          onChange={(event) => onQueryChange(event.target.value)}
          onKeyDown={onKeyDown}
        />
        {query.length > 0 ? (
          <button
            type="button"
            className="bct-picker-clear"
            aria-label={t("botChatTools.clearSearch")}
            onPointerDown={(event) => event.preventDefault()}
            onClick={onClear}
          >
            <PickerIcon d={CLEAR_ICON} size={12} />
          </button>
        ) : null}
      </div>
    </div>
  );
}

function OpenChatsGroup({
  headingId,
  chats,
  activeThreadId,
  highlightedIndex,
  optionId,
  colorOf,
  onHighlight,
  onPick,
}: {
  headingId: string;
  chats: readonly BotChatTabRow[];
  activeThreadId: string;
  highlightedIndex: number;
  optionId: (at: number) => string;
  colorOf: (threadId: string) => BotTabColor | null;
  onHighlight: (at: number) => void;
  onPick: (chat: BotChatTabRow) => void;
}) {
  const t = useWebT();
  return (
    <div role="group" aria-labelledby={headingId} className="bct-picker-group" data-chat-group="open">
      <div id={headingId} className="bct-picker-group-head">
        <span>{t("botChatTools.sectionOpen")}</span>
        <span className="bct-picker-count">{chats.length}</span>
      </div>
      {chats.map((chat, offset) => {
        const color = colorOf(chat.threadId);
        const isActive = chat.threadId === activeThreadId;
        return (
          <div
            key={chat.threadId}
            id={optionId(offset)}
            role="option"
            aria-selected={offset === highlightedIndex}
            data-past-chat={chat.threadId}
            data-open-chat={chat.threadId}
            data-active-chat={isActive ? "" : undefined}
            className="bct-picker-row"
            onPointerDown={(event) => event.preventDefault()}
            onPointerEnter={() => { if (offset !== highlightedIndex) onHighlight(offset); }}
            onClick={() => onPick(chat)}
          >
            {color ? <span className="bct-mark" data-color={color} aria-hidden="true" /> : null}
            <span className="bct-picker-title" data-active={isActive ? "" : undefined}>
              {color ? <span className="sr-only">{t(`botChatTools.color.${color}`)} </span> : null}
              {chat.title}
            </span>
            {chat.running ? (
              <span className="bct-dot" data-state="running" aria-hidden="true" />
            ) : chat.unread && !isActive ? (
              <span className="bct-dot" data-state="unread" aria-hidden="true" />
            ) : null}
            <span className="bct-picker-meta">
              {isActive ? (
                <span className="bct-picker-current" aria-label={t("botChatTools.currentChat")}>
                  <PickerIcon d={CHECK_ICON} size={13} />
                </span>
              ) : null}
              <span className="bct-status-badge" data-chat-status="open">
                {t("botChatTools.statusOpen")}
              </span>
            </span>
          </div>
        );
      })}
    </div>
  );
}

function ClosedChatsGroup({
  headingId,
  chats,
  baseIndex,
  highlightedIndex,
  currentTime,
  optionId,
  colorOf,
  onHighlight,
  onPick,
}: {
  headingId: string;
  chats: readonly ClosedBotChatRow[];
  baseIndex: number;
  highlightedIndex: number;
  currentTime: Date;
  optionId: (at: number) => string;
  colorOf: (threadId: string) => BotTabColor | null;
  onHighlight: (at: number) => void;
  onPick: (chat: ClosedBotChatRow) => void;
}) {
  const t = useWebT();
  return (
    <div role="group" aria-labelledby={headingId} className="bct-picker-group" data-chat-group="closed">
      <div id={headingId} className="bct-picker-group-head">
        <span>{t("botChatTools.sectionClosed")}</span>
        <span className="bct-picker-count">{chats.length}</span>
      </div>
      {chats.map((chat, localIndex) => {
        const at = baseIndex + localIndex;
        const color = colorOf(chat.threadId);
        return (
          <div
            key={chat.threadId}
            id={optionId(at)}
            role="option"
            aria-selected={at === highlightedIndex}
            data-past-chat={chat.threadId}
            data-closed-chat={chat.threadId}
            className="bct-picker-row"
            onPointerDown={(event) => event.preventDefault()}
            onPointerEnter={() => { if (at !== highlightedIndex) onHighlight(at); }}
            onClick={() => onPick(chat)}
          >
            {color ? <span className="bct-mark" data-color={color} aria-hidden="true" /> : null}
            <span className="bct-picker-title">
              {color ? <span className="sr-only">{t(`botChatTools.color.${color}`)} </span> : null}
              {chat.title}
            </span>
            <span className="bct-picker-meta">
              {chat.closedAt ? (
                <span className="bct-picker-time">{shortTime(chat.closedAt, currentTime)}</span>
              ) : null}
              <span className="bct-status-badge" data-chat-status="closed">
                {t("botChatTools.statusClosed")}
              </span>
            </span>
          </div>
        );
      })}
    </div>
  );
}

export function BotClosedChatsPicker({
  anchor,
  openChats,
  closedChats,
  activeThreadId,
  atOpenLimit = false,
  colorOf,
  onSelect,
  onReopen,
  onDismiss,
}: BotClosedChatsPickerProps) {
  const t = useWebT();
  const now = useOptionalHostNow();
  const listId = useId();
  const openHeadingId = useId();
  const closedHeadingId = useId();
  const inputRef = useRef<HTMLInputElement | null>(null);
  const [query, setQuery] = useState("");
  const [highlighted, setHighlighted] = useState(0);
  const [wasOpen, setWasOpen] = useState(false);
  const open = anchor !== null;
  if (open !== wasOpen) {
    setWasOpen(open);
    if (open) {
      setQuery("");
      setHighlighted(0);
    }
  }
  const words = folded(query).split(/\s+/).filter(Boolean);
  const matches = (title: string) => words.length === 0 || words.every((word) => folded(title).includes(word));
  const foundOpen = openChats.filter((chat) => matches(chat.title));
  const foundClosed = closedChats.filter((chat) => matches(chat.title));
  const items: PickerEntry[] = [
    ...foundOpen.map((chat): PickerEntry => ({ kind: "open", chat })),
    ...foundClosed.map((chat): PickerEntry => ({ kind: "closed", chat })),
  ];
  const index = items.length > 0 ? Math.max(0, Math.min(highlighted, items.length - 1)) : -1;
  const optionId = (at: number) => `${listId}-${at}`;
  const pick = (entry: PickerEntry) => {
    onDismiss();
    if (entry.kind === "open") onSelect(entry.chat.threadId);
    else onReopen(entry.chat.threadId);
  };
  const move = (to: number) => {
    setHighlighted(to);
    document.getElementById(optionId(to))?.scrollIntoView?.({ block: "nearest" });
  };
  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (isImeComposingEvent(event) || items.length === 0) return;
    if (event.key === "ArrowDown") move((index + 1) % items.length);
    else if (event.key === "ArrowUp") move((index - 1 + items.length) % items.length);
    else if (event.key === "Home") move(0);
    else if (event.key === "End") move(items.length - 1);
    else if (event.key === "Enter" && items[index]) pick(items[index]);
    else return;
    event.preventDefault();
  };

  return (
    <Popover open={open} onOpenChange={(next) => { if (!next) onDismiss(); }}>
      <PopoverPopup
        anchor={anchor}
        align="end"
        padding="none"
        width="md"
        contentGrows
        aria-label={t("botChatTools.allChats")}
        data-closed-chats=""
      >
        <PickerSearchHeader
          inputRef={inputRef}
          listId={listId}
          activeOptionId={index >= 0 ? optionId(index) : undefined}
          query={query}
          onQueryChange={(value) => { setQuery(value); setHighlighted(0); }}
          onClear={() => { setQuery(""); setHighlighted(0); inputRef.current?.focus({ preventScroll: true }); }}
          onKeyDown={onKeyDown}
        />
        {items.length === 0 ? (
          <p role="status" className="bct-picker-empty">{t("botChatTools.noChatMatch")}</p>
        ) : null}
        <div id={listId} role="listbox" aria-label={t("botChatTools.allChats")} className="bct-picker-list" hidden={items.length === 0}>
          {foundOpen.length > 0 ? (
            <OpenChatsGroup
              headingId={openHeadingId}
              chats={foundOpen}
              activeThreadId={activeThreadId}
              highlightedIndex={index}
              optionId={optionId}
              colorOf={colorOf}
              onHighlight={setHighlighted}
              onPick={(chat) => pick({ kind: "open", chat })}
            />
          ) : null}
          {foundClosed.length > 0 ? (
            <ClosedChatsGroup
              headingId={closedHeadingId}
              chats={foundClosed}
              baseIndex={foundOpen.length}
              highlightedIndex={index}
              currentTime={now()}
              optionId={optionId}
              colorOf={colorOf}
              onHighlight={setHighlighted}
              onPick={(chat) => pick({ kind: "closed", chat })}
            />
          ) : null}
        </div>
        {atOpenLimit && foundClosed.length > 0 ? (
          <p className="bct-picker-limit" data-open-limit-note="">
            {t("botChatTools.openLimit", { count: BOT_CHAT_TABS_OPEN_MAX })}
          </p>
        ) : null}
      </PopoverPopup>
    </Popover>
  );
}
