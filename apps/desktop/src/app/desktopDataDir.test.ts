import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdtempSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { prepareDesktopDataDir } from "./desktopDataDir.ts";

test("a missing desktop data dir and the parents it creates are private on Unix", { skip: process.platform === "win32" }, () => {
  const root = mkdtempSync(join(tmpdir(), "goat2-desktop-data-"));
  try {
    const visible = join(root, "visible");
    chmodSync(root, 0o755);
    const data = join(visible, "above", "data");
    prepareDesktopDataDir(data);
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
    prepareDesktopDataDir(root);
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
      assert.throws(() => prepareDesktopDataDir(join(parent, "data")), /credential or invisible Unicode control/u, segment);
      assert.equal(existsSync(parent), false, segment);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
