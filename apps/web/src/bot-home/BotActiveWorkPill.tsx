// Active Work live pill (Bot Chat): a pulse dot, how many workers the bot left running and the first one's title
// ("1 task running · Build APK", "2 tasks running · Build APK +1"). One task opens in one tap; several open a compact
// picker of them (plus All tasks, the right panel's Tasks list). The bot's live status footer decides when it shows.
import { useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { observeVisibleAnimation } from "../lib/visibleAnimation.ts";
import type { BotActiveWorkItem } from "./botActiveWork.ts";
import { SlackLogo } from "./BotChromeChips.tsx";

function prefersReducedMotion(): boolean {
  return typeof window !== "undefined" && typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export function BotActiveWorkPill({ items, onOpenTask, onOpenWork }: {
  readonly items: readonly BotActiveWorkItem[];
  /** Opens a worker in the right panel by its store key. */
  readonly onOpenTask: (key: string) => void;
  /** Opens the bot's Tasks list (the picker's All tasks). */
  readonly onOpenWork?: (() => void) | undefined;
}): ReactNode {
  const t = useWebT();
  const [open, setOpen] = useState(false);
  const pillRef = useRef<HTMLButtonElement | null>(null);
  const first = items[0];
  if (!first) return null;
  const titleOf = (item: BotActiveWorkItem) => item.title || t("botActiveWork.untitled");
  const title = titleOf(first);
  const many = items.length > 1;
  const showPicker = open && many;
  const label = many ? t("botActiveWork.many", { count: items.length, title, more: items.length - 1 }) : t("botActiveWork.one", { title });
  const close = (refocus: boolean) => {
    setOpen(false);
    if (refocus) pillRef.current?.focus();
  };
  const onKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    if (e.key !== "Escape" || !showPicker) return;
    e.stopPropagation();
    close(true);
  };
  return (
    <span className="bot-active-work" onKeyDown={onKeyDown}>
      <button
        ref={pillRef}
        type="button"
        className="bot-active-work-pill"
        data-bot-active-work=""
        data-reduced-motion={prefersReducedMotion() ? "true" : undefined}
        aria-label={many ? t("botActiveWork.showMany", { count: items.length }) : t("botActiveWork.openOne", { title })}
        aria-expanded={many ? showPicker : undefined}
        onClick={() => (many ? setOpen((v) => !v) : onOpenTask(first.key))}
      >
        <span ref={observeVisibleAnimation} className="bot-active-work-dot" data-bot-active-work-dot="" aria-hidden="true" />
        {first.slack ? <SlackLogo size={11} /> : null}
        <span className="bot-active-work-text">{label}</span>
      </button>
      {showPicker ? (
        <span className="bot-active-work-picker" data-bot-active-work-picker="" role="group" aria-label={t("botActiveWork.listLabel")}>
          {items.map((item) => (
            <button
              key={item.key}
              type="button"
              className="bot-active-work-item"
              data-bot-active-work-item={item.key}
              data-bot-active-work-slack={item.slack ? "true" : undefined}
              onClick={() => {
                close(false);
                onOpenTask(item.key);
              }}
            >
              {item.slack ? <SlackLogo size={11} /> : null}
              {titleOf(item)}
            </button>
          ))}
          {onOpenWork ? (
            <button
              type="button"
              className="bot-active-work-item bot-active-work-all"
              data-bot-active-work-all=""
              onClick={() => {
                close(false);
                onOpenWork();
              }}
            >
              {t("botActiveWork.allTasks")}
            </button>
          ) : null}
        </span>
      ) : null}
    </span>
  );
}
