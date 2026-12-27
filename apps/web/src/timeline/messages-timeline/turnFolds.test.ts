import { describe, expect, it, vi } from "vitest";
// Perf-R6a: a settled turn the host's replay folded (subscribe_thread foldSettledTurns) arrives without its work; its
// fold row still shows, carries the host's duration and opens by loading the omitted lines.
import { RunId } from "@goat2/contracts";
import { line, item } from "../../host/fakeHost.ts";
import type { LogLine } from "../../host/wire.ts";
import { projectGoat2Thread } from "../testing/projectGoat2Thread.ts";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../../session-logic.ts";
import { formatDuration } from "@goat2/client/orchestration-timing";
import { deriveMessagesTimelineRows } from "../../components/chat/MessagesTimeline.logic.ts";
import { hostFoldedTurnsByRunId, threadFindHistory, type HostFoldedTurn } from "./turnFolds.ts";
import { fakeFoldSettledTurns } from "../../host/fake-host/fakeFold.ts";
import type { ToolCallVisibility } from "@goat2/contracts/settings";

const T = "2026-12-12T01:00:00.000Z";
const at = (s: number) => new Date(Date.parse(T) + s * 1000).toISOString();
const accepted = (seq: number, id: string, text: string): LogLine =>
  line(seq, at(seq), { type: "input.accepted", inputId: id, from: { kind: "user" }, mode: "followup", text, clientRequestId: "c-" + id });
const started = (seq: number, runId: string, inputIds: string[]): LogLine =>
  line(seq, at(seq), { type: "run.started", runId, inputIds, generation: 1, engineRef: null });
const finished = (seq: number, runId: string): LogLine => line(seq, at(seq), { type: "run.finished", runId, outcome: "completed" });
const answer = (seq: number, runId: string, id: string, text: string): LogLine =>
  line(seq, at(seq), { type: "item.completed", runId, engineLocator: null, item: item("t", runId, id, at(seq), { type: "assistant_message", messageId: "m-" + id, text, streaming: false }) });
const command = (seq: number, runId: string, id: string, input: string): LogLine =>
  line(seq, at(seq), { type: "item.completed", runId, engineLocator: null, item: item("t", runId, id, at(seq), { type: "command_execution", input, exitCode: 0, output: "ok" }) });

// r1 is settled and folded by the host: its command (seq 3) is not in the replay. r2 is the latest turn, sent whole.
const foldedReplay = [accepted(1, "i1", "first"), started(2, "r1", ["i1"]), answer(4, "r1", "a1", "Done with the first."), finished(5, "r1"),
  accepted(6, "i2", "second"), started(7, "r2", ["i2"]), command(8, "r2", "c2", "ls"), answer(9, "r2", "a2", "Done with the second."), finished(10, "r2")];
const r1 = RunId.make("r1");

function rows(
  lines: LogLine[],
  extra: { hostFoldedTurns?: ReadonlyMap<RunId, HostFoldedTurn>; expandedRunIds?: ReadonlySet<RunId>; toolCallVisibility?: ToolCallVisibility } = {},
) {
  const projected = projectGoat2Thread({ threadId: "t", lines, streaming: {} });
  const timelineEntries = deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: projected.visibleTurnItems, optimisticMessages: [] });
  return deriveMessagesTimelineRows({ timelineEntries, isWorking: false, turnDiffSummaries: [], supportsConversationRollback: false, openRequestIds: projected.openRequestIds, answeredRequestIds: projected.answeredRequestIds, ...extra });
}
const turnFolds = (list: ReturnType<typeof rows>) => list.flatMap((row) => (row.kind === "turn-fold" ? [row] : []));

