import { scopeThreadRef } from "@goat/client-runtime/environment";
import type {
  EnvironmentId,
  ScopedThreadRef,
  SuperRoomChange,
  SuperRoomView,
} from "@goat/contracts";
import { useAtomValue } from "@effect/atom-react";
import { useState } from "react";
import { environmentThreadDetails } from "../../state/threads";
import { ThreadApprovalCard } from "../chat/ChildThreadApprovals";
import { useGT } from "gt-react";
import { Dialog, DialogPopup, DialogTitle, DialogTrigger } from "../ui/dialog";
import { Button } from "../ui/button";

type Delivery = SuperRoomView["deliveries"][number];
type Props = {
  sender?: string;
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

function MemberRequests({ thread, title }: { thread: ScopedThreadRef; title: string }) {
  const pending = useAtomValue(environmentThreadDetails.pendingRequestsAtom(thread));
  const error = useAtomValue(environmentThreadDetails.errorAtom(thread));
  return (
    <>
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
      {pending?.userInputs.map((input) => (
        <div key={input.requestId}>
          {input.questions.map((question) => (
            <p key={question.id}>{question.question}</p>
          ))}
        </div>
      ))}
      {pending?.approvals.map((approval) => (
        <ThreadApprovalCard key={approval.requestId} entry={{ thread, title, approval }} />
      ))}
    </>
  );
}

export function RoomHandoffTrail({ deliveries, ...props }: Props) {
  return deliveries.map((delivery) => (
    <ExecutionDetails key={delivery.handle} delivery={delivery} {...props} />
  ));
}

function ExecutionDetails({
  sender,
  delivery,
  name,
  status,
  environmentId,
  members,
  disabled,
  onChange,
  onJump,
  onMention,
}: Omit<Props, "deliveries"> & { delivery: Delivery }) {
  const gt = useGT();
  const [open, setOpen] = useState(false);
  const { handle, state, rootSeq, resultSeq, cancellableAttempt, runningAttempt } = delivery;
  const threadId =
    delivery.threadId ?? members.find((member) => member.handle === handle)?.threadId;
  const owner = name(handle);
  const label = sender
    ? gt("{sender} → {owner} · {status}", { sender, owner, status: status[state] })
    : owner + " · " + status[state];
  return (
    <div
      role="group"
      aria-label={label}
      className={
        sender
          ? "mt-2 flex flex-wrap items-center gap-x-2 border-s-2 border-border ps-2.5 text-xs text-muted-foreground"
          : "mt-1 flex flex-wrap items-center gap-2 text-xs text-muted-foreground"
      }
    >
      <span>{label}</span>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogTrigger
          render={
            <Button variant="link" size="xs" className="underline decoration-muted-foreground/60" />
          }
        >
          {gt("View execution details")}
        </DialogTrigger>
        {open && (
          <DialogPopup className="max-h-[78dvh] max-w-lg overflow-y-auto p-4">
            <DialogTitle>{gt("View execution details")}</DialogTitle>
            <p className="text-sm">{label}</p>
            {state === "running" && threadId && (
              <MemberRequests thread={scopeThreadRef(environmentId, threadId)} title={owner} />
            )}
            {delivery.preview && (
              <p className="whitespace-pre-wrap break-words">{delivery.preview}</p>
            )}
            {delivery.detail && (
              <p className="break-words text-destructive">
                {delivery.detail ===
                "An approval was declined during this run. The member did not publish a reply."
                  ? gt(
                      "An approval was declined during this run. The member did not publish a reply.",
                    )
                  : delivery.detail === "The member finished without publishing a ROOM_REPLY."
                    ? gt("The member finished without publishing a reply.")
                    : delivery.detail}
              </p>
            )}
            {delivery.tokens != null && (
              <span>{gt("{count} tokens", { count: delivery.tokens })}</span>
            )}
            <div className="flex flex-wrap items-center gap-2">
              {rootSeq != null && (
                <Button
                  variant="ghost"
                  size="xs"
                  onClick={() => {
                    setOpen(false);
                    onJump(rootSeq);
                  }}
                >
                  {gt("Original request")}
                </Button>
              )}
              {resultSeq != null && (
                <Button
                  variant="ghost"
                  size="xs"
                  onClick={() => {
                    setOpen(false);
                    onJump(resultSeq);
                  }}
                >
                  {gt("View result")}
                </Button>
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
                  onClick={() => {
                    setOpen(false);
                    onMention(handle);
                  }}
                >
                  {gt("Mention @{handle}", { handle: name(handle) })}
                </Button>
              )}
            </div>
          </DialogPopup>
        )}
      </Dialog>
    </div>
  );
}
