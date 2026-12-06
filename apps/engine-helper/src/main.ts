#!/usr/bin/env node
// engine-helper entry: stdio JSONL server for one engine session (see ../PROTOCOL.md).
import * as Util from "node:util";

import { engineLoaders } from "./engines.ts";
import { guardInspector } from "./inspectorGuard.ts";
import { createServer, createStdinLineFramer, MAX_STDIN_LINE_BYTES, redactText } from "./server.ts";
import { classifyRejection } from "./rejections.ts";
import { createSlackIpc } from "./slack/ipc.ts";

// Electron-as-Node needs this only to start the helper. Engines and the agent commands they run
// inherit process.env, and the variable breaks every Electron app they launch.
delete process.env["ELECTRON_RUN_AS_NODE"];

// Before any SDK loads: no inspector unless the app is a debugging build (see inspectorGuard.ts).
guardInspector(process, (line) => process.stderr.write(`${line}\n`));

// stdout belongs to the protocol. Anything else that writes there (SDK logging, console.*) goes to
// stderr, before any SDK loads.
const protocolWrite = process.stdout.write.bind(process.stdout);
process.stdout.write = ((chunk: unknown, ...rest: unknown[]) =>
  (process.stderr.write as (...args: unknown[]) => boolean)(chunk, ...rest)) as typeof process.stdout.write;
for (const method of ["log", "info", "debug", "warn", "error", "trace"] as const) {
  console[method] = (...args: unknown[]) => {
    process.stderr.write(`${Util.format(...args)}\n`);
  };
}

let stdoutBroken = false;
let shuttingDown = false;
let slack: ReturnType<typeof createSlackIpc> | undefined;
let server: ReturnType<typeof createServer> | undefined;

const isBrokenPipeError = (error: unknown): boolean => {
  const code = (error as NodeJS.ErrnoException | null)?.code;
  return code === "EPIPE" || code === "ERR_STREAM_DESTROYED";
};

const shutdownCleanly = (forceExitAfter = false): void => {
  if (shuttingDown) return;
  shuttingDown = true;
  void Promise.allSettled([slack?.close(), server?.close()]).finally(() => {
    if (forceExitAfter) process.exit(0);
  });
};

const safeProtocolWrite = (chunk: string, done?: () => void): void => {
  if (stdoutBroken || process.stdout.destroyed || !process.stdout.writable) {
    done?.();
    return;
  }
  try {
    protocolWrite(chunk, done === undefined ? undefined : () => done());
  } catch (error) {
    if (isBrokenPipeError(error)) {
      stdoutBroken = true;
      done?.();
      shutdownCleanly(true);
      return;
    }
    throw error;
  }
};

// slack/* requests: the host's Slack helper process (one per host, no engine session) runs the
// Socket Mode sidecars here; every other line goes to the engine server.
const slackIpc = createSlackIpc({
  write: (frame) => {
    safeProtocolWrite(`${JSON.stringify(frame)}\n`);
  },
});
slack = slackIpc;

const helperServer = createServer({
  engines: engineLoaders,
  write: (line, done) => {
    safeProtocolWrite(`${line}\n`, done);
  },
  exit: (code) => process.exit(code),
  onStop: () => slackIpc.close(),
});
server = helperServer;

const handleLine = (line: string): void => {
  if (!slackIpc.handleLine(line)) helperServer.handleLine(line);
};

process.stdout.on("error", (error: NodeJS.ErrnoException) => {
  if (isBrokenPipeError(error)) {
    stdoutBroken = true;
    shutdownCleanly(true);
    return;
  }
  const detail = redactText(error instanceof Error ? error.message : String(error));
  void slackIpc.close();
  helperServer.fail(`engine-helper stdout error: ${detail}`);
});

process.on("SIGTERM", () => shutdownCleanly(false));
process.on("SIGINT", () => shutdownCleanly(false));

process.on("uncaughtException", (error) => {
  const detail = redactText(error instanceof Error ? error.message : String(error));
  void slackIpc.close();
  helperServer.fail(`engine-helper crashed: ${detail}`);
});
process.on("unhandledRejection", (reason) => {
  const benign = classifyRejection(reason);
  if (benign !== undefined) {
    helperServer.log("warn", redactText(benign));
    return;
  }
  const detail = redactText(reason instanceof Error ? reason.message : String(reason));
  void slackIpc.close();
  helperServer.fail(`engine-helper crashed: ${detail}`);
});

// Readline splits on U+2028/U+2029 too (v1 provider-pi/src/server/rpc.ts:1), so frame by LF only
// with a hard 80 MiB per-line cap so oversized frames never OOM the helper.
const framer = createStdinLineFramer({
  onLine: handleLine,
  maxLineBytes: MAX_STDIN_LINE_BYTES,
  onOversizedLine: () => {
    helperServer.log("warn", `dropping oversized stdin line (exceeded ${MAX_STDIN_LINE_BYTES} bytes)`);
  },
});
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk: string) => {
  framer.push(chunk);
});
process.stdin.on("end", () => {
  framer.end();
  shutdownCleanly(false);
});
