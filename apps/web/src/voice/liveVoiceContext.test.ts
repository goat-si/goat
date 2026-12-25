// What the page tells a voice model about chats: never a bot's notes to itself, never an engine's raw directives, and
// never the words of a chat another machine holds.
import { describe, expect, it } from "vitest";
import { threadKey } from "../host/threadIdentity.ts";
import * as context from "./liveVoiceContext.ts";
import { buildByokSessionInstructions, evaluateLiveVoiceToolCall } from "./liveVoiceTools.ts";
import type { LiveVoiceWorkspaceContextSource } from "./liveVoiceContext.ts";

const LEAK = '::browser-complete{title="Checked browser availability only"}';
const card = (id: string, extra: object = {}) => ({
  id, kind: "user", title: "Title of " + id, status: "idle", appliedSeq: 1, latestAnswerExcerpt: "", lastActivityAt: "2026-12-25T00:00:00Z", ...extra,
});
let nextItem = 0;
const line = (type: "user_message" | "assistant_message", text: string, phase?: string) => {
  nextItem += 1;
  return { type: "item.completed", runId: "run-1", item: { type, id: "item-" + nextItem, text, ...(phase ? { phase } : {}) } };
};
const source = (cards: Record<string, object>, lines: Record<string, object[]> = {}, activeThreadId: string | null = "here"): LiveVoiceWorkspaceContextSource =>
  ({
    mode: "bot_live",
    activeThreadId,
    activeBotId: null,
    activeBotName: null,
    client: { getSnapshot: () => ({ state: { cards, threads: Object.fromEntries(Object.entries(lines).map(([id, all]) => [id, { lines: all }])) } }) },
  }) as never;
/** Everything a voice model can get about these chats. */
const everything = (src: LiveVoiceWorkspaceContextSource): string => {
  const tool = (name: string, args: object = {}) => {
    const outcome = evaluateLiveVoiceToolCall("call-1", name, JSON.stringify(args), src);
    return outcome.kind === "output" ? outcome.output : "";
  };
  return [
    ...context.buildLiveVoiceInitialItems(src).map((item) => item.text),
    context.buildLiveVoiceContextDelta(src, "turn_updated"),
    context.buildLiveVoiceContextDelta(src, "thread_switched"),
    buildByokSessionInstructions(src),
    tool("list_active_threads"),
    tool("peek_current_thread"),
    ...Object.keys(src.client.getSnapshot().state.cards).map((threadId) => tool("read_thread_status", { threadId })),
  ].join("\n");
};

