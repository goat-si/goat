// win-arm64: @cursor/sdk ships no native @cursor/sdk-win32-arm64 package, so the Cursor engine reports that plainly
// instead of failing inside the SDK loader (docs/backlog/P1.md "Windows win-arm64 missing @cursor/sdk-win32-arm64").
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { CURSOR_NATIVE_TARGETS, CURSOR_SDK_VERSION, cursorPlatformUnsupported } from "../src/engines/cursor/platform.ts";

const entry = fileURLToPath(new URL("../src/main.ts", import.meta.url));

test("the Cursor platform list matches the native packages the installed SDK declares", async () => {
  let dir = dirname(createRequire(import.meta.url).resolve("@cursor/sdk"));
  let manifest: { name?: string; version?: string; optionalDependencies?: Record<string, string> } | undefined;
  for (let i = 0; i < 6 && manifest?.name !== "@cursor/sdk"; i += 1, dir = dirname(dir)) {
    try { manifest = JSON.parse(await readFile(join(dir, "package.json"), "utf8")); } catch { manifest = undefined; }
  }
  assert.equal(manifest?.name, "@cursor/sdk");
  assert.equal(manifest?.version, CURSOR_SDK_VERSION);
  const declared = Object.keys(manifest?.optionalDependencies ?? {})
    .filter((name) => name.startsWith("@cursor/sdk-"))
    .map((name) => name.slice("@cursor/sdk-".length))
    .sort();
  assert.deepEqual(declared, [...CURSOR_NATIVE_TARGETS].sort());
});

test("only targets without a native SDK build are refused, with the reason in words", () => {
  for (const target of CURSOR_NATIVE_TARGETS) {
    const [platform, arch] = target.split("-");
    assert.equal(cursorPlatformUnsupported(platform, arch), undefined, target);
  }
  assert.equal(
    cursorPlatformUnsupported("win32", "arm64"),
    `Cursor is not available on Windows on Arm: the Cursor SDK (@cursor/sdk ${CURSOR_SDK_VERSION}) has no native build for win32-arm64.`,
  );
  assert.match(cursorPlatformUnsupported("linux", "riscv64") ?? "", /no native build for linux-riscv64/u);
});

test("on win32-arm64 the real Cursor engine probes as not installed and refuses sessions as unsupported", async () => {
  const work = await mkdtemp(join(tmpdir(), "goat2-cursor-platform-"));
  const preload = join(work, "win-arm64.mjs");
  await writeFile(preload, 'Object.defineProperty(process, "platform", { value: "win32" });\nObject.defineProperty(process, "arch", { value: "arm64" });\n');
  // No GOAT2_ENGINE_HELPER_SDK_CURSOR: this is the real SDK path.
  const child = spawn(process.execPath, ["--import", preload, entry], {
    env: { PATH: process.env.PATH, HOME: "/nonexistent", CURSOR_API_KEY: "fake-key", CURSOR_BACKEND_URL: "http://127.0.0.1:9" },
    stdio: ["pipe", "pipe", "pipe"],
  });
  const replies = new Map<number, (line: any) => void>();
  createInterface({ input: child.stdout }).on("line", (line) => {
    const parsed = JSON.parse(line);
    replies.get(parsed.id)?.(parsed);
  });
  let next = 0;
  const request = (method: string, params: unknown) => new Promise<any>((resolve, reject) => {
    const id = ++next;
    const timer = setTimeout(() => reject(new Error(`timeout waiting for ${method}`)), 10_000);
    replies.set(id, (line) => { clearTimeout(timer); resolve(line); });
    child.stdin.write(`${JSON.stringify({ id, method, params })}\n`);
  });
  const reason = cursorPlatformUnsupported("win32", "arm64");
  try {
    const probe = (await request("probe", { protocol: 1, engine: "cursor", cwd: null, launch: null })).result;
    assert.equal(probe.installed, false);
    assert.equal(probe.status, "error");
    assert.equal(probe.message, reason);
    const initialized = await request("initialize", {
      protocol: 1, engine: "cursor", threadId: "t", cwd: work, resume: null,
      modelSelection: { instanceId: "cursor", model: "auto" }, runtimeMode: "full-access",
      mcp: { url: "http://127.0.0.1:9/mcp", bearerToken: "fake-mcp" }, instructions: null, launch: null,
    });
    assert.equal(initialized.error?.code, "unsupported");
    assert.equal(initialized.error?.message, reason);
  } finally {
    child.kill();
    await rm(work, { recursive: true, force: true });
  }
});
