import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { mkdir, mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import {
  createFileUpdateStorage,
  DESKTOP_UPDATE_CHANNEL_FILE,
  DESKTOP_UPDATE_INSTALL_POLICY_FILE,
  PENDING_DESKTOP_UPDATE_FILE,
  readSavedChannelSync,
  readSavedInstallPolicySync,
} from "./FileUpdateStorage.ts";
import { DESKTOP_UPDATE_INSTALL_RECORD_FILE } from "./updateInstallRecord.ts";

const tempDirs: string[] = [];

async function makeTempDir(): Promise<string> {
  const dir = await mkdtemp(join(tmpdir(), "goat2-file-update-storage-"));
  tempDirs.push(dir);
  return dir;
}

afterEach(async () => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop();
    if (dir !== undefined) await rm(dir, { recursive: true, force: true });
  }
});

describe("FileUpdateStorage", () => {
  it("persists, reads, and clears pending updates atomically and creates nested directories", async () => {
    const root = await makeTempDir();
    const dir = join(root, "nested", "updates");
    const storage = createFileUpdateStorage(dir, "1.0.0");

    assert.equal(await storage.readPendingUpdate(), null);

    const pending = {
      version: "1.2.0",
      channel: "latest" as const,
      downloadedAt: "2026-12-01T12:00:00.000Z",
    };
    await storage.writePendingUpdate(pending);

    assert.deepEqual(await storage.readPendingUpdate(), pending);
    const entries = await readdir(dir);
    assert.deepEqual(entries, [PENDING_DESKTOP_UPDATE_FILE]);
    const raw = JSON.parse(await readFile(join(dir, PENDING_DESKTOP_UPDATE_FILE), "utf8")) as unknown;
    assert.deepEqual(raw, pending);

    await storage.writePendingUpdate(null);
    assert.equal(await storage.readPendingUpdate(), null);
    assert.equal(existsSync(join(dir, PENDING_DESKTOP_UPDATE_FILE)), false);
  });

  it("cleans up corrupt JSON and schema-invalid pending update records", async () => {
    const dir = await makeTempDir();
    const pendingPath = join(dir, PENDING_DESKTOP_UPDATE_FILE);
    const storage = createFileUpdateStorage(dir, "1.0.0");

    // Corrupt JSON
    await writeFile(pendingPath, "{not valid json", "utf8");
    assert.equal(await storage.readPendingUpdate(), null);
    assert.equal(existsSync(pendingPath), false);

    // Invalid channel
    await writeFile(
      pendingPath,
      JSON.stringify({ version: "1.2.0", channel: "beta", downloadedAt: "2026-12-01T00:00:00Z" }),
      "utf8",
    );
    assert.equal(await storage.readPendingUpdate(), null);
    assert.equal(existsSync(pendingPath), false);

    // Empty version / downloadedAt / array payload
    for (const invalid of [
      { version: "   ", channel: "latest", downloadedAt: "2026-12-01T00:00:00Z" },
      { version: "1.2.0", channel: "nightly", downloadedAt: "" },
      ["1.2.0", "latest"],
      null,
    ]) {
      await writeFile(pendingPath, JSON.stringify(invalid), "utf8");
      assert.equal(await storage.readPendingUpdate(), null);
      assert.equal(existsSync(pendingPath), false);
    }
  });

  it("rethrows unexpected IO errors when reading pending update (e.g., EISDIR)", async () => {
    const dir = await makeTempDir();
    await mkdir(join(dir, PENDING_DESKTOP_UPDATE_FILE), { recursive: true });
    const storage = createFileUpdateStorage(dir, "1.0.0");

    await assert.rejects(
      () => storage.readPendingUpdate(),
      (error: NodeJS.ErrnoException) => error.code === "EISDIR",
    );
  });

  it("rejects writing invalid pending update records", async () => {
    const dir = await makeTempDir();
    const storage = createFileUpdateStorage(dir, "1.0.0");

    await assert.rejects(
      () => storage.writePendingUpdate({ version: "", channel: "latest", downloadedAt: "2026-12-01T00:00:00Z" }),
      /Invalid pending desktop update record/,
    );
  });

  it("verifies downloadedFileExists for regular files and rejects missing, empty, or directory paths", async () => {
    const dir = await makeTempDir();
    const storage = createFileUpdateStorage(dir, "1.0.0");
    const filePath = join(dir, "update.zip");
    const subDir = join(dir, "folder");
    await writeFile(filePath, "zip-bytes", "utf8");
    await mkdir(subDir);

    assert.equal(await storage.downloadedFileExists(filePath), true);
    assert.equal(await storage.downloadedFileExists(subDir), false);
    assert.equal(await storage.downloadedFileExists(join(dir, "missing.zip")), false);
    assert.equal(await storage.downloadedFileExists(""), false);
    assert.equal(await storage.downloadedFileExists("   "), false);
  });

  it("integrates install record persistence and not-applied detection", async () => {
    const root = await makeTempDir();
    const dir = join(root, "fresh-dir");
    const storageV1 = createFileUpdateStorage(dir, "1.0.0");

    assert.equal(await storageV1.readNotAppliedInstallVersion(), null);
    await storageV1.writeInstallRecord("1.1.0");
    assert.equal(existsSync(join(dir, DESKTOP_UPDATE_INSTALL_RECORD_FILE)), true);

    // Same app version still running -> reports not-applied target version.
    assert.equal(await storageV1.readNotAppliedInstallVersion(), "1.1.0");

    // Upgraded app version -> clears record and returns null.
    const storageV2 = createFileUpdateStorage(dir, "1.1.0");
    assert.equal(await storageV2.readNotAppliedInstallVersion(), null);
    assert.equal(existsSync(join(dir, DESKTOP_UPDATE_INSTALL_RECORD_FILE)), false);

    await storageV2.writeInstallRecord("1.2.0");
    await storageV2.removeInstallRecord();
    assert.equal(existsSync(join(dir, DESKTOP_UPDATE_INSTALL_RECORD_FILE)), false);
  });

  it("persists, validates, and cleans up saved channel preferences", async () => {
    const dir = await makeTempDir();
    const storage = createFileUpdateStorage(dir, "1.0.0");

    assert.equal(await storage.readSavedChannel(), null);
    assert.equal(readSavedChannelSync(dir), null);
    await storage.writeSavedChannel("nightly");
    assert.equal(await storage.readSavedChannel(), "nightly");
    assert.equal(readSavedChannelSync(dir), "nightly");

    await writeFile(join(dir, DESKTOP_UPDATE_CHANNEL_FILE), JSON.stringify({ channel: "invalid" }), "utf8");
    assert.equal(await storage.readSavedChannel(), null);
    assert.equal(existsSync(join(dir, DESKTOP_UPDATE_CHANNEL_FILE)), false);

    await writeFile(join(dir, DESKTOP_UPDATE_CHANNEL_FILE), "{corrupt", "utf8");
    assert.equal(await storage.readSavedChannel(), null);
  });

  it("persists, validates, and cleans up saved install policy preferences", async () => {
    const dir = await makeTempDir();
    const storage = createFileUpdateStorage(dir, "1.0.0");

    assert.equal(await storage.readSavedInstallPolicy(), null);
    assert.equal(readSavedInstallPolicySync(dir), null);

    await storage.writeSavedInstallPolicy("install-on-quit");
    assert.equal(await storage.readSavedInstallPolicy(), "install-on-quit");
    assert.equal(readSavedInstallPolicySync(dir), "install-on-quit");

    await storage.writeSavedInstallPolicy("paused");
    assert.equal(await storage.readSavedInstallPolicy(), "paused");
    assert.equal(readSavedInstallPolicySync(dir), "paused");

    await writeFile(
      join(dir, DESKTOP_UPDATE_INSTALL_POLICY_FILE),
      JSON.stringify({ installPolicy: "never" }),
      "utf8",
    );
    assert.equal(await storage.readSavedInstallPolicy(), null);
    assert.equal(existsSync(join(dir, DESKTOP_UPDATE_INSTALL_POLICY_FILE)), false);

    await writeFile(join(dir, DESKTOP_UPDATE_INSTALL_POLICY_FILE), "{corrupt", "utf8");
    assert.equal(await storage.readSavedInstallPolicy(), null);
  });
});
