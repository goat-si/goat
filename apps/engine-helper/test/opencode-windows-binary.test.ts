import assert from "node:assert/strict";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import {
  mergePlatformEnv,
  resolveOpenCodeLaunch,
  type WindowsResolveFs,
} from "../src/engines/opencode/windowsBinary.ts";
import { startOpenCode2Runtime } from "../src/engines/opencode2/runtime.ts";

function fakeWinFs(files: Record<string, string>): WindowsResolveFs {
  const map = new Map<string, string>(
    Object.entries(files).map(([k, v]) => [k.toLowerCase(), v]),
  );
  return {
    isFile(filePath: string): boolean {
      return map.has(filePath.toLowerCase());
    },
    readText(filePath: string): string | null {
      return map.get(filePath.toLowerCase()) ?? null;
    },
  };
}

test("resolveOpenCodeLaunch unwraps npm .cmd JS shims to node.exe and skips relative PATH entries (npm-global-install-is-only-shims)", () => {
  const fs = fakeWinFs({
    "C:\\Users\\alice\\AppData\\Roaming\\npm\\opencode.cmd":
      '@ECHO off\r\n"%dp0%\\node.exe" "%dp0%\\node_modules\\opencode-ai\\bin\\opencode.cjs" %*\r\n',
    "C:\\Users\\alice\\AppData\\Roaming\\npm\\node_modules\\opencode-ai\\bin\\opencode.cjs": "// entry",
    "C:\\Program Files\\nodejs\\node.exe": "MZ",
    ".\\opencode.exe": "MZ-hijack",
  });
  const resolved = resolveOpenCodeLaunch(
    "opencode",
    ["serve", "--port=1234"],
    {
      Path: ".;C:\\Users\\alice\\AppData\\Roaming\\npm;C:\\Program Files\\nodejs",
      PATHEXT: ".EXE;.CMD;.BAT",
    },
    "win32",
    fs,
  );
  assert.equal(resolved.command, "C:\\Program Files\\nodejs\\node.exe");
  assert.deepEqual(resolved.args, [
    "C:\\Users\\alice\\AppData\\Roaming\\npm\\node_modules\\opencode-ai\\bin\\opencode.cjs",
    "serve",
    "--port=1234",
  ]);
  assert.equal(resolved.windowsVerbatimArguments, undefined);
});

test("resolveOpenCodeLaunch unwraps native .exe wrapper shims and wraps generic .cmd shims safely", () => {
  const exeFs = fakeWinFs({
    "C:\\Tools\\opencode.cmd": '@ECHO off\r\n"%~dp0\\node_modules\\opencode-win32-x64\\bin\\opencode.exe" %*\r\n',
    "C:\\Tools\\node_modules\\opencode-win32-x64\\bin\\opencode.exe": "MZ",
  });
  const native = resolveOpenCodeLaunch(
    "opencode",
    ["--version"],
    { PATH: "C:\\Tools", PATHEXT: ".EXE;.CMD" },
    "win32",
    exeFs,
  );
  assert.equal(native.command, "C:\\Tools\\node_modules\\opencode-win32-x64\\bin\\opencode.exe");
  assert.deepEqual(native.args, ["--version"]);

  const genericFs = fakeWinFs({
    "C:\\Tools\\opencode.cmd": "@ECHO off\r\necho custom\r\n",
  });
  const wrapped = resolveOpenCodeLaunch(
    "opencode",
    ["--version"],
    { Path: "C:\\Tools", PATHEXT: ".CMD", SystemRoot: "D:\\Windows" },
    "win32",
    genericFs,
  );
  assert.equal(wrapped.command, "D:\\Windows\\System32\\cmd.exe");
  assert.equal(wrapped.windowsVerbatimArguments, true);
  assert.deepEqual(wrapped.args, [
    "/d",
    "/s",
    "/c",
    '""C:\\Tools\\opencode.cmd" "--version""',
  ]);

  assert.throws(
    () =>
      resolveOpenCodeLaunch(
        "opencode",
        ["--bad&calc"],
        { Path: "C:\\Tools", PATHEXT: ".CMD" },
        "win32",
        genericFs,
      ),
    /unsafe characters/,
  );
});

