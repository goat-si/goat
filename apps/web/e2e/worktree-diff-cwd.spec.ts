import { expect, test } from "@playwright/test";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";

const hostBin = process.env.GOAT2_HOST_BIN ?? path.resolve(import.meta.dirname, "../../../target/debug/goat2-host");
const recording = path.resolve(import.meta.dirname, "../../../crates/goat2-engine-codex/tests/fixtures/codex-0.167.0/basic.json");

async function stopHost(host: ChildProcess) {
  if (!host.pid || host.exitCode !== null || host.signalCode !== null) return;
  await new Promise<void>((resolve) => {
    const timer = setTimeout(() => host.kill("SIGKILL"), 5_000);
    host.once("exit", () => { clearTimeout(timer); resolve(); });
    host.kill("SIGTERM");
  });
}

test("worktree turn and Changes diff use the agent workspace", async ({ page }, testInfo) => {
  test.setTimeout(120_000);
  test.skip(!existsSync(hostBin), "build goat2-host to run the real-host worktree diff test");
  const scratch = path.join(homedir(), ".cache/goat2/scratch/cs", `worktree-diff-cwd-${testInfo.parallelIndex}`);
  rmSync(scratch, { recursive: true, force: true });
  const repo = path.join(scratch, "repo");
  mkdirSync(repo, { recursive: true });
  let host: ChildProcess | undefined;
  try {
    const git = (...args: string[]) => execFileSync("git", ["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", ...args], { cwd: repo });
    git("init", "-q", "-b", "main");
    writeFileSync(path.join(repo, "file2.txt"), "base content\n");
    git("add", "file2.txt");
    git("commit", "-qm", "base");
    expect(git("status", "--porcelain").toString()).toBe("");

    const fake = path.join(scratch, "fake-codex.cjs");
    writeFileSync(fake, `#!${process.execPath}
const fs = require("node:fs");
const readline = require("node:readline");
const entries = JSON.parse(fs.readFileSync(${JSON.stringify(recording)}, "utf8")).entries;
const response = (id) => structuredClone(entries.find(e => e.type === "emit_inbound" && e.frame.id === id).frame.result);
const notice = method => structuredClone(entries.find(e => e.type === "emit_inbound" && e.frame.method === method).frame.params);
const send = frame => process.stdout.write(JSON.stringify(frame) + "\\n");
fs.writeFileSync(${JSON.stringify(path.join(scratch, "fake-ready"))}, "ready");
readline.createInterface({ input: process.stdin }).on("line", line => {
  const request = JSON.parse(line);
  if (request.id == null) return;
  let result;
  switch (request.method) {
    case "initialize": result = response(1); break;
    case "thread/start": result = response(2); break;
    case "config/read": result = response(3); break;
    case "turn/start": {
      const cwd = request.params.cwd;
      fs.writeFileSync(require("node:path").join(cwd, "file2.txt"), "edited in worktree\\n");
      fs.writeFileSync(${JSON.stringify(path.join(scratch, "agent-cwd"))}, cwd);
      result = response(4);
      send({ id: request.id, result });
      send({ method: "turn/started", params: notice("turn/started") });
      send({ method: "item/completed", params: entries.filter(e => e.type === "emit_inbound" && e.frame.method === "item/completed").at(-1).frame.params });
      send({ method: "turn/completed", params: notice("turn/completed") });
      return;
    }
    case "account/read": result = { account: null, requiresOpenaiAuth: false }; break;
    case "model/list": result = { data: [], nextCursor: null }; break;
    default: send({ id: request.id, error: { code: -32601, message: "unsupported method" } }); return;
  }
  send({ id: request.id, result });
});
`, { mode: 0o755 });

    const forgeStub = path.join(scratch, "forge-stub.cjs");
    writeFileSync(forgeStub, "process.stdin.resume();\n");
    const token = "worktree-diff-test-token";
    const running = spawn(hostBin, ["serve", "--data-dir", path.join(scratch, "data"), "--port", "0"], {
      env: { ...process.env, GOAT2_ENGINE: "codex", GOAT2_CODEX_BIN: fake, GOAT2_FORGE_HELPER_NODE: process.execPath, GOAT2_FORGE_HELPER_ENTRY: forgeStub, GOAT2_HOST_TOKEN: token, GOAT2_SHELL_PROBE: "0", GOAT2_DEV_ALLOWED_ORIGINS: `http://localhost:${process.env.GOAT2_WEB_PORT ?? "5733"}` },
      stdio: ["ignore", "pipe", "pipe"],
    });
    host = running;
    running.stderr.resume();
    const ready = await new Promise<{ wsUrl: string }>((resolve, reject) => {
      const lines = createInterface({ input: running.stdout });
      const timer = setTimeout(() => finish(new Error("host did not become ready")), 20_000);
      const finish = (error?: Error, value?: { wsUrl: string }) => {
        clearTimeout(timer);
        lines.close();
        running.removeListener("error", onError);
        running.removeListener("exit", onExit);
        if (error) reject(error); else resolve(value!);
      };
      const onError = (error: Error) => finish(error);
      const onExit = (code: number | null) => finish(new Error(`host exited before ready: ${code}`));
      running.once("error", onError);
      running.once("exit", onExit);
      lines.once("line", (line) => {
        try { finish(undefined, JSON.parse(line)); } catch { finish(new Error("invalid host readiness line")); }
      });
    });
    const hostRecord = JSON.parse(readFileSync(path.join(scratch, "data", "host.json"), "utf8"));
    expect(hostRecord.pid).toBe(running.pid);
    expect(hostRecord.port).toBe(Number(new URL(ready.wsUrl).port));
    expect(hostRecord.token).toBe(token);
    await page.goto(`/?host=${encodeURIComponent(ready.wsUrl)}&token=${encodeURIComponent(token)}`);
    const threadId = await page.evaluate(({ url, token, repo }) => new Promise<string>((resolve, reject) => {
      const ws = new WebSocket(`${url}?token=${encodeURIComponent(token)}`);
      const timer = setTimeout(() => { ws.close(); reject(new Error("start_thread timed out")); }, 20_000);
      ws.onerror = () => { clearTimeout(timer); ws.close(); reject(new Error("host connection failed")); };
      ws.onopen = () => ws.send(JSON.stringify({ type: "open_project_folder", reqId: "project", clientRequestId: "worktree-diff-project", workspaceRoot: repo }));
      ws.onmessage = (event) => {
        const frame = JSON.parse(event.data);
        if (frame.reqId === "project") {
          if (!frame.ok || !frame.value?.projectOpened?.project?.id) {
            clearTimeout(timer); ws.close(); reject(new Error("open_project_folder failed")); return;
          }
          ws.send(JSON.stringify({ type: "start_thread", reqId: "start", clientRequestId: "worktree-diff", kind: "user", title: "Worktree diff test", projectId: frame.value.projectOpened.project.id, modelSelection: { instanceId: "codex", model: "gpt-6-luna" }, runtimeMode: "full-access", cwd: repo, workspaceStrategy: { type: "worktree", branch: "wt-diff-test", baseRef: "HEAD", startFromOrigin: false }, text: "Edit the file" }));
          return;
        }
        if (frame.reqId !== "start") return;
        clearTimeout(timer);
        ws.close();
        if (!frame.ok) reject(new Error(JSON.stringify(frame))); else resolve(frame.value.threadId);
      };
    }), { url: ready.wsUrl, token, repo });

    await expect.poll(() => existsSync(path.join(scratch, "fake-ready")), { timeout: 30_000 }).toBe(true);
    await expect.poll(() => existsSync(path.join(scratch, "agent-cwd")), { timeout: 30_000 }).toBe(true);
    const cwd = readFileSync(path.join(scratch, "agent-cwd"), "utf8");
    expect(cwd).not.toBe(repo);
    expect(readFileSync(path.join(cwd, "file2.txt"), "utf8")).toBe("edited in worktree\n");
    expect(readFileSync(path.join(repo, "file2.txt"), "utf8")).toBe("base content\n");
    expect(git("status", "--porcelain").toString()).toBe("");
    expect(execFileSync("git", ["branch", "--show-current"], { cwd }).toString().trim()).toBe("wt-diff-test");

    await page.setViewportSize({ width: 1440, height: 900 });
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    const settled = page.getByTestId("sidebar-settled-shelf-toggle");
    if (await settled.isVisible()) await settled.click();
    const row = page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid=sidebar-row-card]`);
    await expect(row).toBeVisible();
    await row.click();
    const card = page.locator("[data-changed-files-card]");
    await expect(card).toBeVisible({ timeout: 30_000 });
    await expect(card).toHaveAttribute("data-changed-files-state", "collapsed");
    await card.locator("[data-changed-files-header] button").first().click();
    await expect(card.locator('[data-changed-file-row="file2.txt"]')).toBeVisible({ timeout: 30_000 });
    const details = page.locator("[data-thread-details-panel]");
    if (!(await details.isVisible())) {
      await page.getByRole("button", { name: "Toggle thread details panel" }).click();
    }
    await expect(details).toBeVisible();
    const changes = details.locator("[data-changes-action]");
    await expect(changes).toContainText("+1", { timeout: 30_000 });
    await expect(changes).toContainText("-1");
    await changes.click();
    const diffTab = page.locator("[data-right-panel-tabbar]").getByRole("tab", { name: /^Diff/ });
    await expect(diffTab).toBeVisible();
    await diffTab.click();
    await expect(diffTab).toHaveAttribute("aria-selected", "true");
    const panel = page.locator("[data-right-panel-surface-content]");
    const scope = page.getByRole("button", { name: /^Diff scope:/ });
    for (const name of ["This turn", "Thread", "Uncommitted"] as const) {
      await scope.click();
      await page.getByRole("menuitemradio", { name, exact: true }).click();
      await expect(scope).toHaveText(name);
      await expect(panel).toContainText("file2.txt");
      const expand = panel.getByRole("button", { name: "Expand file2.txt" });
      if (await expand.isVisible()) await expand.click();
      await expect(panel.getByText("edited in worktree", { exact: false }).first()).toBeVisible();
    }
    expect(git("status", "--porcelain").toString()).toBe("");
  } finally {
    if (host) await stopHost(host);
    rmSync(scratch, { recursive: true, force: true });
  }
});
