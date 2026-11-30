#!/usr/bin/env node
// One forge helper per machine; stdout is reserved for JSONL responses.
import * as Util from "node:util";

import { createV1Driver, parseV1Settings } from "./drivers/registry.ts";
import { createFramer } from "./framer.ts";
import { createServer } from "./server.ts";

delete process.env["ELECTRON_RUN_AS_NODE"];
const protocolWrite = process.stdout.write.bind(process.stdout);
process.stdout.write = ((chunk: unknown, ...rest: unknown[]) =>
  (process.stderr.write as (...args: unknown[]) => boolean)(chunk, ...rest)) as typeof process.stdout.write;
for (const method of ["log", "info", "debug", "warn", "error", "trace"] as const) {
  console[method] = (...args: unknown[]) => { process.stderr.write(`${Util.format(...args)}\n`); };
}
const diagnostic = (message: string) => { process.stderr.write(`forge-helper: ${message}\n`); };
const server = createServer({
  write: (line, done) => { protocolWrite(`${line}\n`, done); },
  diagnostic,
  stopInput: () => process.stdin.pause(),
  exit: (code) => process.exit(code),
  makeDriver: (name, _seed, settings?: unknown) => name === "v1"
    ? createV1Driver(parseV1Settings(settings))
    : undefined,
});
const framer = createFramer(server.handleLine, diagnostic);
process.on("uncaughtException", () => { diagnostic("Fatal helper error"); process.exit(1); });
process.on("unhandledRejection", () => { diagnostic("Fatal helper error"); process.exit(1); });
process.stdin.on("data", (chunk: Buffer) => framer.feed(chunk));
process.stdin.on("end", () => { framer.end(); void server.close(); });
process.stdin.on("error", () => { diagnostic("Input stream failed"); process.exit(1); });
