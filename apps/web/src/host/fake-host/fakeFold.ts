// The demo host's settled-turn folding (subscribe_thread foldSettledTurns), after the real host's
// crates/goat2-host-ws/src/ws/replay_fold.rs: every settled turn but the latest leaves out its own intermediate items
// (reasoning, commands, tools, searches, screen cells, workspace preparation) and the assistant messages before its
// answer, except every reply marked final, every substantive reply without a phase and the message a question still
// open or answered was about (#6048, #6296); thread_caught_up.foldedTurns names each omitted range. One difference:
// demo logs carry no checkpoint lines, so a turn counts as settled once its own run.finished arrives (the real host
// also waits for the checkpoint it writes right after).
import { isBotNoReplyPlaceholder } from "@goat2/client/bot-notify-dedup";
import type { FoldedTurnDigest, LogLine } from "@goat2/contracts-rs";
import { isSubstantiveAssistantReplyText } from "@goat2/client/runtime/shared/assistantReplyText";
import { encodedBytes } from "./helpers.ts";

const INTERMEDIATE = new Set(["reasoning", "command_execution", "dynamic_tool", "web_search", "file_search", "screen_cell", "workspace_preparation"]);

type AnswerItem = { readonly text?: string; readonly phase?: string | null };

function isThin(item: AnswerItem): boolean {
  return !isSubstantiveAssistantReplyText(item.text ?? "");
}

/** The question requests whose item keeps the message before it: still open, or answered (replay_fold.rs QuestionRequests). */
function questionKeepsContext(lines: readonly LogLine[]): (runId: string, itemId: string, requestId: string) => boolean {
  // By the request's run (empty for a thread-level request) and item, as the web's runId/itemId key.
  const requestByItem = new Map<string, string>();
  const open = new Set<string>();
  const answered = new Set<string>();
  for (const line of lines) {
    if (line.type === "request.opened") {
      if (line.itemId != null) requestByItem.set(`${line.runId ?? ""}/${line.itemId}`, line.requestId);
      open.add(line.requestId);
    } else if (line.type === "request.resolved") {
      open.delete(line.requestId);
      if (line.outcome === "answered") answered.add(line.requestId);
    }
  }
  return (runId, itemId, requestId) =>
    [requestId, requestByItem.get(`${runId}/${itemId}`)].some((id) => id !== undefined && (answered.has(id) || open.has(id)));
}

/** The replay with settled turns folded, and one digest per turn that omitted lines. */
export function fakeFoldSettledTurns(lines: readonly LogLine[], bot = false): { readonly lines: LogLine[]; readonly foldedTurns: FoldedTurnDigest[] } {
  const starts = lines.flatMap((line, index) => (line.type === "run.started" ? [{ index, runId: line.runId }] : []));
  const keepsContext = questionKeepsContext(lines);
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
      // A bot's closing control is hidden. Keep the actual answer even when it was short.
      if (bot && isBotNoReplyPlaceholder((last.line.item as AnswerItem).text ?? "")) {
        const before = answers.slice(0, -1).findLast(({ line }) => {
          const { phase, text } = line.item as AnswerItem;
          return (phase == null || phase === "final_answer") && text?.trim() && !isBotNoReplyPlaceholder(text);
        });
        if (before) keep.add(before.index);
      }
      if (isThin(last.line.item as AnswerItem)) {
        const before = answers.slice(0, -1).findLast(({ line }) => (line.item as AnswerItem).phase !== "commentary" && !isThin(line.item as AnswerItem));
        if (before) keep.add(before.index);
      }
    }
    // The nearest assistant message before a question still open or answered; the walk stops at an earlier question,
    // a user message and a steer the engine accepted into the run.
    for (let index = start; index < end; index += 1) {
      const line = lines[index];
      if (line?.type !== "item.completed" || line.runId !== runId || line.item.type !== "user_input_request") continue;
      if (!keepsContext(runId, line.item.id, (line.item as { requestId: string }).requestId)) continue;
      for (let previous = index - 1; previous > start; previous -= 1) {
        const candidate = lines[previous];
        if (candidate === undefined) break;
        if (candidate.type === "input.delivered" && candidate.runId === runId && candidate.as === "steer" && candidate.outcome === "accepted") break;
        if (candidate.type !== "item.completed" || candidate.runId !== runId) continue;
        if (candidate.item.type === "user_input_request" || candidate.item.type === "user_message") break;
        if (candidate.item.type === "assistant_message") {
          keep.add(previous);
          break;
        }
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
