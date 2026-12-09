#!/usr/bin/env node
// A stand-in goat2-host for `run.ts --mode host-boot --dry-run` and the harness tests, so CI can run the whole
// host-boot path (spawn, start line, /health, footprint, stop, cleanup) without a goat2-host build or a packaged app.
// It measures nothing about GOAT. It behaves like the parts of goat2-host that host-boot relies on:
//   - takes --data-dir <dir> --port <n> and answers GET /health with 200 on 127.0.0.1:<n>;
//   - prints the desktop start line {"wsUrl": ..., "port": n} once it listens;
//   - runs one helper process, so the harness has a process tree to count;
//   - leaves when its stdin closes (the app's way to stop a host it owns), after its helper has left.
// The helper also leaves when its own stdin closes, so it never outlives this host, even when the host is killed.
import { spawn } from "node:child_process";
import { createServer } from "node:http";

const at = process.argv.indexOf("--port");
const port = Number(at >= 0 ? process.argv[at + 1] : undefined);
if (!Number.isInteger(port) || port <= 0) {
  process.stderr.write("fake-host: needs --port <n>\n");
  process.exit(2);
}

const helper = spawn(process.execPath, ["-e", "process.stdin.resume(); process.stdin.on('end', () => process.exit(0));"], {
  stdio: ["pipe", "ignore", "inherit"],
});
helper.stdin.on("error", () => {});

helper.once("spawn", () => {
  const server = createServer((req, res) => {
    const ok = req.url === "/health";
    res.writeHead(ok ? 200 : 404, { "content-type": "application/json" });
    res.end(ok ? '{"ok":true}' : "{}");
  });
  server.listen(port, "127.0.0.1", () => {
    process.stdout.write(`${JSON.stringify({ wsUrl: `ws://127.0.0.1:${port}/ws`, port })}\n`);
  });
  process.stdin.resume();
  process.stdin.on("end", () => {
    const leave = () => {
      server.close();
      process.exit(0);
    };
    if (helper.exitCode !== null || helper.signalCode !== null) leave();
    else {
      helper.once("exit", leave);
      helper.stdin.end();
    }
  });
});
