// Grok Bot live status footer (IMG_3222.png): bare, borderless left-aligned `• • •  <phase>` row right above the composer.
// Strictly follows D3 pure chat (zero raw tool names, commands, or file paths) and `$dev-design` neutral ink restraint.
import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { ContentStreamKind, LogLine, TurnItem } from "../host/wire.ts";
import { createBotResultWatermarks, type BotResultWatermarkSeed } from "../host/botNotifyDedup.ts";
import { couldBeSuppressedBotAssistantReplyPrefix } from "./botReplySanitizer.ts";
import { BotActiveWorkPill } from "./BotActiveWorkPill.tsx";
import type { BotActiveWorkItem } from "./botActiveWork.ts";
import { Face } from "./Face.tsx";
import type { BotRowData } from "../host/store.ts";
import { useBotHomeCopy } from "./copy.ts";
import { useSyncExternalStore } from "react";
import { useOptionalHostClient } from "../host/HostProvider.tsx";

const noSubscribe = () => () => {};

export type BotLiveStatus =
  | { readonly kind: "quiet" }
  | { readonly kind: "thinking" }
  | { readonly kind: "working" }
  | { readonly kind: "wrapping" };

export interface BotLiveStatusInput {
  readonly fenced?: boolean | undefined;
  readonly awaitingUser: boolean;
  readonly running: boolean;
  readonly hasActiveTool: boolean;
  readonly hasStreamedAssistantText: boolean;
  /** The live run already sent the person its result (botDeliveredResultAt): nothing is left to think about. */
  readonly resultDelivered?: boolean | undefined;
}

const NON_TOOL_ITEM_TYPES = new Set(["assistant_message", "user_message", "reasoning"]);

function startedAfter(item: TurnItem, at: string | null | undefined): boolean {
  if (!at || !item.startedAt) return true;
  return Date.parse(item.startedAt) > Date.parse(at);
}

/** A tool is running; with `startedAfterAt`, only one started after that time (the send call that delivered a result
 * is still finishing when its result line lands, and is not new work). */
export function hasActiveBotTool(runningItems: Readonly<Record<string, TurnItem>> | undefined, startedAfterAt?: string | null): boolean {
  if (!runningItems) return false;
  for (const item of Object.values(runningItems)) {
    if (isKnownTurnItem(item) && NON_TOOL_ITEM_TYPES.has(item.type)) continue;
    if (startedAfter(item, startedAfterAt)) return true;
  }
  return false;
}

/**
 * When the live run's session already sent a result for every person's message it carries (`goat_send_to_user` kind
 * "result", source "session"; botNotifyDedup.ts): the latest result's time, else null. A message steered in after it
 * is owed its own answer, and a tool started after it is new work, so the footer speaks again.
 */
export function botDeliveredResultAt(lines: readonly LogLine[] | undefined, resultSeed?: BotResultWatermarkSeed): string | null {
  if (!lines) return null;
  let activeRunId: string | null = null;
  const answers = createBotResultWatermarks(resultSeed);
  for (const line of lines) {
    answers.observe(line);
    if (line.type === "checkpoint") activeRunId = line.fold.activeRunId;
    else if (line.type === "run.started") activeRunId = line.runId;
    else if (line.type === "run.finished" && activeRunId === line.runId) activeRunId = null;
  }
  const at = answers.resultAt(activeRunId);
  if (at === null) return null;
  for (const line of lines) {
    if (line.type !== "item.completed" || line.runId !== activeRunId) continue;
    if (isKnownTurnItem(line.item) && NON_TOOL_ITEM_TYPES.has(line.item.type)) continue;
    if (startedAfter(line.item, at)) return null;
  }
  return at;
}

export function hasStreamedBotAssistantText(
  streaming: Readonly<Record<string, string>> | undefined,
  streamKinds?: Readonly<Record<string, ContentStreamKind>> | undefined,
): boolean {
  if (!streaming) return false;
  for (const [id, text] of Object.entries(streaming)) {
    const kind = streamKinds?.[id] ?? "assistant_text";
    if (kind === "assistant_text" && text.trim().length > 0 && !couldBeSuppressedBotAssistantReplyPrefix(text)) return true;
  }
  return false;
}

