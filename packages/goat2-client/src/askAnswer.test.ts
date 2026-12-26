// The same words as the host's record of an answer (crates/goat2-host-ports/src/bot/asks.rs: answer_words,
// words_without_questions, recorded_words).
import type { RequestOpened } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { askAnswer } from "./askAnswer.ts";
import type { LineOf } from "./wire.ts";

/** A question with ids has an item. An agent's question that is only its summary has none. */
const WITH_IDS = { type: "request.opened", requestId: "ask_1", runId: "r1", itemId: "item_1", kind: "question", summary: "Which channel?", origin: "agent" } as unknown as RequestOpened;
const SUMMARY = { ...WITH_IDS, itemId: null } as RequestOpened;
const MERGE = { ...SUMMARY, kind: "decision", options: [{ id: "merge", label: "Merge it", consequence: "" }] } as RequestOpened;
const answered = (opened: RequestOpened | undefined, answers: unknown, text?: string) =>
  askAnswer(opened, { type: "request.resolved", requestId: "ask_1", outcome: "answered", answers, text } as unknown as LineOf<"request.resolved">);

describe("the words of an answer", () => {
  it.each([
    [{ n: 7 }, "7"],
    [{ n: 1.5 }, "1.5"],
    [{ n: 0 }, "0"],
    [{ signed: false }, "false"],
    [{ many: ["a", 1, true, null, " "] }, "a, 1, true"],
    [{ own: { w: 1.5 } }, '{"w":1.5}'],
    [{ list: { answers: ["Canary", 2] } }, "Canary, 2"],
  ])("reads %j", (answers, words) => {
    expect(answered(WITH_IDS, answers)).toBe("Answered: " + words);
    expect(answered(SUMMARY, answers)).toBe("Answered: " + words);
  });

  it("takes null and empty values as no answer", () => {
    for (const answers of [{}, { a: " ", b: [], c: null, d: { answers: [""] }, e: {} }, null, undefined]) {
      expect(answered(WITH_IDS, answers)).toBe("Answered");
      expect(answered(SUMMARY, answers)).toBe("Answered");
    }
  });

  it("names several answers only where no question does", () => {
    const answers = { channel: "beta", n: 7, signed: false, none: null };
    expect(answered(SUMMARY, answers)).toBe("Answered: channel: beta, n: 7, signed: false");
    expect(answered(WITH_IDS, answers)).toBe("Answered: beta, 7, false");
    // An engine's own question has ids, and an older log can miss the question.
    expect(answered({ ...SUMMARY, origin: undefined } as unknown as RequestOpened, answers)).toBe("Answered: beta, 7, false");
    expect(answered(undefined, answers)).toBe("Answered: beta, 7, false");
    // So has one that brings its questions along, and a sign-in is no question.
    expect(answered({ ...SUMMARY, item: { type: "user_input_request" } } as unknown as RequestOpened, answers)).toBe("Answered: beta, 7, false");
    expect(answered({ ...SUMMARY, kind: "signin" } as RequestOpened, answers)).toBe("Answered: beta, 7, false");
    expect(answered(SUMMARY, { a: " ", c: "Edge" })).toBe("Answered: Edge");
  });
});

describe("a question without an answer", () => {
  const ended = (opened: RequestOpened | undefined, outcome: string, text?: string) =>
    askAnswer(opened, { type: "request.resolved", requestId: "ask_1", outcome, text } as unknown as LineOf<"request.resolved">);
  it.each([
    ["expired", "expired unanswered", "Expired"],
    ["expired", undefined, "Expired"],
    ["withdrawn", "The MCP server no longer waits for this.", "Withdrawn"],
    ["withdrawn", undefined, "Withdrawn"],
    ["cancel", undefined, "Dismissed"],
    ["cancel", " ", "Dismissed"],
    // No client sends a text here. The host does when a run ends, an engine closes the question or after a restart.
    ["cancel", "the run ended", "Question closed"],
    ["cancel", "closed by the engine", "Question closed"],
    ["cancel", "The host restarted before this request was answered.", "Question closed"],
    ["decline", undefined, "Declined"],
    ["from_the_future", undefined, "Question closed"],
  ])("%s with the text %j reads %s", (outcome, text, words) => {
    for (const opened of [WITH_IDS, SUMMARY, MERGE]) expect(ended(opened, outcome, text)).toBe(words);
  });

  it("changes nothing for other requests", () => {
    for (const kind of ["approval", "secret", "handoff", "signin", "usage_limit", "resend"]) {
      const opened = { ...SUMMARY, kind } as RequestOpened;
      expect([ended(opened, "expired"), ended(opened, "withdrawn"), ended(opened, "cancel", "the run ended"), ended(opened, "decline"), ended(opened, "from_the_future")])
        .toEqual(["Closed", "Closed", "Dismissed", "Declined", "Closed"]);
    }
    expect(ended(undefined, "from_the_future")).toBe("Closed");
  });
});

