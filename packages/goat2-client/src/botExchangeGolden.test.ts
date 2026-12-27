// Shared golden vectors with crates/goat2-client-core: crates/goat2-client-core/tests/fixtures/bot-exchange.json runs here
// through botExchange.ts and in Rust through crates/goat2-client-core/tests/bot_exchange_golden.rs.
import { describe, expect, it } from "vitest";
import {
  announcesBotExchange,
  type BotExchangeCardsInput,
  type BotExchangeRowsInput,
  projectBotExchangeCards,
  projectBotExchangeRows,
} from "./botExchange.ts";
import { replaySharedGolden } from "./testing/sharedGolden.test-utils.ts";

const answers = await replaySharedGolden("tests/fixtures/bot-exchange.json", {
  announces: (input: { readonly shown: string | null; readonly state: string }) => announcesBotExchange(input.shown, input.state),
  cards: (input: BotExchangeCardsInput) => projectBotExchangeCards(input),
  rows: (input: BotExchangeRowsInput) => projectBotExchangeRows(input),
});

describe("bot exchange golden vectors (shared with crates/goat2-client-core)", () => {
  it.each(answers.map((a) => [a.section + " / " + a.name, a] as const))("%s", (_name, answer) => {
    expect(answer.actual).toEqual(answer.expected);
  });
});
