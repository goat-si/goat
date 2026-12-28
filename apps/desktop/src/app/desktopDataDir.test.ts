import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { prepareDesktopDataDir } from "./desktopDataDir.ts";
import { checkDataDir, type StartupElectron } from "./startupDiagnostics.ts";

test("a missing desktop data dir and the parents it creates are private on Unix", { skip: process.platform === "win32" }, () => {
  const root = mkdtempSync(join(tmpdir(), "goat2-desktop-data-"));
  try {
    const visible = join(root, "visible");
    chmodSync(root, 0o755);
    const data = join(visible, "above", "data");
    assert.equal(prepareDesktopDataDir(data), null);
    assert.equal(statSync(visible).mode & 0o777, 0o700);
    assert.equal(statSync(join(visible, "above")).mode & 0o777, 0o700);
    assert.equal(statSync(data).mode & 0o777, 0o700);
  } finally {
    chmodSync(root, 0o700);
    rmSync(root, { recursive: true, force: true });
  }
});

test("an existing desktop data dir keeps the read bits its owner chose", { skip: process.platform === "win32" }, () => {
  const root = mkdtempSync(join(tmpdir(), "goat2-desktop-data-"));
  try {
    chmodSync(root, 0o755);
    assert.equal(prepareDesktopDataDir(root), null);
    assert.equal(statSync(root).mode & 0o777, 0o755);
  } finally {
    chmodSync(root, 0o700);
    rmSync(root, { recursive: true, force: true });
  }
});

test("a data dir path that names a credential or hides a character is refused before anything is created", () => {
  const root = mkdtempSync(join(tmpdir(), "goat2-desktop-data-"));
  try {
    for (const segment of ["backup.keychain-db", "app-firebase-adminsdk-prod", "da\u202Eta"]) {
      const parent = join(root, segment);
      const problem = prepareDesktopDataDir(join(parent, "data"));
      assert.equal(problem?.kind, "refused", segment);
      assert.ok(!JSON.stringify(problem).includes(segment), "the problem names the refused path");
      assert.equal(existsSync(parent), false, segment);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a data dir that cannot be created is a problem that names the path, never a throw", () => {
  const root = mkdtempSync(join(tmpdir(), "goat2-desktop-data-"));
  try {
    const file = join(root, "file");
    writeFileSync(file, "not a folder");
    // The path is a file, and a file is above it.
    for (const dataDir of [file, join(file, "data")]) {
      const problem = prepareDesktopDataDir(dataDir);
      assert.equal(problem?.kind, "failed", dataDir);
      assert.equal(problem?.path, dataDir);
      assert.ok(problem?.code, dataDir);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("both problems start the startup error, and main.ts is never handed a refused path", async (t) => {
  t.mock.method(process.stderr, "write", () => true);
  const root = mkdtempSync(join(tmpdir(), "goat2-desktop-data-"));
  try {
    const file = join(root, "file");
    writeFileSync(file, "not a folder");
    const refused = join(root, "backup.keychain-db", "data");
    for (const [configured, kind] of [[refused, "refused"], [join(file, "data"), "failed"]] as const) {
      const shown: Array<{ detail?: string }> = [];
      let exited: (code: number) => void = () => undefined;
      const exit = new Promise<number>((resolve) => void (exited = resolve));
      const electron: StartupElectron = {
        app: { exit: (code) => exited(code ?? 0), whenReady: async () => undefined },
        dialog: { showMessageBoxSync: ((options: { detail?: string }) => (shown.push(options), 0)) as StartupElectron["dialog"]["showMessageBoxSync"] },
        clipboard: { writeText: async () => undefined },
      };
      const checked = checkDataDir(configured, electron, "GOAT 2");
      assert.equal(checked.problem?.kind, kind);
      if (kind === "refused") {
        assert.notEqual(checked.dataDir, configured);
        assert.throws(() => mkdirSync(checked.dataDir, { recursive: true }), "main.ts could write to " + checked.dataDir);
      } else assert.equal(checked.dataDir, configured);
      assert.equal(await exit, 78);
      assert.equal(shown.length, 1);
      assert.equal(shown[0]!.detail!.includes(configured), kind !== "refused");
      assert.equal(existsSync(configured), false);
    }
    assert.equal(existsSync(join(root, "backup.keychain-db")), false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
