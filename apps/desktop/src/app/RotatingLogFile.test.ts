import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  statSync,
  writeFileSync,
  writeSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { enforceCap, RotatingLogFile, trimToNewest } from "./RotatingLogFile.ts";

const tempDir = () => mkdtempSync(join(tmpdir(), "goat2-rotating-log-"));

describe("RotatingLogFile (v1 makeRotatingLogFileWriter)", () => {
  it("startup prunes only canonical rotation suffixes", () => {
    const directory = tempDir();
    const filePath = join(directory, "server-child.log");
    const retained = ["1", "3", "04", "4.0", "4e0", "0x4", "+4", "notes"];
    for (const suffix of [...retained, "4", "50"]) writeFileSync(`${filePath}.${suffix}`, suffix);
    new RotatingLogFile(filePath, { maxFiles: 3 });
    assert.deepEqual(readdirSync(directory).sort(), retained.map((suffix) => `server-child.log.${suffix}`).sort());
  });

  it("rotates past the cap, newest backup first, and drops the oldest", () => {
    const directory = tempDir();
    const filePath = join(directory, "host.log");
    const log = new RotatingLogFile(filePath, { maxBytes: 10, maxFiles: 2 });
    for (const line of ["aaaaaaaa\n", "bbbbbbbb\n", "cccccccc\n", "dddddddd\n"]) log.writeBytes(Buffer.from(line));
    assert.equal(readFileSync(filePath, "utf8"), "dddddddd\n");
    assert.equal(readFileSync(`${filePath}.1`, "utf8"), "cccccccc\n");
    assert.equal(readFileSync(`${filePath}.2`, "utf8"), "bbbbbbbb\n");
    assert.deepEqual(readdirSync(directory).sort(), ["host.log", "host.log.1", "host.log.2"]);
  });

  it("keeps the whole log within maxBytes * (maxFiles + 1) however much is written, piped or written", async () => {
    const directory = tempDir();
    const filePath = join(directory, "desktop.log");
    writeFileSync(filePath, "x".repeat(900)); // a big log left by an earlier run counts too
    const log = new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 3 });
    for (let i = 0; i < 500; i++) log.write(`line ${i} ${"y".repeat(40)}\n`);
    await new Promise<void>((resolve) => log.end(resolve));
    const total = readdirSync(directory).reduce((sum, entry) => sum + statSync(join(directory, entry)).size, 0);
    assert.ok(total <= 1000 * 4, `logs hold ${total} bytes`);
    assert.match(readFileSync(filePath, "utf8"), /line 499 /);
  });

+  it("an existing log over the cap, live or rotated, is trimmed to its newest bytes at startup", () => {
    const directory = tempDir();
    const filePath = join(directory, "host.log");
    writeFileSync(filePath, "o".repeat(4000) + "NEWEST-LIVE");
    writeFileSync(`${filePath}.1`, "o".repeat(3000) + "NEWEST-BACKUP");
    new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 2 });
    assert.ok(statSync(filePath).size <= 1000);
    assert.ok(statSync(`${filePath}.1`).size <= 1000);
    assert.match(readFileSync(filePath, "utf8"), /NEWEST-LIVE$/);
    assert.match(readFileSync(`${filePath}.1`, "utf8"), /NEWEST-BACKUP$/);
  });

  it("a single write larger than the cap keeps only its newest bytes", () => {
    const directory = tempDir();
    const filePath = join(directory, "host.log");
    const log = new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 1 });
    log.writeBytes(Buffer.from("z".repeat(5000) + "TAIL"));
    const total = readdirSync(directory).reduce((sum, entry) => sum + statSync(join(directory, entry)).size, 0);
    assert.ok(total <= 2000, `logs hold ${total} bytes`);
    assert.ok(statSync(filePath).size <= 1000);
    assert.match(readFileSync(filePath, "utf8"), /TAIL$/);
  });

  it("when rotation fails, the live file stops growing at the cap instead of growing without bound", () => {
    const directory = tempDir();
    const filePath = join(directory, "desktop.log");
    // A non-empty directory where the rotated copy goes: removing and renaming onto it both fail.
    mkdirSync(`${filePath}.1`);
    writeFileSync(join(`${filePath}.1`, "keep"), "x");
    const log = new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 1 });
    for (let i = 0; i < 200; i++) log.writeBytes(Buffer.from(`line ${i} ${"y".repeat(40)}\n`));
    assert.ok(statSync(filePath).size <= 1000, `live log is ${statSync(filePath).size} bytes`);
  });

  it("a backup that cannot be pruned at startup does not stop the app, and logging still works", () => {
    const directory = tempDir();
    const filePath = join(directory, "desktop.log");
    mkdirSync(`${filePath}.5`);
    writeFileSync(join(`${filePath}.5`, "keep"), "x");
    let log: RotatingLogFile | undefined;
    assert.doesNotThrow(() => {
      log = new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 1 });
    });
    log?.writeBytes(Buffer.from("still logging\n"));
    assert.equal(readFileSync(filePath, "utf8"), "still logging\n");
  });

