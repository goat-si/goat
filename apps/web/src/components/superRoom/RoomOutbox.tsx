import type { SuperRoomChange, SuperRoomView } from "@goat/contracts";
import { useGT } from "gt-react";
import { useRef } from "react";
import { GripVerticalIcon, PencilIcon, TrashIcon } from "../solar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { Button } from "../ui/button";

type Outbox = NonNullable<SuperRoomView["outbox"]>;
export function RoomOutbox({
  outbox,
  disabled,
  canEdit,
  onEdit,
  submit,
  format,
}: {
  outbox: Outbox;
  disabled: boolean;
  canEdit: (item: Outbox[number]) => boolean;
  onEdit: (item: Outbox[number]) => void;
  submit: (
    change: Extract<SuperRoomChange, { kind: "moveQueued" | "removeQueued" }>,
  ) => Promise<boolean>;
  format: (text: string) => string;
}) {
  const gt = useGT();
  const draggedRequest = useRef<string | null>(null);
  return (
    <ol
      aria-label={gt("Queued")}
      aria-live="polite"
      className="mx-3 -mb-6 max-h-36 shrink-0 overflow-y-auto rounded-xl border border-border bg-card px-3 pt-1 pb-4"
    >
      {outbox.map((item, index) => (
        <li
          key={item.requestId}
          onDragOver={(event) => {
            if (draggedRequest.current && !disabled) event.preventDefault();
          }}
          onDrop={(event) => {
            event.preventDefault();
            const source = draggedRequest.current;
            draggedRequest.current = null;
            if (source && source !== item.requestId && !disabled)
              void submit({
                kind: "moveQueued",
                requestId: source,
                target: item.requestId,
                after: outbox.findIndex((q) => q.requestId === source) < index,
              });
          }}
          className="flex h-8 items-center gap-2 text-xs text-muted-foreground"
        >
          {outbox.length > 1 && (
            <Tooltip>
              <TooltipTrigger
                render={<button type="button" />}
                draggable={!disabled}
                disabled={disabled}
                aria-label={gt("Sort")}
                className="cursor-grab text-muted-foreground hover:text-foreground active:cursor-grabbing"
                onDragStart={(event) => {
                  draggedRequest.current = item.requestId;
                  event.dataTransfer.setData("text/plain", item.requestId);
                  event.dataTransfer.effectAllowed = "move";
                }}
                onDragEnd={() => {
                  draggedRequest.current = null;
                }}
                onKeyDown={(event) => {
                  if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
                  event.preventDefault();
                  const after = event.key === "ArrowDown";
                  const target = outbox[index + (after ? 1 : -1)];
                  if (target)
                    void submit({
                      kind: "moveQueued",
                      requestId: item.requestId,
                      target: target.requestId,
                      after,
                    });
                }}
              >
                <GripVerticalIcon className="size-3.5" />
              </TooltipTrigger>
              <TooltipPopup>{gt("Sort")}</TooltipPopup>
            </Tooltip>
          )}
          <span className="w-4 shrink-0 text-end tabular-nums">{index + 1}</span>
          <Tooltip>
            <TooltipTrigger
              render={<span />}
              className="min-w-0 flex-1 truncate text-sm text-foreground/80"
            >
              {format(item.text)}
            </TooltipTrigger>
            <TooltipPopup>{format(item.text)}</TooltipPopup>
          </Tooltip>
          <Tooltip>
            <TooltipTrigger
              render={
                <Button size="icon-xs" variant="ghost" disabled={disabled || !canEdit(item)} />
              }
              aria-label={gt("Edit")}
              onClick={() => onEdit(item)}
            >
              <PencilIcon className="size-3.5" />
            </TooltipTrigger>
            <TooltipPopup>{gt("Edit")}</TooltipPopup>
          </Tooltip>
          <Tooltip>
            <TooltipTrigger
              render={<Button size="icon-xs" variant="ghost" />}
              aria-label={gt("Remove")}
              disabled={disabled}
              onClick={() => void submit({ kind: "removeQueued", requestId: item.requestId })}
            >
              <TrashIcon className="size-3.5" />
            </TooltipTrigger>
            <TooltipPopup>{gt("Remove")}</TooltipPopup>
          </Tooltip>
        </li>
      ))}
    </ol>
  );
}
