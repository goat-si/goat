import assert from "node:assert/strict";
import { chmod, link, lstat, mkdtemp, readFile, realpath, rm, stat, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { createChromiumSandboxMonitor, handleChromiumSandboxStatus, readChromeSandboxHelper, type HelperFs } from "./chromiumSandbox.ts";
import type { ChromeSandboxHelper } from "./linuxSandboxProbe.ts";

const dirs: string[] = [];
afterEach(async () => {
  for (const dir of dirs.splice(0)) await rm(dir, { recursive: true, force: true });
});

const scratch = async (): Promise<string> => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-sandbox-"));
  dirs.push(dir);
  return dir;
};

const launch = (dir: string, over: { noSandbox: boolean; helper: ChromeSandboxHelper; version: string }) => {
  const lines: string[] = [];
  let helper = over.helper;
  const monitor = createChromiumSandboxMonitor({
    noSandboxSwitch: over.noSandbox,
    helperPath: join(dir, "app", "chrome-sandbox"),
    stateFile: join(dir, "chromium-sandbox.json"),
    appVersion: over.version,
    readHelper: async () => helper,
    log: (line) => lines.push(line),
  });
  return { monitor, lines, setHelper: (next: ChromeSandboxHelper) => { helper = next; } };
};

describe("Chromium sandbox monitor", () => {
  it("notices a helper that an in-place update replaced, on every start until it is set up again", async () => {
    const dir = await scratch();
    const before = launch(dir, { noSandbox: false, helper: "ready", version: "2.0.0" });
    await before.monitor.start();
    assert.equal((await before.monitor.status()).sandboxed, true);

    for (const run of ["first start after the update", "second start"]) {
      const after = launch(dir, { noSandbox: true, helper: "not_set_up", version: "2.0.1" });
      await after.monitor.start();
      const status = await after.monitor.status();
      assert.equal(status.sandboxed, false, run);
      assert.equal(status.lostInUpdate, true, run);
      assert.match(status.fixCommand ?? "", /^sudo chown root:root /u, run);
      assert.equal(after.lines.length, 1, run);
      assert.match(after.lines[0] ?? "", /running without the Chromium sandbox/u, run);
    }
  });

  it("sees the helper being set up while the app runs, and remembers it for the next update", async () => {
    const dir = await scratch();
    const app = launch(dir, { noSandbox: true, helper: "not_set_up", version: "2.0.1" });
    await app.monitor.start();
    app.setHelper("ready");
    const status = await app.monitor.status();
    assert.deepEqual(status, { sandboxed: false, helper: "ready", lostInUpdate: false, fixCommand: null });

    const updated = launch(dir, { noSandbox: true, helper: "not_set_up", version: "2.0.2" });
    await updated.monitor.start();
    assert.equal((await updated.monitor.status()).lostInUpdate, true);
  });

  it("keeps the answer about external pages across starts and forgets it once a sandbox was on", async () => {
    const dir = await scratch();
    const first = launch(dir, { noSandbox: true, helper: "not_set_up", version: "2.0.1" });
    assert.equal(await first.monitor.externalPagesAllowed(), false);
    await first.monitor.allowExternalPages();
    assert.equal(await first.monitor.externalPagesAllowed(), true);

    const second = launch(dir, { noSandbox: true, helper: "not_set_up", version: "2.0.1" });
    assert.equal(await second.monitor.externalPagesAllowed(), true);

    const sandboxed = launch(dir, { noSandbox: false, helper: "ready", version: "2.0.1" });
    await sandboxed.monitor.start();

    const lost = launch(dir, { noSandbox: true, helper: "not_set_up", version: "2.0.2" });
    assert.equal(await lost.monitor.externalPagesAllowed(), false);
  });

  it("asks again when the state file is damaged", async () => {
    const dir = await scratch();
    for (const content of ["{", "[]", '{"externalPagesAllowed":"yes","helperReadyIn":7}']) {
      await writeFile(join(dir, "chromium-sandbox.json"), content);
      const app = launch(dir, { noSandbox: true, helper: "not_set_up", version: "2.0.1" });
      assert.equal(await app.monitor.externalPagesAllowed(), false, content);
      assert.equal((await app.monitor.status()).lostInUpdate, false, content);
    }
  });

  it("holds an answer for this run and logs when it cannot be saved", async () => {
    const dir = await scratch();
    await writeFile(join(dir, "blocked"), "");
    const lines: string[] = [];
    const monitor = createChromiumSandboxMonitor({
      noSandboxSwitch: true, helperPath: join(dir, "chrome-sandbox"), stateFile: join(dir, "blocked", "state.json"),
      appVersion: "2.0.1", readHelper: async () => "not_set_up", log: (line) => lines.push(line),
    });
    await monitor.allowExternalPages();
    assert.equal(await monitor.externalPagesAllowed(), true);
    assert.ok(lines.some((line) => /could not save/u.test(line)));
  });

  it("writes only the two facts it needs", async () => {
    const dir = await scratch();
    const app = launch(dir, { noSandbox: true, helper: "ready", version: "2.0.1" });
    await app.monitor.start();
    await app.monitor.allowExternalPages();
    assert.deepEqual(JSON.parse(await readFile(join(dir, "chromium-sandbox.json"), "utf8")), {
      helperReadyIn: "2.0.1", externalPagesAllowed: true,
    });
  });
});

