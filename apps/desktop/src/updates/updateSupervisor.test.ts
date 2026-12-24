import { strict as assert } from "node:assert";
import { spawn, spawnSync, execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { mkdtemp, mkdir, chmod, lstat, readFile, realpath, rename, rm, symlink, writeFile } from "node:fs/promises";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { cleanHostTestEnv } from "../test-fixtures/cleanTestEnv.ts";
import { SWAP_HELPER_SCRIPT } from "./swapHelperScript.ts";
import { handoffPreparedUpdate } from "./handoffPreparedUpdate.ts";
import { computeTreeManifestSha256, type InPlaceUpdateDeps, type InPlaceUpdateRequest, type PreparedUpdateHandle } from "./prepareInPlaceUpdate.ts";
import { findUpdateSupervisor } from "./updateSupervisor.ts";

test("only a regular executable with no group or other write bit is accepted", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat-supervisor-"));
  try {
    const execPath = join(dir, "App.app", "Contents", "MacOS", "App");
    const binary = join(dir, "App.app", "Contents", "Resources", "bin", "goat2-update-supervisor");
    await mkdir(join(dir, "App.app", "Contents", "Resources", "bin"), { recursive: true });
    assert.equal(await findUpdateSupervisor(execPath), null);
    await writeFile(binary, "test", { mode: 0o755 });
    assert.equal(await findUpdateSupervisor(execPath), binary);
    await chmod(binary, 0o775);
    assert.equal(await findUpdateSupervisor(execPath), null);
    await chmod(binary, 0o644);
    assert.equal(await findUpdateSupervisor(execPath), null);
    await rm(binary);
    await symlink(execPath, binary);
    assert.equal(await findUpdateSupervisor(execPath), null);
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test("handoff selects the supervisor only on macOS and falls back on missing or failed spawn", async (t) => {
  for (const scenario of ["missing", "present", "spawn failure", "dies before ready", "hangs before ready", "linux"] as const) {
    await t.test(scenario, async () => {
      const dir = await mkdtemp(join(tmpdir(), "goat-supervisor-handoff-"));
      try {
        const target = join(dir, "App.app"), staged = join(dir, ".App.app.goat2-update-new-abcd"), staging = join(dir, "staging"), updates = join(dir, "updates");
        const execPath = join(target, "Contents/MacOS/App"), supervisor = join(target, "Contents/Resources/bin/goat2-update-supervisor");
        await Promise.all([mkdir(join(target, "Contents/MacOS"), { recursive: true }), mkdir(join(target, "Contents/Resources/bin"), { recursive: true }), mkdir(staged), mkdir(staging), mkdir(updates)]);
        await writeFile(execPath, "app");
        await writeFile(join(staged, "content"), "update");
        if (scenario !== "missing") await writeFile(supervisor, "helper", { mode: 0o755 });
        const oldStat = await lstat(target), stagedStat = await lstat(staged);
        const handle: PreparedUpdateHandle = { version: "1", downloadedFile: "", method: "mac-zip", targetPath: target, targetDevIno: oldStat, stagedPath: staged, stagedDevIno: stagedStat, stagingDir: staging, backupPath: join(dir, "backup"), keepBackup: false, relaunchKind: "open", relaunchPath: target, oldRelaunchPath: target, expectedSealSha256: "", expectedTreeManifestSha256: await computeTreeManifestSha256(staged), preStaged: true, preparedAtMs: oldStat.mtimeMs, releaseStagingClaim: () => {} };
        const request: InPlaceUpdateRequest = { platform: scenario === "linux" ? "linux" : "darwin", downloadedFile: "", updatesDir: updates, processId: process.pid, isPackaged: false, execPath, env: { PATH: "/bin:/usr/bin", GOAT2_HOST_TOKEN: "secret" } };
        const calls: Array<{ file: string; args: readonly string[]; env: NodeJS.ProcessEnv }> = [];
        const unready = scenario.endsWith("before ready");
        let supervisorAlive = scenario === "hangs before ready";
        const killed: number[] = [];
        const deps: InPlaceUpdateDeps = {
          execFile: async () => ({ stdout: "", stderr: "" }),
          spawnDetached: async (file, args, env) => {
            calls.push({ file, args, env });
            if (scenario === "spawn failure" && file === supervisor) throw new Error("spawn failure");
            if (unready && file === "/bin/sh") {
              const { generation } = JSON.parse(await readFile(join(updates, "swap.lock"), "utf8")) as { generation: string };
              await writeFile(join(staging, "helper.ready"), `${generation}:43`);
              return 43;
            }
            return 42;
          },
          killProcess: (pid) => {
            killed.push(pid);
            supervisorAlive = false;
            // It reports ready at the last moment and is gone.
            const { generation } = JSON.parse(readFileSync(join(updates, "swap.lock"), "utf8")) as { generation: string };
            if (scenario === "hangs before ready") writeFileSync(join(staging, "helper.ready"), `${generation}:42`);
          },
          isProcessAlive: (pid) => pid === 42 && supervisorAlive,
          ...(unready ? { waitForHelperReady: true } : {}),
        };
        const result = await handoffPreparedUpdate(handle, { ...request, helperReadyTimeoutMs: 200 }, deps);
        assert.equal(result.kind, "helper-spawned");
        if (unready) {
          assert.equal(result.kind === "helper-spawned" ? result.helperPid : null, 43);
          assert.deepEqual(killed, [42]);
        }
        assert.equal(calls[0]?.file, ["present", "spawn failure"].includes(scenario) || unready ? supervisor : "/bin/sh");
        if (scenario === "spawn failure" || unready) { assert.equal(calls.length, 2); assert.equal(calls[1]?.file, "/bin/sh"); }
        const shellCall = calls.at(-1)!;
        assert.equal(shellCall.args[0], scenario === "present" ? "--handoff-v1" : "-c");
        assert.equal(shellCall.env.GOAT2_HOST_TOKEN, undefined);
      } finally { await rm(dir, { recursive: true, force: true }); }
    });
  }
});

const native = process.platform === "darwin";
if (!native) console.log("NOT RUN: native update supervisor integration requires macOS");

test("real supervisor and swap script follow and safely refuse bundle moves", { skip: !native }, async (t) => {
  const work = join(homedir(), ".cache/goat2/scratch/update-supervisor-integration");
  await mkdir(work, { recursive: true });
  const binary = join(work, "goat2-update-supervisor");
  const source = join(import.meta.dirname, "../../native/update-supervisor");
  try {
    execFileSync("xcrun", ["swiftc", "-O", "-gnone", "-target", `${process.arch === "arm64" ? "arm64" : "x86_64"}-apple-macos13.0`, "-framework", "Foundation", join(source, "main.swift"), join(source, "Relocation.swift"), "-o", binary], { env: cleanHostTestEnv() });
    assert.equal(JSON.parse(execFileSync(binary, ["--probe"], { encoding: "utf8", env: cleanHostTestEnv() })).version, 1);
    assert.equal(spawnSync(binary, ["--invalid-arg"], { env: cleanHostTestEnv() }).status, 64);
    assert.equal(spawnSync(binary, ["--handoff-v1", "-c"], { env: cleanHostTestEnv() }).status, 64);
    for (const scenario of ["unchanged", "moved", "renamed", "trash", "unwritable", "cancelled", "replaced", "replaced after delete", "replaced after move", "replaced without marker", "collision", "folder moved", "host", "timeout"] as const) {
      await t.test(scenario, async (t) => {
        // Bounded: the file proves that its writer got there.
        const waitFor = (path: string) => t.waitFor(() => lstat(path), { interval: 20, timeout: 10_000 });
        const root = await realpath(await mkdtemp(join(tmpdir(), "goat-supervisor-run-")));
        let app: ReturnType<typeof spawn> | undefined;
        let host: ReturnType<typeof spawn> | undefined;
        try {
          const oldParent = join(root, "old"), newParent = join(root, ["trash", "replaced", "replaced without marker"].includes(scenario) ? ".Trash" : "new");
          const target = join(oldParent, "Old.app"), staged = join(oldParent, ".Old.app.goat2-update-new-abcd");
          const movedFolder = join(root, "elsewhere");
          const newTarget = scenario === "folder moved" ? join(movedFolder, "Old.app") : scenario === "renamed" || scenario === "collision" ? join(oldParent, "Renamed.app") : join(newParent, "Moved.app");
          const staging = join(root, "staging"), lock = join(root, "swap.lock"), log = join(root, "helper.log"), relaunch = join(root, "relaunched");
          await Promise.all([mkdir(target, { recursive: true }), mkdir(staged, { recursive: true }), mkdir(newParent, { recursive: true }), mkdir(staging, { recursive: true })]);
          const quoted = `'${relaunch.replaceAll("'", "'\\''")}'`;
          // Appears with its content, so a reader never sees it empty.
          const recorder = `#!/bin/sh\nprintf '%s\\n' "$0" > ${quoted}.tmp && mv ${quoted}.tmp ${quoted}\n`;
          await Promise.all([writeFile(join(target, "content"), "old"), writeFile(join(staged, "content"), "new"), writeFile(join(target, "recorder"), recorder, { mode: 0o755 }), writeFile(join(staged, "recorder"), recorder, { mode: 0o755 }), writeFile(lock, "generation")]);
          const oldStat = await lstat(target), stagedStat = await lstat(staged);
          const manifest = await computeTreeManifestSha256(staged);
          const started = join(root, "app-started");
          app = spawn("/bin/sh", ["-c", 'printf ready > "$1"; exec /bin/sleep 60', "fixture", started], { env: cleanHostTestEnv(), stdio: "ignore" });
          await new Promise<void>((resolve, reject) => { app!.once("spawn", resolve); app!.once("error", reject); });
          await waitFor(started);
          if (scenario === "host") {
            const hostStarted = join(root, "host-started");
            host = spawn("/bin/sh", ["-c", 'printf ready > "$1"; exec /bin/sleep 60', "fixture", hostStarted], { env: cleanHostTestEnv(), stdio: "ignore" });
            await waitFor(hostStarted);
          }
          const positional = [String(app.pid), target, staged, staged, join(oldParent, ".Old.app.goat2-update-old-abcd"), staging, log, "exec", join(target, "recorder"), scenario === "timeout" ? "1" : "10", "delete", "foreground", scenario === "replaced without marker" ? "" : join(staging, "cancel"), host ? String(host.pid) : "", lock, "generation", manifest, "", "", "", `${stagedStat.dev}:${stagedStat.ino}`, `${oldStat.dev}:${oldStat.ino}`, join(target, "recorder"), "", ""];
          const helper = spawn(binary, ["--handoff-v1", "-c", SWAP_HELPER_SCRIPT, "goat2-update-helper", ...positional], { env: cleanHostTestEnv(), stdio: "ignore" });
          const result = new Promise<number | null>((resolve, reject) => { helper.once("error", reject); helper.once("exit", resolve); });
          await waitFor(join(staging, "helper.ready"));
          if (scenario === "replaced after delete") await rm(target, { recursive: true });
          else if (scenario === "folder moved") await rename(oldParent, movedFolder);
          else if (!["unchanged", "cancelled", "host", "timeout"].includes(scenario)) await rename(target, newTarget);
          if (scenario === "collision") await mkdir(join(oldParent, ".Renamed.app.goat2-update-new-abcd"));
          if (scenario === "unwritable") await chmod(newParent, 0o555);
          if (scenario === "cancelled") await writeFile(join(staging, "cancel"), "cancel");
          const replaced = scenario.startsWith("replaced");
          if (replaced) { await mkdir(target); await writeFile(join(target, "content"), "replacement"); }
          const replacement = replaced ? await lstat(target) : null;
          if (scenario !== "timeout") app.kill("SIGTERM");
          if (host) {
            // discipline-allow: test-fixed-sleep gives a helper that wrongly stops waiting the time to show it; a slow machine only passes
            await new Promise((r) => setTimeout(r, 300));
            assert.equal(helper.exitCode, null, "helper still waits for host after app exits");
            host.kill("SIGTERM");
          }
          const code = await result;
          if (scenario === "unwritable") await chmod(newParent, 0o755);
          const installed = ["unchanged", "cancelled", "host", "timeout"].includes(scenario) ? target : newTarget;
          const expected = ["unchanged", "moved", "renamed", "collision", "folder moved", "replaced after move", "host"].includes(scenario) ? "new" : "old";
          if (scenario !== "replaced after delete") assert.equal(await readFile(join(installed, "content"), "utf8"), expected);
          if (replacement !== null) {
            assert.equal(await readFile(join(target, "content"), "utf8"), "replacement");
            assert.equal((await lstat(target)).ino, replacement.ino, "the replacement is the same folder");
          }
          // Without the marker the script never runs, so its lock ages out as after a crash.
          assert.equal(await lstat(lock).then(() => true, () => false), scenario === "replaced without marker", "lock released");
          const stagedNow = scenario === "folder moved" ? join(movedFolder, ".Old.app.goat2-update-new-abcd") : staged;
          assert.equal(await lstat(stagedNow).then(() => true, () => false), false, "staged copy removed");
          if (["unchanged", "moved", "renamed", "collision", "folder moved", "replaced after move", "unwritable", "host"].includes(scenario)) {
            await waitFor(relaunch);
            assert.equal((await readFile(relaunch, "utf8")).trim(), join(installed, "recorder"));
          }
          assert.equal(code, ["trash", "unwritable", "replaced without marker", "timeout"].includes(scenario) ? 1 : 0);
        } finally {
          app?.kill("SIGKILL");
          host?.kill("SIGKILL");
          await chmod(join(root, "new"), 0o755).catch(() => undefined);
          await rm(root, { recursive: true, force: true });
        }
      });
    }
  } finally { await rm(work, { recursive: true, force: true }); }
});
