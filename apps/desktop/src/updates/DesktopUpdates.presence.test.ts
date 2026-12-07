// Automatic restarts and the person's presence (docs/design/macos-first-run-update.md S2); GOAT 2-specific.
import { test } from "node:test";
import { strict as assert } from "node:assert";
import { DesktopUpdates, type RunningWorkPort } from "./DesktopUpdates.ts";
import { FakeUpdateStorage } from "./FakeUpdateStorage.ts";
import { FakeUpdateFeed } from "./FakeUpdateFeed.ts";
import { AUTO_RESTART_AWAY_SECONDS } from "./updatePresence.ts";

class Work implements RunningWorkPort {
  value = 0; listeners = new Set<() => void>();
  count() { return this.value; }
  subscribe(listener: () => void) { this.listeners.add(listener); return () => this.listeners.delete(listener); }
}

// an automatic restart never quits the app under a person who is using the computer.
function presenceSetup(options: { away: () => number; awayRecheckMs?: number }) {
  const feed = new FakeUpdateFeed();
  const work = new Work();
  const storage = new FakeUpdateStorage();
  const updates = new DesktopUpdates({
    currentVersion: "1.0.0",
    channel: "latest",
    installPolicy: "restart-when-idle",
    updater: feed,
    runningWork: work,
    storage,
    askInstall: async () => "now",
    autoDownload: false,
    idleInstallDelayMs: 5,
    awayRecheckMs: options.awayRecheckMs ?? 5,
    presence: { awaySeconds: options.away },
  });
  updates.configure();
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
  return { feed, work, storage, updates };
}
const settle = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const installs = (feed: FakeUpdateFeed) => feed.calls.filter((c) => c === "install").length;

test("an automatic restart waits while the person uses the computer and goes ahead once they are away", async (t) => {
  let away = 0;
  const { feed, updates } = presenceSetup({ away: () => away });
  t.after(() => updates.dispose());
  await updates.check();
  await updates.download();
  await settle(40);
  assert.equal(installs(feed), 0, "no quit while the person is at the computer");
  assert.equal(updates.getState().status, "downloaded");
  assert.equal(updates.getState().message, null);
  away = AUTO_RESTART_AWAY_SECONDS;
  await settle(40);
  assert.equal(installs(feed), 1);
  assert.deepEqual(feed.installRequests, [{ automatic: true }]);
});

test("an automatic install the handoff defers re-arms without an error or an install record", async (t) => {
  const { feed, storage, updates } = presenceSetup({ away: () => AUTO_RESTART_AWAY_SECONDS });
  t.after(() => updates.dispose());
  const answers: Array<"deferred" | undefined> = ["deferred"];
  feed.install = () => answers.shift();
  await updates.check();
  await updates.download();
  await settle(40);
  assert.ok(installs(feed) >= 2, "the deferred install was tried again");
  assert.equal(updates.getState().status, "downloaded");
  assert.equal(updates.getState().message, null);
  assert.equal(storage.installTarget, "1.1.0", "the retry that went through wrote its record");
  assert.deepEqual(feed.installRequests, [{ automatic: true }, { automatic: true }]);
});

test("a deferred automatic install leaves no install record behind", async (t) => {
  const { feed, storage, updates } = presenceSetup({ away: () => AUTO_RESTART_AWAY_SECONDS, awayRecheckMs: 60_000 });
  t.after(() => updates.dispose());
  feed.install = () => "deferred";
  await updates.check();
  await updates.download();
  await settle(40);
  assert.equal(installs(feed), 1);
  assert.equal(storage.installTarget, null);
  assert.equal(updates.getState().message, null);
});

test("pausing installs stops an automatic restart that waits for the person to leave", async (t) => {
  let away = 0;
  const { feed, updates } = presenceSetup({ away: () => away });
  t.after(() => updates.dispose());
  await updates.check();
  await updates.download();
  await settle(20);
  updates.setInstallPolicy("paused");
  away = AUTO_RESTART_AWAY_SECONDS;
  await settle(40);
  assert.equal(installs(feed), 0);
});

test("the person's own install ignores presence and is not marked automatic", async (t) => {
  const { feed, updates } = presenceSetup({ away: () => 0, awayRecheckMs: 60_000 });
  t.after(() => updates.dispose());
  updates.setInstallPolicy("paused");
  await updates.check();
  await updates.download();
  assert.equal((await updates.install()).completed, true);
  assert.deepEqual(feed.installRequests, [undefined]);
});
