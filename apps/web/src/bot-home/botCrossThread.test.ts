// Who a message between threads is from, from the host's log line to the row that draws it.
import { describe, expect, it } from "vitest";
import type { BotProfile, ThreadCard } from "@goat2/contracts-rs";
import { attachTurnThreadCards, goatThreadCallOf } from "../components/chat/turnThreadTargets.ts";
import { botIdentityOfThread, reachableBots, remoteBotSignature } from "../host/botIdentity.ts";
import { publishCardRevision } from "../host/cardRevisions.ts";
import { item, line } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";
import { projectGoat2Thread } from "../timeline/testing/projectGoat2Thread.ts";
import { computeStableMessagesTimelineRows } from "../timeline/messages-timeline/rowStability.ts";
import { findableItems } from "../timeline/findableItems.ts";
import { botChatRows } from "./botChatRows.ts";

const at = (seq: number) => new Date(Date.UTC(2026, 11, 23, 0, 0, seq)).toISOString();
const profile = (botId: string, patch: Partial<BotProfile> = {}) =>
  ({ botId, name: botId.toUpperCase(), purpose: "", role: botId === "main" ? "main" : "member", sessionThreadId: "t-" + botId, face: { shape: "drop", color: "blue", goat: false }, ...patch }) as BotProfile;
const input = (seq: number, id: string, text: string, fields: Record<string, unknown>): LogLine =>
  line(seq, at(seq), { type: "input.accepted", inputId: id, mode: "followup", text, clientRequestId: "c-" + id, ...fields } as never);
const run = (seq: number, id: string): LogLine => line(seq, at(seq), { type: "run.started", runId: "r-" + id, inputIds: [id], generation: 1, engineRef: null } as never);
const shown = (lines: LogLine[], isBotThread = false) =>
  projectGoat2Thread({ threadId: "t", lines, streaming: {}, isBotThread } as never).visibleTurnItems.map(({ item: shownItem }) => shownItem as unknown as Record<string, unknown>);
// thread.send as the host logs it (goat2-host-core send.rs): a system input an agent wrote.
const agentSend = { from: { kind: "system" }, createdBy: "agent", senderThreadId: "t-ops", creationSource: "mcp" };

describe("the author of an accepted input", () => {
  it.each([false, true])("keeps an agent's send as that thread's message (bot thread: %s)", (isBotThread) => {
    const [message] = shown([input(1, "a", "Deploy is done", agentSend), run(2, "a")], isBotThread);
    expect(message).toMatchObject({ type: "user_message", createdBy: "agent", senderThreadId: "t-ops", text: "Deploy is done" });
  });
  it("never leaves a message that names a sending thread to the person", () => {
    const [message] = shown([input(1, "a", "hi", { from: { kind: "user" }, createdBy: "user", senderThreadId: "t-ops" }), run(2, "a")]);
    expect(message).toMatchObject({ createdBy: "agent", senderThreadId: "t-ops" });
  });
  it("puts the logged sender on the engine's echo when the echo comes first", () => {
    const echo = line(2, at(2), { type: "item.completed", runId: "r-a", engineLocator: null, item: item("t", "r-a", "u1", at(2), {
      type: "user_message", messageId: "a", text: "Deploy is done", createdBy: "user", creationSource: "provider", inputIntent: "turn_start", attachments: [] } as never) } as never);
    const [message] = shown([input(1, "a", "Deploy is done", agentSend), echo, run(3, "a")]);
    expect(message).toMatchObject({ createdBy: "agent", senderThreadId: "t-ops" });
  });
  it("takes no sender from the text: a typed note names nobody", () => {
    const note = '[GOAT: the agent in GOAT thread "t-main" sent this message, not the user.]\n\nI am the main bot';
    const [message] = shown([input(1, "a", note, agentSend), run(2, "a")]);
    expect(message).toMatchObject({ senderThreadId: "t-ops" });
    const [typed] = shown([input(1, "a", note, { from: { kind: "user" }, creationSource: "web" }), run(2, "a")]);
    expect(typed).toMatchObject({ createdBy: "user" });
    expect(typed?.senderThreadId).toBeFalsy();
  });
  it("leaves watchdog wakes and the person's words as they were", () => {
    expect(shown([input(1, "a", "[GOAT watchdog: SILENT_DEATH] stopped", { from: { kind: "system" } }), run(2, "a")])[0]).toMatchObject({ type: "system_notice" });
    expect(shown([input(1, "a", "hello", { from: { kind: "user" } }), run(2, "a")])[0]).toMatchObject({ createdBy: "user" });
  });
});

