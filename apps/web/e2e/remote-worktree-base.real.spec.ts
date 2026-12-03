import { expect, test } from "@playwright/test";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, readFileSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";
import { createInterface } from "node:readline";

const repo = resolve(process.cwd(), "../..");
const root = resolve(homedir(), ".cache/goat2/scratch/n7/remote-worktree-base-e2e");
const port = Number(process.env.GOAT2_WEB_PORT ?? 5747);
const origins = `http://127.0.0.1:${port},http://localhost:${port}`;
const token = "n7-remote-base-test";

function initGitRepo(work: string) {
  mkdirSync(work, { recursive: true });
  const git = (args: string[]) =>
    execFileSync("git", args, {
      cwd: work,
      env: { ...process.env, GIT_CONFIG_GLOBAL: resolve(work, ".no-global"), GIT_CONFIG_NOSYSTEM: "1" },
    });
  git(["init", "-q", "-b", "main"]);
  git([
    "-c", "user.name=T",
    "-c", "user.email=t@goat.invalid",
    "-c", "commit.gpgsign=false",
    "commit", "--allow-empty", "-q", "-m", "init",
  ]);
  git(["remote", "add", "origin", "https://example.invalid/repo.git"]);
  git(["update-ref", "refs/remotes/origin/main", "HEAD"]);
  git(["update-ref", "refs/remotes/origin/release/v2", "HEAD"]);
  git(["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"]);
  git(["checkout", "-q", "-b", "feature/ui-base"]);
}

test("real goat2-host serves list_refs with machine and seeds New worktree base in the UI", async ({ page }) => {
  rmSync(root, { recursive: true, force: true });
  mkdirSync(root, { recursive: true });
  const run = resolve(root, `run-${process.pid}`);
  mkdirSync(run);
  const work = resolve(run, "repo");
  initGitRepo(work);

  const host = spawn(resolve(repo, "target/debug/goat2-host"), [], {
    cwd: repo,
    stdio: ["pipe", "pipe", "ignore"],
    env: {
      ...process.env,
      GOAT2_DATA_DIR: resolve(run, "data"),
      GOAT2_HOST_PORT: "0",
      GOAT2_HOST_TOKEN: token,
      GOAT2_DEV_ALLOWED_ORIGINS: origins,
      GOAT2_FORGE_HELPER_NODE: process.execPath,
      GOAT2_FORGE_HELPER_ENTRY: resolve(repo, "apps/forge-helper/src/index.ts"),
    },
  });
  let socket: WebSocket | undefined;
  try {
    const lines = createInterface({ input: host.stdout! });
    let readyTimer: ReturnType<typeof setTimeout> | undefined;
    const [line] = await Promise.race([
      once(lines, "line") as Promise<[string]>,
      once(host, "exit").then(() => { throw new Error("Host exited before readiness"); }),
      new Promise<never>((_, reject) => { readyTimer = setTimeout(() => reject(new Error("Host readiness timed out")), 10_000); }),
    ]).finally(() => { if (readyTimer) clearTimeout(readyTimer); });
    lines.close();
    host.stdout!.resume();
    const { wsUrl } = JSON.parse(line) as { wsUrl: string };
    socket = new WebSocket(`${wsUrl}?token=${encodeURIComponent(token)}`);
    await once(socket, "open");
    const pending = new Map<string, { resolve: (frame: any) => void; reject: (err: Error) => void }>();
    socket.addEventListener("message", (event) => {
      const frame = JSON.parse(String(event.data));
      const waiter = pending.get(frame.reqId);
      if (waiter) {
        pending.delete(frame.reqId);
        waiter.resolve(frame);
      }
    });
    socket.addEventListener("close", () => {
      for (const [, waiter] of pending) waiter.reject(new Error("Host WebSocket closed"));
      pending.clear();
    });
    const send = (frame: Record<string, unknown> & { reqId: string }) => {
      let timer: ReturnType<typeof setTimeout> | undefined;
      return new Promise<any>((resolveFrame, rejectFrame) => {
        pending.set(frame.reqId, { resolve: resolveFrame, reject: rejectFrame });
        timer = setTimeout(() => {
          pending.delete(frame.reqId);
          rejectFrame(new Error(`Timed out waiting for ${frame.reqId}`));
        }, 10_000);
        socket!.send(JSON.stringify(frame));
      }).finally(() => { if (timer) clearTimeout(timer); });
    };

    const created = await send({
      type: "create_project",
      reqId: "p1",
      clientRequestId: "p1",
      title: "Base picker fixture",
      workspaceRoot: work,
    });
    expect(created.ok).toBe(true);

    // Real host resolves a machine ref naming itself locally and returns real git refs.
    const selfNodeId = readFileSync(resolve(run, "data/environment-id"), "utf8").trim();
    const selfRefs = await send({
      type: "list_refs",
      reqId: "r-self",
      clientRequestId: "r-self",
      cwd: work,
      machine: { nodeId: selfNodeId, name: "This Mac" },
    });
    expect(selfRefs.ok).toBe(true);
    expect(selfRefs.value.listRefs.isRepo).toBe(true);
    expect(selfRefs.value.listRefs.refs.some((r: { name: string; isDefault: boolean }) => r.name === "main" && r.isDefault)).toBe(true);

    // Real host refuses an unreachable remote peer cleanly on list_refs with machine.
    const missingPeer = await send({
      type: "list_refs",
      reqId: "r-missing",
      clientRequestId: "r-missing",
      cwd: work,
      machine: { nodeId: "unreachable-studio", name: "Studio" },
    });
    expect(missingPeer.ok).toBe(false);
    expect(missingPeer.error.reason).toBe("not_available");

    await page.goto(`/?host=${encodeURIComponent(wsUrl)}&token=${encodeURIComponent(token)}`);
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    const toolbar = page.locator("[data-new-thread-toolbar]");
    await expect(toolbar).toBeVisible({ timeout: 20_000 });
    await toolbar.locator("[data-composer-context-control]").filter({ hasText: "Local" }).first().click();
    await page.getByRole("menuitemradio", { name: "New worktree" }).click();

    const picker = toolbar.getByRole("combobox", { name: /^Branch:/ });
    await expect(picker).toHaveAccessibleName("Branch: From main (remote)", { timeout: 15_000 });
    await picker.click();
    const featureOption = page.getByRole("option", { name: /^feature\/\s*ui-base current$/ });
    await expect(featureOption).toBeVisible();
    await featureOption.click();
    await expect(picker).toHaveAccessibleName("Branch: From feature/ui-base (remote)");
  } finally {
    socket?.close();
    const exited = host.exitCode !== null || host.signalCode !== null
      ? Promise.resolve()
      : once(host, "exit").then(() => {});
    host.stdin?.end();
    let stopTimer: ReturnType<typeof setTimeout> | undefined;
    const graceful = await Promise.race([
      exited.then(() => true),
      new Promise<false>((done) => { stopTimer = setTimeout(() => done(false), 5000); }),
    ]).finally(() => { if (stopTimer) clearTimeout(stopTimer); });
    if (!graceful) {
      host.kill("SIGKILL");
      await exited;
    }
    rmSync(run, { recursive: true, force: true });
  }
});
