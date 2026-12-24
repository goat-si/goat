import { CheckIcon, CopyIcon } from "~/components/solar";
import { commandDisplayText } from "@goat2/client/work-log";
import { type ReactNode, useState } from "react";

import { useCopyToClipboard } from "~/hooks/useCopyToClipboard";
import { cn } from "~/lib/utils";
import { Button } from "../ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { ShellCommandBlock } from "./ShellCommandBlock";
import { isSelectionClick } from "./selectionClick";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import { useWebT } from "../../i18n/index.ts";

export function ToolCallCard(props: {
  readonly title: string;
  readonly footer?: ReactNode;
  readonly children: ReactNode;
}) {
  return (
    <div
      data-tool-call-card
      className="overflow-hidden rounded-[10px] border-[length:var(--hairline-width,1px)] border-(--border-subtle) bg-(--surface-code-well) tabular-nums"
    >
      <div className="flex h-7 items-center ps-2.5 pe-1 font-sans text-xs text-muted-foreground">
        <span className="min-w-0 truncate">{props.title}</span>
      </div>
      <div className="px-2.5 pb-2">{props.children}</div>
      {props.footer ? (
        <div className="flex justify-end px-2.5 pb-1.5 font-sans text-xs text-muted-foreground">
          {props.footer}
        </div>
      ) : null}
    </div>
  );
}

/**
 * Wraps one part of a tool call with its own copy button, shown on hover or keyboard focus.
 * The wrapped content reserves the button's lane with `pe-7` so the button never covers text.
 */
export function CopyRegion(props: {
  readonly text: string;
  readonly label: string;
  readonly children: ReactNode;
}) {
  const t = useWebT();
  const { copyToClipboard, isCopied } = useCopyToClipboard({ timeout: 1500, target: "text" });
  const text = props.text;
  return (
    <div className="group/copy relative">
      {props.children}
      {text.trim() ? (
        // Touch screens have no hover, so the button stays visible there.
        <span className="absolute top-0 right-0 opacity-0 transition-opacity group-hover/copy:opacity-100 focus-within:opacity-100 pointer-coarse:opacity-100">
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  type="button"
                  variant="ghost-muted"
                  size="icon-xs"
                  aria-label={props.label}
                  onClick={() => copyToClipboard(text, undefined)}
                />
              }
            >
              {isCopied ? <CheckIcon className="size-3" /> : <CopyIcon className="size-3" />}
            </TooltipTrigger>
            <TooltipPopup side="top">{isCopied ? t("chat.tableCopied") : props.label}</TooltipPopup>
          </Tooltip>
        </span>
      ) : null}
    </div>
  );
}

export function ShellCommandLine({ command }: { readonly command: string }) {
  const [expanded, setExpanded] = useState(false);
  const toggle = () => setExpanded((value) => !value);
  return (
    <div
      role="button"
      tabIndex={0}
      aria-expanded={expanded}
      onClick={(event) => {
        if (isSelectionClick(event)) return;
        toggle();
      }}
      onKeyDown={(event) => {
        if (
          event.target !== event.currentTarget ||
          (event.key !== "Enter" && event.key !== " ") ||
          event.repeat ||
          isImeComposingEvent(event)
        )
          return;
        event.preventDefault();
        toggle();
      }}
      className={cn(
        "cursor-pointer rounded-sm pe-7 focus-visible:outline-2 focus-visible:outline-ring",
        !expanded && "line-clamp-2",
      )}
    >
      <span aria-hidden className="me-[1ch] text-muted-foreground select-none">
        $
      </span>
      <ShellCommandBlock command={commandDisplayText(command)} />
    </div>
  );
}