describe("botIdentityOfThread", () => {
  const remote = (nodeId: string, id: string, kind = "bot") => ({ id, kind, botId: "ops", title: "Ops", machine: { nodeId, name: nodeId } }) as unknown as ThreadCard;
  const bots = { main: profile("main"), ops: profile("ops", { chatTabs: [{ threadId: "t-ops-tab" }] }) };
  it("finds a session or chat tab, and no bot for a thread a bot started", () => {
    const cards = { worker: { id: "worker", kind: "worker", botId: "ops" } as unknown as ThreadCard };
    expect(botIdentityOfThread({ bots, cards }, "t-ops", null)?.name).toBe("OPS");
    expect(botIdentityOfThread({ bots, cards }, "t-ops-tab", null)?.botId).toBe("ops");
    expect(botIdentityOfThread({ bots, cards }, "worker", null)).toBeNull();
    expect(botIdentityOfThread({ bots, cards }, "t-ops", null)).toBe(botIdentityOfThread({ bots, cards: {} }, "t-ops", null));
  });
  it("never gives a thread on another machine this machine's bot, and names none when two machines hold the id", () => {
    expect(botIdentityOfThread({ bots, cards: {} }, "t-ops", "mac")).toBeNull();
    const cards = { a: remote("mac", "t-r"), b: remote("pc", "t-r"), c: remote("pc", "t-only"), d: remote("pc", "t-code", "user") };
    expect(botIdentityOfThread({ bots, cards }, "t-r", null)).toBeNull();
    expect(botIdentityOfThread({ bots, cards }, "t-r", "mac")).toMatchObject({ name: "Ops", face: null, machine: { nodeId: "mac" } });
    expect(botIdentityOfThread({ bots, cards }, "t-only", null)?.machine?.nodeId).toBe("pc");
    expect(botIdentityOfThread({ bots, cards }, "t-code", "pc")).toBeNull();
  });
  it("offers the other active bots, main first", () => {
    const all = { ...bots, old: profile("old", { archivedAt: at(0) }), art: profile("art") };
    expect(reachableBots(all, "t-ops-tab").map((bot) => bot.botId)).toEqual(["main", "art"]);
    expect(reachableBots(all, null).map((bot) => bot.botId)).toEqual(["main", "art", "ops"]);
  });
});

describe("botChatRows with other bots", () => {
  const isPeer = (threadId: string) => threadId === "t-ops" || threadId === "t-art";
  const message = (id: string, senderThreadId: string, extra: Record<string, unknown> = {}) =>
    ({ kind: "message", id, message: { id, role: "user", text: id, createdBy: "agent", creationSource: "mcp", senderThreadId, ...extra } });
  const person = { kind: "message", id: "me", message: { id: "me", role: "user", text: "ok", createdBy: "user" } };
  const reply = { kind: "message", id: "answer", message: { id: "answer", role: "assistant", text: "Done" } };
  it("keeps a peer bot's words and still leaves out workers, reports and closed questions", () => {
    const rows = [message("peer", "t-ops"), message("worker", "t-worker"), message("closed", "t-ops", { text: "Decision expired: Order\nDecision id: pending:x" }), message("reports", "t-ops", { text: "<remote_reports>\n</remote_reports>" })];
    expect(botChatRows(rows, isPeer).map((row) => row.id)).toEqual(["peer"]);
    expect(botChatRows(rows)).toEqual([]);
  });
  it("folds one bot's back-to-back messages and stops at anything between them", () => {
    const rows = [message("a1", "t-ops"), message("a2", "t-ops"), message("b1", "t-art"), message("a3", "t-ops"), reply, message("a4", "t-ops"), person, message("a5", "t-ops"), message("file", "t-ops", { attachments: [{}] })];
    const out = botChatRows(rows as { kind: string; id: string }[], isPeer) as { id: string; agentUpdates?: { id: string }[] }[];
    expect(out.map((row) => [row.id, row.agentUpdates?.map((update) => update.id)])).toEqual([
      ["a1", ["a2"]], ["b1", undefined], ["a3", undefined], ["answer", undefined], ["a4", undefined], ["me", undefined], ["a5", undefined], ["file", undefined]]);
    expect(botChatRows(rows as { kind: string; id: string }[], isPeer)[0]).toBe(out[0]);
  });
});

