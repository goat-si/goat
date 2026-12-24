import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createUpdateQuitLimit, UNATTENDED_HELPER_WAIT_S, UNATTENDED_QUIT_LIMIT_MS } from "./updateQuitLimit.ts";
import { SWAP_HELPER_MAX_WAIT_S } from "./swapHelperScript.ts";

describe("the quit of an unattended update has an end", () => {
  it("exits the app once the limit passed, and only once", (t) => {
    t.mock.timers.enable({ apis: ["setTimeout"] });
    let exits = 0;
    const lines: string[] = [];
    const limit = createUpdateQuitLimit({ exitApp: () => { exits += 1; }, log: (line) => lines.push(line) });
    limit.arm("1.2.0");
    t.mock.timers.tick(UNATTENDED_QUIT_LIMIT_MS - 1);
    assert.equal(exits, 0);
    t.mock.timers.tick(1);
    assert.equal(exits, 1);
    assert.match(lines.join(), /did not quit for 1\.2\.0 within 60 s/);
    t.mock.timers.tick(UNATTENDED_QUIT_LIMIT_MS * 3);
    assert.equal(exits, 1);
  });

  it("does nothing after the quit was taken back", (t) => {
    t.mock.timers.enable({ apis: ["setTimeout"] });
    let exits = 0;
    const limit = createUpdateQuitLimit({ exitApp: () => { exits += 1; } });
    limit.arm("1.2.0");
    limit.disarm();
    t.mock.timers.tick(UNATTENDED_QUIT_LIMIT_MS * 2);
    assert.equal(exits, 0);
  });

  it("leaves the helper time after the limit, and far less than a watched update", () => {
    assert.ok(UNATTENDED_HELPER_WAIT_S * 1000 > UNATTENDED_QUIT_LIMIT_MS);
    assert.ok(UNATTENDED_HELPER_WAIT_S < SWAP_HELPER_MAX_WAIT_S);
  });
});
