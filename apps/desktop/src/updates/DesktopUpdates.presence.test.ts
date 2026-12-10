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

// An automatic restart never quits the app under a person who is using the computer.
function presenceSetup(options: { away: () => number; awayRecheckMs?: number }) {
  const feed = new FakeUpdateFeed();
  const storage = new FakeUpdateStorage();
  const presence = { asked: 0, awaySeconds: () => { presence.asked += 1; return options.away(); } };
  const updates = new DesktopUpdates({
    currentVersion: "1.0.0",
    channel: "latest",
    installPolicy: "restart-when-idle",
    updater: feed,
    runningWork: new Work(),
    storage,
    askInstall: async () => "now",
    autoDownload: false,
    idleInstallDelayMs: 2,
    awayRecheckMs: options.awayRecheckMs ?? 2,
    presence,
  });
  updates.configure();
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
  return { feed, storage, updates, presence };
}
const installs = (feed: FakeUpdateFeed) => feed.calls.filter((c) => c === "install").length;
/** Waits, at most about 5 s, until the condition holds; the updater's own idle timers are real. */
async function until(condition: () => boolean, what: string): Promise<void> {
  for (let i = 0; i < 2_500 && !condition(); i += 1) {
    await new Promise((resolve) => setTimeout(resolve, 2)); // discipline-allow: test-fixed-sleep bounded poll of a condition the updater's real timers reach; no child process
  }
  assert.ok(condition(), "timed out waiting for " + what);
}

test("an automatic restart waits while the person uses the computer and goes ahead once they are away", async (t) => {
  let away = 0;
  const { feed, updates, presence } = presenceSetup({ away: () => away });
  t.after(() => updates.dispose());
  await updates.check();
  await updates.download();
  await until(() => presence.asked >= 3, "three presence checks");
  assert.equal(installs(feed), 0, "no quit while the person is at the computer");
  assert.equal(updates.getState().status, "downloaded");
  assert.equal(updates.getState().message, null);
  away = AUTO_RESTART_AWAY_SECONDS;
  await until(() => installs(feed) === 1, "the install once away");
  assert.deepEqual(feed.installRequests, [{ automatic: true }]);
});

test("an automatic install the handoff defers re-arms without an error", async (t) => {
  const { feed, storage, updates } = presenceSetup({ away: () => AUTO_RESTART_AWAY_SECONDS });
  t.after(() => updates.dispose());
  const answers: Array<"deferred" | undefined> = ["deferred"];
  feed.install = () => answers.shift();
  await updates.check();
  await updates.download();
  await until(() => installs(feed) === 2, "the retry after the deferred handoff");
  assert.equal(updates.getState().status, "relaunching");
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
  await until(() => installs(feed) === 1, "the deferred handoff");
  await until(() => storage.installTarget === null, "the record removed");
  assert.equal(updates.getState().message, null);
});

test("pausing installs stops an automatic restart that waits for the person to leave", async (t) => {
  let away = 0;
  const { feed, updates, presence } = presenceSetup({ away: () => away });
  t.after(() => updates.dispose());
  await updates.check();
  await updates.download();
  await until(() => presence.asked >= 1, "the first presence check");
  updates.setInstallPolicy("paused");
  const askedAtPause = presence.asked;
  away = AUTO_RESTART_AWAY_SECONDS;
  // A paused policy clears the idle timer, so nothing asks again and nothing installs.
  await new Promise((resolve) => setTimeout(resolve, 20)); // discipline-allow: test-fixed-sleep proves an absence: enough real time for several 2 ms rechecks to have run had any been armed
  assert.ok(presence.asked <= askedAtPause + 1);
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