describe("host-folded turns (Perf-R6a)", () => {
  it("a folded turn without its work has no fold row unless the host said it folded it", () => {
    expect(turnFolds(rows(foldedReplay)).map((row) => row.runId)).toEqual(["r2"]);
    const folds = turnFolds(rows(foldedReplay, { hostFoldedTurns: new Map([[r1, { durationMs: 65_000, loading: false, error: null }]]) }));
    expect(folds.map((row) => row.runId)).toEqual(["r1", "r2"]);
    expect(folds[0]).toMatchObject({ expanded: false, hostFold: { loading: false, error: null } });
    // The host's run time wins over the entry timestamps, which miss the folded work.
    expect(folds[0]?.duration).toBe(formatDuration(65_000));
    expect(folds[1]?.hostFold).toBeUndefined();
  });

  it("an opened folded turn shows its loading state until the work arrives, then folds as any other turn", () => {
    const loading = turnFolds(rows(foldedReplay, { hostFoldedTurns: new Map([[r1, { loading: true, error: null }]]), expandedRunIds: new Set([r1]) }));
    expect(loading[0]).toMatchObject({ runId: "r1", expanded: true, hostFold: { loading: true, error: null } });
    const loaded = [...foldedReplay.slice(0, 2), command(3, "r1", "c1", "ls"), ...foldedReplay.slice(2)];
    const after = rows(loaded, { expandedRunIds: new Set([r1]) });
    expect(turnFolds(after)[0]).toMatchObject({ runId: "r1", expanded: true });
    expect(turnFolds(after)[0]?.hostFold).toBeUndefined();
    expect(after.some((row) => row.kind === "work")).toBe(true);
  });

  it("builds the host-folded map from the view's digests and pages", () => {
    const digest = (runId: string, durationMs?: number) => ({ turnIndex: 0, runId, fromSeq: 1, toSeq: 2, omittedItems: 1, omittedBytes: 1, ...(durationMs === undefined ? {} : { durationMs }) });
    expect(hostFoldedTurnsByRunId(undefined, undefined)).toBeUndefined();
    const map = hostFoldedTurnsByRunId([digest("r1", 5), digest("r2"), digest("r3")], { r2: { reqId: "fold:r2:3" }, r3: { reqId: null, error: "boom" } });
    expect([...map!.entries()]).toEqual([
      ["r1", { durationMs: 5, loading: false, error: null }],
      ["r2", { loading: true, error: null }],
      ["r3", { loading: false, error: "boom" }],
    ]);
  });
});

describe("host-folded turns without an answer (Perf-R6a review)", () => {
  // r1 settled without any assistant message: the host folded all of its work, so nothing of it is drawn.
  const answerless = [accepted(1, "i1", "first"), started(2, "r1", ["i1"]), finished(5, "r1"),
    accepted(6, "i2", "second"), started(7, "r2", ["i2"]), answer(9, "r2", "a2", "Done with the second."), finished(10, "r2")];

  it("draws the fold row right after the turn's prompt", () => {
    const list = rows(answerless, { hostFoldedTurns: new Map([[r1, { durationMs: 3_000, loading: false, error: null }]]) });
    const kinds = list.map((row) => (row.kind === "turn-fold" ? `fold:${row.runId}` : row.kind === "message" ? `${row.message.role}:${row.message.text}` : row.kind));
    const fold = kinds.indexOf("fold:r1");
    expect(fold).toBeGreaterThan(kinds.indexOf("user:first"));
    expect(fold).toBeLessThan(kinds.indexOf("user:second"));
  });

  it("draws the row of a run that started without a prompt at the run's start", () => {
    // r1 started on its own (no input) and settled without an answer: nothing of it is drawn, and no prompt marks it.
    const promptless = [accepted(1, "i0", "zero"), started(2, "r0", ["i0"]), answer(3, "r0", "a0", "Done with zero."), finished(4, "r0"),
      started(5, "r1", []), finished(7, "r1"),
      accepted(8, "i2", "second"), started(9, "r2", ["i2"]), answer(10, "r2", "a2", "Done with the second."), finished(11, "r2")];
    const folds = hostFoldedTurnsByRunId([{ runId: "r1", durationMs: 2_000 }], undefined, promptless);
    expect(folds?.get(r1)?.startedAt).toBe(at(5));
    const list = rows(promptless, { hostFoldedTurns: folds! });
    const kinds = list.map((row) => (row.kind === "turn-fold" ? `fold:${row.runId}` : row.kind === "message" ? `${row.message.role}:${row.message.text}` : row.kind));
    const fold = kinds.indexOf("fold:r1");
    expect(fold).toBeGreaterThan(kinds.indexOf("assistant:Done with zero."));
    expect(fold).toBeLessThan(kinds.indexOf("user:second"));
  });
});

