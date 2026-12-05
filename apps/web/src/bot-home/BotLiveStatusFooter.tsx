// Grok Bot live status footer (IMG_3222.png): bare, borderless left-aligned `• • •  <phase>` row right above the composer.
// Strictly follows D3 pure chat (zero raw tool names, commands, or file paths) and `$dev-design` neutral ink restraint.
import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { ContentStreamKind, TurnItem } from "../host/wire.ts";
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
}

export function hasActiveBotTool(runningItems: Readonly<Record<string, TurnItem>> | undefined): boolean {
  if (!runningItems) return false;
  for (const item of Object.values(runningItems)) {
    if (!isKnownTurnItem(item)) return true;
    if (item.type !== "assistant_message" && item.type !== "user_message" && item.type !== "reasoning") return true;
  }
  return false;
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