describe("Chromium sandbox status for Settings", () => {
  it("answers only the app's own page, and null where there is nothing to report", async () => {
    const dir = await scratch();
    const { monitor } = launch(dir, { noSandbox: true, helper: "not_set_up", version: "2.0.1" });
    assert.equal((await handleChromiumSandboxStatus("app", (event) => event === "app", monitor))?.sandboxed, false);
    assert.equal(await handleChromiumSandboxStatus("guest", (event) => event === "app", monitor), null);
    assert.equal(await handleChromiumSandboxStatus("app", () => true, null), null);
  });
});

describe("chrome-sandbox helper file", () => {
  it("needs a root owner and mode 4755, like the launcher's own check", async () => {
    const dir = await scratch();
    const helper = join(dir, "chrome-sandbox");
    assert.equal(await readChromeSandboxHelper(helper), "missing");
    await writeFile(helper, "");
    await chmod(helper, 0o755);
    const realFsWithSuidMount: HelperFs = {
      stat, lstat, realpath,
      mountinfo: async () => "22 1 254:0 / / rw,relatime - ext4 /dev/vda rw",
    };
    assert.equal(await readChromeSandboxHelper(helper, realFsWithSuidMount), "not_set_up");
    const withFacts = (uid: number, mode: number, mountOptions = "rw,relatime"): HelperFs => {
      const stat = async () => ({ uid, mode, nlink: 1, isFile: () => true });
      return { stat, lstat: stat, realpath: async (path) => path, mountinfo: async () => "22 1 254:0 / / " + mountOptions + " - ext4 /dev/vda rw" };
    };
    assert.equal(await readChromeSandboxHelper(helper, withFacts(0, 0o104755)), "ready");
    assert.equal(await readChromeSandboxHelper(helper, withFacts(1000, 0o104755)), "not_set_up");
    assert.equal(await readChromeSandboxHelper(helper, withFacts(0, 0o100755)), "not_set_up");
    assert.equal(await readChromeSandboxHelper(helper, withFacts(0, 0o106755)), "not_set_up");
    assert.equal(await readChromeSandboxHelper(helper, withFacts(0, 0o104755, "rw,nosuid")), "blocked");
    assert.equal(await readChromeSandboxHelper(helper, withFacts(1000, 0o100755, "rw,nosuid")), "blocked");
  });

  it("never offers root a link or a path a terminal could misread", async () => {
    const dir = await scratch();
    const target = join(dir, "target");
    await writeFile(target, "");
    await symlink(target, join(dir, "symlink"));
    await link(target, join(dir, "hard link"));
    await writeFile(join(dir, "two\nlines"), "");
    for (const name of ["symlink", "hard link", "two\nlines"]) {
      assert.equal(await readChromeSandboxHelper(join(dir, name)), "missing", name);
    }
  });
});
