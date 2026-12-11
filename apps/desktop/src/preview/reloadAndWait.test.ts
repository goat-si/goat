import { strict as assert } from "node:assert";
import { EventEmitter } from "node:events";
import { test } from "node:test";
import { reloadAndWait } from "./loadUrlAllowingRedirects.ts";

// A guest stand-in: reload() / reloadIgnoringCache() record which one ran; the test emits the guest's events.
function fakeGuest() {
  const events = new EventEmitter();
  const calls: string[] = [];
  const wc = Object.assign(events, {
    reload: () => void calls.push("reload"),
    reloadIgnoringCache: () => void calls.push("reloadIgnoringCache"),
  });
  return { wc: wc as unknown as Electron.WebContents, events, calls };
}

test("reloadAndWait reloads the guest itself and answers on the reload's commit", async () => {
  const guest = fakeGuest();
  let settled = false;
  const done = reloadAndWait(guest.wc, false, 6_000, () => 1_000).then(() => (settled = true));
  assert.deepEqual(guest.calls, ["reload"]);
  for (let turn = 0; turn < 5; turn += 1) await Promise.resolve();
  assert.equal(settled, false, "waits for the commit");
  guest.events.emit("did-navigate", {}, "https://app.example/", 200);
  await done;
  assert.equal(guest.events.listenerCount("did-navigate"), 0, "its listeners come off");

  const hard = fakeGuest();
  const hardDone = reloadAndWait(hard.wc, true, 6_000, () => 1_000);
  assert.deepEqual(hard.calls, ["reloadIgnoringCache"]);
  hard.events.emit("did-fail-load", {}, -105, "name not resolved", "https://app.example/", true);
  await hardDone;
});

test("reloadAndWait rejects when the guest is destroyed or the reload never commits", async () => {
  const gone = fakeGuest();
  const goneDone = reloadAndWait(gone.wc, false, 6_000, () => 1_000);
  gone.events.emit("did-fail-load", {}, -3, "aborted", "https://app.example/", true); // ERR_ABORTED is not an answer
  gone.events.emit("destroyed");
  await assert.rejects(goneDone, /destroyed/);

  const slow = fakeGuest();
  // The clock says 60 ms are left: the wait gives up after them when no commit came.
  await assert.rejects(reloadAndWait(slow.wc, false, 1_060, () => 1_000), /did not commit/);
});
