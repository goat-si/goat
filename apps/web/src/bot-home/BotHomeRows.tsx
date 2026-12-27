// What Bot Home lists: a bot on the shelf, and one conversation (a bot, one of its other chats, or what several bots
// share). Each opens with a click, Enter or Space, and its accessible name says in words what its marks show.
import type { HTMLAttributes, KeyboardEvent } from "react";
import type { BotRowData } from "../host/store.ts";
import { useWebLocale } from "../i18n/index.ts";
import { shortTime } from "../lib/format.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { PinChromeIcon } from "./BotChromeChips.tsx";
import type { HomeItem } from "./botHomeModel.ts";
import { fillCopy } from "./copy.ts";
import { Face } from "./Face.tsx";
import { ProactiveDot } from "./proactiveAttention.tsx";
import { useBotSidebarCopy, type BotSidebarCopy } from "./sidebarCopy.ts";
import type { BotManagementTrigger } from "./BotManagementMenu.tsx";

export const SHELF_FACE = 52;
const ROW_FACE = 40;
/** Two faces of a shared conversation, placed corner to corner in the space of one. */
const ROOM_FACE = 26;

type Hot = HTMLAttributes<HTMLElement>;

export function PinGlyph({ off }: { readonly off: boolean }) {
  return <PinChromeIcon off={off} size={12} />;
}

/** Marks the main bot on the shelf. */
function MainMark() {
  return (
    <svg className="bh-main-mark" width={10} height={10} viewBox="0 0 12 12" fill="currentColor" aria-hidden="true" focusable="false" data-bot-main-mark="">
      <path d="M6 .9 7.5 4l3.4.5-2.5 2.400.6 3.400L6 8.700 3 10.300l.6-3.400-2.500-2.400 3.400-.5z" />
    </svg>
  );
}

function stateText(state: BotRowData["state"], copy: BotSidebarCopy): string | null {
  return state === "needs-you" ? copy.statusNeedsYou : state === "working" ? copy.statusWorking : null;
}

interface Marks { readonly proactive: boolean; readonly unread: boolean }

function label(name: string, state: BotRowData["state"], { proactive, unread }: Marks, copy: BotSidebarCopy, role: string | null = null): string {
  return [name, role, stateText(state, copy), proactive ? copy.proactiveUnread : null, unread ? copy.unread : null].filter(Boolean).join(", ");
}

function onActivate(act: () => void) {
  return {
    onClick: act,
    onKeyDown: (e: KeyboardEvent) => {
      if (isImeComposingEvent(e) || e.target !== e.currentTarget) return;
      if (e.key === "Enter" || e.key === " ") { e.preventDefault(); act(); }
    },
  };
}

interface TileProps extends Marks {
  readonly row: BotRowData;
  readonly selected: boolean;
  readonly onOpen: () => void;
  /** Null for the main bot, which always leads. */
  readonly onUnpin: (() => void) | null;
  /** Prewarming and dragging, from the list that owns them. */
  readonly hot: Hot;
  readonly management?: BotManagementTrigger;
}

