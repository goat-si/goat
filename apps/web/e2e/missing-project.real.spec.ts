import { expect, test } from "@playwright/test";
import { spawn, execFileSync } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, renameSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";
import { createInterface } from "node:readline";

const repo = resolve(process.cwd(), "../..");
const root = resolve(homedir(), ".cache/goat2/scratch/df1/missing-project-e2e");
const origin = `http://127.0.0.1:${Number(process.env.GOAT2_WEB_PORT ?? 5738)}`;
const token = "df1-missing-project-test";

test("real host reports moved and deleted workspace", async ({ page }) => {
  // This fixture owns this directory and removes it after the host stops.
  mkdirSync(root, { recursive: true });
  const run = resolve(root, `run-${process.pid}`);
  mkdirSync(run);
  const work = resolve(run, "project");
  const moved = resolve(run, "moved");
  mkdirSync(work);
  execFileSync("git", ["init", "-q", work]);
  const host = spawn(resolve(repo, "target/debug/goat2-host"), [], {
    cwd: repo, stdio: ["pipe", "pipe", "ignore"],
    env: { ...process.env, GOAT2_DATA_DIR: resolve(run, "data"), GOAT2_HOST_PORT: "0", GOAT2_HOST_TOKEN: token, GOAT2_DEV_ALLOWED_ORIGINS: origin,
      GOAT2_FORGE_HELPER_NODE: process.execPath, GOAT2_FORGE_HELPER_ENTRY: resolve(repo, "apps/forge-helper/dist/main.js") },
  });
  let socket: WebSocket | undefined;
  try {
    const lines = createInterface({ input: host.stdout! });
    const [line] = await Promise.race([once(lines, "line") as Promise<[string]>, once(host, "exit").then(() => { throw new Error("Host exited before readiness"); }), new Promise<never>((_, reject) => setTimeout(() => reject(new Error("Host readiness timed out")), 10_000))]);
    lines.close(); host.stdout!.resume();
    const { wsUrl } = JSON.parse(line) as { wsUrl: string };
    socket = new WebSocket(`${wsUrl}?token=${encodeURIComponent(token)}`);
    await once(socket, "open");
    const pending = new Map<string, (frame: any) => void>();
    socket.addEventListener("message", (event) => { const frame = JSON.parse(String(event.data)); const resolveFrame = pending.get(frame.reqId); if (resolveFrame) { pending.delete(frame.reqId); resolveFrame(frame); } });
    const command = async (frame: Record<string, unknown> & { reqId: string }) => {
      const response = new Promise<any>((resolveFrame) => pending.set(frame.reqId, resolveFrame));
      socket!.send(JSON.stringify(frame));
      const result = await response;
      if (!result.ok) throw new Error(`Host rejected ${String(frame.type)}: ${JSON.stringify(result.error)}`);
      return result.value;
    };
    const created = await command({ type: "create_project", reqId: "project", clientRequestId: "project", title: "Missing workspace fixture", workspaceRoot: work });
    const projectId = created.projectCreated.id as string;
    const thread = await command({ type: "start_thread", reqId: "thread", clientRequestId: "thread", kind: "user", title: "Workspace fixture thread", cwd: work, projectId, modelSelection: { instanceId: "codex", model: "test-model" } });
    const normal = await command({ type: "git_status", reqId: "normal", clientRequestId: "normal", cwd: work, threadId: thread.threadId });
    expect(normal.gitStatus.isRepo).toBe(true);
    await page.goto(`/?host=${encodeURIComponent(wsUrl)}&token=${encodeURIComponent(token)}`);
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await page.getByRole("button", { name: /^Threads 1$/ }).click();
    await page.getByText("Workspace fixture thread", { exact: true }).first().click();
    const version = page.locator('[aria-label="Version Control"]');
    if (!await version.isVisible()) await page.getByRole("button", { name: "Toggle thread details panel" }).click();
    await expect(version.locator('[data-thread-panel-run-context]')).toBeVisible({ timeout: 20_000 });
    renameSync(work, moved);
    await page.getByRole("button", { name: "Toggle thread details panel" }).click();
    await expect(version).not.toBeVisible();
    await page.getByRole("button", { name: "Toggle thread details panel" }).click();
    await expect(version.getByText(/Workspace folder is unavailable/)).toBeVisible();
    await expect(version.getByRole("button", { name: "Project settings" })).toBeVisible();
    rmSync(moved, { recursive: true });
    await page.getByRole("button", { name: "Toggle thread details panel" }).click();
    await expect(version).not.toBeVisible();
    await page.reload();
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    const fold = page.getByRole("button", { name: /^Threads 1$/ });
    if (await fold.getAttribute("aria-expanded") !== "true") await fold.click();
    await page.getByText("Workspace fixture thread", { exact: true }).first().click();
    await page.getByRole("button", { name: "Toggle thread details panel" }).click();
    await expect(version.getByText(/Workspace folder is unavailable/)).toBeVisible();
    await version.getByRole("button", { name: "Project settings" }).click();
    await expect(page.locator('[data-settings-page="projects"]')).toBeVisible();
    await expect(page.getByLabel("Project", { exact: true })).toHaveValue(projectId);
  } finally {
    socket?.close();
    const exited = host.exitCode !== null || host.signalCode !== null ? Promise.resolve() : once(host, "exit").then(() => {});
    host.stdin?.end();
    const graceful = await Promise.race([exited.then(() => true), new Promise<false>((done) => setTimeout(() => done(false), 5000))]);
    if (!graceful) { host.kill("SIGKILL"); await exited; }
    rmSync(run, { recursive: true, force: true });
  }
});
