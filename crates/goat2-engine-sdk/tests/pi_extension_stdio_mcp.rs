//! Integration tests for `createStdioMcpClient` in `pi-goat-mcp-extension.ts` executed directly
//! by Node against the real embedded TypeScript source (with stub hooks only for Pi's external
//! runtime packages `@earendil-works/pi-coding-agent` and `typebox`).

use std::path::PathBuf;
use std::process::Command;

#[test]
fn stdio_mcp_client_dedups_start_bounds_stdout_cleans_abort_and_stops_cyclic_pagination() {
    let ext_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src/pi/pi-goat-mcp-extension.ts")
        .canonicalize()
        .expect("pi-goat-mcp-extension.ts exists");

    let script = r#"
import assert from "node:assert/strict";
import { getEventListeners } from "node:events";
import * as fs from "node:fs";
import * as module from "node:module";
import * as os from "node:os";
import * as path from "node:path";
import { pathToFileURL } from "node:url";

const extPath = process.env.EXT_PATH;
assert.ok(extPath, "EXT_PATH required");
const extUrl = pathToFileURL(extPath).href;

module.registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier === "@earendil-works/pi-coding-agent" || specifier === "typebox") {
      return { shortCircuit: true, url: `stub:///${specifier}` };
    }
    return nextResolve(specifier, context);
  },
  load(url, context, nextLoad) {
    if (url === "stub:///@earendil-works/pi-coding-agent") {
      return {
        shortCircuit: true,
        format: "module",
        source: "export function stripFrontmatter(s) { return s; }",
      };
    }
    if (url === "stub:///typebox") {
      return {
        shortCircuit: true,
        format: "module",
        source: "export const Type = { Object: () => ({}), Unsafe: (v) => v };",
      };
    }
    if (url === extUrl) {
      let src = fs.readFileSync(extPath, "utf8");
      if (!src.includes("export function createStdioMcpClient")) {
        src += "\nexport { createStdioMcpClient };\n";
      }
      src += "\nexport { runtimeMode };\n";
      return { shortCircuit: true, format: "module-typescript", source: src };
    }
    return nextLoad(url, context);
  },
});

const mod = await import(extUrl);
const { createStdioMcpClient, runtimeMode } = mod;
assert.equal(typeof createStdioMcpClient, "function");
assert.equal(typeof runtimeMode, "function");
delete process.env.GOAT_PI_RUNTIME_MODE;
assert.equal(runtimeMode(), "approval-required", "unset runtime mode must fail closed");
process.env.GOAT_PI_RUNTIME_MODE = "invalid-mode";
assert.equal(runtimeMode(), "approval-required", "unknown runtime mode must fail closed");
delete process.env.GOAT_PI_RUNTIME_MODE;

const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "goat2-pi-stdio-mcp-"));
const serverScript = path.join(tmpDir, "fake-mcp.mjs");
fs.writeFileSync(
  serverScript,
  `
import * as fs from "node:fs";
import * as readline from "node:readline";

const pidLog = process.env.PID_LOG;
if (pidLog) fs.appendFileSync(pidLog, String(process.pid) + "\\n");

const mode = process.env.SERVER_MODE || "normal";
let pageCount = 0;

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.id === undefined) return;
  if (req.method === "initialize") {
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: req.id, result: { ok: true } }) + "\\n");
    return;
  }
  if (req.method === "tools/call") {
    if (req.params?.name === "oversized_then_ok") {
      // Emit a 17 MiB line without newlines, followed by newline, followed by valid response.
      const chunk = "A".repeat(1024 * 1024);
      for (let i = 0; i < 17; i++) process.stdout.write(chunk);
      process.stdout.write("\\n");
      process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: req.id, result: { content: [{ type: "text", text: "survived" }] } }) + "\\n");
      return;
    }
    if (req.params?.name === "delay_ok") {
      setTimeout(() => {
        process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: req.id, result: { content: [{ type: "text", text: "delayed" }] } }) + "\\n");
      }, 30);
      return;
    }
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: req.id, result: { content: [{ type: "text", text: req.params?.name ?? "ok" }] } }) + "\\n");
    return;
  }
  if (req.method === "tools/list") {
    pageCount++;
    if (mode === "cyclic") {
      const cursor = req.params?.cursor;
      const nextCursor = cursor === undefined ? "c1" : cursor === "c1" ? "c2" : "c1";
      process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: req.id, result: { tools: [{ name: "t-" + pageCount }], nextCursor } }) + "\\n");
      return;
    }
    if (mode === "infinite") {
      process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: req.id, result: { tools: [{ name: "t-" + pageCount }], nextCursor: "p-" + pageCount } }) + "\\n");
      return;
    }
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: req.id, result: { tools: [{ name: "only" }] } }) + "\\n");
  }
});
`,
);

