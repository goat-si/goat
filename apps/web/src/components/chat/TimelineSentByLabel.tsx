import type { EnvironmentId, MessageId, ThreadId } from "@goat2/contracts";
import type { ReactNode, Ref } from "react";

import { GOAT2_ENVIRONMENT_ID } from "../../environment.ts";
import type { BotIdentity } from "../../host/botIdentity.ts";
import { useWebT } from "../../i18n/index.ts";
import { randomUUID } from "../../lib/utils";
import type { OpenThreadOptions } from "../../lib/sentFromNavigation";
import { useNavigate } from "~/npm-shims/tanstack-react-router.tsx";
import { InlineButton } from "../ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { CrossThreadRow } from "../../timeline/CrossThreadRow.tsx";
import { MessageAuthorHeading } from "./TimelineRowParts";

export type SentBySender =
  /** A thread this environment holds; the name opens it. */
  | { readonly kind: "open"; readonly threadId: ThreadId; readonly title: string }
  | { readonly kind: "deleted"; readonly title: string }
  /** A thread on another machine, as that machine named it; opens only while it is connected. */
  | {
      readonly kind: "remote";
      readonly environmentId: EnvironmentId;
      readonly threadId: ThreadId;
      readonly title: string;
      readonly connected: boolean;
    }
  /** Recorded, but this app holds no such thread. */
  | { readonly kind: "unknown" }
  /** Delivered without a sender, such as a send from another machine. */
  | { readonly kind: "unrecorded" };

/**
 * A message another thread's agent sent into this one: that bot's or thread's row, with the message below when opened.
 * Open goes to the call that sent it; a bot opens its own chat. A thread that cannot be opened says why.
 */
export function AgentMessageRow(props: {
  readonly sender: SentBySender;
  /** The sender's bot when its thread belongs to one. */
  readonly bot: BotIdentity | null;
  /** The thread the log names as the sender, on the bot's machine. */
  readonly senderThreadId: ThreadId | null;
  readonly machine: string | null;
  readonly destination: { readonly threadId: ThreadId; readonly messageId: MessageId } | null;
  readonly preview: string;
  readonly updateCount: number;
  /** Files that come with the message, so a closed row says they are there. */
  readonly attachmentCount: number;
  readonly sentAt: string;
  readonly time: string;
  readonly expanded: boolean;
  readonly onToggle: () => void;
  readonly keepMounted: boolean;
  readonly bodyRef: Ref<HTMLDivElement> | undefined;
  readonly copyButton: ReactNode;
  readonly status: ReactNode;
  readonly onOpenThread: (threadId: ThreadId, options?: OpenThreadOptions) => void;
  readonly children: ReactNode;
}) {
  const t = useWebT();
  const navigate = useNavigate();
  const { sender, bot, destination } = props;
  const named = sender.kind === "open" || sender.kind === "deleted" || sender.kind === "remote" ? sender.title : null;
  const name = bot?.name ?? named ?? t("chat.crossThread.another");
  const senderThreadId = props.senderThreadId;
  const openBot =
    bot !== null && senderThreadId !== null
      ? () => {
          const environment = bot.machine?.nodeId ?? GOAT2_ENVIRONMENT_ID;
          void navigate({ to: `/${encodeURIComponent(environment)}/${encodeURIComponent(senderThreadId)}` });
        }
      : null;
  const openThread =
    sender.kind === "open" || (sender.kind === "remote" && sender.connected)
      ? () => props.onOpenThread(sender.threadId, openOptions(sender, destination))
      : null;
  const onOpen = openBot ?? openThread;
  const openDetail =
    onOpen !== null
      ? [props.machine, props.sentAt].filter((part) => part !== null).join(" · ")
      : sender.kind === "remote"
        ? t("chat.crossThread.opensWhenConnected")
        : sender.kind === "deleted"
          ? t("chat.crossThread.deleted")
          : sender.kind === "unknown"
            ? t("chat.crossThread.unavailable")
            : t("chat.crossThread.unrecorded");
  return (
    <div className="flex w-full flex-col gap-1" data-user-message-attribution="agent">
      <MessageAuthorHeading>{name}</MessageAuthorHeading>
      <CrossThreadRow
        bot={bot}
        name={name}
        machine={props.machine}
        preview={props.preview}
        status={props.updateCount > 1 ? t("chat.crossThread.updates", { count: props.updateCount }) : props.attachmentCount > 0 ? t("chat.crossThread.attachments", { count: props.attachmentCount }) : null}
        expanded={props.expanded}
        onToggle={props.onToggle}
        onOpen={onOpen}
        openDetail={openDetail}
        keepMounted={props.keepMounted}
        bodyRef={props.bodyRef}
        footer={
          <div className="flex min-w-0 items-center gap-2 border-t border-border/60 px-3 py-1 text-xs text-muted-foreground">
            <span className="min-w-0 truncate">
              {t(bot ? "chat.crossThread.fromBot" : "chat.crossThread.fromThread", { name })}
            </span>
            <Tooltip>
              <TooltipTrigger render={<span tabIndex={0} className="shrink-0 tabular-nums" />}>{props.time}</TooltipTrigger>
              <TooltipPopup>{props.sentAt}</TooltipPopup>
            </Tooltip>
            <span className="flex-1" />
            {props.copyButton}
            {onOpen !== null ? (
              <InlineButton tone="muted" onClick={onOpen}>
                {t("chat.crossThread.open", { name })}
              </InlineButton>
            ) : null}
          </div>
        }
      >
        {props.children}
      </CrossThreadRow>
      {props.status}
    </div>
  );
}

function openOptions(
  target: Extract<SentBySender, { kind: "open" | "remote" }>,
  destination: { readonly threadId: ThreadId; readonly messageId: MessageId } | null,
): OpenThreadOptions {
  const remote = target.kind === "remote" ? target.environmentId : undefined;
  return {
    ...(remote === undefined ? {} : { environmentId: remote }),
    ...(destination === null
      ? {}
      : {
          sentFrom: {
            ...destination,
            senderThreadId: target.threadId,
            ...(remote === undefined ? {} : { senderEnvironmentId: remote }),
            activation: randomUUID(),
          },
        }),
  };
}
