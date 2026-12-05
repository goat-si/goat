import type { LogLine } from "@goat2/contracts-rs";
import { describe, expect, it } from "vite-plus/test";

import {
  applyThreadEvents,
  emptyThreadState,
  projectGoat2Thread,
} from "../goat2/threadProjection.ts";
import { goatBotItemReaders } from "./readers.ts";
import { buildGoatBotTimeline, goatBotReplyingSince, type GoatBotPendingInput } from "./rows.ts";

// A GOAT 2 host keeps no channel ledger: a person's message in the bot's session thread is the
// projected `input.accepted` line, a user_message with no channel metadata whose messageId is the
// host's input id. That id is also the send receipt's requestKey (ingestGoat2BotMessage).
const AT = "2026-12-05T08:00:00.000Z";
const AT2 = "2026-12-05T08:00:05.000Z";
const THREAD = "bot-session";

const line = <T extends LogLine["type"]>(
  seq: number,
  body: Omit<Extract<LogLine, { type: T }>, "v" | "seq" | "at"> & { readonly at?: string },
): LogLine => ({ ...body, v: 1, seq, at: body.at ?? AT }) as LogLine;

const accepted = (seq: number, inputId: string, clientRequestId: string, text: string) =>
  line<"input.accepted">(seq, {
    type: "input.accepted",
    inputId,
    from: { kind: "user" },
    mode: "followup",
    text,
    clientRequestId,
    at: seq > 3 ? AT2 : AT,
  });

const answer = (seq: number, runId: string, id: string, text: string) =>
  line<"item.completed">(seq, {
    type: "item.completed",
    runId,
    item: {
      id,
      threadId: THREAD,
      runId,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: seq,
      status: "completed",
      title: null,
      startedAt: AT,
      completedAt: AT,
      updatedAt: AT,
      type: "assistant_message",
      messageId: `m-${id}`,
      text,
      streaming: false,
    },
    engineLocator: null,
  } as never);

const sent = (clientKey: string, requestKey: string | null, text: string): GoatBotPendingInput => ({
  clientKey,
  threadId: THREAD,
  text,
  createdAt: AT,
  state: requestKey === null ? "sending" : "accepted",
  requestKey,
});

function timeline(lines: ReadonlyArray<LogLine>, pending: ReadonlyArray<GoatBotPendingInput>) {
  const state = applyThreadEvents(emptyThreadState(THREAD), THREAD, lines);
  const projection = projectGoat2Thread(state, { environmentId: "goat2-mbp" });
  return buildGoatBotTimeline({
    visibleTurnItems: projection.visibleTurnItems,
    pendingInputs: pending,
    readers: goatBotItemReaders,
    answerReferences: true,
    conversationOnly: true,
  }).flatMap((row) => (row.kind === "user" ? [{ id: row.id, text: row.text }] : []));
}

