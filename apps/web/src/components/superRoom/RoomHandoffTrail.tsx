import { roomErrorText } from "./roomText";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import type {
  EnvironmentId,
  ScopedThreadRef,
  SuperRoomChange,
  SuperRoomView,
} from "@goat/contracts";
import { useAtomValue } from "@effect/atom-react";
import { useRef } from "react";
import { createPortal } from "react-dom";
import { useExecutionPanel } from "./RoomExecutionLayout";
import { ShieldAlertIcon, XIcon } from "../solar";
import { environmentThreadDetails } from "../../state/threads";
import { ThreadApprovalCard } from "../chat/ChildThreadApprovals";
import { useGT } from "gt-react";
import { Button } from "../ui/button";
import { Tooltip, TooltipTrigger, TooltipPopup } from "../ui/tooltip";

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

export function PendingApprovalNotice({
  thread,
  action,
}: {
  thread: ScopedThreadRef;
  action?: { member: string; open: () => void };
}) {
  const gt = useGT();
  const pending = useAtomValue(environmentThreadDetails.pendingRequestsAtom(thread));
  if (!pending?.approvals.length) return null;
  const label = gt("Needs approval · {count}", { count: pending.approvals.length });
  if (action)
    return (
      <div className="flex min-h-7 items-center gap-2 text-xs">
        <ShieldAlertIcon aria-hidden="true" className="size-4 shrink-0 text-warning-foreground" />
        <span className="min-w-0 flex-1 truncate">
          {action.member} · {label}
        </span>
        <Button
          type="button"
          size="xs"
          variant="secondary"
          onClick={action.open}
          aria-label={action.member + " · " + label}
        >
          {gt("View execution details")}
        </Button>
      </div>
    );
  return (
    <span className="rounded bg-muted px-1.5 py-0.5 font-medium text-foreground">{label}</span>
  );
}

function MemberRequests({ thread, title }: { thread: ScopedThreadRef; title: string }) {
  const gt = useGT();
  const pending = useAtomValue(environmentThreadDetails.pendingRequestsAtom(thread));
  const error = useAtomValue(environmentThreadDetails.errorAtom(thread));
  return (
    <>
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {roomErrorText(gt, error)}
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
        <ThreadApprovalCard
          presentation="inspector"
          key={approval.requestId}
          entry={{ thread, title, approval }}
        />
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
  const panel = useExecutionPanel();
  const key = JSON.stringify([delivery.seq, delivery.handle]);
  const open = panel.selected === key;
  const trigger = useRef<HTMLButtonElement>(null);
  function close() {
    panel.select(null);
    trigger.current?.focus();
  }
  const { handle, state, rootSeq, resultSeq, cancellableAttempt, runningAttempt } = delivery;
  const threadId =
    delivery.threadId ?? members.find((member) => member.handle === handle)?.threadId;
  const reason = delivery.detail && roomErrorText(gt, delivery.detail, name);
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
      {state === "running" && threadId && (
        <PendingApprovalNotice thread={scopeThreadRef(environmentId, threadId)} />
      )}
      {(state === "failed" || state === "stopped") && reason && (
        <Tooltip>
          <TooltipTrigger
            render={<span className="line-clamp-2 min-w-0 break-words text-destructive" />}
          >
            {reason}
          </TooltipTrigger>
          <TooltipPopup>{reason}</TooltipPopup>
        </Tooltip>
      )}
      <Button
        ref={trigger}
        variant="link"
        size="xs"
        aria-expanded={open}
        onClick={() => (open ? close() : panel.select(key))}
      >
        {gt("View execution details")}
      </Button>
      {open &&
        panel.host &&
        createPortal(
          <aside
            aria-label={gt("View execution details")}
            onKeyDown={(event) => {
              if (event.key === "Escape" && !event.defaultPrevented) close();
            }}
            className="flex min-h-0 flex-1 flex-col text-sm"
          >
            <header className="flex shrink-0 items-start justify-between gap-2 border-b border-border px-4 py-3">
              <div className="min-w-0">
                <h2 className="font-semibold">{gt("View execution details")}</h2>
                <p className="mt-1 break-words text-xs text-muted-foreground">{label}</p>
                {delivery.modelSelection && (
                  <p className="mt-1 break-words text-xs text-muted-foreground">
                    {gt("Model")} · {delivery.modelSelection.model}
                    {delivery.modelSelection.options
                      ?.map((o) => " · " + o.id + "=" + String(o.value))
                      .join("")}
                  </p>
                )}
              </div>
              <Button
                autoFocus
                variant="ghost-muted"
                size="xs"
                aria-label={gt("Close")}
                onClick={close}
              >
                <XIcon />
              </Button>
            </header>
            <div className="min-h-0 space-y-4 overflow-y-auto p-4">
              {state === "running" && threadId && (
                <MemberRequests thread={scopeThreadRef(environmentId, threadId)} title={owner} />
              )}
              {delivery.preview && (
                <p className="whitespace-pre-wrap break-words">{delivery.preview}</p>
              )}
              {delivery.detail && <p className="break-words text-destructive">{reason}</p>}
              {delivery.tokens != null && (
                <span>{gt("{count} tokens", { count: delivery.tokens })}</span>
              )}
              <div className="flex flex-wrap items-center gap-2">
                {rootSeq != null && (
                  <Button
                    variant="ghost"
                    size="xs"
                    onClick={() => {
                      close();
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
                      close();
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
                {runningAttempt != null && (state === "running" || state === "queued") && (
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
                      close();
                      onMention(handle);
                    }}
                  >
                    {gt("Mention @{handle}", { handle: name(handle) })}
                  </Button>
                )}
              </div>
            </div>
          </aside>,
          panel.host,
        )}
    </div>
  );
}