describe("thread find over folded turns (Perf-R6a)", () => {
  const history = { hasOlder: false, loading: false, error: null, onLoadOlder: vi.fn(), onFindOlder: vi.fn() };
  const digest = (runId: string) => ({ runId });

  it("counts folded turns as more to load through the history's find loader", () => {
    expect(threadFindHistory(history, [digest("r1"), digest("r2")], undefined)).toMatchObject({ hasOlder: true, loading: false, pageError: null });
    expect(threadFindHistory(history, [digest("r1"), digest("r2")], { r2: { reqId: "x" } })).toMatchObject({ hasOlder: true, loading: true });
    expect(threadFindHistory(history, [digest("r1")], { r1: { reqId: null, error: "boom" } })).toMatchObject({ hasOlder: true, pageError: "boom" });
    expect(threadFindHistory({ ...history, hasOlder: true }, undefined, undefined)).toMatchObject({ hasOlder: true, loading: false, pageError: null });
    // Without a find loader (a view that cannot expand folded turns) they do not count.
    expect(threadFindHistory({ ...history, onFindOlder: undefined }, [digest("r1")], undefined)).toMatchObject({ hasOlder: false });
    expect(threadFindHistory(undefined, [digest("r1")], undefined)).toMatchObject({ hasOlder: false });
  });

  it("hands find the history's own stable loader on every render, never a new function", () => {
    // Find loads again whenever this reference changes; a new closure per render paged the whole thread while it streamed.
    const first = threadFindHistory({ ...history }, [digest("r1")], undefined).onLoadOlder;
    const second = threadFindHistory({ ...history }, [digest("r1")], { r1: { reqId: "q" } }).onLoadOlder;
    expect(first).toBe(history.onFindOlder);
    expect(second).toBe(history.onFindOlder);
    expect(threadFindHistory({ ...history, onFindOlder: undefined }, undefined, undefined).onLoadOlder).toBe(history.onLoadOlder);
    expect(threadFindHistory(undefined, undefined, undefined).onLoadOlder).toBe(threadFindHistory(undefined, undefined, undefined).onLoadOlder);
  });
});

