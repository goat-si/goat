import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { constants, existsSync, mkdtempSync, openSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { Socket } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";
import { BENCH_MARK_NAMES, formatBenchMark, openBenchSink } from "./benchSink.ts";

const work = mkdtempSync(join(tmpdir(), "goat2-bench-sink-"));
after(() => rmSync(work, { recursive: true, force: true }));
let seq = 0;
const fifo = (): string => {
  const path = join(work, "m" + (seq += 1) + ".fifo");
  assert.equal(spawnSync("mkfifo", [path]).status, 0);
  return path;
};
const logs: string[] = [];
const log = (line: string) => void logs.push(line);

describe("bench mark lines", () => {
  it("formats one NDJSON line with t as an exact decimal string", () => {
    assert.equal(
      formatBenchMark("first-word", 9223372036854775807123n, 42, { sinceSendMs: 12.5 }),
      '{"v":1,"mark":"first-word","t":"9223372036854775807123","pid":42,"data":{"sinceSendMs":12.5}}\n',
    );
    assert.ok(BENCH_MARK_NAMES.includes("process-start"));
  });
});

describe("bench sink", { skip: process.platform === "win32" ? "POSIX FIFO" : false }, () => {
  it("writes marks into the harness's FIFO", async () => {
    const path = fifo();
    // The harness's side: read end opened O_RDWR before the app starts.
    const reader = new Socket({ fd: openSync(path, constants.O_RDWR | constants.O_NONBLOCK), readable: true, writable: false });
    let got = "";
    reader.setEncoding("utf8");
    const line = new Promise<void>((done) => reader.on("data", (chunk: string) => { got += chunk; if (got.endsWith("\n")) done(); }));
    const sink = openBenchSink(path, process.platform, log);
    sink.write(formatBenchMark("ready-to-show", 5n, 1));
    await line;
    assert.equal(got, '{"v":1,"mark":"ready-to-show","t":"5","pid":1,"data":{}}\n');
    assert.equal(sink.failed, false);
    sink.close();
    reader.destroy();
  });

  it("refuses a regular file and never writes, truncates or creates one", () => {
    const plain = join(work, "plain.ndjson");
    writeFileSync(plain, "keep");
    assert.throws(() => openBenchSink(plain, process.platform, log), /is not a FIFO/u);
    assert.equal(readFileSync(plain, "utf8"), "keep");
    const missing = join(work, "missing.fifo");
    assert.throws(() => openBenchSink(missing, process.platform, log), /ENOENT/u);
    assert.equal(existsSync(missing), false);
  });

  it("refuses a symlink, even to a FIFO", () => {
    const link = join(work, "link.fifo");
    symlinkSync(fifo(), link);
    assert.throws(() => openBenchSink(link, process.platform, log), /is not a FIFO/u);
  });

  it("refuses a FIFO nobody reads instead of blocking the app's start", () => {
    assert.throws(() => openBenchSink(fifo(), process.platform, log), /ENXIO/u);
  });

  it("refuses a path that stops being a FIFO between the check and the open", () => {
    const closed: number[] = [];
    const fs = {
      lstat: () => ({ isFIFO: () => true }), open: () => 4242, fstat: () => ({ isFIFO: () => false }),
      close: (fd: number) => void closed.push(fd),
    };
    assert.throws(() => openBenchSink("/x", "linux", log, fs), /is not a FIFO/u);
    assert.deepEqual(closed, [4242], "the refused descriptor is closed");
  });
});

