// Installs inside the update window (#7237): the only automatic ones that stop running work.
import { test } from "node:test";
import { strict as assert } from "node:assert";
import { DesktopUpdates, type DesktopUpdateInstallPolicy } from "./DesktopUpdates.ts";
import { FakeUpdateStorage } from "./FakeUpdateStorage.ts";
import { FakeUpdateFeed } from "./FakeUpdateFeed.ts";
import { AUTO_RESTART_AWAY_SECONDS } from "./updatePresence.ts";

async function ready(installPolicy: DesktopUpdateInstallPolicy, away = AUTO_RESTART_AWAY_SECONDS) {
  const feed = new FakeUpdateFeed();
  const updates = new DesktopUpdates({
    currentVersion: "1.0.0", channel: "latest", installPolicy, updater: feed, storage: new FakeUpdateStorage(),
    runningWork: { count: () => 3, subscribe: () => () => undefined },
    askInstall: async () => { throw new Error("nobody is asked"); },
    autoDownload: false, idleInstallDelayMs: 100_000, awayRecheckMs: 100_000,
    presence: { awaySeconds: () => away },
  });
  updates.configure();
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
  await updates.check();
  await updates.download();
  return { feed, updates };
}
const installs = (feed: FakeUpdateFeed) => feed.calls.filter((c) => c === "install").length;

for (const policy of ["restart-when-idle", "install-on-quit"] as const) {
  test(`with ${policy} three running threads are stopped inside the window, and only there`, async (t) => {
    const { feed, updates } = await ready(policy);
    t.after(() => updates.dispose());
    assert.equal(installs(feed), 0, "outside the window it waits");
    assert.equal(await updates.installInWindow(), true);
    assert.deepEqual(feed.installRequests, [{ automatic: true, force: true }]);
    assert.equal(updates.getState().status, "relaunching");
  });
}

test("a paused updater, a person at the computer and a chosen wait are left alone", async (t) => {
  const paused = await ready("paused");
  const present = await ready("install-on-quit", 10);
  const chosen = await ready("install-on-quit");
  t.after(() => { for (const { updates } of [paused, present, chosen]) updates.dispose(); });
  await chosen.updates.install({ mode: "when-work-finishes" });
  for (const { feed, updates } of [paused, present, chosen]) {
    assert.equal(await updates.installInWindow(), false);
    assert.equal(installs(feed), 0);
  }
});

test("a handoff that finds the window closed changes nothing and is not an attempt, a failure is one", async (t) => {
  const { feed, updates } = await ready("install-on-quit");
  t.after(() => updates.dispose());
  feed.install = () => "deferred";
  assert.equal(await updates.installInWindow(), false);
  assert.equal(updates.getState().status, "downloaded");
  feed.install = () => { throw new Error("no space left"); };
  assert.equal(await updates.installInWindow(), true);
  assert.equal(updates.getState().status, "downloaded");
});