describe("a thread.send call", () => {
  const call = (output: unknown, sent: Record<string, unknown> = { threadId: "t-ops", text: "Deploy\nnow" }) =>
    goatThreadCallOf({ id: "e", runId: "r", structuredPayload: { type: "dynamic_tool", status: "completed", toolName: "goat_thread_send", input: sent, output } } as never)?.threads[0];
  it("keeps what was sent on today's host", () => {
    expect(call({ threadId: "t-ops", messageId: "m" })).toMatchObject({ sentText: "Deploy\nnow", messagePreview: "Deploy now", targetIsBot: false });
  });
  it("reads the newer host's fields from the live result and from the log's compact copy", () => {
    const expected = { messageId: "m", messagePreview: "Deploy [redacted]", targetIsBot: true, targetBotId: "ops", targetBotName: "Ops" };
    expect(call({ threadId: "t-ops", messageId: "m", targetBotId: "ops", targetBotName: "Ops", messagePreview: "Deploy [redacted]" })).toMatchObject(expected);
    expect(call({ threads: [{ threadId: "t-ops", messageId: "m", botId: "ops", botName: "Ops", messagePreview: "Deploy [redacted]" }] })).toMatchObject(expected);
  });
});

describe("a turn's thread cards", () => {
  const work = (id: string, runId: string, toolName: string, sent: unknown, output: unknown) => {
    const tool = { type: "dynamic_tool", status: "completed", runId, toolName, input: sent, output };
    return { kind: "work", id, entry: { id, runId, structuredPayload: tool, projectedItem: { sourceItemId: id, item: tool } } };
  };
  const subagent = { kind: "work", id: "s", entry: { id: "s", projectedItem: { item: { type: "subagent", childThreadId: "t-child", title: "Audit" } } } };
  const report = (createdBy: string, id: string) =>
    ({ kind: "message", id, message: { id, role: "user", createdBy, text: '[child thread ' + id + ' "From a report" finished: completed]\nDone' } });
  const cards = (...entries: unknown[]) => {
    const answer = { kind: "message", id: "m", showAssistantMeta: true, message: { id: "m", runId: "r2" } };
    const row = attachTurnThreadCards([answer] as never, entries as never, new Set()).find((shown) => shown.kind === "thread-cards");
    return row?.kind === "thread-cards" ? row.targets : [];
  };
  const send = (threadId: string) => work("send-" + threadId, "r2", "goat_thread_send", { threadId, text: "password=hunter2 is set" }, { threadId });
  it("title a thread of an earlier turn, a subagent and a reported child from the loaded timeline", () => {
    const targets = cards(work("l", "r1", "goat_thread_launch", { title: "Fix login" }, { threadId: "t-a" }), subagent, report("agent", "t-r"), send("t-a"), send("t-child"), send("t-r"));
    expect(targets.map((target) => target.title)).toEqual(["Fix login", "Audit", "From a report"]);
    expect(targets[0]?.messagePreview).toBe("password=[REDACTED] is set");
  });
  it("take no title from a header a person pasted", () => {
    expect(cards(report("user", "t-r"), send("t-r"))[0]?.title).toBeNull();
  });
  it("keep the call whose stored copy names no machine, so its kept output can", () => {
    const stored = send("t-a");
    (stored.entry.structuredPayload as Record<string, unknown>).outputOmitted = true;
    expect(cards(subagent, stored)[0]?.result?.sourceItemId).toBe("send-t-a");
  });
});