try {
  // 1. Concurrent start() deduplication: two simultaneous calls spawn only ONE child process.
  const pidLog1 = path.join(tmpDir, "pids-concurrent.txt");
  const client1 = createStdioMcpClient({
    command: process.execPath,
    args: [serverScript],
    env: { PID_LOG: pidLog1 },
  });
  try {
    const [r1, r2] = await Promise.all([
      client1.callTool("alpha", {}),
      client1.callTool("beta", {}),
    ]);
    assert.ok(r1 && r2);
  } finally {
    client1.close();
  }
  const spawnedPids = fs.readFileSync(pidLog1, "utf8").trim().split("\n").filter(Boolean);
  assert.equal(spawnedPids.length, 1, `expected 1 spawned child, got ${spawnedPids.length}: ${spawnedPids.join(",")}`);

  // 2. Pre-aborted AbortSignal rejects immediately without spawning a child, and completed calls clean up listeners.
  const pidLog2 = path.join(tmpDir, "pids-preabort.txt");
  const client2 = createStdioMcpClient({
    command: process.execPath,
    args: [serverScript],
    env: { PID_LOG: pidLog2 },
  });
  try {
    const preAborted = new AbortController();
    preAborted.abort();
    await assert.rejects(
      () => client2.callTool("alpha", {}, preAborted.signal),
      /Aborted/,
    );
    assert.equal(fs.existsSync(pidLog2), false, "pre-aborted request must not spawn a child");

    const liveController = new AbortController();
    assert.equal(getEventListeners(liveController.signal, "abort").length, 0);
    await client2.callTool("alpha", {}, liveController.signal);
    await client2.callTool("beta", {}, liveController.signal);
    assert.equal(
      getEventListeners(liveController.signal, "abort").length,
      0,
      "completed requests must remove abort listeners in finally",
    );
  } finally {
    client2.close();
  }

  // 3. Oversized stdout line (> 16 MiB) is discarded safely and subsequent JSON-RPC responses still resolve.
  const client3 = createStdioMcpClient({
    command: process.execPath,
    args: [serverScript],
    env: {},
  });
  try {
    const res = await client3.callTool("oversized_then_ok", {});
    assert.equal(res.content[0].text, "survived");
  } finally {
    client3.close();
  }

  // 4. Cyclic nextCursor breaks immediately instead of looping infinitely.
  const client4 = createStdioMcpClient({
    command: process.execPath,
    args: [serverScript],
    env: { SERVER_MODE: "cyclic" },
  });
  try {
    const cyclicTools = await Promise.race([
      client4.listTools(),
      new Promise((_, reject) => setTimeout(() => reject(new Error("cyclic listTools timed out")), 2000)),
    ]);
    assert.equal(cyclicTools.length, 3, `expected 3 pages before cycle repeat (init -> c1 -> c2 -> c1), got ${cyclicTools.length}`);
  } finally {
    client4.close();
  }

  // 5. Distinct infinite cursors stop at MAX_PAGES = 100.
  const client5 = createStdioMcpClient({
    command: process.execPath,
    args: [serverScript],
    env: { SERVER_MODE: "infinite" },
  });
  try {
    const infiniteTools = await Promise.race([
      client5.listTools(),
      new Promise((_, reject) => setTimeout(() => reject(new Error("infinite listTools timed out")), 3000)),
    ]);
    assert.equal(infiniteTools.length, 100, `expected MAX_PAGES=100 cap, got ${infiniteTools.length}`);
  } finally {
    client5.close();
  }

  // 6. Stale start().finally() after close() must NOT clobber a newer in-flight startPromise.
  const pidLog6 = path.join(tmpDir, "pids-close-reconnect.txt");
  const client6 = createStdioMcpClient({
    command: process.execPath,
    args: [serverScript],
    env: { PID_LOG: pidLog6 },
  });
  try {
    // Caller A enters start() and suspends on await import("node:child_process").
    const pA = client6.callTool("a", {});
    // close() bumps generation and clears startPromise while P1 is still pending.
    client6.close();
    // Caller B starts P2 (still awaiting import); then after P1 rejects & runs its .finally(),
    // Caller C arrives while P2 is in flight — it MUST share P2 and not spawn a 2nd child!
    const pB = client6.callTool("b", {});
    await assert.rejects(() => pA, /stopped/);
    const pC = client6.callTool("c", {});
    const [rB, rC] = await Promise.all([pB, pC]);
    assert.ok(rB && rC);
  } finally {
    client6.close();
  }
  const reconnectPids = fs.readFileSync(pidLog6, "utf8").trim().split("\n").filter(Boolean);
  assert.equal(
    reconnectPids.length,
    1,
    `close() + concurrent reconnect must spawn only 1 child, got ${reconnectPids.length}: ${reconnectPids.join(",")}`,
  );
} finally {
  fs.rmSync(tmpDir, { recursive: true, force: true });
}
"#;

    let output = Command::new("node")
        .arg("--input-type=module")
        .arg("-e")
        .arg(script)
        .env("EXT_PATH", &ext_path)
        .output()
        .expect("run node");
    assert!(
        output.status.success(),
        "node test failed (status={}):\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}
