import { test } from "node:test";
import assert from "node:assert/strict";
import { chmod, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import * as path from "node:path";
import * as Effect from "effect/Effect";
import { makeProcess, processEnvironment } from "../../src/host/process.ts";

// #4288: in the packaged app the helper runs on the app's Electron binary as Node. Started without
// ELECTRON_RUN_AS_NODE=1 that binary is the GUI app, which never runs the wrapper. These stand-ins
// behave the same way: without the switch they exit 0 without running anything (the packaged
// second instance quits), so the command's output is missing.
const node = JSON.stringify(process.execPath);
const asNodeOnly = `#!/bin/sh\n[ "$ELECTRON_RUN_AS_NODE" = 1 ] || exit 0\nexec ${node} "$@"\n`;
const guiOnly = "#!/bin/sh\nexit 0\n";
// The real command reports whether it inherited the switch, even though the caller tried to pass it.
const command = { operation: "test", command: process.execPath, args: ["-e", "process.stdout.write(process.env.ELECTRON_RUN_AS_NODE ?? 'clean')"], cwd: process.cwd(), env: { ELECTRON_RUN_AS_NODE: "1" } };

async function executable(file: string, text: string) {
  await mkdir(path.dirname(file), { recursive: true });
  await writeFile(file, text);
  await chmod(file, 0o755);
}

test("on Electron the wrapper runs as Node and the command never sees ELECTRON_RUN_AS_NODE", { skip: process.platform === "win32" }, async (t) => {
  const dir = await mkdtemp(path.join(tmpdir(), "forge-electron-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const app = path.join(dir, "app-binary");
  await executable(app, asNodeOnly);
  const port = makeProcess({ runtime: { execPath: app, electron: "45.5.0" } });
  const result = await Effect.runPromise(port.run(command));
  assert.equal(result.stdout, "clean");
});

test("on macOS the wrapper runs from the bundle's LSUIElement Helper binary", { skip: process.platform !== "darwin" }, async (t) => {
  const dir = await mkdtemp(path.join(tmpdir(), "forge-electron-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const bundle = path.join(dir, "GOAT 2 (Test).app");
  const main = path.join(bundle, "Contents/MacOS/GOAT 2 (Test)");
  await executable(main, guiOnly);
  await executable(path.join(bundle, "Contents/Frameworks/GOAT 2 (Test) Helper.app/Contents/MacOS/GOAT 2 (Test) Helper"), asNodeOnly);
  const port = makeProcess({ runtime: { execPath: main, electron: "45.5.0" } });
  const result = await Effect.runPromise(port.run(command));
  assert.equal(result.stdout, "clean");
});

test("command environments drop an inherited or caller-supplied ELECTRON_RUN_AS_NODE", () => {
  for (const name of ["git", "gh"]) {
    const env = processEnvironment({ ...command, command: name }, { PATH: "/usr/bin", ELECTRON_RUN_AS_NODE: "1" });
    assert.equal(Object.hasOwn(env, "ELECTRON_RUN_AS_NODE"), false);
    assert.equal(env.PATH, "/usr/bin");
  }
});
