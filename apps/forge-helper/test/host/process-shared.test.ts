import { test } from "node:test";
import assert from "node:assert/strict";
import { chmod, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import path from "node:path";
import * as Effect from "effect/Effect";
import { sharedProcess } from "../../src/host/process.ts";
import { resolveGitLabBinary } from "../../src/drivers/gitlabRedirectProbe.ts";

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
async function waitFor(check: () => boolean | Promise<boolean>, what: string) {
  const deadline = performance.now() + 10_000;
  while (!(await check())) {
    if (performance.now() >= deadline) throw new Error(`Timed out waiting for ${what}`);
    await sleep(20);
  }
}

test("nine concurrent requests including the GitLab version probe share limits and clean up", { skip: process.platform === "win32" }, async () => {
  const root = path.join(homedir(), ".cache/goat2/scratch/forge", `shared-${process.pid}`);
  await rm(root, { recursive: true, force: true }); await mkdir(root, { recursive: true });
  const readyFile = path.join(root, "probe-ready");
  const git = path.join(root, "git"), glab = path.join(root, "glab");
  await writeFile(git, `#!${process.execPath}\nprocess.stdout.write(String(process.pid)+'\\n');setInterval(()=>{},1000);\n`);
  await writeFile(glab, `#!${process.execPath}\nrequire('node:fs').writeFileSync(${JSON.stringify(readyFile)},String(process.pid));setInterval(()=>{},1000);\n`);
  await chmod(git, 0o700); await chmod(glab, 0o700);
  const probeAbort = new AbortController();
  const probe = resolveGitLabBinary(glab, probeAbort.signal);
  const controllers = Array.from({ length: 8 }, () => new AbortController());
  const started: Array<{ index: number; pid: number }> = [];
  let jobs: Array<Promise<unknown>> = [];
  try {
    let probePid = 0;
    await waitFor(async () => { try { probePid = Number(await readFile(readyFile, "utf8")); return probePid > 0; } catch (error) { if ((error as NodeJS.ErrnoException).code === "ENOENT") return false; throw error; } }, "GitLab probe readiness");
    jobs = controllers.map((controller, index) => Effect.runPromise(sharedProcess.run({
      operation: "shared limit test", command: "git", args: [], cwd: root,
      env: { PATH: `${root}${path.delimiter}${process.env.PATH ?? ""}` }, timeoutMs: 60_000,
      onStdoutChunk: (chunk) => { const pid = Number(Buffer.from(chunk).toString().trim()); if (pid > 0 && !started.some((x) => x.index === index)) started.push({ index, pid }); },
    }), { signal: controller.signal }));
    for (const job of jobs) void job.catch(() => {});
    await waitFor(() => started.length >= 7, "seven Git children ready beside the probe");
    // Bound the absence check only after seven children and the probe have attested readiness.
    const deadline = performance.now() + 1_000;
    while (started.length === 7 && performance.now() < deadline) await sleep(10);
    assert.equal(started.length, 7, "probe must consume one of the eight shared slots");
    controllers[started[0]!.index]!.abort();
    await waitFor(() => started.length === 8, "queued eighth Git child ready");
    probeAbort.abort();
    for (const controller of controllers) controller.abort();
    await Promise.allSettled([...jobs, probe]);
    for (const pid of [probePid, ...started.map((item) => item.pid)]) {
      assert.throws(() => process.kill(pid, 0), { code: "ESRCH" });
    }
  } finally {
    probeAbort.abort();
    for (const controller of controllers) controller.abort();
    await Promise.allSettled([...jobs, probe]);
    await rm(root, { recursive: true, force: true });
  }
});
