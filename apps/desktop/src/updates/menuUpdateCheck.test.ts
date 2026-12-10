// P1-04.3 item 1 (GOAT 1 #3989): the app menu's "Check for Updates…" ran a check and showed nothing; the result was only
// visible on Settings › About. GOAT 1 answered every menu check with a native dialog
// (apps/desktop/src/window/DesktopApplicationMenu.ts:68-162 @ 916b5ccc1b2).
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { initialState, type DesktopUpdateState } from "./updateMachine.ts";
import { checkForUpdatesFromMenu, type MenuUpdateCheckDeps } from "./menuUpdateCheck.ts";

type Box = { title?: string; message: string; detail?: string; buttons?: string[] };

function harness(state: Partial<DesktopUpdateState>, opts: { checked?: boolean; responses?: number[]; install?: Partial<DesktopUpdateState> & { accepted?: boolean; completed?: boolean } } = {}) {
  const boxes: Box[] = [];
  const calls: string[] = [];
  const responses = [...(opts.responses ?? [])];
  const current: DesktopUpdateState = { ...initialState("1.2.3", "latest"), ...state };
  const deps: MenuUpdateCheckDeps = {
    displayName: "GOAT 2",
    updates: {
      check: async () => { calls.push("check"); return { checked: opts.checked ?? true, state: current }; },
      download: async () => { calls.push("download"); return { accepted: true, completed: true, state: current }; },
      install: async () => {
        calls.push("install");
        const { accepted = true, completed = true, ...rest } = opts.install ?? {};
        return { accepted, completed, state: { ...current, ...rest } };
      },
    },
    showMessageBox: async (options) => { boxes.push(options as Box); return { response: responses.shift() ?? 0 }; },
  };
  return { deps, boxes, calls };
}

test("a menu check that finds nothing newer says so", async () => {
  const h = harness({ status: "up-to-date" });
  await checkForUpdatesFromMenu(h.deps);
  assert.deepEqual(h.calls, ["check"]);
  assert.equal(h.boxes.length, 1);
  assert.equal(h.boxes[0]?.title, "You're up to date!");
  assert.equal(h.boxes[0]?.message, "GOAT 2 1.2.3 is currently the newest version available.");
});

test("a menu check that finds an update offers Download and downloads on yes", async () => {
  const h = harness({ status: "available", availableVersion: "1.3.0" }, { responses: [0] });
  await checkForUpdatesFromMenu(h.deps);
  assert.equal(h.boxes[0]?.title, "Update available");
  assert.equal(h.boxes[0]?.message, "GOAT 2 1.3.0 is available.");
  assert.deepEqual(h.boxes[0]?.buttons, ["Download", "Later"]);
  assert.deepEqual(h.calls, ["check", "download"]);
});

test("Later leaves an available update alone", async () => {
  const h = harness({ status: "available", availableVersion: "1.3.0" }, { responses: [1] });
  await checkForUpdatesFromMenu(h.deps);
  assert.deepEqual(h.calls, ["check"]);
});

test("a downloaded update offers Restart and reports a failed install", async () => {
  const h = harness(
    { status: "downloaded", downloadedVersion: "1.3.0", availableVersion: "1.3.0" },
    { responses: [0, 0], install: { completed: false, errorContext: "install", message: "EACCES: permission denied" } },
  );
  await checkForUpdatesFromMenu(h.deps);
  assert.equal(h.boxes[0]?.title, "Update ready");
  assert.deepEqual(h.boxes[0]?.buttons, ["Restart", "Later"]);
  assert.deepEqual(h.calls, ["check", "install"]);
  assert.equal(h.boxes[1]?.title, "Update installation failed");
  assert.equal(h.boxes[1]?.detail, "EACCES: permission denied");
});

test("a download already running is reported", async () => {
  const h = harness({ status: "downloading", availableVersion: "1.3.0" });
  await checkForUpdatesFromMenu(h.deps);
  assert.equal(h.boxes[0]?.title, "Update downloading");
  assert.equal(h.boxes[0]?.message, "GOAT 2 1.3.0 is already downloading.");
});

test("a failed check shows its error", async () => {
  const h = harness({ status: "error", errorContext: "check", message: "Could not check for updates: offline" });
  await checkForUpdatesFromMenu(h.deps);
  assert.equal(h.boxes[0]?.title, "Update check failed");
  assert.equal(h.boxes[0]?.detail, "Could not check for updates: offline");
});

test("updates that are off say why instead of staying silent", async () => {
  const h = harness({ status: "disabled", enabled: false, message: "This build has no update feed." }, { checked: false });
  await checkForUpdatesFromMenu(h.deps);
  assert.equal(h.boxes[0]?.title, "Updates unavailable");
  assert.equal(h.boxes[0]?.detail, "This build has no update feed.");
});

test("a check refused because another update action runs says so", async () => {
  const h = harness({ status: "checking" }, { checked: false });
  await checkForUpdatesFromMenu(h.deps);
  assert.equal(h.boxes[0]?.title, "Checking for updates");
});

test("a translocated macOS app surfaces its actionable installation notice on Check for Updates without downloading", async () => {
  const notice =
    "GOAT can't update itself while it runs from where it was downloaded. Move GOAT to Applications and reopen it. Servers this app connects to, including this Mac's SSH runtime, still update on their own.";
  const avail = harness(
    { status: "available", availableVersion: "1.3.0", installationNotice: notice },
    { responses: [0] },
  );
  await checkForUpdatesFromMenu(avail.deps);
  assert.deepEqual(avail.calls, ["check"]);
  assert.equal(avail.boxes.length, 1);
  assert.equal(avail.boxes[0]?.title, "Update available");
  assert.match(avail.boxes[0]?.detail ?? "", /Move GOAT to Applications/i);
  assert.deepEqual(avail.boxes[0]?.buttons, ["OK"]);

  const upToDate = harness({ status: "up-to-date", installationNotice: notice });
  await checkForUpdatesFromMenu(upToDate.deps);
  assert.deepEqual(upToDate.calls, ["check"]);
  assert.match(upToDate.boxes[0]?.detail ?? "", /Move GOAT to Applications/i);

  // Non-English localized notice still resolves as download-blocked and never offers Download.
  const koNotice = "GOAT가 다운로드한 위치에서 실행 중이라 자체 업데이트를 할 수 없어요.";
  const koHarness = harness({ status: "available", availableVersion: "1.3.0", installationNotice: koNotice }, { responses: [0] });
  await checkForUpdatesFromMenu({
    ...koHarness.deps,
    translate: ((id: string) => (id === "updateInstallTranslocated" ? koNotice : id)) as NonNullable<MenuUpdateCheckDeps["translate"]>,
  });
  assert.deepEqual(koHarness.calls, ["check"]);
  assert.deepEqual(koHarness.boxes[0]?.buttons, ["ok"]);
});
