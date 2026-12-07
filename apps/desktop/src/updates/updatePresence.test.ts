import assert from "node:assert/strict";
import { test } from "node:test";
import { AUTO_RESTART_AWAY_SECONDS, BACKGROUND_RELAUNCH_FLAG, backgroundRelaunch, isPersonAway } from "./updatePresence.ts";

test("the person counts as away only after AUTO_RESTART_AWAY_SECONDS, and a failing read counts as present", () => {
  assert.equal(isPersonAway(undefined), true);
  assert.equal(isPersonAway({ awaySeconds: () => AUTO_RESTART_AWAY_SECONDS - 1 }), false);
  assert.equal(isPersonAway({ awaySeconds: () => AUTO_RESTART_AWAY_SECONDS }), true);
  assert.equal(isPersonAway({ awaySeconds: () => Number.NaN }), false);
  assert.equal(isPersonAway({ awaySeconds: () => { throw new Error("no idle time"); } }), false);
});

test("the background relaunch flag is read once", () => {
  const relaunched = backgroundRelaunch(["/Applications/GOAT 2.app/Contents/MacOS/GOAT 2", BACKGROUND_RELAUNCH_FLAG]);
  assert.equal(relaunched.take(), true);
  assert.equal(relaunched.take(), false);
  assert.equal(backgroundRelaunch(["/Applications/GOAT 2.app/Contents/MacOS/GOAT 2"]).take(), false);
});
