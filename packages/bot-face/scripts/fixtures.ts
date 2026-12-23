// Writes the golden files in fixtures/. Both engines replay them.
//   node packages/bot-face/scripts/fixtures.ts           write the files
//   node packages/bot-face/scripts/fixtures.ts --check   exit 1 when a file is not up to date
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { frameFixtureText } from "./frame-fixture.ts";
import { stateFixtureText } from "../test/state-fixture.ts";

/** File name and what it must contain. */
export const FIXTURES: readonly (readonly [string, () => string])[] = [
  ["face-frames.json", frameFixtureText],
  ["face-state.json", stateFixtureText],
];

export const fixturePath = (name: string): string => fileURLToPath(new URL("../fixtures/" + name, import.meta.url));

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  for (const [name, build] of FIXTURES) {
    const text = build();
    if (!process.argv.includes("--check")) {
      writeFileSync(fixturePath(name), text);
      console.log("wrote fixtures/" + name + ", " + Buffer.byteLength(text) + " bytes");
    } else if (readFileSync(fixturePath(name), "utf8") !== text) {
      console.error("fixtures/" + name + " is stale. Run: node packages/bot-face/scripts/fixtures.ts");
      process.exitCode = 1;
    }
  }
}
