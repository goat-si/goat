// GOAT 2 seam: the user message hover bar actions besides Copy (owner v2 spec 2026-12-16): Edit opens the inline editor
// in place of the bubble, and Fork forks the conversation before the message into a new thread with its prompt as draft.
import { use } from "react";
import { GitForkIcon, PencilIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { useWebT } from "../i18n/index.ts";
import { DeferredUserMessageInlineEditor } from "./deferredRewindBranchDialog.ts";
import { TimelineMessageForkContext } from "./threadContext.ts";

const preloadEditor = () => {
  void DeferredUserMessageInlineEditor.preload().catch(() => undefined);
};

export function EditUserMessageButton({
  disabled,
  editing,
  onClick,
}: {
  readonly disabled: boolean;
  readonly editing: boolean;
  readonly onClick: () => void;
}) {
  const tr = useWebT();
  const label = tr("editFromHere.edit");
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            type="button"
            size="xs"
            variant="ghost-muted"
            data-user-message-edit=""
            disabled={disabled}
            aria-label={label}
            aria-expanded={editing}
            onPointerEnter={preloadEditor}
            onFocus={preloadEditor}
            onClick={(event) => {
              // Safari does not focus a clicked button; the editor returns focus here on Cancel or Escape.
              event.currentTarget.focus();
              onClick();
            }}
          />
        }
      >
        <PencilIcon className="size-3" />
      </TooltipTrigger>
      <TooltipPopup side="top">{label}</TooltipPopup>
    </Tooltip>
  );
}

export function ForkUserMessageButton({ messageId, itemId }: { readonly messageId: string; readonly itemId: string | null }) {
  const tr = useWebT();
  const fork = use(TimelineMessageForkContext);
  if (fork === null) return null;
  const target = fork.forkable.has(messageId) ? messageId : itemId !== null && fork.forkable.has(itemId) ? itemId : null;
  const unavailable = target === null || fork.busy;
  const tooltip = target === null
    ? tr("editFromHere.forkUnavailableFirstMessage")
    : fork.busy
      ? tr("editFromHere.forking")
      : tr("editFromHere.forkTooltip");
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            type="button"
            size="xs"
            variant="ghost-muted"
            data-user-message-fork=""
            aria-label={tr("editFromHere.fork")}
            aria-disabled={unavailable || undefined}
            className="aria-disabled:cursor-not-allowed aria-disabled:opacity-50"
            onClick={(event) => {
              if (unavailable || target === null) return;
              const box = event.currentTarget.getBoundingClientRect();
              fork.onFork(target, { x: box.left, y: box.bottom });
            }}
          />
        }
      >
        <GitForkIcon className="size-3" />
      </TooltipTrigger>
      <TooltipPopup side="top">{tooltip}</TooltipPopup>
    </Tooltip>
  );
}
