// Shared golden vectors with crates/goat2-client-core: crates/goat2-client-core/tests/fixtures/cross-thread.json runs here
// and in Rust through crates/goat2-client-core/tests/cross_thread_golden.rs.
import { botMentionAliases, koreanAddress } from "@goat2/client/bot-address";
import { redactSecretText } from "@goat2/client/secret-text";
import { replaySharedGolden } from "@goat2/client/testing/shared-golden";
import { describe, expect, it } from "vitest";
import {
  collectCrossThreadTargets,
  type CrossThreadFeedEntry,
  feedThreadTitles,
  keptTurnThreadResultPlace,
  namedPlace,
  readGoatThreadCall,
  type TurnThreadItemInput,
} from "./shared/turnThreadTargets.ts";

interface Feed {
  readonly entries: readonly CrossThreadFeedEntry[];
}
interface Ask {
  readonly threadId: string;
  readonly host?: string;
  readonly nodeId?: string;
}

// Only TypeScript gives the call's own text.
const cards = (input: Feed) => collectCrossThreadTargets(input.entries).map(({ sentText: _sentText, ...target }) => target);

const answers = await replaySharedGolden("tests/fixtures/cross-thread.json", {
  botMentionAliases: (input: { readonly query: string; readonly name: string; readonly botId: string }) =>
    botMentionAliases(input.query, input.name, input.botId),
  feedThreadTitles: (input: Feed & { readonly asks: readonly Ask[] }) => {
    const titleOf = feedThreadTitles(input.entries);
    return input.asks.map((ask) => titleOf(ask.threadId, namedPlace(ask.host, ask.nodeId)));
  },
  koreanAddress: (input: { readonly text: string }) => koreanAddress(input.text),
  redactedText: (input: { readonly text: string }) => redactSecretText(input.text),
  turnThreadSameMachine: cards,
  turnThreadTargets: cards,
});

describe("messages between threads: golden vectors shared with crates/goat2-client-core", () => {
  it.each(answers.map((a) => [a.section + " / " + a.name, a] as const))("%s", (_name, answer) => {
    expect(answer.actual).toEqual(answer.expected);
  });
});

describe("a call's kept output", () => {
  const launch = (output: unknown, outputOmitted: boolean): TurnThreadItemInput => ({
    runId: "r", itemId: "i", itemType: "dynamic_tool", status: "completed",
    toolName: "goat.goat_call", input: { path: "thread.launch" }, output, outputOmitted,
  });

  it("says where the thread runs, which the stored copy never does", () => {
    const output = { threadId: "t", host: "cc-03", peerNodeId: "n3" };
    expect(keptTurnThreadResultPlace("t", launch(output, false))).toEqual({ threadId: "t", host: "cc-03", nodeId: "n3" });
    expect(keptTurnThreadResultPlace("other", launch(output, false))).toBeNull();
    expect(keptTurnThreadResultPlace("t", launch(output, true))).toBeNull();
  });

  it("keeps the message id and the text of a send", () => {
    const call = readGoatThreadCall({ ...launch({ threadId: "t", messageId: "m" }, false), toolName: "goat_thread_send", input: { text: "Deploy\nnow" } });
    expect(call?.threads[0]).toMatchObject({ messageId: "m", sent: { sentText: "Deploy\nnow", messagePreview: null } });
  });
});
