import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { lstat, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { it } from "node:test";
import { computeTreeManifestSha256, handoffPreparedUpdate } from "./applyVerifiedUpdate.ts";

it("rejects a prepared installer that differs from the verified download", async () => {
  const root = await mkdtemp(join(tmpdir(), "verified-handoff-"));
  try {
    const setup = join(root, "setup.exe");
    await writeFile(setup, "replacement");
    const stat = await lstat(setup);
    const digest = createHash("sha256").update("replacement").digest("hex");
    const manifest = await computeTreeManifestSha256(setup);
    let spawned = false;
    await assert.rejects(handoffPreparedUpdate({
      version: "2", downloadedFile: setup, method: "windows-installer", targetPath: root,
      targetDevIno: stat, stagedPath: setup, stagedDevIno: stat, stagingDir: "", backupPath: "",
      keepBackup: false, relaunchKind: "exec", relaunchPath: "app.exe", oldRelaunchPath: "app.exe", expectedSealSha256: digest,
      expectedTreeManifestSha256: manifest, preStaged: true, preparedAtMs: 0, releaseStagingClaim: () => {},
    }, {
      platform: "win32", downloadedFile: setup, updatesDir: root, processId: 1, isPackaged: true,
      execPath: "C:\\Users\\test\\AppData\\Local\\Programs\\GOAT 2\\GOAT 2.exe", env: { LOCALAPPDATA: "C:\\Users\\test\\AppData\\Local" }, expectedDownloadSha256: "a".repeat(64),
    }, {
      execFile: async () => ({ stdout: "", stderr: "" }),
      spawnDetached: async () => { spawned = true; throw new Error("unexpected helper spawn"); },
    }), (error: unknown) => (error as { textId?: string }).textId === "updateArtifactSwap");
    assert.equal(spawned, false);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});
it("accepts an upper-case verified digest and passes the data folder separately from the scrubbed environment", async () => {
  const root = await mkdtemp(join(tmpdir(), "verified-handoff-case-"));
  try {
    const setup = join(root, "setup.exe");
    await writeFile(setup, "installer");
    const stat = await lstat(setup);
    const digest = createHash("sha256").update("installer").digest("hex");
    const manifest = await computeTreeManifestSha256(setup);
    let spawned = false;
    const relaunchDataDir = "C:\\Custom Data [QA]";
    await assert.rejects(handoffPreparedUpdate({
      version: "2", downloadedFile: setup, method: "windows-installer", targetPath: root,
      targetDevIno: stat, stagedPath: setup, stagedDevIno: stat, stagingDir: "", backupPath: "",
      keepBackup: false, relaunchKind: "exec", relaunchPath: "app.exe", oldRelaunchPath: "app.exe", expectedSealSha256: digest,
      expectedTreeManifestSha256: manifest, preStaged: true, preparedAtMs: 0, releaseStagingClaim: () => {},
    }, {
      platform: "win32", downloadedFile: setup, updatesDir: root, processId: 1, isPackaged: true,
      execPath: "C:\\Users\\test\\AppData\\Local\\Programs\\GOAT 2\\GOAT 2.exe", relaunchDataDir,
      env: { LOCALAPPDATA: "C:\\Users\\test\\AppData\\Local", GOAT2_DATA_DIR: ".\\relative", GOAT2_HOST_PORT: "12345" },
      expectedDownloadSha256: digest.toUpperCase(),
    }, {
      execFile: async () => ({ stdout: "", stderr: "" }),
      spawnDetached: async (_file, args, env) => {
        assert.deepEqual(args.slice(-2), ["-RelaunchDataDir", relaunchDataDir]);
        assert.equal(env.GOAT2_DATA_DIR, undefined);
        assert.equal(env.GOAT2_HOST_PORT, undefined);
        spawned = true;
        throw new Error("helper spawn reached");
      },
    }), (error: unknown) => (error as { textId?: string }).textId !== "updateArtifactSwap");
    assert.equal(spawned, true, "an upper-case digest of the same file was treated as a different installer");
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});
