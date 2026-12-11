import { isMutedByQuietHours } from "@goat2/client";
import {
  resolveNotificationFatigueConfig,
  type HostNotificationSettings,
  type NotificationFatigueConfig,
  type NotificationFatigueVerdict,
} from "@goat2/client/notifications";

import type { DoorbellKind } from "./doorbell";

export interface FatigueAlertInput {
  readonly eventId: string;
  readonly kind: DoorbellKind;
  readonly environmentId?: string;
  readonly threadId?: string;
  readonly requestId?: string;
}

export type FatigueDecisionReason =
  | "deliver_normal"
  | "urgent_exempt"
  | "duplicate_event"
  | "coalesce_window"
  | "burst_cap_quiet"
  | "burst_cap_coalesce"
  | "quiet_hours"
  | "quiet_escalation";

export interface FatigueDecision {
  readonly verdict: NotificationFatigueVerdict;
  readonly reason: FatigueDecisionReason;
  readonly coalescedCount: number;
}

export interface QuietEscalationEvent {
  readonly requestId: string;
  readonly eventId: string;
  readonly environmentId?: string;
  readonly threadId?: string;
  readonly verdict: "deliver_quiet";
  readonly reason: "quiet_escalation";
}

export interface NotificationFatiguePolicyOptions {
  readonly now?: () => number;
  readonly hostSettings?: HostNotificationSettings | null;
  readonly config?: Partial<NotificationFatigueConfig>;
  readonly maxSeenEvents?: number;
}

export interface NotificationFatiguePolicy {
  readonly evaluate: (input: FatigueAlertInput) => FatigueDecision;
  readonly evaluatePendingEscalations: () => ReadonlyArray<QuietEscalationEvent>;
  readonly resolveRequest: (requestId: string) => void;
  readonly updateHostSettings: (settings: HostNotificationSettings | null) => void;
  readonly reset: () => void;
}

interface ThreadFatigueState {
  lastDeliveredAtMs: number;
  coalescedCount: number;
  recentDeliveryTimesMs: Array<number>;
  quietOverflowEmitted: boolean;
}

interface HeldNeedsYouRecord {
  readonly requestId: string;
  readonly eventId: string;
  readonly environmentId?: string;
  readonly threadId?: string;
  readonly heldSinceMs: number;
  escalated: boolean;
}

const DEFAULT_MAX_SEEN_EVENTS = 512;
const MAX_HELD_ESCALATIONS = 64;

function threadKeyOf(input: FatigueAlertInput): string {
  return `${input.environmentId ?? "_"}::${input.threadId ?? "_"}`;
}

/**
 * Bounded mobile notification fatigue policy:
 * - Deduplicates identical eventIds
 * - Coalesces rapid non-urgent alerts per thread within `coalesceWindowMs`
 * - Enforces per-thread burst caps (`burstCapPerThread` in `burstWindowMs`) with quiet downgrade then coalesce
 * - Never drops `needs_you` due to non-urgent burst caps
 * - Respects host quiet hours (`isMutedByQuietHours`) and escalates quiet-held `needs_you` at most once
 *   after `quietEscalationDelayMs`.
 */
