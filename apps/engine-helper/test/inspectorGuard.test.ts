import { spawn } from "node:child_process";
import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";

import { guardInspector } from "../src/inspectorGuard.ts";

const guard = fileURLToPath(new URL("../src/inspectorGuard.ts", import.meta.url));

/** Runs a Node child that installs the guard, optionally sends it SIGUSR1, and reports what it saw. */
async function runGuarded(opts: { readonly env: NodeJS.ProcessEnv; readonly nodeArgs: readonly string[]; readonly signal: boolean }) {
  const script = `
    const inspector = await import("node:inspector");
    const { guardInspector } = await import(${JSON.stringify(guard)});
    const before = inspector.url() !== undefined;
    const active = guardInspector(process, (line) => console.log(line));
    console.log(JSON.stringify({ ready: true, before, active, after: inspector.url() !== undefined }));
    setTimeout(() => { console.log(JSON.stringify({ alive: true, end: inspector.url() !== undefined })); process.exit(0); }, 1500);
  `;
  const child = spawn(process.execPath, [...opts.nodeArgs, "--input-type=module", "-e", script], {
    env: opts.env,
    stdio: ["ignore", "pipe", "pipe"],
  });
  let out = "";
  let err = "";
  let sent = false;
  child.stdout.on("data", (b: Buffer) => {
    out += b.toString();
    if (opts.signal && !sent && out.includes('"ready":true')) {
      sent = true;
      child.kill("SIGUSR1");
    }
  });
  child.stderr.on("data", (b: Buffer) => (err += b.toString()));
  const code = await new Promise<number | null>((resolve) => child.on("exit", (c) => resolve(c)));
  return { code, out, err };
}

const unixOnly = { skip: process.platform === "win32" };

describe("engine helper inspector guard", () => {
  it("installs nothing when the app is a debugging build", () => {
    const listeners: string[] = [];
    const active = guardInspector({ env: { GOAT2_DEV_INSPECT: "1" }, on: (event) => listeners.push(event) }, () => {}, {
      url: () => "ws://127.0.0.1:9229/x",
      close: () => assert.fail("must not close a permitted inspector"),
    });
    assert.equal(active, false);
    assert.deepEqual(listeners, []);
  });

  it("ignores SIGUSR1 and closes an inspector opened at startup otherwise", () => {
    const listeners: string[] = [];
    let closed = 0;
    const lines: string[] = [];
    const active = guardInspector({ env: {}, on: (event) => listeners.push(event) }, (line) => lines.push(line), {
      url: () => "ws://127.0.0.1:9229/x",
      close: () => (closed += 1),
    });
    assert.equal(active, true);
    assert.deepEqual(listeners, ["SIGUSR1"]);
    assert.equal(closed, 1);
    assert.equal(lines.length, 1);
  });

  it("keeps a real helper process alive and inspector-free after SIGUSR1", unixOnly, async () => {
    const env = { ...process.env };
    delete env["GOAT2_DEV_INSPECT"];
    delete env["NODE_OPTIONS"];
    const { code, out, err } = await runGuarded({ env, nodeArgs: [], signal: true });
    assert.equal(code, 0, `exit ${code}; stdout: ${out}; stderr: ${err}`);
    assert.match(out, /ignored SIGUSR1/);
    assert.match(out, /"alive":true,"end":false/);
    assert.doesNotMatch(err, /Debugger listening/);
  });

  it("closes an inspector that --inspect opened before the guard ran", unixOnly, async () => {
    const env = { ...process.env };
    delete env["GOAT2_DEV_INSPECT"];
    delete env["NODE_OPTIONS"];
    const { code, out, err } = await runGuarded({ env, nodeArgs: ["--inspect=127.0.0.1:0"], signal: false });
    assert.equal(code, 0, `exit ${code}; stdout: ${out}; stderr: ${err}`);
    assert.match(out, /"before":true,"active":true,"after":false/);
    assert.match(out, /"alive":true,"end":false/);
  });
});
