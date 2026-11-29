import { spawn } from "node:child_process";
import { EventEmitter } from "node:events";
import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { inspectorAllowed, installInspectorGuard } from "./inspectorGuard.ts";

describe("inspector guard", () => {
  it("allows the inspector only for a debugging build or GOAT2_DEV_INSPECT=1 at run time", () => {
    assert.equal(inspectorAllowed({}, {}), false);
    assert.equal(inspectorAllowed({ GOAT2_DEV_INSPECT: "0" }, { inspect: false }), false);
    assert.equal(inspectorAllowed({}, { inspect: true }), true);
    assert.equal(inspectorAllowed({ GOAT2_DEV_INSPECT: "1" }, {}), true);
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