describe("replies a steered turn keeps when it folds", () => {
  const reply = (seq: number, runId: string, id: string, text: string, phase?: "final_answer" | "commentary"): LogLine =>
    line(seq, at(seq), { type: "item.completed", runId, engineLocator: null, item: item("t", runId, id, at(seq), { type: "assistant_message", messageId: "m-" + id, text, streaming: false, ...(phase === undefined ? {} : { phase }) }) });
  const steer = (seq: number, runId: string): LogLine[] => [
    line(seq, at(seq), { type: "input.accepted", inputId: "i-s", from: { kind: "user" }, mode: "steer", text: "STEER: also check the lock", clientRequestId: "c-s" }),
    line(seq, at(seq), { type: "input.steering", inputId: "i-s", runId }),
    line(seq, at(seq), { type: "input.delivered", inputId: "i-s", runId, as: "steer", outcome: "accepted" }),
  ];
  const report = "Findings so far:\n- the cache is stale\n- the lock is never released";
  const result = "## Result\nThe cache now refreshes and the lock is released on every path.";
  // r1: an unphased substantive reply (an engine that sends no phase), a tool, the steer, thin narration, a tool, a
  // short reply the engine marked final, explicit commentary, a tool and the final answer. r2 is the latest turn.
  const steered = [accepted(1, "i1", "first"), started(2, "r1", ["i1"]), reply(3, "r1", "a-report", report), command(4, "r1", "c1", "ls"),
    ...steer(5, "r1"), reply(6, "r1", "a-narr", "Checking files."), command(7, "r1", "c2", "cat lock.rs"),
    reply(8, "r1", "a-pre", "Lock checked.", "final_answer"), reply(9, "r1", "a-comm", "Looking at the cache next.", "commentary"),
    command(10, "r1", "c3", "cargo test"), reply(11, "r1", "a-final", result, "final_answer"), finished(12, "r1"),
    accepted(13, "i2", "second"), started(14, "r2", ["i2"]), answer(15, "r2", "a2", "Done with the second."), finished(16, "r2")];
  const shownTexts = (list: ReturnType<typeof rows>) =>
    list.flatMap((row) => (row.kind === "message" && row.message.role === "assistant" ? [row.message.text] : []));

  it("the demo host's replay folding keeps every final answer and unphased substantive reply", () => {
    const { lines } = fakeFoldSettledTurns(steered);
    const kept = new Set(lines.flatMap((entry) => (entry.type === "item.completed" ? [entry.item.id] : [])));
    for (const id of ["a-report", "a-pre", "a-final", "a2"]) expect(kept.has(id), id).toBe(true);
    for (const id of ["a-narr", "a-comm", "c1", "c2", "c3"]) expect(kept.has(id), id).toBe(false);
  });

  it("the demo host's replay folding drops a trailing commentary once the turn kept an answer", () => {
    const tail = [accepted(1, "i1", "first"), started(2, "r1", ["i1"]), reply(3, "r1", "a-final", result, "final_answer"),
      reply(4, "r1", "a-tail", "Cleaning up the scratch files.", "commentary"), finished(5, "r1"),
      accepted(6, "i2", "second"), started(7, "r2", ["i2"]), reply(8, "r2", "a-only", "Looked around; nothing to change.", "commentary"), finished(9, "r2"),
      accepted(10, "i3", "third"), started(11, "r3", ["i3"]), answer(12, "r3", "a3", "Done with the third."), finished(13, "r3")];
    const kept = new Set(fakeFoldSettledTurns(tail).lines.flatMap((entry) => (entry.type === "item.completed" ? [entry.item.id] : [])));
    expect(kept.has("a-final")).toBe(true);
    expect(kept.has("a-tail")).toBe(false);
    // A turn whose only message is commentary keeps it.
    expect(kept.has("a-only")).toBe(true);
  });

  it.each(["showAll", "zen"] as const)("a settled turn in %s shows the substantive reply above the steer and folds the narration", (toolCallVisibility) => {
    const shown = shownTexts(rows(steered, { toolCallVisibility }));
    expect(shown).toContain(report);
    expect(shown).toContain("Lock checked.");
    expect(shown).toContain(result);
    expect(shown).not.toContain("Checking files.");
    expect(shown).not.toContain("Looking at the cache next.");
  });
});