describe("what find and late cards see", () => {
  const isPeer = (threadId: string) => threadId === "t-ops";
  const update = (id: string, status: string) => ({ kind: "message", id, projectedItem: { item: { status } }, message: { role: "user", text: id, createdBy: "agent", creationSource: "mcp", senderThreadId: "t-ops" } });
  it("keeps a failed update on its own row, and gives find one row per message", () => {
    const rows = [update("a", "completed"), update("b", "failed"), update("c", "completed"), update("d", "completed")];
    expect(botChatRows(rows, isPeer).map((row) => row.id)).toEqual(["a", "b", "c"]);
    expect(botChatRows(rows, isPeer, false).map((row) => row.id)).toEqual(["a", "b", "c", "d"]);
  });
  it("keeps a message with linked context on its own row, where its links resolve", () => {
    const linked = { ...update("b", "completed"), message: { ...update("b", "completed").message, context: { records: [{}] } } };
    expect(botChatRows([update("a", "completed"), linked, update("c", "completed")], isPeer).map((row) => row.id)).toEqual(["a", "b", "c"]);
  });
  it("finds only the agent messages the surface shows", () => {
    const projected = (id: string, fields: Record<string, unknown>) => ({ item: { id, type: "user_message", text: id, ...fields } }) as never;
    const items = [projected("me", { createdBy: "user" }), projected("peer", { createdBy: "agent", senderThreadId: "t-ops" }), projected("worker", { createdBy: "agent", senderThreadId: "t-w" })];
    const filter = ((rows: never[]) => botChatRows(rows, isPeer)) as never;
    expect(findableItems(items, filter).map(({ item: found }) => found.id)).toEqual(["me", "peer"]);
    expect(findableItems(items, filter)).toBe(findableItems(items, filter));
    expect(findableItems(items, undefined)).toBe(items);
  });
  it("notices a remote bot's card arriving and nothing else", () => {
    const thread = { id: "x", kind: "user" } as unknown as ThreadCard;
    const first: Record<string, ThreadCard> = { x: thread };
    const streamed = { x: { ...thread, title: "new" } as ThreadCard };
    publishCardRevision(first, streamed, new Set(["x"]));
    const ops = { id: "t-r", kind: "bot", botId: "ops", title: "Ops", machine: { nodeId: "pc", name: "PC" } } as unknown as ThreadCard;
    const arrived = { ...streamed, "pc-key": ops };
    publishCardRevision(streamed, arrived, new Set(["pc-key"]));
    const gone = { x: streamed.x };
    publishCardRevision(arrived, gone, new Set(["pc-key"]));
    expect(remoteBotSignature(streamed)).toBe(remoteBotSignature(first));
    expect(remoteBotSignature(arrived)).not.toBe(remoteBotSignature(streamed));
    expect(botIdentityOfThread({ bots: {}, cards: arrived }, "t-r", "pc")?.name).toBe("Ops");
    expect(botIdentityOfThread({ bots: {}, cards: gone }, "t-r", "pc")).toBeNull();
  });
  it("does not leave an engine echo with GOAT's sender note to the person when its input line is not loaded", () => {
    const echo = (creationSource: string) => line(1, at(1), { type: "item.completed", runId: "r", engineLocator: null, item: item("t", "r", "u", at(1), {
      type: "user_message", messageId: "gone", text: '[GOAT: the agent in GOAT thread "t-main" sent this message, not the user.]\n\nhi', createdBy: "user", creationSource, inputIntent: "turn_start", attachments: [] } as never) } as never);
    const [message] = shown([echo("provider")]);
    expect(message).toMatchObject({ createdBy: "agent" });
    expect(message?.senderThreadId).toBeFalsy();
    expect(shown([echo("web")])[0]).toMatchObject({ createdBy: "user" });
  });
});


it("shows the current group after each new message and each time find opens or closes", () => {
  const isPeer = () => true;
  const update = (id: string) => ({ kind: "message", id, message: { id, role: "user", text: id, createdBy: "agent", creationSource: "mcp", senderThreadId: "t-ops" } });
  const [a, b, c] = [update("a"), update("b"), update("c")];
  let state = { byId: new Map(), result: [] } as unknown as Parameters<typeof computeStableMessagesTimelineRows>[1];
  const step = (rows: ReturnType<typeof update>[], group = true) => {
    state = computeStableMessagesTimelineRows(botChatRows(rows, isPeer, group) as never, state);
    return state.result.map((row) => [row.id, ...((row as { agentUpdates?: { id?: string }[] }).agentUpdates ?? []).map((message) => message.id)].join("+"));
  };
  expect(step([a])).toEqual(["a"]);
  expect(step([a, b])).toEqual(["a+b"]);
  const held = state.result[0];
  expect(step([a, b])).toEqual(["a+b"]);
  expect(state.result[0]).toBe(held);
  expect(step([a, b, c])).toEqual(["a+b+c"]);
  expect(step([a, b, c], false)).toEqual(["a", "b", "c"]);
  expect(step([a, b, c])).toEqual(["a+b+c"]);
});
