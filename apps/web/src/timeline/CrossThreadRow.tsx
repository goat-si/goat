// One calm row for a message between threads: who (a bot's still face and name, or a thread's glyph and title), one line
// of what was said, and the message itself below when opened. The row never sits on the right like the person's own
// bubble. A face is drawn only for a resolved bot, so a bot and a working thread never look alike.
import { useId, type ReactElement, type ReactNode, type Ref } from "react";
import { ArrowUpRightIcon, ChevronDownIcon, MessagesSquareIcon } from "~/components/solar";
import { BotIdentityFace } from "../face/BotIdentityFace.tsx";
import type { BotIdentity } from "../host/botIdentity.ts";
import { useWebT } from "../i18n/index.ts";
import { cn } from "../lib/utils";
import { Button } from "../components/ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";

export interface CrossThreadRowProps {
  readonly bot: BotIdentity | null;
  readonly name: string;
  /** What the row says in place of the name, such as "Sent to Ops". */
  readonly title?: string;
  /** The other machine the thread runs on, by name; null for this machine. */
  readonly machine: string | null;
  readonly preview: string | ReactElement;
  /** Neutral text at the end of the row, such as "Needs you"; null shows nothing. */
  readonly status?: string | null;
  readonly expanded: boolean;
  readonly onToggle: () => void;
  /** Null when the thread cannot be opened; `openDetail` then says why. */
  readonly onOpen: (() => void) | null;
  readonly openDetail: string;
  /** Find reads the page's text, so a closed body stays mounted and hidden while find is open. */
  readonly keepMounted?: boolean;
  readonly bodyRef?: Ref<HTMLDivElement> | undefined;
  readonly children: ReactNode;
  readonly footer?: ReactNode;
}

export function CrossThreadRow(props: CrossThreadRowProps) {
  const t = useWebT();
  const bodyId = useId();
  const { bot, expanded, onOpen, bodyRef } = props;
  const openLabel = t("chat.crossThread.open", { name: props.name });
  return (
    <div
      className="w-full min-w-0 rounded-2xl border border-border/60 bg-muted/45 text-sm text-foreground"
      data-cross-thread-row={bot ? "bot" : "thread"}
    >
      <div className="flex min-w-0 items-center gap-1 pe-1.5">
        <button
          type="button"
          aria-expanded={expanded}
          aria-controls={bodyId}
          data-scroll-anchor-ignore
          onClick={props.onToggle}
          className="flex min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-2xl px-3 py-2 text-left focus-visible:outline-2 focus-visible:outline-ring"
        >
          {bot ? (
            <BotIdentityFace bot={bot} size={20} />
          ) : (
            <span className="flex size-5 shrink-0 items-center justify-center">
              <MessagesSquareIcon aria-hidden className="size-4 text-muted-foreground" />
            </span>
          )}
          <span className="max-w-[45%] shrink-0 truncate font-semibold">{props.title ?? props.name}</span>
          {bot ? (
            <span className="shrink-0 text-2xs text-muted-foreground" data-cross-thread-role="">
              {t(bot.role === "main" ? "botSidebar.roleMain" : "botSidebar.roleMember")}
            </span>
          ) : null}
          {props.machine !== null ? (
            <span
              className="shrink-0 truncate text-2xs text-muted-foreground"
              style={{ maxWidth: "25%" }}
              data-cross-thread-machine=""
            >
              · {props.machine}
            </span>
          ) : null}
          <span className="min-w-0 flex-1 truncate text-muted-foreground" data-cross-thread-preview="">
            {typeof props.preview === "string" ? props.preview.normalize("NFC") : props.preview}
          </span>
          {props.status ? (
            <span className="shrink-0 text-xs text-muted-foreground" data-cross-thread-status="">
              {props.status}
            </span>
          ) : null}
          <ChevronDownIcon aria-hidden className={cn("size-3.5 shrink-0 text-muted-foreground", expanded && "rotate-180")} />
        </button>
        <Tooltip>
          <TooltipTrigger
            render={
              <Button
                size="icon-xs"
                variant="ghost-muted"
                aria-label={openLabel}
                aria-disabled={onOpen === null || undefined}
                data-cross-thread-open=""
                onClick={() => onOpen?.()}
              />
            }
          >
            <ArrowUpRightIcon />
          </TooltipTrigger>
          <TooltipPopup>{props.openDetail}</TooltipPopup>
        </Tooltip>
      </div>
      <div id={bodyId} ref={bodyRef} hidden={!expanded} data-cross-thread-body="">
        {expanded || props.keepMounted ? (
          <>
            <div className={cn("px-3 pt-1 pb-3", !props.keepMounted && "max-h-96 overflow-auto")}>{props.children}</div>
            {props.footer}
          </>
        ) : null}
      </div>
    </div>
  );
}