describe("Live Voice context hygiene", () => {
  it("leaves out working notes and keeps answers, also ones without a phase", () => {
    const said = everything(
      source({ here: card("here") }, {
        here: [
          line("user_message", "Is it green?"),
          line("assistant_message", "Note to self: poll CI", "commentary"),
          line("assistant_message", "Older engines name no phase."),
          line("assistant_message", "CI is green.", "final_answer"),
        ],
      }),
    );
    expect(said).not.toContain("Note to self");
    for (const kept of ["Is it green?", "Older engines name no phase.", "CI is green."]) expect(said).toContain(kept);
  });

  it("does not spend the history on working notes", () => {
    const notes = Array.from({ length: 12 }, (_, n) => line("assistant_message", "note " + n, "commentary"));
    const items = context.buildLiveVoiceInitialItems(source({ here: card("here") }, { here: [line("user_message", "Ship it"), ...notes] }));
    expect(items.slice(1)).toEqual([{ role: "user", text: "Ship it" }]);
  });

  it("removes raw directive lines from answers, and drops an answer that is nothing else", () => {
    const src = source(
      { here: card("here", { latestAnswerExcerpt: "Here it is.\n" + LEAK }), other: card("other", { latestAnswerExcerpt: LEAK.slice(0, 30) }) },
      { here: [line("assistant_message", "Done.\n" + LEAK + "\nAll pass.", "final_answer"), line("assistant_message", LEAK, "final_answer")] },
    );
    const said = everything(src);
    expect(said).not.toContain("::");
    expect(said).toContain("Done. All pass.");
    expect(context.buildLiveVoiceInitialItems(src)).toHaveLength(2);
  });

  it("keeps what a person typed and directives inside code", () => {
    const said = everything(source({ here: card("here") }, { here: [line("user_message", "::x{}"), line("assistant_message", "```\n::tool-status{}\n```")] }));
    expect(said).toContain("::x{}");
    expect(said).toContain("::tool-status{}");
  });

  it("never quotes the card's excerpt, which can be a working note also after a completed run", () => {
    const note = { latestAnswerExcerpt: "Note to self: poll CI" };
    for (const state of [{ status: "running" }, { status: "needs_you" }, { status: "idle", latestRunOutcome: "completed" }]) {
      const cards = { here: card("here", { ...note, ...state }), other: card("other", { ...note, ...state }) };
      expect(everything(source(cards))).not.toContain("Note to self");
    }
  });

  it("summarizes a sibling chat with its last loaded answer", () => {
    const cards = { here: card("here"), other: card("other") };
    const lines = { other: [line("assistant_message", "CI is green.", "final_answer"), line("assistant_message", "Note to self", "commentary")] };
    expect(context.buildLiveVoiceInitialItems(source(cards, lines))[0]?.text).toContain('title="Title of other" — CI is green.');
  });
});

describe("Live Voice and chats of linked machines", () => {
  const machine = { nodeId: "node-b", name: "studio" };
  const linked = card("there", {
    machine,
    title: "Mail from Dana about the merger",
    latestAnswerExcerpt: "Dana wrote: the price is 12",
    workspace: { branch: "goat/mail-from-dana" },
    effectiveCwd: "/work/mail-from-dana",
  });
  const key = threadKey("there", machine);
  const lines = [line("user_message", "What did Dana write about the price?"), line("assistant_message", "Dana wrote: the price is 12", "final_answer")];
  const secret = /dana|merger|price/i;

  it("sends no words of such a chat, whether it is the bound one or a sibling", () => {
    // This machine has a chat with the same id.
    const cards = { here: card("here"), there: card("there"), [key]: linked };
    const local = [line("assistant_message", "Local answer", "final_answer")];
    for (const active of ["here", "there", key]) {
      const said = everything(source(cards, { here: local, there: local, [key]: lines }, active));
      expect(said).not.toMatch(secret);
      // The model can still name it, tell its state and say where it runs.
      for (const kept of ["there", "studio", "status=idle", "Title of here", "Title of there", "Local answer"]) expect(said).toContain(kept);
    }
  });

  it("sends nothing of a loaded chat whose card is gone when its key names a machine", () => {
    expect(everything(source({ here: card("here") }, { [key]: lines }, key))).not.toMatch(secret);
  });

  it("still shows the person the title on screen and lets them approve a message to it", () => {
    const src = source({ [key]: linked }, { [key]: lines }, key);
    const read = evaluateLiveVoiceToolCall("c1", "read_thread_status", JSON.stringify({ threadId: key }), src);
    expect(read.card?.title.params).toEqual({ thread: linked.title });
    const send = evaluateLiveVoiceToolCall("c2", "delegate_to_thread", JSON.stringify({ threadId: key, text: "Go on" }), src);
    expect(send).toMatchObject({ kind: "confirm", pending: { threadId: key, threadTitle: linked.title, text: "Go on" } });
  });

  it("announces that it finished without its title", () => {
    expect(context.liveVoiceFinishedNotice(linked as never)).not.toMatch(secret);
    expect(context.liveVoiceFinishedNotice(linked as never)).toContain("studio");
    expect(context.liveVoiceFinishedNotice(card("here") as never)).toBe('Thread "Title of here" finished (idle).');
  });
});
