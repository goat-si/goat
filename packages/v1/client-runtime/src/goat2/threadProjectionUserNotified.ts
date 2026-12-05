import type * as DateTime from "effect/DateTime";

export interface Goat2UserNotifiedDraft {
  readonly seq: number;
  readonly runId: string | null;
  readonly kind: string;
  readonly source?: string;
  readonly text: string;
  readonly at: DateTime.Utc;
}

const SENTENCE_END = /[.!?…。！？]$/u;

/**
 * Matches `guards::final_text` (`crates/goat2-host-core/src/bot/guards.rs:355`):
 * when `run_finished` strips a repeated ack prefix from `last_answer`, the emitted
 * `user.notified` (`kind: "result"`, `source: "session"`) is the trimmed suffix of
 * the run's completed `assistant_message`.
 */
function isFinalTextMirror(assistantText: string, notifiedText: string): boolean {
  if (assistantText === notifiedText) return true;
  if (assistantText.length <= notifiedText.length) return false;
  if (!assistantText.endsWith(notifiedText)) return false;
  const prefixRaw = assistantText.slice(0, assistantText.length - notifiedText.length);
  if (!/\s$/u.test(prefixRaw)) return false;
  const prefix = prefixRaw.trim();
  return prefix.length > 0 && SENTENCE_END.test(prefix);
}

/**
 * Selects `user.notified` lines to project as synthetic `assistant_message` items on bot
 * threads: preserves every distinct `user.notified` log event (including host-written
 * `fixed`/`fallback` receipts and null-run notices), skipping only `source === "session"`
 * events that demonstrably mirror an unconsumed completed or live-streaming `assistant_message`
 * of the same non-null `runId` (each assistant item consumes at most one mirror match).
 */
export function selectProjectedUserNotified(input: {
  readonly lines: ReadonlyArray<Goat2UserNotifiedDraft>;
  readonly completedAssistantTextsByRun: ReadonlyMap<string, ReadonlyArray<string>>;
  readonly activeRunId: string | null;
  readonly activeStreamingTexts: ReadonlyArray<string>;
}): Array<Goat2UserNotifiedDraft> {
  if (input.lines.length === 0) return [];
  const remainingByRun = new Map<string, Array<string>>();
  for (const [runId, texts] of input.completedAssistantTextsByRun) {
    remainingByRun.set(runId, [...texts]);
  }
  const remainingStreaming = [...input.activeStreamingTexts];
  const selected: Array<Goat2UserNotifiedDraft> = [];

  for (const entry of input.lines) {
    const trimmed = entry.text.trim();
    if (trimmed.length === 0) continue;
    if (entry.runId !== null && entry.source === "session") {
      const completed = remainingByRun.get(entry.runId);
      if (completed !== undefined && completed.length > 0) {
        const allowSuffixMirror = entry.kind === "result";
        const matchIdx = completed.findIndex((text) =>
          allowSuffixMirror ? isFinalTextMirror(text, trimmed) : text === trimmed,
        );
        if (matchIdx >= 0) {
          completed.splice(matchIdx, 1);
          continue;
        }
      }
      if (entry.runId === input.activeRunId && remainingStreaming.length > 0) {
        const streamIdx = remainingStreaming.indexOf(trimmed);
        if (streamIdx >= 0) {
          remainingStreaming.splice(streamIdx, 1);
          continue;
        }
      }
    }
    selected.push({ ...entry, text: trimmed });
  }
  return selected;
}
