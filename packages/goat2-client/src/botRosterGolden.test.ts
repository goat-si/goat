// Shared golden vectors with crates/goat2-client-core: crates/goat2-client-core/tests/fixtures/bot-roster.json runs here
// through botRoster.ts and botRooms.ts, and in Rust through crates/goat2-client-core/tests/bot_roster_golden.rs.
import { describe, expect, it } from "vitest";
import { listBotRooms } from "./botRooms.ts";
import { layoutBotRoster } from "./botRoster.ts";
import { replaySharedGolden } from "./testing/sharedGolden.test-utils.ts";

const answers = await replaySharedGolden("tests/fixtures/bot-roster.json", { layout: layoutBotRoster, rooms: listBotRooms });

describe("bot roster golden vectors (shared with crates/goat2-client-core)", () => {
  it.each(answers.map((a) => [a.section + " / " + a.name, a] as const))("%s", (_name, answer) => {
    expect(answer.actual).toEqual(answer.expected);
  });
});
