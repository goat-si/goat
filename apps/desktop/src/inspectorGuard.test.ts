import { spawn } from "node:child_process";
import { EventEmitter } from "node:events";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import {
  inspectorAllowed,
  installInspectorGuard,
  publishInspectorDecision,
  scrubNodeOptions,
  stripInspectOptions,
} from "./inspectorGuard.ts";

describe("inspector guard", () => {
  it("allows the inspector in a packaged app only when the build kept it", () => {
    assert.equal(inspectorAllowed({}, {}, true), false);
    assert.equal(inspectorAllowed({ GOAT2_DEV_INSPECT: "0" }, { inspect: false }, true), false);
    assert.equal(inspectorAllowed({}, { inspect: true }, true), true);
    // The fuse is off: a run-time opt-in cannot open an inspector, so it must not drop the guard either.
    assert.equal(inspectorAllowed({ GOAT2_DEV_INSPECT: "1" }, { inspect: false }, true), false);
    assert.equal(inspectorAllowed({ GOAT2_DEV_INSPECT: "1" }, {}, true), false);
  });

  it("follows GOAT2_DEV_INSPECT=1 in an unpackaged run", () => {
    assert.equal(inspectorAllowed({}, {}, false), false);
    assert.equal(inspectorAllowed({ GOAT2_DEV_INSPECT: "1" }, {}, false), true);
  });

  it("publishes the decision for the host and its helpers", () => {
    const env: NodeJS.ProcessEnv = { GOAT2_DEV_INSPECT: "1" };
    publishInspectorDecision(env, false);
    assert.equal(env.GOAT2_DEV_INSPECT, undefined);
    publishInspectorDecision(env, true);
    assert.equal(env.GOAT2_DEV_INSPECT, "1");
  });

  it("fails closed: any inspector mention in NODE_OPTIONS removes the variable when the inspector is refused", () => {
    for (const value of [
      "--inspect-brk",
      '"--inspect-brk=127.0.0.1:0"',
      "--inspect_wait=0 --enable-source-maps",
      '--require="/a b/x.js" \\"--inspect\\"',
      "--debug_port=1",
      "--INSPECT",
      '"--in\\spect=127.0.0.1:0"',
      '--in"spect"-brk',
      "--debug\\-port=1",
    ]) {
      const env: NodeJS.ProcessEnv = { NODE_OPTIONS: value };
      assert.equal(stripInspectOptions(env, false), true, value);
      assert.equal(env.NODE_OPTIONS, undefined, value);
    }
  });

  it("passes NODE_OPTIONS on byte for byte when it mentions no inspector, or when the inspector is allowed", () => {
    const untouched = '--require="/path with  spaces/hook.js" --enable-source-maps  --max-old-space-size=4096';
    const env: NodeJS.ProcessEnv = { NODE_OPTIONS: untouched };
    assert.equal(stripInspectOptions(env, false), false);
    assert.equal(env.NODE_OPTIONS, untouched);
    const allowed: NodeJS.ProcessEnv = { NODE_OPTIONS: "--inspect-brk=0" };
    assert.equal(stripInspectOptions(allowed, true), false);
    assert.equal(allowed.NODE_OPTIONS, "--inspect-brk=0");
    const none: NodeJS.ProcessEnv = {};
    assert.equal(stripInspectOptions(none, false), false);
    assert.equal("NODE_OPTIONS" in none, false);
  });

  for (const nodeOptions of ["--inspect-brk=127.0.0.1:0", '"--inspect-brk=127.0.0.1:0"', '"--in\\spect-brk=127.0.0.1:0"']) {
    it(`a stock Node child after the strip of NODE_OPTIONS=${nodeOptions} opens no inspector and does not pause`, { skip: process.platform === "win32" }, async () => {
      const env: NodeJS.ProcessEnv = { ...process.env, NODE_OPTIONS: nodeOptions };
      stripInspectOptions(env, false);
      const child = spawn(process.execPath, ["-e", "console.log(require('node:inspector').url() === undefined ? 'no-inspector' : 'inspector')"], {
        env,
        stdio: ["ignore", "pipe", "pipe"],
      });
      let out = "";
      let err = "";
      child.stdout.on("data", (b: Buffer) => (out += b.toString()));
      child.stderr.on("data", (b: Buffer) => (err += b.toString()));
      const timer = setTimeout(() => child.kill("SIGKILL"), 5000);
      const code = await new Promise<number | null>((resolve) => child.on("exit", (c) => resolve(c)));
      clearTimeout(timer);
      assert.equal(code, 0, `exit ${code}; stdout: ${out}; stderr: ${err}`);
      assert.match(out, /no-inspector/);
      assert.doesNotMatch(err, /Debugger listening/);
    });
  }

  it("a packaged build without the debugging opt-in drops every NODE_OPTIONS, not only inspector ones", () => {
    for (const value of [
      "--require=/tmp/hook.js",
      '--import "data:text/javascript,1"',
      "--experimental-loader=./x.mjs",
      "--max-old-space-size=4096",
      "--inspect-brk",
    ]) {
      const env: NodeJS.ProcessEnv = { NODE_OPTIONS: value };
      assert.equal(scrubNodeOptions(env, false, true), "all", value);
      assert.equal("NODE_OPTIONS" in env, false, value);
    }
    const empty: NodeJS.ProcessEnv = { NODE_OPTIONS: "" };
    assert.equal(scrubNodeOptions(empty, false, true), "all");
    assert.equal("NODE_OPTIONS" in empty, false);
    const none: NodeJS.ProcessEnv = {};
    assert.equal(scrubNodeOptions(none, false, true), null);
  });

  it("a packaged debugging build and an unpackaged run keep the narrower inspector-only rule", () => {
    const debugBuild: NodeJS.ProcessEnv = { NODE_OPTIONS: "--require=/tmp/hook.js --inspect" };
    assert.equal(scrubNodeOptions(debugBuild, true, true), null);
    assert.equal(debugBuild.NODE_OPTIONS, "--require=/tmp/hook.js --inspect");
    const devRun: NodeJS.ProcessEnv = { NODE_OPTIONS: "--require=/tmp/hook.js" };
    assert.equal(scrubNodeOptions(devRun, false, false), null);
    assert.equal(devRun.NODE_OPTIONS, "--require=/tmp/hook.js");
    const devInspect: NodeJS.ProcessEnv = { NODE_OPTIONS: "--inspect-brk" };
    assert.equal(scrubNodeOptions(devInspect, false, false), "inspector");
    assert.equal("NODE_OPTIONS" in devInspect, false);
  });

  it("a stock Node child of a packaged build does not load a --require hook from NODE_OPTIONS", { skip: process.platform === "win32" }, async () => {
    const dir = mkdtempSync(join(tmpdir(), "goat2-node-options-"));
    try {
      const hook = join(dir, "hook.cjs");
      writeFileSync(hook, "console.log('hook-loaded');\n");
      const env: NodeJS.ProcessEnv = { ...process.env, NODE_OPTIONS: `--require=${hook}` };
      scrubNodeOptions(env, false, true);
      const child = spawn(process.execPath, ["-e", "console.log('child-ran')"], { env, stdio: ["ignore", "pipe", "pipe"] });
      let out = "";
      child.stdout.on("data", (b: Buffer) => (out += b.toString()));
      const code = await new Promise<number | null>((resolve) => child.on("exit", (c) => resolve(c)));
      assert.equal(code, 0);
      assert.match(out, /child-ran/);
      assert.doesNotMatch(out, /hook-loaded/);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("installs no SIGUSR1 handler when the inspector is allowed", () => {
    const proc = new EventEmitter();
    assert.equal(installInspectorGuard(proc as unknown as NodeJS.Process, true, () => {}), false);
    assert.equal(proc.listenerCount("SIGUSR1"), 0);
  });

  it("keeps a real process alive and inspector-free when it gets SIGUSR1", { skip: process.platform === "win32" }, async () => {
    const guard = fileURLToPath(new URL("./inspectorGuard.ts", import.meta.url));
    const script = `
      const { installInspectorGuard } = await import(${JSON.stringify(guard)});
      installInspectorGuard(process, false, (line) => console.log(line));
      console.log("ready");
      setTimeout(() => { console.log("alive"); process.exit(0); }, 1500);
    `;
    const child = spawn(process.execPath, ["--input-type=module", "-e", script], { stdio: ["ignore", "pipe", "pipe"] });
    let out = "";
    let err = "";
    child.stdout.on("data", (b: Buffer) => {
      out += b.toString();
      if (out.includes("ready") && !out.includes("sent")) {
        out += "sent\n";
        child.kill("SIGUSR1");
      }
    });
    child.stderr.on("data", (b: Buffer) => (err += b.toString()));
    const code = await new Promise<number | null>((resolve) => child.on("exit", (c) => resolve(c)));
    assert.equal(code, 0, `exit ${code}; stdout: ${out}; stderr: ${err}`);
    assert.match(out, /ignored SIGUSR1/);
    assert.match(out, /alive/);
    assert.doesNotMatch(err, /listening on ws:/);
  });
});
