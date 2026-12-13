import assert from "node:assert/strict";
import { mkdtemp, readdir, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { sweepStaleTempFiles, sweepUpdateStateTempFiles, writeFileAtomic } from "./writeFileAtomic.ts";

const tempDirs: string[] = [];

async function makeTempDir(): Promise<string> {
  const dir = await mkdtemp(join(tmpdir(), "goat-write-atomic-"));
  tempDirs.push(dir);
  return dir;
}

afterEach(async () => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop();
    if (dir !== undefined) {
      await rm(dir, { recursive: true, force: true });
    }
  }
});

describe("writeFileAtomic", () => {
  it("enforces strict durability order: mkdir -> open(wx) -> writeFile -> sync -> close -> rename -> dirSync", async () => {
    const dir = await makeTempDir();
    const target = join(dir, "pending-desktop-update.json");
    const events: string[] = [];

    await writeFileAtomic(target, '{"ok":true}\n', {
      platform: "linux",
      fsOps: {
        mkdir: async () => {
          events.push("mkdir");
          return undefined;
        },
        openFile: async (_path, flags, mode) => {
          events.push(`openFile:${flags}:${mode.toString(8)}`);
          return {
            writeFile: async () => {
              events.push("file.writeFile");
            },
            sync: async () => {
              events.push("file.sync");
            },
            close: async () => {
              events.push("file.close");
            },
          };
        },
        rename: async () => {
          events.push("rename");
        },
        openDir: async () => {
          events.push("openDir");
          return {
            sync: async () => {
              events.push("dir.sync");
            },
            close: async () => {
              events.push("dir.close");
            },
          };
        },
      },
    });

    assert.deepEqual(events, [
      "mkdir",
      "openFile:wx:600",
      "file.writeFile",
      "file.sync",
      "file.close",
      "rename",
      "openDir",
      "dir.sync",
      "dir.close",
    ]);
  });

  it("closes handle before removing temp on sync failure and keeps existing target intact", async () => {
    const dir = await makeTempDir();
    const target = join(dir, "state.json");
    await writeFile(target, "original", "utf8");
    const events: string[] = [];

    await assert.rejects(
      () =>
        writeFileAtomic(target, "replacement", {
          platform: "win32",
          fsOps: {
            openFile: async () => ({
              writeFile: async () => {
                events.push("file.writeFile");
              },
              sync: async () => {
                events.push("file.sync:throw");
                throw new Error("disk full");
              },
              close: async () => {
                events.push("file.close");
              },
            }),
            rm: async () => {
              events.push("rm:temp");
            },
          },
        }),
      /disk full/,
    );

    assert.deepEqual(events, ["file.writeFile", "file.sync:throw", "file.close", "rm:temp"]);
    assert.equal(await readFile(target, "utf8"), "original");
  });

  it("skips directory fsync on win32 and writes real files durably without leftover temps", async () => {
    const dir = await makeTempDir();
    const target = join(dir, "channel.json");
    let openedDir = false;

    await writeFileAtomic(target, '{"channel":"nightly"}\n', {
      platform: "win32",
      fsOps: {
        openDir: async () => {
          openedDir = true;
          throw new Error("must not open directory on win32");
        },
      },
    });

    assert.equal(openedDir, false);
    assert.equal(await readFile(target, "utf8"), '{"channel":"nightly"}\n');
    assert.deepEqual(await readdir(dir), ["channel.json"]);
  });

  it("sweeps dead-PID crash-torn temp files while preserving live-PID temps, target, and symlinks", async () => {
    const dir = await makeTempDir();
    const target = join(dir, "pending-desktop-update.json");
    const stale = join(dir, ".pending-desktop-update.json.99999991.deadbeef.tmp");
    const active = join(dir, `.pending-desktop-update.json.${process.pid}.cafebabe.tmp`);
    const link = join(dir, ".pending-desktop-update.json.99999992.symlink.tmp");

    await writeFile(target, '{"ok":true}', "utf8");
    await writeFile(stale, "torn", "utf8");
    await writeFile(active, "inflight", "utf8");
    if (process.platform !== "win32") {
      await symlink(target, link);
    }

    const removed = await sweepStaleTempFiles(dir, "pending-desktop-update.json", {
      isPidAlive: (pid) => pid === process.pid,
    });

    assert.equal(removed, 1);
    const remaining = await readdir(dir);
    assert.ok(remaining.includes("pending-desktop-update.json"));
    assert.ok(remaining.includes(`.pending-desktop-update.json.${process.pid}.cafebabe.tmp`));
    assert.ok(!remaining.includes(".pending-desktop-update.json.99999991.deadbeef.tmp"));
    if (process.platform !== "win32") {
      assert.ok(remaining.includes(".pending-desktop-update.json.99999992.symlink.tmp"));
    }

    const multiStale = join(dir, ".desktop-update-channel.json.99999995.abcd.tmp");
    await writeFile(multiStale, "torn-2", "utf8");
    const swept = await sweepUpdateStateTempFiles(dir, ["desktop-update-channel.json"]);
    assert.equal(swept, 1);
    assert.ok(!(await readdir(dir)).includes(".desktop-update-channel.json.99999995.abcd.tmp"));
  });
});