describe("a pending question keeps its explanation visible (#6048)", () => {
  const reply = (seq: number, runId: string, id: string, text: string, phase: "final_answer" | "commentary"): LogLine =>
    line(seq, at(seq), { type: "item.completed", runId, engineLocator: null, item: item("t", runId, id, at(seq), { type: "assistant_message", messageId: "m-" + id, text, streaming: false, phase }) });
  const question = (seq: number, runId: string, id: string, answered: boolean): LogLine =>
    line(seq, at(seq), {
      type: "item.completed",
      runId,
      engineLocator: null,
      item: item("t", runId, id, at(seq), {
        type: "user_input_request",
        requestId: "req-" + id,
        questions: [{
          id: "q1",
          header: "Choice",
          question: "Which row should we keep?",
          options: [
            { label: "Keep", description: "Use the comparison" },
            { label: "Drop", description: "Discard it" },
          ],
        }],
        ...(answered
          ? { questionAnswer: { requestId: "req-" + id, answers: { q1: "Keep" }, attachmentsByQuestionId: {} } }
          : {}),
      }),
    });
  // Commentary, not an unphased substantive reply: a markdown table and a live-html fence live in this message.
  const explanation = [
    "The comparison the question refers to:",
    "",
    "| Option | Cost |",
    "| --- | --- |",
    "| Keep | low |",
    "",
    "```live-html title=comparison",
    "<table><tr><td>Keep</td></tr></table>",
    "```",
  ].join("\n");
  // Earlier narration, then the explanation, then a read-only tool, then request.ask, then a short final that does not
  // repeat the comparison. The tool between the explanation and the question must not swallow the explanation.
  const asked = (answered: boolean, finalText: string): LogLine[] => [
    accepted(1, "i1", "compare the options"),
    started(2, "r1", ["i1"]),
    reply(3, "r1", "a-clock", "Checking the clock.", "commentary"),
    reply(4, "r1", "a-explain", explanation, "commentary"),
    command(5, "r1", "c-date", "date"),
    question(6, "r1", "q1", answered),
    reply(7, "r1", "a-final", finalText, "final_answer"),
    finished(8, "r1"),
  ];
  const shownTexts = (list: ReturnType<typeof rows>) =>
    list.flatMap((row) => (row.kind === "message" && row.message.role === "assistant" ? [row.message.text] : []));
  const commands = (list: ReturnType<typeof rows>) =>
    list.flatMap((row) => (row.kind === "work" ? row.groupedEntries.flatMap((entry) => (entry.command === undefined ? [] : [entry.command])) : []));
  const questionLabels = (list: ReturnType<typeof rows>) =>
    list.flatMap((row) => (row.kind === "work" ? row.groupedEntries.flatMap((entry) => (entry.itemType === "user_input_request" ? [entry.label] : [])) : []));
  const openQuestion = (seq: number, requestId: string, itemId: string): LogLine =>
    line(seq, at(seq), { type: "request.opened", requestId, runId: "r1", itemId, kind: "question", summary: "Which row should we keep?" });
  const closeQuestion = (seq: number, requestId: string, outcome: "cancel" | "expired" | "answered"): LogLine =>
    line(seq, at(seq), { type: "request.resolved", requestId, outcome });
  const steer = (seq: number): LogLine[] => [
    line(seq, at(seq), { type: "input.accepted", inputId: "i-s", from: { kind: "user" }, mode: "steer", text: "STEER: also check the lock", clientRequestId: "c-s" }),
    line(seq, at(seq), { type: "input.steering", inputId: "i-s", runId: "r1" }),
    line(seq, at(seq), { type: "input.delivered", inputId: "i-s", runId: "r1", as: "steer", outcome: "accepted" }),
  ];

  it("keeps the commentary explanation outside the fold while the request is open", () => {
    const list = rows([...asked(false, ""), openQuestion(6, "req-q1", "q1")]);
    expect(shownTexts(list)).toEqual([explanation, ""]);
    expect(commands(list)).not.toContain("date");
    expect(questionLabels(list)).toEqual([]);
    expect(turnFolds(list).map((row) => row.runId)).toEqual(["r1"]);
  });

  it("keeps that explanation when the host request id differs from the item request id", () => {
    const list = rows([...asked(false, ""), openQuestion(6, "host-req", "q1")]);
    expect(shownTexts(list)).toEqual([explanation, ""]);
  });

  // #6296: the answer card stays in the timeline, and the person acts on the message it answered next.
  it("keeps that explanation once the question has a stored answer, even if the request is still open", () => {
    const list = rows([...asked(true, ""), openQuestion(6, "req-q1", "q1")]);
    expect(shownTexts(list)).toEqual([explanation, ""]);
    expect(commands(list)).not.toContain("date");
    expect(questionLabels(list)).toEqual(["Answered questions"]);
    expect(turnFolds(list).map((row) => row.runId)).toEqual(["r1"]);
  });

  it.each(["cancel", "expired"] as const)("folds the explanation once the request is %s", (outcome) => {
    const list = rows([...asked(false, ""), openQuestion(6, "req-q1", "q1"), closeQuestion(6, "req-q1", outcome)]);
    expect(shownTexts(list)).toEqual([""]);
    expect(questionLabels(list)).toEqual([]);
  });

  it("keeps the explanation once the request is answered (#6296)", () => {
    const list = rows([...asked(false, ""), openQuestion(6, "req-q1", "q1"), closeQuestion(6, "req-q1", "answered")]);
    expect(shownTexts(list)).toEqual([explanation, ""]);
    expect(commands(list)).not.toContain("date");
    expect(turnFolds(list).map((row) => row.runId)).toEqual(["r1"]);
  });

  it("keeps the explanation when only the answered request names the item", () => {
    const list = rows([...asked(false, ""), openQuestion(6, "host-req", "q1"), closeQuestion(6, "host-req", "answered")]);
    expect(shownTexts(list)).toEqual([explanation, ""]);
  });

  it("folds the explanation when the question's request is not in the loaded log", () => {
    const list = rows(asked(false, ""));
    expect(shownTexts(list)).toEqual([""]);
  });

  it("does not keep an earlier question's explanation for a later open question", () => {
    const lines = [
      accepted(1, "i1", "compare the options"),
      started(2, "r1", ["i1"]),
      reply(3, "r1", "a-early", "Earlier comparison.", "commentary"),
      question(4, "r1", "q-old", false),
      openQuestion(4, "req-q-old", "q-old"),
      closeQuestion(4, "req-q-old", "cancel"),
      command(5, "r1", "c-date", "date"),
      question(6, "r1", "q-new", false),
      openQuestion(6, "req-q-new", "q-new"),
      reply(7, "r1", "a-final", "", "final_answer"),
      finished(8, "r1"),
    ];
    expect(shownTexts(rows(lines))).toEqual([""]);
  });

  it("does not keep commentary from before a steer that precedes the open question", () => {
    const lines = [
      accepted(1, "i1", "compare the options"),
      started(2, "r1", ["i1"]),
      reply(3, "r1", "a-before", "Before the steer.", "commentary"),
      ...steer(4),
      command(5, "r1", "c-date", "date"),
      question(6, "r1", "q1", false),
      openQuestion(6, "req-q1", "q1"),
      reply(7, "r1", "a-final", "", "final_answer"),
      finished(8, "r1"),
    ];
    expect(shownTexts(rows(lines))).toEqual([""]);
  });

  it("keeps the explanation that follows a steer", () => {
    const lines = [
      accepted(1, "i1", "compare the options"),
      started(2, "r1", ["i1"]),
      reply(3, "r1", "a-before", "Before the steer.", "commentary"),
      ...steer(4),
      reply(5, "r1", "a-after", "After the steer.", "commentary"),
      command(6, "r1", "c-date", "date"),
      question(7, "r1", "q1", false),
      openQuestion(7, "req-q1", "q1"),
      reply(8, "r1", "a-final", "", "final_answer"),
      finished(9, "r1"),
    ];
    expect(shownTexts(rows(lines))).toEqual(["After the steer.", ""]);
  });
});

