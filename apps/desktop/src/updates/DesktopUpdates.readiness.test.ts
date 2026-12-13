// The update readiness gate (Part 9-02 §5.1): a TCC guide, a pending prompt or a crashed renderer holds an
// automatic restart, and the restart goes ahead on its own once that clears.
import { test } from "node:test";
import { strict as assert } from "node:assert";
import { DesktopUpdates, type RunningWorkPort } from "./DesktopUpdates.ts";
import { FakeUpdateStorage } from "./FakeUpdateStorage.ts";
import { FakeUpdateFeed } from "./FakeUpdateFeed.ts";
import { AUTO_RESTART_AWAY_SECONDS } from "./updatePresence.ts";
import { registerUpdateReadinessSources } from "./updateReadinessGate.ts";

class Work implements RunningWorkPort {
  count() { return 0; }
  subscribe() { return () => undefined; }
}

function setup() {
  const feed = new FakeUpdateFeed();
  const updates = new DesktopUpdates({
    currentVersion: "1.0.0",
    channel: "latest",
    installPolicy: "restart-when-idle",
    updater: feed,
    runningWork: new Work(),
    storage: new FakeUpdateStorage(),
    askInstall: async () => "now",
    autoDownload: false,
    idleInstallDelayMs: 2,
    awayRecheckMs: 2,
    presence: { awaySeconds: () => AUTO_RESTART_AWAY_SECONDS },
  });
  updates.configure();
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
  return { feed, updates };
}
const installs = (feed: FakeUpdateFeed) => feed.calls.filter((c) => c === "install").length;
async function until(condition: () => boolean, what: string): Promise<void> {
  for (let i = 0; i < 2_500 && !condition(); i += 1) {
    await new Promise((resolve) => setTimeout(resolve, 2)); // discipline-allow: test-fixed-sleep bounded poll of a condition the updater's real timers reach; no child process
  }
  assert.ok(condition(), "timed out waiting for " + what);
}

test("an open TCC guide holds the automatic restart, which goes ahead once the guide closes", async (t) => {
  let guideOpen = true;
  let reads = 0;
  registerUpdateReadinessSources({ permissionGuideOpen: () => { reads += 1; return guideOpen; } });
  const { feed, updates } = setup();
  t.after(() => { updates.dispose(); registerUpdateReadinessSources({}); });
  await updates.check();
  await updates.download();
  await until(() => reads >= 3, "the gate read again after it refused");
  assert.equal(installs(feed), 0, "no restart while the guide is open");
  guideOpen = false;
  await until(() => installs(feed) === 1, "the restart once the guide closed");
});

test("a pending prompt holds the person's when-work-finishes install until it settles", async (t) => {
  let pending = 1;
  registerUpdateReadinessSources({ promptPendingCount: () => pending });
  const { feed, updates } = setup();
  t.after(() => { updates.dispose(); registerUpdateReadinessSources({}); });
  updates.setInstallPolicy("paused");
  await updates.check();
  await updates.download();
  assert.equal((await updates.install({ mode: "when-work-finishes" })).completed, false);
  assert.equal(installs(feed), 0);
  pending = 0;
  await until(() => installs(feed) === 1, "the held install once the prompt settled");
});
