// GOAT 2 seam: Fork on a user message (owner v2 spec 2026-12-16) forks the conversation before that message into a new
// thread whose composer draft is the message's prompt. A message can fork when a visible run comes before it; the first
// message cannot. Steered messages sit inside a run, so they have no "before" to fork at and offer no Fork.
import { useMemo } from "react";
import type { OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";
import { useStableCallback } from "../lib/useLatest.ts";
import { collapseCapabilityContextForDraft } from "../composer/composerCapabilityContext.ts";
import type { TimelineMessageForkContextValue } from "./threadContext.ts";

export interface MessageForkTarget {
  /** Projected run id of the run just before the message (fork-qualified in a fork's composed history). */
  readonly runId: string;
  readonly draft: string;
}

/** Fork targets keyed by both the user message id and its item id (rows name a message by either). */
export function deriveMessageForkTargets(items: ReadonlyArray<OrchestrationV2ProjectedTurnItem>): ReadonlyMap<string, MessageForkTarget> {
  const targets = new Map<string, MessageForkTarget>();
  let previous: string | null = null;
  let current: string | null = null;
  for (const { item } of items) {
    const runId = item.runId ?? null;
    if (runId === null) continue;
    if (runId !== current) {
      previous = current;
      current = runId;
    }
    if (item.type !== "user_message" || previous === null) continue;
    if (item.inputIntent === "steer" || item.inputIntent === "promoted_queued_to_steer") continue;
    const target = { runId: previous, draft: collapseCapabilityContextForDraft(item.text) };
    targets.set(String(item.id), target);
    if (item.messageId) targets.set(String(item.messageId), target);
  }
  return targets;
}

export function useMessageForkContext(input: {
  readonly enabled: boolean;
  readonly items: ReadonlyArray<OrchestrationV2ProjectedTurnItem>;
  readonly busy: boolean;
  readonly onFork: (target: MessageForkTarget, anchor: { readonly x: number; readonly y: number }) => void;
}): TimelineMessageForkContextValue | null {
  const { enabled, items, busy } = input;
  const targets = useMemo(() => deriveMessageForkTargets(items), [items]);
  // Streaming replaces the items on every delta; the rows only re-render when the set of forkable messages changes.
  const signature = [...targets.keys()].join("\n");
  const forkable = useMemo(() => new Set(signature === "" ? [] : signature.split("\n")), [signature]);
  const latestTargets = useStableCallback(() => targets);
  const handleFork = useStableCallback(input.onFork);
  const onFork = useStableCallback((messageId: string, anchor: { readonly x: number; readonly y: number }) => {
    const target = latestTargets().get(messageId);
    if (target) handleFork(target, anchor);
  });
  return useMemo(() => (enabled ? { forkable, busy, onFork } : null), [enabled, forkable, busy, onFork]);
}