export function ShelfTile({ row, selected, unread, proactive, onOpen, onUnpin, hot, management }: TileProps) {
  const copy = useBotSidebarCopy();
  const main = row.role === "main";
  const activate = onActivate(onOpen);
  return (
    <div role="listitem" className="bh-tile" onContextMenu={management?.onContextMenu}>
      <div role="button" tabIndex={0} className="bh-tile-main bh-focus" aria-label={label(row.name, row.state, { proactive, unread }, copy, main ? copy.roleMain : null)}
        {...(selected ? { "aria-current": "true" as const } : {})} data-tile={row.botId} data-selected={selected} data-bot-state={row.state} data-unread={unread}
        {...hot} {...activate}
        onKeyDown={(event) => {
          if (management && (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10"))) {
            management.onKeyboardContextMenu(event);
            return;
          }
          activate.onKeyDown(event);
        }}>
        <span className="bh-face bh-tile-face" style={{ height: SHELF_FACE, width: SHELF_FACE }}>
          <Face bot={row} size={SHELF_FACE} />
          {/* The face marks a bot that needs the person itself. */}
          {row.state === "needs-you" ? null : proactive ? <span className="bh-tile-dot"><ProactiveDot /></span>
            : unread ? <span className="bh-unread bh-tile-dot" data-bot-unread="" /> : null}
        </span>
        <span className="bh-tile-name">{main ? <MainMark /> : null}{row.name}</span>
      </div>
      {management ? management.moreButton : onUnpin ? (
        <button type="button" className="bh-pin-action" data-unpin={row.botId} aria-label={fillCopy(copy.unpinLabel, { name: row.name })} onClick={onUnpin}>
          <PinGlyph off />
        </button>
      ) : null}
    </div>
  );
}

interface RowProps extends Marks {
  readonly item: HomeItem;
  readonly now: Date;
  readonly selected: boolean;
  readonly onOpen: () => void;
  readonly pin: { readonly off: boolean; readonly act: () => void } | null;
  readonly hot: Hot;
  readonly management?: BotManagementTrigger;
}

export function HomeRow({ item, now, selected, unread, proactive, onOpen, pin, hot, management }: RowProps) {
  const copy = useBotSidebarCopy();
  const locale = useWebLocale();
  const name = item.kind === "bot" ? item.row.name : item.kind === "chat" ? item.chat.title : item.title;
  const line = item.kind === "bot" ? item.row.line : item.kind === "chat" ? [item.row.name, item.chat.line].filter(Boolean).join(" · ") : item.line;
  const state = item.kind === "bot" ? item.row.state : "idle";
  const word = stateText(state, copy);
  const id = item.kind === "bot" ? { "data-bot-row": item.row.botId } : item.kind === "chat" ? { "data-chat-row": item.chat.threadId } : { "data-room-row": item.room.boardId };
  const activate = onActivate(onOpen);
  return (
    <div role="listitem" className="bh-row" data-selected={selected} onContextMenu={management?.onContextMenu}>
      <div role="button" tabIndex={0} className="bh-row-main bh-focus" aria-label={label(name, state, { proactive, unread }, copy)}
        {...(selected ? { "aria-current": "true" as const } : {})} {...id} data-selected={selected} data-bot-state={state} data-unread={unread}
        {...hot} {...activate}
        onKeyDown={(event) => {
          if (management && (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10"))) {
            management.onKeyboardContextMenu(event);
            return;
          }
          activate.onKeyDown(event);
        }}>
        {item.kind === "room" ? (
          <span className="bh-face bh-face-pair" data-faces={item.members.length} style={{ height: ROW_FACE, width: ROW_FACE }}>
            {item.members.slice(0, 2).map((member) => <span key={member.botId}><Face bot={member} size={ROOM_FACE} /></span>)}
          </span>
        ) : <span className="bh-face" style={{ height: ROW_FACE, width: ROW_FACE }}><Face bot={item.row} size={ROW_FACE} /></span>}
        <span className="bh-row-text">
          <span className="bh-row-head">
            <span className="bh-row-name">{name}</span>
            {proactive ? <ProactiveDot /> : null}
            <span className="bh-row-time">{shortTime(item.at || null, now, locale)}</span>
          </span>
          {line !== "" || word !== null || unread ? (
            <span className="bh-row-head">
              <span className="bh-row-line">
                {word !== null ? <span className="bh-row-word" data-state={state} data-bot-status="">{word}</span> : null}
                {word !== null && line !== "" ? " · " : ""}{line}
              </span>
              {word === null && unread ? <span className="bh-unread" data-bot-unread="" /> : null}
            </span>
          ) : null}
        </span>
      </div>
      {management ? management.moreButton : pin ? (
        <button type="button" className="bh-pin-action" {...(item.kind === "bot" ? (pin.off ? { "data-unpin": item.row.botId } : { "data-pin": item.row.botId }) : {})}
          aria-label={fillCopy(pin.off ? copy.unpinLabel : copy.pinLabel, { name })} onClick={pin.act}>
          <PinGlyph off={pin.off} />{pin.off ? copy.unpin : copy.pin}
        </button>
      ) : null}
    </div>
  );
}