// #6296: an agent writes a draft, then asks about it with GOAT request.ask (a question with choices). The host writes
// the question item into the run, opens a thread-level request (runId null) naming that item, and the person's answer
// resolves it. The draft must stay readable after the answer, and after the next turn, beside the answered question.
describe("an answered request.ask keeps its draft visible (#6296)", () => {
  const draft = ["Draft reply to the customer:", "", "Thanks for the report. We fixed the export and will ship it Monday."].join("\n");
  const commentary = (seq: number, runId: string, id: string, text: string): LogLine =>
    line(seq, at(seq), { type: "item.completed", runId, engineLocator: null, item: item("t", runId, id, at(seq), { type: "assistant_message", messageId: "m-" + id, text, streaming: false, phase: "commentary" }) });
  const finalReply = (seq: number, runId: string, id: string, text: string): LogLine =>
    line(seq, at(seq), { type: "item.completed", runId, engineLocator: null, item: item("t", runId, id, at(seq), { type: "assistant_message", messageId: "m-" + id, text, streaming: false, phase: "final_answer" }) });
  const askItem = (seq: number): LogLine =>
    line(seq, at(seq), {
      type: "item.completed",
      runId: "r1",
      engineLocator: null,
      item: item("t", "r1", "item_req-ask", at(seq), {
        type: "user_input_request",
        requestId: "req-ask",
        questions: [{
          id: "review",
          header: "Draft",
          question: "Does this draft work?",
          options: [
            { label: "Looks good", description: "Send it as written" },
            { label: "I have edits", description: "Change it first" },
          ],
        }],
      }),
    });
  const askOpened = (seq: number): LogLine =>
    line(seq, at(seq), { type: "request.opened", requestId: "req-ask", runId: null, itemId: "item_req-ask", kind: "question", origin: "agent", summary: "Does this draft work?" });
  const askResolved = (seq: number, outcome: "answered" | "cancel"): LogLine =>
    line(seq, at(seq), { type: "request.resolved", requestId: "req-ask", outcome, ...(outcome === "answered" ? { answers: { review: "I have edits" } } : {}) });
  const draftTurn = (outcome: "answered" | "cancel"): LogLine[] => [
    accepted(1, "i1", "draft a reply to the customer"),
    started(2, "r1", ["i1"]),
    commentary(3, "r1", "a-look", "Reading the ticket."),
    command(4, "r1", "c-ticket", "goat ticket show 42"),
    commentary(5, "r1", "a-draft", draft),
    askItem(6),
    askOpened(6),
    askResolved(7, outcome),
    finalReply(8, "r1", "a-final", "Tell me what to change."),
    finished(9, "r1"),
  ];
  const shownTexts = (list: ReturnType<typeof rows>) =>
    list.flatMap((row) => (row.kind === "message" && row.message.role === "assistant" ? [row.message.text] : []));

  it("keeps the draft outside the work fold after the person answers", () => {
    const list = rows(draftTurn("answered"));
    expect(shownTexts(list)).toEqual([draft, "Tell me what to change."]);
    expect(turnFolds(list).map((row) => row.runId)).toEqual(["r1"]);
  });

  it("still keeps the draft after the next turn", () => {
    const list = rows([
      ...draftTurn("answered"),
      accepted(10, "i2", "make it shorter"),
      started(11, "r2", ["i2"]),
      command(12, "r2", "c-edit", "goat ticket draft 42"),
      finalReply(13, "r2", "a-shorter", "Shortened."),
      finished(14, "r2"),
    ]);
    expect(shownTexts(list)).toEqual([draft, "Tell me what to change.", "Shortened."]);
  });

  it("folds the draft when the question was dismissed", () => {
    expect(shownTexts(rows(draftTurn("cancel")))).toEqual(["Tell me what to change."]);
  });

  it("keeps the draft in a replay the host folded after the next turn", () => {
    const nextTurn = [
      accepted(10, "i2", "make it shorter"),
      started(11, "r2", ["i2"]),
      finalReply(12, "r2", "a-shorter", "Shortened."),
      finished(13, "r2"),
    ];
    const answered = fakeFoldSettledTurns([...draftTurn("answered"), ...nextTurn]);
    expect(answered.foldedTurns.map((turn) => turn.runId)).toEqual(["r1"]);
    expect(shownTexts(rows(answered.lines))).toEqual([draft, "Tell me what to change.", "Shortened."]);
    const dismissed = fakeFoldSettledTurns([...draftTurn("cancel"), ...nextTurn]);
    expect(shownTexts(rows(dismissed.lines))).toEqual(["Tell me what to change.", "Shortened."]);
  });
});

describe("a reply whose files come after its words", () => {
  it("keeps the words in view when the last message holds files alone", () => {
    const file = { type: "file", id: "att-1", name: "report.hwp", mimeType: "application/x-hwp", sizeBytes: 10 };
    const message = (seq: number, id: string, text: string, extra: object): LogLine =>
      line(seq, at(seq), { type: "item.completed", runId: "r1", engineLocator: null, item: item("t", "r1", id, at(seq), { type: "assistant_message", messageId: "m-" + id, text, streaming: false, ...extra } as never) });
    const list = rows([
      accepted(1, "i1", "make a report"), started(2, "r1", ["i1"]), message(3, "note", "Looking.", { phase: "commentary" }), command(4, "r1", "c1", "ls"),
      message(5, "words", "The report is ready.", { phase: "commentary" }), command(6, "r1", "c2", "deliver"),
      message(7, "files", "", { phase: "final_answer", attachments: [file] }), finished(8, "r1"),
    ]);
    const shown = list.flatMap((row) => (row.kind === "message" && row.message.role === "assistant" ? [[row.message.text, row.message.attachments?.length ?? 0]] : []));
    expect(shown).toEqual([["The report is ready.", 0], ["", 1]]);
  });
});
