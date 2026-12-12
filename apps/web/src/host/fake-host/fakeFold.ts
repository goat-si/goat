// The demo host's settled-turn folding (subscribe_thread foldSettledTurns), after the real host's
// crates/goat2-host-ws/src/ws/replay_fold.rs: every settled turn but the latest leaves out its own intermediate items
// (reasoning, commands, tools, searches, screen cells, workspace preparation) and the assistant messages before its
// answer, except every reply marked final and every substantive reply without a phase; thread_caught_up.foldedTurns
// names each omitted range. One difference: demo logs carry no checkpoint lines, so a turn counts as settled once its
// own run.finished arrives (the real host also waits for the checkpoint it writes right after).
import type { FoldedTurnDigest, LogLine } from "@goat2/contracts-rs";
import { isSubstantiveAssistantReplyText } from "@goat2/shared/assistantReplyText";
import { encodedBytes } from "./helpers.ts";

const INTERMEDIATE = new Set(["reasoning", "command_execution", "dynamic_tool", "web_search", "file_search", "screen_cell", "workspace_preparation"]);

type AnswerItem = { readonly text?: string; readonly phase?: string | null };

function isThin(item: AnswerItem): boolean {
  return !isSubstantiveAssistantReplyText(item.text ?? "");
}

/** The replay with settled turns folded, and one digest per turn that omitted lines. */
export function fakeFoldSettledTurns(lines: readonly LogLine[]): { readonly lines: LogLine[]; readonly foldedTurns: FoldedTurnDigest[] } {
  const starts = lines.flatMap((line, index) => (line.type === "run.started" ? [{ index, runId: line.runId }] : []));
  const omit = new Set<number>();
  const foldedTurns: FoldedTurnDigest[] = [];
  for (const [turn, current] of starts.entries()) {
    const following = starts[turn + 1];
    if (following === undefined) break;
    const { index: start, runId } = current;
    const end = following.index;
    const finished = lines.slice(start, end).find((line) => line.type === "run.finished" && line.runId === runId);
    if (!finished) continue;
    const items = lines.slice(start, end).flatMap((line, offset) =>
      line.type === "item.completed" && line.runId === runId ? [{ index: start + offset, line }] : []);
    const answers = items.filter(({ line }) => line.item.type === "assistant_message" && (line.item as { delivery?: unknown }).delivery == null);
    // Every reply marked final, and every substantive one without a phase, wherever it sits.
    const keep = new Set(
      answers.flatMap(({ index, line }) => {
        const answer = line.item as AnswerItem;
        return answer.phase === "final_answer" || (answer.phase == null && !isThin(answer)) ? [index] : [];
      }),
    );
    const last = answers.at(-1);
    // The last message stays unless it is explicit commentary after an answer already kept, so a commentary-only
    // turn is never left without its message.
    if (last && ((last.line.item as AnswerItem).phase !== "commentary" || keep.size === 0)) {
      keep.add(last.index);
      if (isThin(last.line.item as AnswerItem)) {
        const before = answers.slice(0, -1).findLast(({ line }) => (line.item as AnswerItem).phase !== "commentary" && !isThin(line.item as AnswerItem));
        if (before) keep.add(before.index);
      }
    }
    const digest: FoldedTurnDigest = { turnIndex: turn, runId, fromSeq: Number.MAX_SAFE_INTEGER, toSeq: 0, omittedItems: 0, omittedBytes: 0 };
    for (const { index, line } of items) {
      const foldable = line.item.type === "assistant_message" ? answers.some((a) => a.index === index) && !keep.has(index) : INTERMEDIATE.has(line.item.type);
      if (!foldable) continue;
      omit.add(index);
      digest.fromSeq = Math.min(digest.fromSeq, line.seq);
      digest.toSeq = Math.max(digest.toSeq, line.seq);
      digest.omittedItems += 1;
      digest.omittedBytes += encodedBytes(line) + 1;
    }
    const elapsed = Date.parse(finished.at) - Date.parse(lines[start]?.at ?? "");
    if (digest.omittedItems > 0) foldedTurns.push(Number.isFinite(elapsed) && elapsed >= 0 ? { ...digest, durationMs: elapsed } : digest);
  }
  return { lines: lines.filter((_, index) => !omit.has(index)), foldedTurns };
}
