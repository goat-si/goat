import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  appendFileSync,
  chmodSync,
  existsSync,
  linkSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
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

/** Node on Windows: fs.constants has no O_NOFOLLOW and no O_NONBLOCK (corpus node-windows-no-nofollow-flag). */
const WINDOWS_OPEN_FLAGS = { noFollow: undefined, nonBlock: undefined } as const;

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

  it("when rotation fails, the live file stops growing at the cap instead of growing without bound", { skip: process.platform !== "darwin" }, () => {
    const directory = tempDir();
    const filePath = join(directory, "desktop.log");
    // An immutable backup: within the rules, but rotation can neither remove nor replace it.
    writeFileSync(`${filePath}.1`, "old");
    execFileSync("chflags", ["uchg", `${filePath}.1`]);
    try {
      const log = new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 1 });
      for (let i = 0; i < 200; i++) log.writeBytes(Buffer.from(`line ${i} ${"y".repeat(40)}\n`));
      assert.ok(statSync(filePath).size <= 1000, `live log is ${statSync(filePath).size} bytes`);
      assert.match(readFileSync(filePath, "utf8"), /^line 0 /, "lines were not written up to the cap");
    } finally {
      execFileSync("chflags", ["nouchg", `${filePath}.1`]);
    }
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


  it("a hard link made to the live log after startup never receives a line", () => {
    const directory = tempDir();
    const filePath = join(directory, "host.log");
    let now = 0;
    const log = new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 1, now: () => now });
    log.writeBytes(Buffer.from("first\n"));
    const outside = join(directory, "outside.txt");
    linkSync(filePath, outside);
    log.writeBytes(Buffer.from("second\n"));
    assert.equal(readFileSync(outside, "utf8"), "first\n", "a line reached the shared file");
    now += 10_000; // the next check unlinks the shared name and starts a fresh live file
    log.writeBytes(Buffer.from("third\n"));
    assert.equal(readFileSync(outside, "utf8"), "first\n");
    assert.equal(readFileSync(filePath, "utf8"), "third\n");
  });

  it("when the live log is a shared hard link that cannot be unlinked, nothing is written", { skip: process.platform !== "darwin" }, () => {
    const base = tempDir();
    const directory = join(base, "logs");
    mkdirSync(directory);
    const filePath = join(directory, "host.log");
    writeFileSync(filePath, "start\n");
    const outside = join(base, "outside.txt");
    linkSync(filePath, outside);
    execFileSync("chflags", ["uchg", directory]); // the folder refuses unlink; the file stays writable
    try {
      const log = new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 1 });
      log.writeBytes(Buffer.from("must not appear\n"));
      assert.equal(readFileSync(outside, "utf8"), "start\n");
    } finally {
      execFileSync("chflags", ["nouchg", directory]);
    }
  });

  it("a folder at a backup name stays where it is and rotation stops", () => {
    const directory = tempDir();
    const filePath = join(directory, "host.log");
    mkdirSync(`${filePath}.1`);
    const log = new RotatingLogFile(filePath, { maxBytes: 100, maxFiles: 2 });
    for (let i = 0; i < 20; i++) log.writeBytes(Buffer.from(`line ${i} ${"y".repeat(20)}\n`));
    assert.equal(lstatSync(`${filePath}.1`).isDirectory(), true);
    assert.equal(existsSync(`${filePath}.2`), false, "the folder was moved by rotation");
    assert.ok(!existsSync(filePath) || statSync(filePath).size <= 100);
  });


  it("a FIFO at the live name blocks the writer instead of hanging it", () => {
    const directory = tempDir();
    const filePath = join(directory, "host.log");
    execFileSync("mkfifo", [filePath]);
    const log = new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 1 });
    const started = Date.now();
    log.writeBytes(Buffer.from("line\n")); // would block forever opening a FIFO with no reader
    assert.ok(Date.now() - started < 2_000);
    assert.equal(lstatSync(filePath).isFIFO(), true, "the FIFO was touched");
  });

  it("a symlink put at the live name after startup is removed at the next check and logging resumes", () => {
    const directory = tempDir();
    const filePath = join(directory, "host.log");
    const target = join(directory, "elsewhere.txt");
    writeFileSync(target, "keep");
    let now = 0;
    const log = new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 1, now: () => now });
    log.writeBytes(Buffer.from("first\n"));
    rmSync(filePath);
    symlinkSync(target, filePath);
    log.writeBytes(Buffer.from("refused\n"));
    now += 10_000;
    log.writeBytes(Buffer.from("resumed\n"));
    assert.equal(readFileSync(target, "utf8"), "keep");
    assert.equal(lstatSync(filePath).isSymbolicLink(), false);
    assert.equal(readFileSync(filePath, "utf8"), "resumed\n");
  });

  it("a live file that grew outside the writer is rotated by its real size, not the cached one", () => {
    const directory = tempDir();
    const filePath = join(directory, "host.log");
    const log = new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 1 });
    log.writeBytes(Buffer.from("first\n"));
    appendFileSync(filePath, "x".repeat(990)); // someone else filled it to the cap
    log.writeBytes(Buffer.from("second line\n"));
    assert.ok(statSync(filePath).size <= 1000, `live log is ${statSync(filePath).size} bytes`);
    assert.equal(readFileSync(filePath, "utf8"), "second line\n");
  });


  it("never throws when the log cannot be written", () => {
    const directory = tempDir();
    const log = new RotatingLogFile(join(directory, "gone", "x.log"), { maxFiles: 1 });
    // The folder exists after construction; remove write access by pointing at a directory path.
    const asDirectory = new RotatingLogFile(directory, { maxFiles: 1 });
    assert.doesNotThrow(() => asDirectory.writeBytes(Buffer.from("text")));
    assert.doesNotThrow(() => log.writeBytes(Buffer.from("text")));
  });

  describe("without a no-follow open flag (Node on Windows)", () => {
    it("a symlink put at the live name after startup never receives a line", () => {
      const directory = tempDir();
      const filePath = join(directory, "host.log");
      const target = join(directory, "elsewhere.txt");
      writeFileSync(target, "keep");
      let now = 0;
      const log = new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 1, now: () => now, openFlags: WINDOWS_OPEN_FLAGS });
      log.writeBytes(Buffer.from("first\n"));
      rmSync(filePath);
      symlinkSync(target, filePath);
      log.writeBytes(Buffer.from("refused\n"));
      assert.equal(readFileSync(target, "utf8"), "keep", "the line followed the symlink");
      now += 10_000; // the next check unlinks the link and starts a fresh live file
      log.writeBytes(Buffer.from("resumed\n"));
      assert.equal(readFileSync(target, "utf8"), "keep");
      assert.equal(lstatSync(filePath).isSymbolicLink(), false);
      assert.equal(readFileSync(filePath, "utf8"), "resumed\n");
    });

    it("a dangling symlink at the live name never creates the file it names", () => {
      const directory = tempDir();
      const filePath = join(directory, "host.log");
      const log = new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 1, now: () => 0, openFlags: WINDOWS_OPEN_FLAGS });
      log.writeBytes(Buffer.from("first\n"));
      rmSync(filePath);
      const missing = join(directory, "made-through-the-link.txt");
      symlinkSync(missing, filePath);
      log.writeBytes(Buffer.from("refused\n"));
      assert.equal(existsSync(missing), false, "the write created the link's target");
    });

    it("logs and rotates as usual when nothing is a link", () => {
      const directory = tempDir();
      const filePath = join(directory, "host.log");
      const log = new RotatingLogFile(filePath, { maxBytes: 10, maxFiles: 2, openFlags: WINDOWS_OPEN_FLAGS });
      for (const line of ["aaaaaaaa\n", "bbbbbbbb\n", "cccccccc\n"]) log.writeBytes(Buffer.from(line));
      assert.equal(readFileSync(filePath, "utf8"), "cccccccc\n");
      assert.equal(readFileSync(`${filePath}.1`, "utf8"), "bbbbbbbb\n");
      assert.equal(readFileSync(`${filePath}.2`, "utf8"), "aaaaaaaa\n");
    });
  });

  describe("buffered async Writable stream path (P0-7)", () => {
    it("buffers chunks in memory on write() without per-chunk sync disk writes and flushes coalesced batches asynchronously", async () => {
      const directory = tempDir();
      const filePath = join(directory, "host.log");
      const log = new RotatingLogFile(filePath, { maxBytes: 4096, maxFiles: 2, flushIntervalMs: 500 });
      log.write("chunk-1\n");
      log.write("chunk-2\n");
      log.write("chunk-3\n");
      // Must buffer asynchronously instead of synchronously creating/writing per chunk on the Main thread.
      assert.equal(existsSync(filePath), false, "write() synchronously wrote to disk on the same tick");
      await log.flush();
      assert.equal(readFileSync(filePath, "utf8"), "chunk-1\nchunk-2\nchunk-3\n");
      await new Promise<void>((resolve) => log.end(resolve));
    });

    it("rotates asynchronously across bursts, honors maxBytes cap trimming, and supports flushSync() for exit safety", async () => {
      const directory = tempDir();
      const filePath = join(directory, "host.log");
      const log = new RotatingLogFile(filePath, { maxBytes: 24, maxFiles: 2, flushIntervalMs: 500 });
      log.write("111111111111\n");
      await log.flush();
      log.write("222222222222\n");
      log.write("333333333333\n");
      log.flushSync();
      assert.ok(statSync(filePath).size <= 24);
      assert.match(readFileSync(filePath, "utf8"), /333333333333\n$/);
      await new Promise<void>((resolve) => log.end(resolve));
    });

    it("handles Windows fallback (no O_NOFOLLOW) asynchronously without throwing ENOENT on first write", async () => {
      const directory = tempDir();
      const filePath = join(directory, "win-async.log");
      const log = new RotatingLogFile(filePath, {
        maxBytes: 100,
        maxFiles: 2,
        openFlags: WINDOWS_OPEN_FLAGS,
        flushIntervalMs: 500,
      });
      log.write("alpha\n");
      log.write("beta\n");
      await log.flush();
      assert.equal(readFileSync(filePath, "utf8"), "alpha\nbeta\n");
      await new Promise<void>((resolve) => log.end(resolve));
    });

    it("does not hang on a FIFO in the async flush path", async () => {
      const directory = tempDir();
      const filePath = join(directory, "fifo-async.log");
      execFileSync("mkfifo", [filePath]);
      const log = new RotatingLogFile(filePath, { maxBytes: 1000, maxFiles: 1, flushIntervalMs: 500 });
      log.write("line\n");
      await log.flush();
      assert.equal(lstatSync(filePath).isFIFO(), true);
      await new Promise<void>((resolve) => log.end(resolve));
    });

    it("never loses a threshold-sized (>32KB) burst on immediate flushSync() or process.exit(0)", () => {
      const directory = tempDir();
      const filePath = join(directory, "exit-flush.log");
      const log = new RotatingLogFile(filePath, { maxBytes: 128 * 1024, maxFiles: 1, flushIntervalMs: 500 });
      const payload = "FATAL_SYNC:" + "X".repeat(40_000) + "\n";
      log.write(payload);
      log.flushSync();
      assert.equal(readFileSync(filePath, "utf8"), payload);

      // Child process calling process.exit(0) right after a >32KB write must flush via process.on("exit").
      const exitFile = join(directory, "child-exit.log");
      const moduleUrl = new URL("./RotatingLogFile.ts", import.meta.url).href;
      execFileSync(process.execPath, [
        "--input-type=module",
        "-e",
        `import { RotatingLogFile } from ${JSON.stringify(moduleUrl)};
         const log = new RotatingLogFile(${JSON.stringify(exitFile)}, { maxBytes: 128 * 1024, maxFiles: 1, flushIntervalMs: 5000 });
         log.write("FATAL_BEFORE_EXIT:" + "X".repeat(40_000) + "\\n");
         process.exit(0);`,
      ]);
      const written = readFileSync(exitFile, "utf8");
      assert.ok(written.startsWith("FATAL_BEFORE_EXIT:"), "process exit lost buffered threshold batch");
      assert.equal(written.length, "FATAL_BEFORE_EXIT:".length + 40_000 + 1);
    });

    it("destroy() waits for in-flight async drain without losing or reordering writes", async () => {
      const directory = tempDir();
      const filePath = join(directory, "destroy-drain.log");
      const log = new RotatingLogFile(filePath, { maxBytes: 64 * 1024, maxFiles: 1, flushIntervalMs: 1, flushThresholdBytes: 16 });
      log.write("first-batch-1234567890\n");
      // Let microtask start async drain, then queue a second batch and destroy immediately.
      await Promise.resolve();
      log.write("second-batch-1234567890\n");
      await new Promise<void>((resolve) => {
        log.once("close", resolve);
        log.destroy();
      });
      assert.equal(readFileSync(filePath, "utf8"), "first-batch-1234567890\nsecond-batch-1234567890\n");
    });

    it("enforces post-startup symlink, hard-link, and Windows dangling symlink safety in the async path", async () => {
      const directory = tempDir();
      const target = join(directory, "outside.txt");
      writeFileSync(target, "keep");
      let now = 0;

      // Post-startup symlink on POSIX path
      const symLogPath = join(directory, "sym-async.log");
      const symLog = new RotatingLogFile(symLogPath, { maxBytes: 1000, maxFiles: 1, now: () => now, flushIntervalMs: 500 });
      symLog.write("first\n");
      await symLog.flush();
      rmSync(symLogPath);
      symlinkSync(target, symLogPath);
      symLog.write("refused\n");
      await symLog.flush();
      assert.equal(readFileSync(target, "utf8"), "keep");
      now += 10_000;
      symLog.write("resumed\n");
      await symLog.flush();
      assert.equal(readFileSync(target, "utf8"), "keep");
      assert.equal(readFileSync(symLogPath, "utf8"), "resumed\n");

      // Post-startup hard link on POSIX path
      const hardLogPath = join(directory, "hard-async.log");
      const hardLog = new RotatingLogFile(hardLogPath, { maxBytes: 1000, maxFiles: 1, now: () => now, flushIntervalMs: 500 });
      hardLog.write("one\n");
      await hardLog.flush();
      const linked = join(directory, "linked-async.txt");
      linkSync(hardLogPath, linked);
      hardLog.write("two\n");
      await hardLog.flush();
      assert.equal(readFileSync(linked, "utf8"), "one\n");

      // Windows dangling symlink on async path
      const winLogPath = join(directory, "win-dangling-async.log");
      const winLog = new RotatingLogFile(winLogPath, {
        maxBytes: 1000,
        maxFiles: 1,
        now: () => 0,
        openFlags: WINDOWS_OPEN_FLAGS,
        flushIntervalMs: 500,
      });
      winLog.write("first\n");
      await winLog.flush();
      rmSync(winLogPath);
      const missing = join(directory, "never-created-async.txt");
      symlinkSync(missing, winLogPath);
      winLog.write("refused\n");
      await winLog.flush();
      assert.equal(existsSync(missing), false);
    });
  });
});