export function createNotificationFatiguePolicy(
  options: NotificationFatiguePolicyOptions = {},
): NotificationFatiguePolicy {
  const now = options.now ?? Date.now;
  let hostSettings: HostNotificationSettings | null = options.hostSettings ?? null;
  let config = resolveNotificationFatigueConfig(hostSettings, options.config);
  const maxSeenEvents = Math.max(32, options.maxSeenEvents ?? DEFAULT_MAX_SEEN_EVENTS);

  const seenEvents = new Map<string, number>();
  const threadStates = new Map<string, ThreadFatigueState>();
  const heldNeedsYou = new Map<string, HeldNeedsYouRecord>();

  const recordSeenEvent = (eventId: string, currentMs: number): boolean => {
    if (seenEvents.has(eventId)) return false;
    seenEvents.set(eventId, currentMs);
    while (seenEvents.size > maxSeenEvents) {
      const oldest = seenEvents.keys().next().value;
      if (oldest === undefined) break;
      seenEvents.delete(oldest);
    }
    return true;
  };

  const pruneThreadStates = () => {
    while (threadStates.size > config.maxTrackedThreads) {
      const oldest = threadStates.keys().next().value;
      if (oldest === undefined) break;
      threadStates.delete(oldest);
    }
  };

  const trackHeldNeedsYou = (input: FatigueAlertInput, currentMs: number) => {
    const key = input.requestId ?? input.eventId;
    if (heldNeedsYou.has(key)) return;
    heldNeedsYou.set(key, {
      requestId: key,
      eventId: input.eventId,
      ...(input.environmentId !== undefined ? { environmentId: input.environmentId } : {}),
      ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
      heldSinceMs: currentMs,
      escalated: false,
    });
    while (heldNeedsYou.size > MAX_HELD_ESCALATIONS) {
      const oldest = heldNeedsYou.keys().next().value;
      if (oldest === undefined) break;
      heldNeedsYou.delete(oldest);
    }
  };

  const evaluate = (input: FatigueAlertInput): FatigueDecision => {
    const currentMs = now();
    if (!recordSeenEvent(input.eventId, currentMs)) {
      return { verdict: "coalesce", reason: "duplicate_event", coalescedCount: 0 };
    }

    if (hostSettings !== null && isMutedByQuietHours(hostSettings, input.kind, new Date(currentMs))) {
      if (input.kind === "needs_you") {
        trackHeldNeedsYou(input, currentMs);
      }
      return { verdict: "suppress_quiet_hours", reason: "quiet_hours", coalescedCount: 0 };
    }

    if (input.kind === "needs_you") {
      return { verdict: "deliver", reason: "urgent_exempt", coalescedCount: 0 };
    }

    const key = threadKeyOf(input);
    const existing = threadStates.get(key);
    if (existing === undefined) {
      threadStates.set(key, {
        lastDeliveredAtMs: currentMs,
        coalescedCount: 0,
        recentDeliveryTimesMs: [currentMs],
        quietOverflowEmitted: false,
      });
      pruneThreadStates();
      return { verdict: "deliver", reason: "deliver_normal", coalescedCount: 0 };
    }

    // Refresh LRU order.
    threadStates.delete(key);
    threadStates.set(key, existing);

    // Prune timestamps outside sliding burst window.
    const windowStart = currentMs - config.burstWindowMs;
    existing.recentDeliveryTimesMs = existing.recentDeliveryTimesMs.filter((t) => t > windowStart);
    if (existing.recentDeliveryTimesMs.length < config.burstCapPerThread) {
      existing.quietOverflowEmitted = false;
    }

    // Short coalesce window suppresses rapid back-to-back updates on the same thread.
    if (currentMs >= existing.lastDeliveredAtMs && currentMs - existing.lastDeliveredAtMs < config.coalesceWindowMs) {
      existing.coalescedCount += 1;
      return {
        verdict: "coalesce",
        reason: "coalesce_window",
        coalescedCount: existing.coalescedCount,
      };
    }

    // Per-thread burst cap: allow first overflow quietly, coalesce subsequent overflow until window drains.
    if (existing.recentDeliveryTimesMs.length >= config.burstCapPerThread) {
      if (!existing.quietOverflowEmitted) {
        existing.quietOverflowEmitted = true;
        existing.lastDeliveredAtMs = currentMs;
        const flushed = existing.coalescedCount;
        existing.coalescedCount = 0;
        return {
          verdict: "deliver_quiet",
          reason: "burst_cap_quiet",
          coalescedCount: flushed,
        };
      }
      existing.coalescedCount += 1;
      return {
        verdict: "coalesce",
        reason: "burst_cap_coalesce",
        coalescedCount: existing.coalescedCount,
      };
    }

    existing.lastDeliveredAtMs = currentMs;
    existing.recentDeliveryTimesMs.push(currentMs);
    const flushed = existing.coalescedCount;
    existing.coalescedCount = 0;
    return {
      verdict: "deliver",
      reason: "deliver_normal",
      coalescedCount: flushed,
    };
  };

  const evaluatePendingEscalations = (): ReadonlyArray<QuietEscalationEvent> => {
    const currentMs = now();
    const out: Array<QuietEscalationEvent> = [];
    for (const record of heldNeedsYou.values()) {
      if (record.escalated) continue;
      if (currentMs - record.heldSinceMs >= config.quietEscalationDelayMs) {
        record.escalated = true;
        out.push({
          requestId: record.requestId,
          eventId: record.eventId,
          ...(record.environmentId !== undefined ? { environmentId: record.environmentId } : {}),
          ...(record.threadId !== undefined ? { threadId: record.threadId } : {}),
          verdict: "deliver_quiet",
          reason: "quiet_escalation",
        });
      }
    }
    return out;
  };

  const resolveRequest = (requestId: string): void => {
    heldNeedsYou.delete(requestId);
  };

  const updateHostSettings = (settings: HostNotificationSettings | null): void => {
    hostSettings = settings;
    config = resolveNotificationFatigueConfig(hostSettings, options.config);
  };

  const reset = (): void => {
    seenEvents.clear();
    threadStates.clear();
    heldNeedsYou.clear();
  };

  return {
    evaluate,
    evaluatePendingEscalations,
    resolveRequest,
    updateHostSettings,
    reset,
  };
}

export const sharedNotificationFatiguePolicy: NotificationFatiguePolicy =
  createNotificationFatiguePolicy();

export function evaluateMobileNotificationFatigue(input: FatigueAlertInput): FatigueDecision {
  return sharedNotificationFatiguePolicy.evaluate(input);
}

export function updateMobileNotificationFatigueHostSettings(
  settings: HostNotificationSettings | null,
): void {
  sharedNotificationFatiguePolicy.updateHostSettings(settings);
}

/** The GOAT Bot attention kinds (ChannelAttentionEvent["kind"]). */
export type BotAttentionKind = "question" | "approval" | "sign_in" | "failed" | "finished";

const BOT_ATTENTION_FATIGUE_KIND: Record<BotAttentionKind, DoorbellKind> = {
  question: "needs_you",
  approval: "needs_you",
  sign_in: "needs_you",
  failed: "turn_failed",
  finished: "turn_completed",
};

/**
 * A local GOAT Bot alert as the policy reads it. Every ask (question, approval, sign in) is needs_you by its kind,
 * whether or not it carries a request id, so the policy never holds one back; results are turn results.
 */
export function botAttentionFatigueInput(event: {
  readonly environmentId: string;
  readonly eventId: string;
  readonly botId: string;
  readonly taskId: string;
  readonly kind: BotAttentionKind;
  readonly requestId?: string;
}): FatigueAlertInput {
  return {
    eventId: `${event.environmentId}:${event.eventId}`,
    kind: BOT_ATTENTION_FATIGUE_KIND[event.kind],
    environmentId: event.environmentId,
    threadId: `bot:${event.botId}:${event.taskId}`,
    ...(event.requestId !== undefined ? { requestId: event.requestId } : {}),
  };
}

/** Whether a local alert is posted at all: a coalesced, repeated or held one is not. */
export function shouldPostLocalAlert(decision: FatigueDecision): boolean {
  return decision.verdict === "deliver" || decision.verdict === "deliver_quiet";
}
