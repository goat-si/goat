// Shared golden vectors with crates/goat2-client-core: crates/goat2-client-core/tests/fixtures/bot-colors.json runs here
// through colors.ts and in Rust through crates/goat2-client-core/tests/bot_colors_golden.rs.
import { replaySharedGolden } from "@goat2/client/testing/shared-golden";
import { describe, expect, it } from "vitest";
import { faceFromId } from "../shapes.ts";
import { COLOR_IDS, COLORS, resolveBotColor } from "./colors.ts";

const answers = await replaySharedGolden("tests/fixtures/bot-colors.json", {
  palette: () => COLOR_IDS.map((id) => ({ id, ...COLORS[id] })),
  resolve: (input: { readonly color: string }) => resolveBotColor(input.color),
  // The palette order decides the face of a bot that has none.
  derivedFace: (input: { readonly botId: string }) => {
    const { shape, color } = faceFromId(input.botId);
    return { shape, color };
  },
});

describe("bot color golden vectors (shared with crates/goat2-client-core)", () => {
  it.each(answers.map((a) => [a.section + " / " + a.name, a] as const))("%s", (_name, answer) => {
    expect(answer.actual).toEqual(answer.expected);
  });
});
