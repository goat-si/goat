// Grok Bot live status footer (IMG_3222.png): bare, borderless left-aligned `• • •  <phase>` row right above the composer.
// Strictly follows D3 pure chat (zero raw tool names, commands, or file paths) and `$dev-design` neutral ink restraint.
import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { ContentStreamKind, LogLine, TurnItem } from "../host/wire.ts";
import { createBotResultWatermarks, type BotResultWatermarkSeed } from "../host/botNotifyDedup.ts";
import { fillCopy, useBotHomeCopy } from "./copy.ts";

export type BotLiveStatus =
  | { readonly kind: "quiet" }
  | { readonly kind: "thinking" }
  | { readonly kind: "working" }
  | { readonly kind: "wrapping" }
  | { readonly kind: "background"; readonly count: number };

export interface BotLiveStatusInput {
  readonly fenced?: boolean | undefined;
  readonly awaitingUser: boolean;
  readonly running: boolean;
  readonly hasActiveTool: boolean;
  readonly hasStreamedAssistantText: boolean;
  readonly backgroundActiveCount: number;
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
    if (kind === "assistant_text" && text.trim().length > 0) return true;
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
  if (input.backgroundActiveCount > 0) return { kind: "background", count: input.backgroundActiveCount };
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

export interface BotLiveStatusFooterProps extends BotLiveStatusInput {
  readonly onOpenWork?: (() => void) | undefined;
}

export function BotLiveStatusFooter({
  fenced = false,
  awaitingUser,
  running,
  hasActiveTool,
  hasStreamedAssistantText,
  backgroundActiveCount,
  resultDelivered,
  onOpenWork,
}: BotLiveStatusFooterProps) {
  const copy = useBotHomeCopy();
  const status = deriveBotLiveStatus({
    fenced,
    awaitingUser,
    running,
    hasActiveTool,
    hasStreamedAssistantText,
    backgroundActiveCount,
    resultDelivered,
  });
  if (status.kind === "quiet") return null;

  const reduced = prefersReducedMotion();

  if (status.kind === "background") {
    const label = fillCopy(copy.liveBackgroundWork, { count: status.count });
    const ariaLabel = fillCopy(copy.liveBackgroundWorkLabel, { count: status.count });
    return (
      <div className="bot-live-status-wrap">
        <button
          type="button"
          className="bot-live-status bot-live-status-button"
          data-bot-live-status="background"
          data-reduced-motion={reduced ? "true" : undefined}
          aria-label={ariaLabel}
          onClick={onOpenWork}
        >
          <TypingDots />
          <span className="bot-live-status-text">{label}</span>
        </button>
      </div>
    );
  }

  const label =
    status.kind === "working"
      ? copy.liveWorking
      : status.kind === "wrapping"
        ? copy.liveWrappingUp
        : copy.liveThinking;

  return (
    <div className="bot-live-status-wrap">
      <div
        className="bot-live-status"
        role="status"
        aria-live="polite"
        data-bot-live-status={status.kind}
        data-reduced-motion={reduced ? "true" : undefined}
      >
        <TypingDots />
        <span className="bot-live-status-text">{label}</span>
      </div>
    </div>
  );
}