describe("GOAT Bot timeline on a GOAT 2 host", () => {
  it("shows each sent message once, in order, once its receipt names the projected input", () => {
    const lines = [
      accepted(1, "in-1", "k-1", "ㅎㅇㅎㅇ"),
      line<"run.started">(2, { type: "run.started", runId: "run-1", generation: 1, engineRef: null, inputIds: ["in-1"] }),
      answer(3, "run-1", "a-1", "안녕하세요!"),
      line<"run.finished">(4, { type: "run.finished", runId: "run-1", outcome: "completed", at: AT2 }),
      accepted(5, "in-2", "k-2", "안녕"),
      line<"run.started">(6, { type: "run.started", runId: "run-2", generation: 1, engineRef: null, inputIds: ["in-2"], at: AT2 }),
    ];
    // Both sends were accepted; the queue still holds them until their rows are acknowledged.
    const rows = timeline(lines, [sent("k-1", "in-1", "ㅎㅇㅎㅇ"), sent("k-2", "in-2", "안녕")]);
    expect(rows.map((row) => row.text)).toEqual(["ㅎㅇㅎㅇ", "안녕"]);
    expect(rows.some((row) => row.id.startsWith("pending:"))).toBe(false);
  });

  it("reads a channel-less person's message by the host input id it carries", () => {
    const state = applyThreadEvents(emptyThreadState(THREAD), THREAD, [accepted(1, "in-7", "k-7", "hi")]);
    const item = projectGoat2Thread(state).visibleTurnItems.map((entry) => entry.item)[0];
    if (item?.type !== "user_message") throw new Error("expected the projected user message");
    expect(item.channel).toBeUndefined();
    expect(item.completedAt).toBeNull();
    expect(goatBotItemReaders.message(item)?.requestKey).toBe("in-7");
    expect(goatBotItemReaders.message(item)?.readAt).toBeNull();
  });

  it("derives readAt from run.started, input.delivered, and checkpoint fold without partial channel meta", () => {
    const unreadState = applyThreadEvents(emptyThreadState(THREAD), THREAD, [
      accepted(1, "in-1", "k-1", "before run"),
    ]);
    const unreadProjection = projectGoat2Thread(unreadState, { environmentId: "goat2-mbp" });
    const unreadRows = buildGoatBotTimeline({
      visibleTurnItems: unreadProjection.visibleTurnItems,
      pendingInputs: [],
      readers: goatBotItemReaders,
      answerReferences: true,
      conversationOnly: true,
    }).filter((row) => row.kind === "user");
    expect(unreadRows).toHaveLength(1);
    expect(unreadRows[0]?.delivery).toEqual({ state: "delivered" });

    const startedState = applyThreadEvents(emptyThreadState(THREAD), THREAD, [
      accepted(1, "in-1", "k-1", "started msg"),
      line<"run.started">(2, {
        type: "run.started",
        runId: "run-1",
        generation: 1,
        engineRef: null,
        inputIds: ["in-1"],
        at: AT2,
      }),
      accepted(3, "in-2", "k-2", "steered msg"),
      line<"input.delivered">(4, {
        type: "input.delivered",
        inputId: "in-2",
        runId: "run-1",
        as: "steer",
        outcome: "accepted",
        at: "2026-12-05T08:00:08.000Z",
      }),
    ]);
    const startedProjection = projectGoat2Thread(startedState, { environmentId: "goat2-mbp" });
    const startedUsers = buildGoatBotTimeline({
      visibleTurnItems: startedProjection.visibleTurnItems,
      pendingInputs: [],
      readers: goatBotItemReaders,
      answerReferences: true,
      conversationOnly: true,
    }).filter((row) => row.kind === "user");
    expect(startedUsers.map((row) => row.delivery)).toEqual([
      { state: "read", readAt: AT2 },
      { state: "read", readAt: "2026-12-05T08:00:08.000Z" },
    ]);

    const foldState = applyThreadEvents(emptyThreadState(THREAD), THREAD, [
      line<"checkpoint">(1, {
        type: "checkpoint",
        card: {
          id: THREAD,
          kind: "bot",
          title: "GOAT Bot",
          projectId: null,
          botId: "main",
          parent: null,
          engine: {
            providerInstanceId: "codex",
            modelSelection: { instanceId: "codex", model: "gpt-5" },
            runtimeMode: "full-access",
            cwd: "/repo",
          },
          engineRef: null,
          status: "running",
          activeRunId: "run-fold",
          activeRunStartedAt: AT2,
          needsYou: null,
          latestAnswerExcerpt: "",
          children: { total: 0, running: 0, needsYou: 0 },
          followUpMode: "steer",
          archivedAt: null,
          updatedAt: AT2,
          epoch: "epoch-1",
          appliedSeq: 1,
          cardSeq: 1,
        },
        fold: {
          activeRunId: "run-fold",
          activeRunInputIds: ["in-fold"],
          activeRunStartedAt: AT2,
          activeRunReachedEngine: true,
          queuedInputs: [
            {
              inputId: "in-fold",
              text: "from checkpoint",
              mode: "followup",
              source: { kind: "user" },
            },
          ],
          heldInputs: [],
          openRequests: [],
          runningChildIds: [],
          lastRunOutcome: null,
          counters: { runs: 1, items: 0, inputs: 1 },
        },
        at: AT2,
      } as never),
    ]);
    const foldProjection = projectGoat2Thread(foldState, { environmentId: "goat2-mbp" });
    const foldUsers = buildGoatBotTimeline({
      visibleTurnItems: foldProjection.visibleTurnItems,
      pendingInputs: [],
      readers: goatBotItemReaders,
      answerReferences: true,
      conversationOnly: true,
    }).filter((row) => row.kind === "user");
    expect(foldUsers).toHaveLength(1);
    expect(foldUsers[0]?.delivery).toEqual({ state: "read", readAt: AT2 });
  });

  it("projects multi-bubble user.notified replies on bot threads while deduping single-bubble last_answer mirrors", () => {
    const created = line<"thread.created">(1, {
      type: "thread.created",
      kind: "bot",
      title: "GOAT Bot",
      projectId: null,
      botId: "main",
      parent: null,
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-5" },
        runtimeMode: "full-access",
        cwd: "/repo",
      },
      followUpMode: "steer",
    } as never);

    // 3 sequential goat_send_to_user bubbles in one turn (IMG_3218.png).
    const multiState = applyThreadEvents(emptyThreadState(THREAD), THREAD, [
      created,
      accepted(2, "in-1", "k-1", "Check the deploy"),
      line<"run.started">(3, { type: "run.started", runId: "run-1", generation: 1, engineRef: null, inputIds: ["in-1"] }),
      line<"user.notified">(4, { type: "user.notified", runId: "run-1", kind: "ack", source: "session", text: "Checking the deploy now." }),
      line<"user.notified">(5, { type: "user.notified", runId: "run-1", kind: "result", source: "session", text: "Staging passed all checks." }),
      line<"user.notified">(6, { type: "user.notified", runId: "run-1", kind: "result", source: "session", text: "Production is live." }),
      line<"run.finished">(7, { type: "run.finished", runId: "run-1", outcome: "completed", at: AT2 }),
    ]);
    const multiRows = buildGoatBotTimeline({
      visibleTurnItems: projectGoat2Thread(multiState).visibleTurnItems,
      pendingInputs: [],
      readers: goatBotItemReaders,
      answerReferences: true,
      conversationOnly: true,
    }).filter((row) => row.kind === "bot");
    expect(multiRows.map((row) => [row.text, row.groupPosition])).toEqual([
      ["Checking the deploy now.", "first"],
      ["Staging passed all checks.", "middle"],
      ["Production is live.", "last"],
    ]);

    // 1-bubble reply where guards::run_finished mirrors last_answer as user.notified (IMG_3220.png): NEVER duplicates!
    const singleState = applyThreadEvents(emptyThreadState(THREAD), THREAD, [
      created,
      accepted(2, "in-1", "k-1", "Hello"),
      line<"run.started">(3, { type: "run.started", runId: "run-1", generation: 1, engineRef: null, inputIds: ["in-1"] }),
      answer(4, "run-1", "a-1", "Hey! How can I help?"),
      line<"run.finished">(5, { type: "run.finished", runId: "run-1", outcome: "completed", at: AT2 }),
      line<"user.notified">(6, { type: "user.notified", runId: "run-1", kind: "result", source: "session", text: "Hey! How can I help?" }),
    ]);
    const singleRows = buildGoatBotTimeline({
      visibleTurnItems: projectGoat2Thread(singleState).visibleTurnItems,
      pendingInputs: [],
      readers: goatBotItemReaders,
      answerReferences: true,
      conversationOnly: true,
    }).filter((row) => row.kind === "bot");
    expect(singleRows.map((row) => row.text)).toEqual(["Hey! How can I help?"]);

    // Stripped-ack suffix mirror from guards::final_text also dedupes cleanly.
    const suffixState = applyThreadEvents(emptyThreadState(THREAD), THREAD, [
      created,
      accepted(2, "in-1", "k-1", "Check tests"),
      line<"run.started">(3, { type: "run.started", runId: "run-1", generation: 1, engineRef: null, inputIds: ["in-1"] }),
      line<"user.notified">(4, { type: "user.notified", runId: "run-1", kind: "ack", source: "session", text: "Checking the tests." }),
      answer(5, "run-1", "a-1", "Checking the tests. All pass."),
      line<"run.finished">(6, { type: "run.finished", runId: "run-1", outcome: "completed", at: AT2 }),
      line<"user.notified">(7, { type: "user.notified", runId: "run-1", kind: "result", source: "session", text: "All pass." }),
    ]);
    const suffixRows = buildGoatBotTimeline({
      visibleTurnItems: projectGoat2Thread(suffixState).visibleTurnItems,
      pendingInputs: [],
      readers: goatBotItemReaders,
      answerReferences: true,
      conversationOnly: true,
    }).filter((row) => row.kind === "bot");
    expect(suffixRows.map((row) => row.text)).toEqual([
      "Checking the tests.",
      "Checking the tests. All pass.",
    ]);
  });

  it("clears goatBotReplyingSince once a channel-less bot reply lands", () => {
    const waitingState = applyThreadEvents(emptyThreadState(THREAD), THREAD, [
      accepted(1, "in-1", "k-1", "ping"),
      line<"run.started">(2, { type: "run.started", runId: "run-1", generation: 1, engineRef: null, inputIds: ["in-1"], at: AT2 }),
    ]);
    expect(
      goatBotReplyingSince({
        visibleTurnItems: projectGoat2Thread(waitingState).visibleTurnItems,
        readers: goatBotItemReaders,
      }),
    ).toBe(AT2);

    const answeredState = applyThreadEvents(waitingState, THREAD, [
      answer(3, "run-1", "a-1", "pong"),
    ]);
    expect(
      goatBotReplyingSince({
        visibleTurnItems: projectGoat2Thread(answeredState).visibleTurnItems,
        readers: goatBotItemReaders,
      }),
    ).toBeNull();
  });

  it("preserves distinct user.notified events with identical text (both null-run and same-run)", () => {
    const created = line<"thread.created">(1, {
      type: "thread.created",
      kind: "bot",
      title: "GOAT Bot",
      projectId: null,
      botId: "main",
      parent: null,
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-5" },
        runtimeMode: "full-access",
        cwd: "/repo",
      },
      followUpMode: "steer",
    } as never);

    // Distinct null-run notices with identical text must NOT collapse into one bubble.
    const nullRunState = applyThreadEvents(emptyThreadState(THREAD), THREAD, [
      created,
      line<"user.notified">(2, { type: "user.notified", runId: null, kind: "ack", source: "fixed", text: "Working on it — I'll reply here." }),
      line<"user.notified">(3, { type: "user.notified", runId: null, kind: "ack", source: "fixed", text: "Working on it — I'll reply here.", at: AT2 }),
    ]);
    const nullRunBots = buildGoatBotTimeline({
      visibleTurnItems: projectGoat2Thread(nullRunState).visibleTurnItems,
      pendingInputs: [],
      readers: goatBotItemReaders,
      answerReferences: true,
      conversationOnly: true,
    }).filter((row) => row.kind === "bot");
    expect(nullRunBots.map((row) => row.text)).toEqual([
      "Working on it — I'll reply here.",
      "Working on it — I'll reply here.",
    ]);

    // Distinct same-run sends with identical text (without a completed assistant_message mirror) both stay.
    const sameRunState = applyThreadEvents(emptyThreadState(THREAD), THREAD, [
      created,
      accepted(2, "in-1", "k-1", "Ping twice"),
      line<"run.started">(3, { type: "run.started", runId: "run-1", generation: 1, engineRef: null, inputIds: ["in-1"] }),
      line<"user.notified">(4, { type: "user.notified", runId: "run-1", kind: "result", source: "session", text: "Done." }),
      line<"user.notified">(5, { type: "user.notified", runId: "run-1", kind: "result", source: "session", text: "Done.", at: AT2 }),
      line<"run.finished">(6, { type: "run.finished", runId: "run-1", outcome: "completed", at: AT2 }),
    ]);
    const sameRunBots = buildGoatBotTimeline({
      visibleTurnItems: projectGoat2Thread(sameRunState).visibleTurnItems,
      pendingInputs: [],
      readers: goatBotItemReaders,
      answerReferences: true,
      conversationOnly: true,
    }).filter((row) => row.kind === "bot");
    expect(sameRunBots.map((row) => row.text)).toEqual(["Done.", "Done."]);
  });

  it("never gives a queued message a false Read receipt when an earlier run replies after it, while falling back on matching run", () => {
    const created = line<"thread.created">(1, {
      type: "thread.created",
      kind: "bot",
      title: "GOAT Bot",
      projectId: null,
      botId: "main",
      parent: null,
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-5" },
        runtimeMode: "full-access",
        cwd: "/repo",
      },
      followUpMode: "steer",
    } as never);

    // User sends in-1 (run-1 starts), then queues in-2 while run-1 is still active, then run-1 replies.
    // in-1 is read; in-2 is still queued and MUST stay delivered (NOT falsely Read).
    const queuedState = applyThreadEvents(emptyThreadState(THREAD), THREAD, [
      created,
      accepted(2, "in-1", "k-1", "first task"),
      line<"run.started">(3, { type: "run.started", runId: "run-1", generation: 1, engineRef: null, inputIds: ["in-1"] }),
      accepted(4, "in-2", "k-2", "queued follow-up"),
      answer(5, "run-1", "a-1", "Finished first task."),
      line<"run.finished">(6, { type: "run.finished", runId: "run-1", outcome: "completed", at: AT2 }),
    ]);
    const queuedUsers = buildGoatBotTimeline({
      visibleTurnItems: projectGoat2Thread(queuedState).visibleTurnItems,
      pendingInputs: [],
      readers: goatBotItemReaders,
      answerReferences: true,
      conversationOnly: true,
    }).filter((row) => row.kind === "user");
    expect(queuedUsers.map((row) => [row.text, row.delivery.state])).toEqual([
      ["first task", "read"],
      ["queued follow-up", "delivered"],
    ]);

    // Matching run fallback: completed user message with runId === "run-1" and null completedAt
    // gets Read when a later bot reply shares runId === "run-1".
    const projected = projectGoat2Thread(queuedState).visibleTurnItems;
    const withMissingCompletedAt = projected.map((entry) =>
      entry.item.type === "user_message" && entry.item.messageId === "in-1"
        ? { ...entry, item: { ...entry.item, completedAt: null } }
        : entry,
    );
    const fallbackUsers = buildGoatBotTimeline({
      visibleTurnItems: withMissingCompletedAt,
      pendingInputs: [],
      readers: goatBotItemReaders,
      answerReferences: true,
      conversationOnly: true,
    }).filter((row) => row.kind === "user");
    expect(fallbackUsers.map((row) => [row.text, row.delivery.state])).toEqual([
      ["first task", "read"],
      ["queued follow-up", "delivered"],
    ]);
  });

  it("never gives a pending steer a false Read receipt before input.delivered accepted, even after a same-run reply", () => {
    const created = line<"thread.created">(1, {
      type: "thread.created",
      kind: "bot",
      title: "GOAT Bot",
      projectId: null,
      botId: "main",
      parent: null,
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-5" },
        runtimeMode: "full-access",
        cwd: "/repo",
      },
      followUpMode: "steer",
    } as never);

    // in-1 starts run-1; in-2 is sent as a pending steer (input.steering) while run-1 is active;
    // run-1 then emits a same-run assistant_message BEFORE input.delivered(accepted) for in-2.
    const pendingSteerState = applyThreadEvents(emptyThreadState(THREAD), THREAD, [
      created,
      accepted(2, "in-1", "k-1", "original prompt"),
      line<"run.started">(3, { type: "run.started", runId: "run-1", generation: 1, engineRef: null, inputIds: ["in-1"] }),
      accepted(4, "in-2", "k-2", "steer follow-up"),
      line<"input.steering">(5, { type: "input.steering", inputId: "in-2", runId: "run-1" }),
      answer(6, "run-1", "a-1", "Working on original prompt."),
    ]);
    const beforeDelivered = buildGoatBotTimeline({
      visibleTurnItems: projectGoat2Thread(pendingSteerState).visibleTurnItems,
      pendingInputs: [],
      readers: goatBotItemReaders,
      answerReferences: true,
      conversationOnly: true,
    }).filter((row) => row.kind === "user");
    expect(beforeDelivered.map((row) => [row.text, row.delivery.state])).toEqual([
      ["original prompt", "read"],
      ["steer follow-up", "delivered"],
    ]);

    // Once input.delivered(accepted) arrives for the steer, it transitions cleanly to read.
    const acceptedSteerState = applyThreadEvents(pendingSteerState, THREAD, [
      line<"input.delivered">(7, {
        type: "input.delivered",
        inputId: "in-2",
        runId: "run-1",
        as: "steer",
        outcome: "accepted",
        at: AT2,
      }),
    ]);
    const afterDelivered = buildGoatBotTimeline({
      visibleTurnItems: projectGoat2Thread(acceptedSteerState).visibleTurnItems,
      pendingInputs: [],
      readers: goatBotItemReaders,
      answerReferences: true,
      conversationOnly: true,
    }).filter((row) => row.kind === "user");
    expect(afterDelivered.map((row) => [row.text, row.delivery])).toEqual([
      ["original prompt", { state: "read", readAt: AT }],
      ["steer follow-up", { state: "read", readAt: AT2 }],
    ]);
  });

  it("does not clear goatBotReplyingSince on an unrelated null-run notification", () => {
    const created = line<"thread.created">(1, {
      type: "thread.created",
      kind: "bot",
      title: "GOAT Bot",
      projectId: null,
      botId: "main",
      parent: null,
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-5" },
        runtimeMode: "full-access",
        cwd: "/repo",
      },
      followUpMode: "steer",
    } as never);
    const waitingWithNullNotice = applyThreadEvents(emptyThreadState(THREAD), THREAD, [
      created,
      accepted(2, "in-1", "k-1", "ping"),
      line<"run.started">(3, { type: "run.started", runId: "run-1", generation: 1, engineRef: null, inputIds: ["in-1"], at: AT2 }),
      line<"user.notified">(4, { type: "user.notified", runId: null, kind: "ack", source: "fixed", text: "Pool notice.", at: AT2 }),
    ]);
    expect(
      goatBotReplyingSince({
        visibleTurnItems: projectGoat2Thread(waitingWithNullNotice).visibleTurnItems,
        readers: goatBotItemReaders,
      }),
    ).toBe(AT2);
  });

  it("never suppresses fixed or fallback host receipts even when a same-run assistant message matches their text", () => {
    const created = line<"thread.created">(1, {
      type: "thread.created",
      kind: "bot",
      title: "GOAT Bot",
      projectId: null,
      botId: "main",
      parent: null,
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-5" },
        runtimeMode: "full-access",
        cwd: "/repo",
      },
      followUpMode: "steer",
    } as never);
    const fixedText = "Working on it — I'll reply here.";
    const state = applyThreadEvents(emptyThreadState(THREAD), THREAD, [
      created,
      accepted(2, "in-1", "k-1", "long task 1"),
      line<"run.started">(3, { type: "run.started", runId: "run-1", generation: 1, engineRef: null, inputIds: ["in-1"] }),
      line<"user.notified">(4, { type: "user.notified", runId: "run-1", kind: "ack", source: "fixed", text: fixedText }),
      line<"user.notified">(5, { type: "user.notified", runId: "run-1", kind: "ack", source: "fixed", text: fixedText }),
      line<"user.notified">(6, { type: "user.notified", runId: "run-1", kind: "ack", source: "fallback", text: "Still on it." }),
      answer(7, "run-1", "a-1", fixedText),
      answer(8, "run-1", "a-2", "Still on it."),
    ]);
    const bots = buildGoatBotTimeline({
      visibleTurnItems: projectGoat2Thread(state).visibleTurnItems,
      pendingInputs: [],
      readers: goatBotItemReaders,
      answerReferences: true,
      conversationOnly: true,
    }).filter((row) => row.kind === "bot");
    expect(bots.map((row) => row.text)).toEqual([
      fixedText,
      fixedText,
      "Still on it.",
      fixedText,
      "Still on it.",
    ]);
  });
});

