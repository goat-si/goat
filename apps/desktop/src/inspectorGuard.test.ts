import { spawn } from "node:child_process";
import { EventEmitter } from "node:events";
import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { inspectorAllowed, installInspectorGuard, publishInspectorDecision } from "./inspectorGuard.ts";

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
