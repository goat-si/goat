import { test } from "node:test";
import { strict as assert } from "node:assert";
import { DesktopUpdates, type RunningWorkPort } from "./DesktopUpdates.ts";
import { FakeUpdateStorage } from "./FakeUpdateStorage.ts";
import { FakeUpdateFeed } from "./FakeUpdateFeed.ts";

class Work implements RunningWorkPort {
  count() { return 0; }
  subscribe() { return () => {}; }
}

for (const swapEscapeHatch of [true, false]) {
  test(`a swap that hangs past the stall timeout ${swapEscapeHatch ? "offers a working force quit" : "stays with the installer helper that owns the relaunch"}`, async (t) => {
    const feed = new FakeUpdateFeed();
    let forced = 0;
    const updates = new DesktopUpdates({
      currentVersion: "1.0.0", channel: "latest", updater: feed, runningWork: new Work(), storage: new FakeUpdateStorage(),
      askInstall: async () => "now", autoDownload: false, sleep: async () => {}, restartStallTimeoutMs: 15_000, swapEscapeHatch,
      forceQuitAndRelaunch: () => { forced += 1; },
    });
    t.after(() => updates.dispose());
    updates.configure();
    feed.check = async () => { feed.emit("update-available", { version: "1.1.0" }); };
    feed.download = async () => { feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" }); };
    await updates.check();
    assert.equal((await updates.download()).completed, true);

    let swapReached!: () => void;
    const reached = new Promise<void>((resolve) => { swapReached = resolve; });
    feed.install = () => { swapReached(); return new Promise<never>(() => {}); };
    t.mock.timers.enable({ apis: ["setTimeout"] });
    void updates.install();
    await reached;
    assert.equal(updates.getState().status, "restarting_swapping");
    t.mock.timers.tick(15_000);
    assert.equal(updates.getState().restart?.stalled === true, swapEscapeHatch, "stall mark of a hung swap");
    const result = await updates.forceQuitAndRelaunch();
    assert.equal(result.accepted, swapEscapeHatch);
    assert.equal(forced, swapEscapeHatch ? 1 : 0);
  });
}
