import { scopeThreadRef } from "@goat/client-runtime/environment";
import type { EnvironmentId, SuperRoomChange, SuperRoomView } from "@goat/contracts";
import { Link } from "@tanstack/react-router";
import { useGT } from "gt-react";
import { buildThreadRouteParams } from "../../threadRoutes";
import { Button } from "../ui/button";

type Delivery = SuperRoomView["deliveries"][number];
type Props = {
  sender: string;
  deliveries: readonly Delivery[];
  name: (handle: string) => string;
  status: Record<Delivery["state"], string>;
  environmentId: EnvironmentId;
  members: SuperRoomView["members"];
  disabled: boolean;
  onChange: (change: SuperRoomChange) => unknown;
  onJump: (seq: number) => void;
  onMention?: ((handle: string) => void) | undefined;
};

export function RoomHandoffTrail({
  sender,
  deliveries,
  name,
  status,
  environmentId,
  members,
  disabled,
  onChange,
  onJump,
  onMention,
}: Props) {
  const gt = useGT();
  return deliveries.map((delivery) => {
    const { handle, state, rootSeq, resultSeq, cancellableAttempt, runningAttempt } = delivery;
    const threadId =
      delivery.threadId ?? members.find((member) => member.handle === handle)?.threadId;
    return (
      <details key={handle} className="mt-2 text-xs text-muted-foreground">
        <summary className="w-fit max-w-full cursor-pointer rounded-sm hover:text-foreground">
          {gt("{sender} → {owner} · {status}", {
            sender,
            owner: name(handle),
            status: status[state],
          })}
        </summary>
        <div className="ms-1 mt-1 border-s-2 border-border ps-2">
          {delivery.detail && <p className="break-words text-destructive">{delivery.detail}</p>}
          {delivery.tokens != null && (
            <span>{gt("{count} tokens", { count: delivery.tokens })}</span>
          )}
          <div className="flex flex-wrap items-center gap-2">
            {rootSeq != null && (
              <Button variant="ghost" size="xs" onClick={() => onJump(rootSeq)}>
                {gt("Original request")}
              </Button>
            )}
            {resultSeq != null && (
              <Button variant="ghost" size="xs" onClick={() => onJump(resultSeq)}>
                {gt("View result")}
              </Button>
            )}
            {threadId && (state === "running" || state === "failed" || state === "done") && (
              <Link
                className="underline underline-offset-2"
                to="/$environmentId/$threadId"
                params={buildThreadRouteParams(scopeThreadRef(environmentId, threadId))}
              >
                {gt("Open thread")}
              </Link>
            )}
            {cancellableAttempt != null && state === "queued" && (
              <Button
                size="xs"
                variant="outline"
                disabled={disabled}
                onClick={() =>
                  void onChange({
                    kind: "cancelHandoff",
                    seq: delivery.seq,
                    handle,
                    attempt: cancellableAttempt,
                  })
                }
              >
                {gt("Cancel handoff")}
              </Button>
            )}
            {runningAttempt != null && state === "running" && (
              <Button
                size="xs"
                variant="outline"
                disabled={disabled}
                onClick={() =>
                  void onChange({
                    kind: "stopHandoff",
                    seq: delivery.seq,
                    handle,
                    attempt: runningAttempt,
                  })
                }
              >
                {gt("Stop")}
              </Button>
            )}
            {delivery.retryable && (
              <Button
                size="xs"
                variant="outline"
                disabled={disabled}
                onClick={() => void onChange({ kind: "retry", seq: delivery.seq, handle })}
              >
                {gt("Retry")}
              </Button>
            )}
            {state === "limited" && onMention && (
              <Button
                size="xs"
                variant="outline"
                disabled={disabled}
                onClick={() => onMention(handle)}
              >
                {gt("Mention @{handle}", { handle: name(handle) })}
              </Button>
            )}
          </div>
        </div>
      </details>
    );
  });
}
