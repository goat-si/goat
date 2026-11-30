import { test } from "node:test";
import assert from "node:assert/strict";
import { spawn, execFile } from "node:child_process";
import { mkdir, readFile, rm } from "node:fs/promises";
import { homedir } from "node:os";
import path from "node:path";
import { promisify } from "node:util";
import { fileURLToPath } from "node:url";

const ps = promisify(execFile);
const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
async function waitFor<T>(read: () => Promise<T | undefined>, name: string): Promise<T> {
  const deadline = performance.now() + 10_000;
  for (;;) {
    const value = await read();
    if (value !== undefined) return value;
    if (performance.now() >= deadline) throw new Error(`Timed out waiting for ${name}`);
    await sleep(20);
  }
}
async function filePid(file: string): Promise<number | undefined> {
  try { const pid = Number(await readFile(file, "utf8")); return pid > 0 ? pid : undefined; }
  catch (error) { if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined; throw error; }
}
async function groupMembers(group: number): Promise<Array<{ pid: number; state: string }>> {
  const output = await ps("/bin/ps", ["-e", "-o", "pid=,pgid=,stat="]);
  return output.stdout.split("\n").flatMap((line) => {
    const match = /^\s*(\d+)\s+(\d+)\s+(\S+)/.exec(line);
    return match && Number(match[2]) === group ? [{ pid: Number(match[1]), state: match[3]! }] : [];
  });
}

for (const mode of ["before", "after"] as const) {
  test(`helper death ${mode} handoff closes the watcher lifeline`, { skip: process.platform === "win32" }, async () => {
    const root = path.join(homedir(), ".cache/goat2/scratch/forge", `lifeline-${process.pid}-${mode}`);
    await rm(root, { recursive: true, force: true }); await mkdir(root, { recursive: true });
    const files = ["helper", "child", "descendant", "retire", "group"].map((x) => path.join(root, x));
    const fixture = fileURLToPath(new URL("../fixtures/provider-tree-main.ts", import.meta.url));
    const hooks = fileURLToPath(new URL("../support/v1Hooks.ts", import.meta.url));
    const child = spawn(process.execPath, ["--import", hooks, fixture, ...files, mode], { stdio: ["pipe", "pipe", "pipe"] });
    child.stdin.write(`${JSON.stringify({ id: 1, method: "initialize" })}\n${JSON.stringify({ id: 2, method: "pr.get" })}\n`);
    const owned = new Set<number>();
    try {
      await waitFor(() => filePid(files[0]!), "helper readiness");
      const group = await waitFor(() => filePid(files[4]!), "watcher readiness");
      let members = await groupMembers(group);
      assert.ok(members.some((member) => member.pid === group));
      if (mode === "before") {
        assert.ok(members.length >= 2, "wrapper and watcher started");
        if (process.platform === "linux") for (const member of members) {
          const env = await readFile(`/proc/${member.pid}/environ`);
          assert.equal(env.includes(Buffer.from("synthetic-provider-token")), false);
        }
      } else {
        await waitFor(() => filePid(files[1]!), "provider readiness");
        await waitFor(() => filePid(files[2]!), "reparented descendant readiness");
        members = await groupMembers(group);
      }
      for (const member of members) owned.add(member.pid);
      child.kill("SIGKILL");
      await waitFor(async () => (await groupMembers(group)).every((member) => member.state.startsWith("Z")) ? true : undefined, "provider group cleanup");
      owned.clear();
      if (mode === "before") {
        assert.equal(await filePid(files[1]!), undefined, "CLI never started");
        assert.equal(await filePid(files[2]!), undefined, "no descendant started");
      }
    } finally {
      if (child.exitCode === null && child.signalCode === null) child.kill("SIGKILL");
      for (const pid of owned) {
        try { process.kill(pid, "SIGKILL"); } catch (error) { if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error; }
      }
      await rm(root, { recursive: true, force: true });
    }
  });
}
