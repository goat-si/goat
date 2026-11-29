import assert from "node:assert/strict";
import { mkdtempSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { RotatingLogFile } from "./RotatingLogFile.ts";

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

  it("never throws when the log cannot be written", () => {
    const directory = tempDir();
    const log = new RotatingLogFile(join(directory, "gone", "x.log"), { maxFiles: 1 });
    // The folder exists after construction; remove write access by pointing at a directory path.
    const asDirectory = new RotatingLogFile(directory, { maxFiles: 1 });
    assert.doesNotThrow(() => asDirectory.writeBytes(Buffer.from("text")));
    assert.doesNotThrow(() => log.writeBytes(Buffer.from("text")));
  });
});
