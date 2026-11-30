import assert from "node:assert/strict";
import { chmod, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { makeGitLabAdapter } from "../../src/drivers/gitlab.ts";
import { createV1Driver, parseV1Settings } from "../../src/drivers/registry.ts";
import { makeProviderRuntime, type ProviderRuntime } from "../../src/drivers/runtime.ts";
import type { ProviderAdapterFactory } from "../../src/drivers/types.ts";
import { ForgeError } from "../../src/protocol.ts";

test("registry disposal interrupts real GitLab version resolution and redirect probe", async (t) => {
  for (const phase of ["version", "probe"] as const) {
    const root = join(homedir(), ".cache", "goat2", "scratch", "forge"); await mkdir(root, { recursive: true });
    const dir = await mkdtemp(join(root, "gitlab-generation-"));
    const bin = join(dir, "fake-glab.mjs"), ready = join(dir, "ready");
    await writeFile(bin, `#!/usr/bin/env node\nimport { writeFileSync } from "node:fs";\nconst args = process.argv.slice(2);\nif (args[0] === "--version" && ${JSON.stringify(phase)} !== "version") console.log("glab version 9.9.9");\nelse { writeFileSync(${JSON.stringify(ready)}, String(process.pid)); setInterval(() => {}, 1000); }\n`);
    await chmod(bin, 0o755);
    const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
    let generation: AbortSignal | undefined;
    const factories: Record<string, ProviderAdapterFactory> = {
      gitlab: async (rt: ProviderRuntime, signal?: AbortSignal) => {
        generation = signal;
        return makeGitLabAdapter(rt, { executable: bin, ...(signal ? { signal } : {}) });
      },
    };
    const driver = createV1Driver(parseV1Settings(undefined), { runtime, factories });
    const controller = new AbortController();
    const key = { cwd: dir, host: "example.test", repository: "a/b", number: 1 };
    const credential = { provider: "gitlab", origin: "https://example.test", account: "alice", sourceFingerprint: "synthetic", value: "synthetic-token" };
    const cancelled = driver.getPullRequest(key, controller.signal, { credential }).then(() => null, (error) => error);
    const waiting = driver.getPullRequest(key, new AbortController().signal, { credential }).then(() => null, (error) => error);
    let pid: number | undefined;
    try {
      const readyBy = Date.now() + 10_000;
      while (Date.now() < readyBy) {
        try { pid = Number(await readFile(ready, "utf8")); break; }
        catch { await new Promise((resolve) => setTimeout(resolve, 20)); }
      }
      assert.ok(pid, `fake glab did not start ${phase}`);
      controller.abort();
      const cancelledError = await cancelled;
      assert.ok(cancelledError instanceof ForgeError && cancelledError.code === "cancelled");
      assert.ok(generation, "factory must receive the generation signal");
      assert.equal(generation.aborted, false);
      const disposing = driver.dispose();
      assert.equal(generation.aborted, true);
      await disposing;
      const waitingError = await waiting;
      assert.ok(waitingError instanceof ForgeError && waitingError.code === "unavailable");
      assert.throws(() => process.kill(pid!, 0), { code: "ESRCH" });
    } finally {
      controller.abort();
      if (pid) { try { process.kill(pid, "SIGKILL"); } catch { /* already gone */ } }
      await driver.dispose(); await cancelled; await waiting;
      await rm(dir, { recursive: true, force: true });
    }
  }
});

test("runtime disposal also aborts a directly constructed GitLab probe", async () => {
  const root = join(homedir(), ".cache", "goat2", "scratch", "forge"); await mkdir(root, { recursive: true });
  const dir = await mkdtemp(join(root, "gitlab-runtime-generation-"));
  const bin = join(dir, "fake-glab.mjs"), ready = join(dir, "ready");
  await writeFile(bin, `#!/usr/bin/env node\nimport { writeFileSync } from "node:fs";\nif (process.argv[2] === "--version") console.log("glab version 9.9.9");\nelse { writeFileSync(${JSON.stringify(ready)}, String(process.pid)); setInterval(() => {}, 1000); }\n`);
  await chmod(bin, 0o755);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  const operation = makeGitLabAdapter(runtime, { executable: bin }).then(() => null, (error) => error);
  let pid: number | undefined, disposed = false;
  try {
    const readyBy = Date.now() + 10_000;
    while (Date.now() < readyBy) {
      try { pid = Number(await readFile(ready, "utf8")); break; }
      catch { await new Promise((resolve) => setTimeout(resolve, 20)); }
    }
    assert.ok(pid, "fake glab did not start the probe");
    await runtime.dispose(); disposed = true;
    const error = await operation;
    assert.ok(error instanceof ForgeError && error.code === "unavailable");
    assert.throws(() => process.kill(pid!, 0), { code: "ESRCH" });
  } finally {
    if (pid) { try { process.kill(pid, "SIGKILL"); } catch { /* already gone */ } }
    if (!disposed) await runtime.dispose();
    await operation;
    await rm(dir, { recursive: true, force: true });
  }
});