export function deriveBotLiveStatus(input: BotLiveStatusInput): BotLiveStatus {
  if (input.fenced || input.awaitingUser) return { kind: "quiet" };
  if (input.running) {
    if (input.hasActiveTool) return { kind: "working" };
    // The answer is already in the chat; what streams now is turn-closing chatter the chat leaves out.
    if (input.resultDelivered) return { kind: "quiet" };
    if (input.hasStreamedAssistantText) return { kind: "wrapping" };
    return { kind: "thinking" };
  }
  return { kind: "quiet" };
}

function prefersReducedMotion(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

function TypingDots() {
  return (
    <span className="bot-typing-dots" aria-hidden="true">
      <span className="bot-typing-dot" data-bot-typing-dot="" />
      <span className="bot-typing-dot" data-bot-typing-dot="" />
      <span className="bot-typing-dot" data-bot-typing-dot="" />
    </span>
  );
}

/** The Active Work pill shows while the bot has running workers, except when the conversation waits on the person (the
 * ask speaks), the bot is fenced, the right sidebar already shows those workers, or the composer's background-work banner already lists them. */
export function showBotActiveWork(input: {
  readonly count: number;
  readonly fenced?: boolean | undefined;
  readonly awaitingUser: boolean;
  readonly composerShowsBackgroundWork?: boolean | undefined;
  readonly rightPanelOpen?: boolean | undefined;
}): boolean {
  return (
    input.count > 0 &&
    !input.fenced &&
    !input.awaitingUser &&
    !input.composerShowsBackgroundWork &&
    !input.rightPanelOpen
  );
}

export interface BotLiveStatusFooterProps extends BotLiveStatusInput {
  /** Optional bot profile for showing the animated bot face beside the calm status text. */
  readonly bot?: BotRowData | undefined;
  /** The bot's running workers (useBotActiveWork). */
  readonly activeWork?: readonly BotActiveWorkItem[] | undefined;
  /** The composer's background-work banner lists the bot's work now, so the pill stays hidden. */
  readonly composerShowsBackgroundWork?: boolean | undefined;
  /** The right sidebar is open and displays active worker activity, so the inline worker pill stays quiet. */
  readonly rightPanelOpen?: boolean | undefined;
  /** Opens one worker by its store key. */
  readonly onOpenTask?: ((key: string) => void) | undefined;
  /** Opens the bot's Tasks list (the pill's picker, All tasks). */
  readonly onOpenWork?: (() => void) | undefined;
}

export function BotLiveStatusFooter({
  bot,
  fenced = false,
  awaitingUser,
  running,
  hasActiveTool,
  hasStreamedAssistantText,
  resultDelivered,
  activeWork,
  composerShowsBackgroundWork,
  rightPanelOpen,
  onOpenTask,
  onOpenWork,
}: BotLiveStatusFooterProps) {
  const copy = useBotHomeCopy();
  const client = useOptionalHostClient();
  const connection = useSyncExternalStore(client?.subscribe ?? noSubscribe, () => client?.getSnapshot().connection ?? "open");
  const status = deriveBotLiveStatus({
    fenced,
    awaitingUser,
    running,
    hasActiveTool,
    hasStreamedAssistantText,
    resultDelivered,
  });
  // While the host is unreachable nothing is known to be working: no busy dots and no worker list that may be stale. The bot chat's status banner
  // (App.tsx deriveStatusBanners: reconnecting / host disconnected / offline) already says so.
  if (connection !== "open") return null;
  const work = activeWork ?? [];
  const pill =
    onOpenTask && showBotActiveWork({ count: work.length, fenced, awaitingUser, composerShowsBackgroundWork, rightPanelOpen })
      ? <BotActiveWorkPill key={work.length > 1 ? "many" : "one"} items={work} onOpenTask={onOpenTask} onOpenWork={onOpenWork} />
      : null;
  if (status.kind === "quiet") return pill ? <div className="bot-live-status-wrap bot-live-status-row">{pill}</div> : null;

  const reduced = prefersReducedMotion();

  const label =
    status.kind === "working"
      ? copy.liveWorking
      : status.kind === "wrapping"
        ? copy.liveWrappingUp
        : copy.liveThinking;

  return (
    <div className="bot-live-status-wrap bot-live-status-row">
      <div
        className="bot-live-status"
        role="status"
        aria-live="polite"
        data-bot-live-status={status.kind}
        data-reduced-motion={reduced ? "true" : undefined}
      >
        {bot ? <Face bot={bot} size={18} live={!reduced} reading={status.kind === "thinking"} /> : <TypingDots />}
        <span className="bot-live-status-text">{label}</span>
      </div>
      {pill}
    </div>
  );
}
