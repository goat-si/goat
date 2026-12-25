// A bot's closed chats (#6599): the last closed first, found by title, any of them reopened with a click or Enter. Its own
// chunk, loaded with the first open.
import "../i18n/groups/botChatTools.ts";
import { useId, useState, type KeyboardEvent } from "react";
import { Popover, PopoverPopup } from "../components/ui/popover";
import { Input } from "../components/ui/input";
import { useOptionalHostNow } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { shortTime } from "../lib/format.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import type { BotTabColor } from "./botChatTabColors.ts";
import type { ClosedBotChatRow } from "./botChatTabs.ts";

export interface BotClosedChatsPickerProps {
  /** The button the list hangs from; null while closed. */
  readonly anchor: HTMLElement | null;
  readonly chats: readonly ClosedBotChatRow[];
  readonly colorOf: (threadId: string) => BotTabColor | null;
  readonly onReopen: (threadId: string) => void;
  readonly onDismiss: () => void;
}

const folded = (text: string) => text.normalize("NFKC").toLowerCase();

export function BotClosedChatsPicker({ anchor, chats, colorOf, onReopen, onDismiss }: BotClosedChatsPickerProps) {
  const t = useWebT();
  const now = useOptionalHostNow();
  const listId = useId();
  const [query, setQuery] = useState("");
  const [highlighted, setHighlighted] = useState(0);
  const [wasOpen, setWasOpen] = useState(false);
  const open = anchor !== null;
  if (open !== wasOpen) {
    setWasOpen(open);
    if (open) { setQuery(""); setHighlighted(0); }
  }
  const words = folded(query).split(/\s+/).filter(Boolean);
  const found = chats.filter((chat) => { const title = folded(chat.title); return words.every((word) => title.includes(word)); });
  const index = Math.min(highlighted, found.length - 1);
  const optionId = (at: number) => listId + "-" + at;
  const pick = (threadId: string) => { onDismiss(); onReopen(threadId); };
  const move = (to: number) => {
    setHighlighted(to);
    document.getElementById(optionId(to))?.scrollIntoView?.({ block: "nearest" });
  };
  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (isImeComposingEvent(event) || found.length === 0) return;
    if (event.key === "ArrowDown") move((index + 1) % found.length);
    else if (event.key === "ArrowUp") move((index - 1 + found.length) % found.length);
    else if (event.key === "Enter") { const chat = found[index]; if (chat) pick(chat.threadId); }
    else return;
    event.preventDefault();
  };
  return (
    <Popover open={open} onOpenChange={(next) => { if (!next) onDismiss(); }}>
      <PopoverPopup anchor={anchor} align="end" padding="none" width="md" contentGrows aria-label={t("app.botChatTabs.closedChats")} data-closed-chats="">
        <div className="p-2 pb-1">
          <Input
            size="sm"
            role="combobox"
            aria-expanded="true"
            aria-autocomplete="list"
            aria-controls={listId}
            aria-activedescendant={index >= 0 ? optionId(index) : undefined}
            aria-label={t("botChatTools.searchClosed")}
            placeholder={t("botChatTools.searchClosed")}
            value={query}
            onChange={(event) => { setQuery(event.target.value); setHighlighted(0); }}
            onKeyDown={onKeyDown}
          />
        </div>
        {found.length === 0 ? <p role="status" className="px-3.5 pt-1 pb-3 text-xs text-muted-foreground">{t("botChatTools.noClosedMatch")}</p> : null}
        <ul id={listId} role="listbox" aria-label={t("app.botChatTabs.closedChats")} className="m-0 max-h-80 list-none overflow-y-auto p-1 pt-0" hidden={found.length === 0}>
          {found.map((chat, at) => {
            const color = colorOf(chat.threadId);
            return (
              <li
                key={chat.threadId}
                id={optionId(at)}
                role="option"
                aria-selected={at === index}
                data-closed-chat={chat.threadId}
                className="flex h-8 cursor-pointer items-center gap-2 rounded-lg px-2.5 text-[13px] text-foreground [contain-intrinsic-block-size:2rem] [content-visibility:auto] aria-selected:bg-accent aria-selected:text-accent-foreground"
                onPointerDown={(event) => event.preventDefault()}
                onMouseMove={() => { if (at !== index) setHighlighted(at); }}
                onClick={() => pick(chat.threadId)}
              >
                {color ? <span className="bct-mark" data-color={color} /> : null}
                <span className="min-w-0 flex-1 truncate">{color ? <span className="sr-only">{t(`app.botChatTabs.color.${color}`)} </span> : null}{chat.title}</span>
                {chat.closedAt ? <span className="shrink-0 text-xs text-muted-foreground tabular-nums">{shortTime(chat.closedAt, now())}</span> : null}
              </li>
            );
          })}
        </ul>
      </PopoverPopup>
    </Popover>
  );
}
