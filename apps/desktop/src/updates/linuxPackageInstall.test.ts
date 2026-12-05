import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PassThrough } from "node:stream";
import { test } from "node:test";
import { spawn } from "node:child_process";
import { runLinuxPackageInstaller } from "./linuxPackageInstall.ts";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";

for (const code of [0, 126, 127]) test(`package helper receives only approved environment and handles exit ${code}`, async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-linux-install-"));
  try {
    const file = join(dir, "payload.deb");
    await writeFile(file, "package bytes");
    let bytes = "";
    const fakeSpawn = ((command: string, args: string[], options: { env: NodeJS.ProcessEnv }) => {
      assert.equal(command, "/usr/bin/pkexec");
      assert.deepEqual(args, ["--disable-internal-agent", "/opt/goat2-desktop/install-update", Buffer.from("sig").toString("base64")]);
      assert.deepEqual(options.env, { PATH: "/usr/bin:/bin", DISPLAY: ":9", XDG_RUNTIME_DIR: "/run/user/123" });
      const child = new EventEmitter() as EventEmitter & { stdin: PassThrough };
      child.stdin = new PassThrough();
      child.stdin.on("data", (chunk: Buffer) => { bytes += chunk.toString(); });
      child.stdin.on("end", () => child.emit("close", code));
      return child;
    }) as unknown as typeof spawn;
    const run = runLinuxPackageInstaller("/opt/goat2-desktop/install-update", file, Buffer.from("sig"), fakeSpawn,
      { DISPLAY: ":9", XDG_RUNTIME_DIR: "/run/user/123", GOAT2_HOST_TOKEN: "secret", ELECTRON_RUN_AS_NODE: "1", PATH: "/untrusted" });
    if (code === 0) await run;
    else await assert.rejects(run, (error: unknown) => error instanceof UpdateDiagnostic && error.textId === (code === 126 ? "updateLinuxInstallCancelled" : "updateLinuxInstallFailed"));
    assert.equal(bytes, "package bytes");
  } finally { await rm(dir, { recursive: true, force: true }); }
});