test("resolveOpenCodeLaunch fails closed with ENOENT for unresolved bare commands instead of falling back to CWD or relative PATH", () => {
  const relativePathFs = fakeWinFs({
    ".\\opencode.exe": "MZ-relative-hijack",
    "bin\\opencode.cmd": "@ECHO off\r\n",
  });
  assert.throws(
    () =>
      resolveOpenCodeLaunch(
        "opencode",
        ["--version"],
        { Path: ".;bin", PATHEXT: ".EXE;.CMD" },
        "win32",
        relativePathFs,
      ),
    (err: unknown) => (err as NodeJS.ErrnoException)?.code === "ENOENT",
  );

  const cwdOnlyFs = fakeWinFs({
    "opencode.exe": "MZ-cwd-hijack",
    ".\\opencode.exe": "MZ-cwd-hijack",
  });
  assert.throws(
    () =>
      resolveOpenCodeLaunch(
        "opencode",
        ["--version"],
        { PATH: "C:\\EmptyBin", PATHEXT: ".EXE;.CMD" },
        "win32",
        cwdOnlyFs,
      ),
    (err: unknown) => (err as NodeJS.ErrnoException)?.code === "ENOENT",
  );
});

test("mergePlatformEnv deduplicates case-insensitive Windows PATH keys and lets override PATH win selection", () => {
  const merged = mergePlatformEnv(
    { Path: "C:\\Old", SystemRoot: "C:\\Windows" },
    { PATH: "C:\\New" },
    "win32",
  );
  assert.equal(merged.PATH, "C:\\New");
  assert.equal(merged.Path, undefined);
  assert.equal(merged.SystemRoot, "C:\\Windows");

  // Deduplicates colliding keys already present in a single environment object too.
  const deduped = mergePlatformEnv({}, { Path: "C:\\Old", PATH: "C:\\New" }, "win32");
  assert.equal(deduped.PATH, "C:\\New");
  assert.equal(deduped.Path, undefined);

  const fs = fakeWinFs({
    "C:\\Old\\opencode.exe": "MZ-v1",
    "C:\\New\\opencode.exe": "MZ-v2",
  });
  const selected = resolveOpenCodeLaunch("opencode", ["--version"], merged, "win32", fs);
  assert.equal(selected.command, "C:\\New\\opencode.exe");
});

test("startOpenCode2Runtime retries with a fresh port when initial bind fails with EADDRINUSE (reserve-port-then-bind-race)", async () => {
  const dir = await mkdtemp(join(tmpdir(), "oc2-port-race-"));
  try {
    const attemptFile = join(dir, "attempts.txt");
    const fakeScript = join(dir, "flaky-bind.mjs");
    await writeFile(
      fakeScript,
      `
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
const attemptFile = process.env.ATTEMPT_FILE;
const count = existsSync(attemptFile) ? Number(readFileSync(attemptFile, "utf8")) : 0;
writeFileSync(attemptFile, String(count + 1));
if (count === 0) {
  process.stderr.write("Error: listen EADDRINUSE: address already in use 127.0.0.1\\n");
  process.exit(1);
}
const portArg = process.argv.find((a) => a.startsWith("--port="));
const port = Number(portArg.slice("--port=".length));
const password = process.env.OPENCODE_PASSWORD;
const expected = "Basic " + Buffer.from("opencode:" + password).toString("base64");
const server = createServer((req, res) => {
  if (req.headers.authorization !== expected) { res.writeHead(401).end(); return; }
  if (req.url === "/api/info") {
    res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ version: "2.3.4", pid: process.pid, urls: [], paths: { tmp: "/tmp" } }));
  } else if (req.url === "/api/event") {
    res.writeHead(200, { "content-type": "text/event-stream" });
    res.flushHeaders();
  } else res.writeHead(404).end();
});
server.listen(port, "127.0.0.1", () => {
  process.stdout.write("opencode server listening on http://127.0.0.1:" + port + "\\n");
});
`,
    );
    const runtime = await startOpenCode2Runtime({
      cwd: dir,
      launch: {
        binary: process.execPath,
        args: [fakeScript],
        env: { ATTEMPT_FILE: attemptFile },
      },
    });
    try {
      assert.equal(runtime.version, "2.3.4");
      const info = await runtime.client.server.info();
      assert.ok(info.pid > 0);
    } finally {
      await runtime.close();
    }
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
