// Shared golden vectors with crates/goat2-client-core: crates/goat2-client-core/tests/fixtures/bot-roster.json runs here
// through botRoster.ts and in Rust through crates/goat2-client-core/tests/bot_roster_golden.rs.
import { describe, expect, it } from "vitest";
import { layoutDesktopRoster, type DesktopRosterRow } from "./botRoster.ts";
import { replaySharedGolden } from "./testing/sharedGolden.test-utils.ts";

const answers = await replaySharedGolden("tests/fixtures/bot-roster.json", {
  desktop: (input: { readonly rows: readonly DesktopRosterRow[]; readonly pinnedKeys: readonly string[]; readonly pinnedLimit: number | null }) =>
    layoutDesktopRoster(input.rows, input.pinnedKeys, input.pinnedLimit),
});

describe("bot roster golden vectors (shared with crates/goat2-client-core)", () => {
  it.each(answers.map((a) => [a.name, a] as const))("%s", (_name, answer) => {
    expect(answer.actual).toEqual(answer.expected);
  });
});
