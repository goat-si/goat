import assert from "node:assert/strict";
import { it } from "node:test";
import { readFileSync } from "node:fs";
import * as Channels from "./channels.ts";

it("exposes the preview bridge on the v1 channel names main handles", () => {
  const source = readFileSync(new URL("../preload.cts", import.meta.url), "utf8");
  const inlined = Object.fromEntries(
    [...source.matchAll(/^ {2}(PREVIEW_[A-Z_]+_CHANNEL): "([^"]+)",$/gmu)].map((match) => [match[1], match[2]]),
  );
  const expected = Object.fromEntries(Object.entries(Channels).filter(([name]) => name.startsWith("PREVIEW_")));
  assert.deepEqual(inlined, expected);
});
