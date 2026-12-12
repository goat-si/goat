// The bench mark sink (Part 14 P14-0): one NDJSON line per mark to the FIFO or named pipe the ademark harness serves
// (scripts/bench/ademark/app.ts). Electron-free, so fake-app.ts writes through the same code.
//
// POSIX: the path must already be a FIFO (lstat, so a symlink is refused) and is opened O_WRONLY | O_NONBLOCK |
// O_NOFOLLOW: never created, never truncated, never a regular file, and the open fails at once (ENXIO) when no harness
// reads it instead of blocking the app's start. The fd becomes a non-blocking net.Socket, so a write never stalls the
// main thread. Windows: a client of the named pipe the harness listens on.
import { closeSync, constants, fstatSync, lstatSync, openSync } from "node:fs";
import { connect, Socket } from "node:net";

export const BENCH_MARK_WIRE_VERSION = 1;

/** Every mark the app writes; the harness (scripts/bench/ademark/marks.ts MARK_NAMES) reads the same list. */
export const BENCH_MARK_NAMES = [
  "process-start",
  "ready-to-show",
  "first-usable-window",
  "send",
  "thread-created",
  "first-word",
  "key-timings",
  "idle-sample",
  "mem-sample",
  "scenario-done",
  "scenario-error",
] as const;
export type BenchMarkName = (typeof BENCH_MARK_NAMES)[number];

export type BenchMarkData = Readonly<Record<string, number | string | readonly number[]>>;

/** One mark line; t is process.hrtime.bigint() as a decimal string (exact, whatever the uptime). */
export function formatBenchMark(mark: BenchMarkName, t: bigint, pid: number, data: BenchMarkData = {}): string {
  return JSON.stringify({ v: BENCH_MARK_WIRE_VERSION, mark, t: t.toString(), pid, data }) + "\n";
}

export interface BenchSink {
  write(line: string): void;
  close(): void;
  /** A write or the connection failed; later writes are dropped and the harness fails the sample on a missing mark. */
  readonly failed: boolean;
}

export interface BenchSinkFs {
  readonly lstat: (path: string) => { isFIFO(): boolean };
  readonly open: (path: string, flags: number) => number;
  readonly fstat: (fd: number) => { isFIFO(): boolean };
  readonly close: (fd: number) => void;
}

const realFs: BenchSinkFs = { lstat: (p) => lstatSync(p), open: (p, f) => openSync(p, f), fstat: (fd) => fstatSync(fd), close: (fd) => closeSync(fd) };

/** Opens the sink, or throws why it cannot (the caller then leaves bench mode off). */
export function openBenchSink(path: string, platform: NodeJS.Platform, log: (line: string) => void, fs: BenchSinkFs = realFs): BenchSink {
  let socket: Socket;
  if (platform === "win32") {
    socket = connect(path);
  } else {
    if (!fs.lstat(path).isFIFO()) throw new Error(path + " is not a FIFO");
    const fd = fs.open(path, constants.O_WRONLY | constants.O_NONBLOCK | (constants.O_NOFOLLOW ?? 0) | (constants.O_NOCTTY ?? 0));
    if (!fs.fstat(fd).isFIFO()) {
      fs.close(fd);
      throw new Error(path + " is not a FIFO");
    }
    socket = new Socket({ fd, readable: false, writable: true });
  }
  let failed = false;
  socket.on("error", (error) => {
    if (!failed) log("bench: mark sink failed, later marks are dropped: " + error.message);
    failed = true;
  });
  return {
    write: (line) => {
      if (!failed) socket.write(line);
    },
    close: () => socket.end(),
    get failed() {
      return failed;
    },
  };
}

