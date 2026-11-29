import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  linkSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  statSync,
  symlinkSync,
  writeFileSync,
  writeSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { enforceCap, RotatingLogFile } from "./RotatingLogFile.ts";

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

  it("an existing log over the cap, live or rotated (left from before the cap), is removed at startup", () => {
    const directory = tempDir();
    const filePath = join(directory, "host.log");
    writeFileSync(filePath, "o".repeat(4000));
    writeFileSync(`${filePath}.1`, "o".repeat(3000));
    writeFileSync(`${filePath}.2`, "small");
    new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 2 });
    assert.equal(existsSync(filePath), false);
    assert.equal(existsSync(`${filePath}.1`), false);
    assert.equal(readFileSync(`${filePath}.2`, "utf8"), "small");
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

  it("a symlink or hard link in a managed name never changes the file it points to", () => {
    const directory = tempDir();
    const outside = join(directory, "outside");
    mkdirSync(outside);
    const target = join(outside, "precious.txt");
    writeFileSync(target, "p".repeat(5000));
    const filePath = join(directory, "host.log");
    symlinkSync(target, `${filePath}.1`);
    linkSync(target, `${filePath}.2`);
    const log = new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 2 });
    for (let i = 0; i < 100; i++) log.writeBytes(Buffer.from(`line ${i} ${"y".repeat(40)}\n`));
    assert.equal(readFileSync(target, "utf8"), "p".repeat(5000), "a file outside the logs was changed");
  });

  it("an oversized file that cannot be removed is reported, so rotation does not keep it", { skip: process.platform !== "darwin" }, () => {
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

  it("a look-alike file next to the log is never removed", () => {
    const directory = tempDir();
    const filePath = join(directory, "host.log");
    for (const name of ["host.log.trim", "host.log.trim-1-0123456789ab", "host.log.bak", "host.logs"]) writeFileSync(join(directory, name), "not ours");
    const log = new RotatingLogFile(filePath, { maxBytes: 100, maxFiles: 1 });
    for (let i = 0; i < 20; i++) log.writeBytes(Buffer.from(`line ${i} ${"y".repeat(20)}\n`));
    for (const name of ["host.log.trim", "host.log.trim-1-0123456789ab", "host.log.bak", "host.logs"]) {
      assert.equal(readFileSync(join(directory, name), "utf8"), "not ours", `${name} was touched`);
    }
  });

  it("a symlink at the live log name is replaced by a real log; its target is never written", () => {
    const directory = tempDir();
    const target = join(directory, "elsewhere.txt");
    writeFileSync(target, "keep");
    const filePath = join(directory, "desktop.log");
    symlinkSync(target, filePath);
    const log = new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 1 });
    log.writeBytes(Buffer.from("hello\n"));
    assert.equal(readFileSync(target, "utf8"), "keep");
    assert.equal(lstatSync(filePath).isSymbolicLink(), false);
    assert.equal(readFileSync(filePath, "utf8"), "hello\n");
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