describe("the reason", () => {
  it("stands as a note beside the answer of a question with ids, never in its place", () => {
    expect(answered(WITH_IDS, { n: 7 }, "Seven are free")).toBe("Answered: 7\n- note: Seven are free");
    expect(answered(WITH_IDS, { channel: "beta" }, "It is safer")).toBe("Answered: beta\n- note: It is safer");
    // The host tells the agent "(no answer)" and the note here.
    expect(answered(WITH_IDS, { n: null }, "Nobody knows")).toBe("Answered\n- note: Nobody knows");
  });

  it("shows words and note once for a question that is only its summary", () => {
    const answers = { name: ["Canary", "Nightly"] }, both = "Answered: Canary, Nightly\n- note: Both are free";
    expect(answered(SUMMARY, answers, "Canary, Nightly\n- note: Both are free")).toBe(both);
    // A log from before the note has the reason alone.
    expect(answered(SUMMARY, answers, "Both are free")).toBe(both);
    for (const same of [undefined, " ", "Canary, Nightly", " Canary, Nightly\n"]) expect(answered(SUMMARY, answers, same)).toBe("Answered: Canary, Nightly");
    expect(answered(SUMMARY, { channel: "beta", n: 7 }, "channel: beta, n: 7\n- note: Tested")).toBe("Answered: channel: beta, n: 7\n- note: Tested");
    expect(answered(SUMMARY, { name: " " }, "Ask the person")).toBe("Answered: Ask the person");
    // Blanks that the host wrote into the text.
    expect(answered(SUMMARY, { name: [" Canary", ""] }, " Canary, \n- note: Free")).toBe("Answered: Canary\n- note: Free");
  });

  it("stays whole when the answer or the reason holds the same mark", () => {
    const words = "Beta\n- note: not stable";
    expect(answered(SUMMARY, { ask_1: words }, words)).toBe("Answered: " + words);
    expect(answered(SUMMARY, { ask_1: words }, words + "\n- note: Tested")).toBe("Answered: " + words + "\n- note: Tested");
    expect(answered(SUMMARY, { ask_1: "Beta" }, "Beta\n- note: a\n- note: b")).toBe("Answered: Beta\n- note: a\n- note: b");
  });

  it("shows the words of a phone that sent them twice once", () => {
    expect(answered(WITH_IDS, { channel: "beta" }, "beta")).toBe("Answered: beta");
    // Android puts every answer on its own line of the text.
    expect(answered(WITH_IDS, { channel: "beta", more: ["a", "b"] }, "beta\na, b")).toBe("Answered: beta, a, b");
    expect(answered(SUMMARY, { channel: "beta", more: ["a", "b"] }, "beta\na, b")).toBe("Answered: channel: beta, more: a, b");
  });

  // JavaScript puts whole numbers among the ids first, in ascending order. The phone sends the order asked.
  it("shows them once in any order, and counts every answer", () => {
    const answers = { 10: "ten", 2: "two" };
    expect(answered(WITH_IDS, answers, "ten\ntwo")).toBe("Answered: two, ten");
    expect(answered(SUMMARY, answers, "ten\ntwo")).toBe("Answered: 2: two, 10: ten");
    expect(answered(WITH_IDS, answers, "ten\ntwo\n- note: Both are free")).toBe("Answered: two, ten\n- note: Both are free");
    // Something is missing or added, so the text says more than the answers.
    expect(answered(WITH_IDS, answers, "ten")).toBe("Answered: two, ten\n- note: ten");
    expect(answered(WITH_IDS, { a: "yes", b: "yes" }, "yes")).toBe("Answered: yes, yes\n- note: yes");
    expect(answered(WITH_IDS, { a: "yes", b: "yes" }, "yes\nyes")).toBe("Answered: yes, yes");
    expect(answered(WITH_IDS, { a: "yes", b: "no" }, "yes\nyes")).toBe("Answered: yes, no\n- note: yes yes".replace("yes yes", "yes\nyes"));
    // An answer that begins like another one, and answers that are only a part of a word.
    expect(answered(WITH_IDS, { 3: "main", 1: "main branch" }, "main\nmain branch")).toBe("Answered: main branch, main");
    expect(answered(WITH_IDS, { 2: "two", 1: "one" }, "twoone")).toBe("Answered: one, two\n- note: twoone");
  });

  it("keeps an answer in own words, which has no other part", () => {
    expect(answered(MERGE, undefined, " Wait for Monday ")).toBe("Answered: Wait for Monday");
    expect(answered(WITH_IDS, null, "Beta")).toBe("Answered: Beta");
  });

  it("stands beside the option an agent chose, and an option that a phone sent twice shows once", () => {
    const decided = (text?: string, optionId = "merge") =>
      askAnswer(MERGE, { type: "request.resolved", requestId: "ask_1", outcome: "decided", optionId, text } as unknown as LineOf<"request.resolved">);
    expect(decided()).toBe("Answered: Merge it");
    expect(decided("All tests pass")).toBe("Answered: Merge it\n- note: All tests pass");
    for (const same of ["Merge it", "merge it", "merge"]) expect(decided(same)).toBe("Answered: Merge it");
    expect(decided("All tests pass", "gone")).toBe("Answered: gone\n- note: All tests pass");
  });
});
