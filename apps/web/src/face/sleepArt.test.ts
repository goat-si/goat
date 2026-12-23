import { readFileSync } from "node:fs";
import { expect, it } from "vitest";
import { SLEEP_ART_PATH, sleepArtText } from "../../scripts/build-sleep-art.ts";

it("the still sleeping face is what the engine draws at rest", () => {
  expect(readFileSync(SLEEP_ART_PATH, "utf8") === sleepArtText(), "run: node apps/web/scripts/build-sleep-art.ts").toBe(true);
});