+  it("when an oversized log cannot be trimmed it is removed, so the cap still holds and no temp file is left", () => {
    const directory = tempDir();
    const filePath = join(directory, "host.log");
    writeFileSync(filePath, "o".repeat(5000));
    writeFileSync(`${filePath}.1`, "p".repeat(5000));
    // Unreadable files: their newest bytes cannot be read, so trimming fails (removal still works).
    for (const path of [filePath, `${filePath}.1`]) chmodSync(path, 0o000);
    const log = new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 1 });
    // One line: its write rotates the untrimmed live file once.
    log.writeBytes(Buffer.from(`line 99 ${"y".repeat(40)}\n`));
    const managed = [filePath, `${filePath}.1`].filter((path) => existsSync(path));
    const total = managed.reduce((sum, path) => sum + statSync(path).size, 0);
    assert.ok(total <= 2000, `managed logs hold ${total} bytes`);
    assert.match(readFileSync(filePath, "utf8"), /line 99 /);
    assert.deepEqual(readdirSync(directory).filter((entry) => entry.includes("trim")), [], "a temp file was left");
  });

+  it("cleanup after a failed trim never deletes a file it did not create", () => {
    const directory = tempDir();
    const filePath = join(directory, "host.log");
    // Someone else's file at the old temp name, and an oversized log whose trim fails (folder in the way
    // of nothing: the log itself is missing, so stat fails).
    writeFileSync(`${filePath}.trim`, "not ours");
    new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 1 });
    assert.equal(readFileSync(`${filePath}.trim`, "utf8"), "not ours");
  });

  it("an oversized file that can be neither trimmed nor removed is reported, so rotation does not keep it", { skip: process.platform !== "darwin" }, () => {
    const directory = tempDir();
    const filePath = join(directory, "host.log");
    writeFileSync(filePath, "o".repeat(5000));
    execFileSync("chflags", ["uchg", filePath]); // immutable: no rewrite, rename or removal
    try {
      assert.equal(enforceCap(filePath, 1000), false);
      assert.equal(enforceCap(join(directory, "missing.log"), 1000), true);
      writeFileSync(join(directory, "small.log"), "ok");
      assert.equal(enforceCap(join(directory, "small.log"), 1000), true);
    } finally {
      execFileSync("chflags", ["nouchg", filePath]);
    }
  });

+  it("a trim whose write fails after creating its temp file removes that file and keeps the log", () => {
    const directory = tempDir();
    const filePath = join(directory, "host.log");
    writeFileSync(filePath, "o".repeat(5000));
    const failingWrite = (fd: number, data: Uint8Array) => {
      writeSync(fd, data, 0, 100); // part of the tail is on disk when the error comes
      throw Object.assign(new Error("no space left on device"), { code: "ENOSPC" });
    };
    assert.equal(trimToNewest(filePath, 1000, failingWrite), false);
    assert.deepEqual(readdirSync(directory), ["host.log"], "a partly written temp file was left");
    assert.equal(statSync(filePath).size, 5000, "the log was changed by a failed trim");
  });

+  it("startup sweeps this writer's leftover trim files and nothing else", () => {
    const directory = tempDir();
    const filePath = join(directory, "host.log");
    const ours = [`${filePath}.trim-123-0123456789ab`, `${filePath}.1.trim-9-abcdefabcdef`];
    const notOurs = [`${filePath}.trim`, `${filePath}.trim-x-0123456789ab`, `${filePath}.trim-1-0123`, join(directory, "other.log.trim-1-0123456789ab")];
    for (const path of [...ours, ...notOurs]) writeFileSync(path, "x");
    new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 1 });
    for (const path of ours) assert.equal(existsSync(path), false, `${path} was not swept`);
    for (const path of notOurs) assert.equal(existsSync(path), true, `${path} is not ours but was removed`);
  });

  it("no new trim file is created while an earlier one of ours cannot be removed", { skip: process.platform !== "darwin" }, () => {
    const directory = tempDir();
    const filePath = join(directory, "host.log");
    writeFileSync(filePath, "o".repeat(5000));
    const stuck = `${filePath}.trim-1-0123456789ab`;
    writeFileSync(stuck, "left by a failed trim");
    execFileSync("chflags", ["uchg", stuck]);
    try {
      assert.equal(trimToNewest(filePath, 1000), false);
      assert.deepEqual(readdirSync(directory).sort(), ["host.log", "host.log.trim-1-0123456789ab"], "another temp file was created");
      // The oversized log is still removed by enforceCap, so the cap holds.
      assert.equal(enforceCap(filePath, 1000), true);
    } finally {
      execFileSync("chflags", ["nouchg", stuck]);
    }
  });

  it("never throws when the log cannot be written", () => {
    const directory = tempDir();
    const log = new RotatingLogFile(join(directory, "gone", "x.log"), { maxFiles: 1 });
    // The folder exists after construction; remove write access by pointing at a directory path.
    const asDirectory = new RotatingLogFile(directory, { maxFiles: 1 });
    assert.doesNotThrow(() => asDirectory.writeBytes(Buffer.from("text")));
    assert.doesNotThrow(() => log.writeBytes(Buffer.from("text")));
  });
});
