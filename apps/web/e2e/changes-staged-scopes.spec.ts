import { expect, test } from "@playwright/test";
import { spawn, execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";

const hostBin =
  process.env.GOAT2_HOST_BIN ?? path.resolve(import.meta.dirname, "../../../target/debug/goat2-host");
test.skip(!existsSync(hostBin), "build goat2-host to run the real-host Changes test");

test("staged and unstaged scopes read the real repository and survive reload", async ({ page }) => {
  const scratch = path.join(homedir(), ".cache/goat2/scratch/cs/changes-staged-scopes");
  rmSync(scratch, { recursive: true, force: true });
  const repo = path.join(scratch, "repo");
  mkdirSync(repo, { recursive: true });
  const git = (...args: string[]) => execFileSync("git", ["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", ...args], { cwd: repo });
  git("init", "-q");
  writeFileSync(path.join(repo, "staged.txt"), "base\n");
  writeFileSync(path.join(repo, "unstaged.txt"), "before\n");
  git("add", "-A");
  git("commit", "-qm", "base");
  writeFileSync(path.join(repo, "staged.txt"), "in index\n");
  git("add", "staged.txt");
  writeFileSync(path.join(repo, "staged.txt"), "on disk\n");
  writeFileSync(path.join(repo, "unstaged.txt"), "after\n");
  writeFileSync(path.join(repo, "untracked.txt"), "new file\n");
  const index = readFileSync(path.join(repo, ".git/index"));
  const token = "changes-test-token";
  const host = spawn(hostBin, ["serve", "--data-dir", path.join(scratch, "data"), "--port", "0"], {
    env: { ...process.env, GOAT2_ENGINE: "fake", GOAT2_HOST_TOKEN: token, GOAT2_SHELL_PROBE: "0", GOAT2_DEV_ALLOWED_ORIGINS: `http://localhost:${process.env.GOAT2_WEB_PORT ?? "5733"}` },
    stdio: ["ignore", "pipe", "pipe"],
  });
  try {
    const ready = await new Promise<{ wsUrl: string }>((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error("host did not become ready")), 20_000);
      host.once("error", reject);
      host.once("exit", (code) => reject(new Error(`host exited before ready: ${code}`)));
      createInterface({ input: host.stdout }).once("line", (line) => {
        clearTimeout(timer);
        try { resolve(JSON.parse(line)); } catch (error) { reject(error); }
      });
    });
    await page.goto(`/?host=${encodeURIComponent(ready.wsUrl)}&token=${encodeURIComponent(token)}`);
    const threadId = await page.evaluate(({ url, token, repo }) => new Promise<string>((resolve, reject) => {
      const ws = new WebSocket(`${url}?token=${encodeURIComponent(token)}`);
      const timer = setTimeout(() => { ws.close(); reject(new Error("start_thread timed out")); }, 20_000);
      ws.onerror = () => { clearTimeout(timer); reject(new Error("host connection failed")); };
      ws.onopen = () => ws.send(JSON.stringify({ type: "start_thread", reqId: "start", clientRequestId: "test", kind: "user", title: "Changes scope test", modelSelection: { instanceId: "codex", model: "m" }, runtimeMode: "full-access", cwd: repo, text: "test" }));
      ws.onmessage = (event) => {
        const frame = JSON.parse(event.data);
        if (frame.reqId !== "start") return;
        clearTimeout(timer);
        ws.close();
        if (!frame.ok) reject(new Error(JSON.stringify(frame)));
        else resolve(frame.value.threadId);
      };
    }), { url: ready.wsUrl, token, repo });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    const settled = page.getByTestId("sidebar-settled-shelf-toggle");
    if (await settled.isVisible()) await settled.click();
    const row = page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid=sidebar-row-card]`);
    await expect(row).toBeVisible();
    await row.click();
    const panelToggle = page.getByRole("button", { name: "Toggle right panel" });
    if (await panelToggle.getAttribute("aria-pressed") !== "true") await panelToggle.click();
    await page.getByRole("button", { name: /^Diff\b/ }).click();
    const panel = page.locator("[data-right-panel-surface-content]");
    const scope = page.getByRole("button", { name: /^Diff scope:/ });
    for (const [name, present, absent, hunk] of [
      ["Staged", ["staged.txt"], ["unstaged.txt", "untracked.txt"], "in index"],
      ["Unstaged", ["staged.txt", "unstaged.txt", "untracked.txt"], [], "on disk"],
      ["Uncommitted", ["staged.txt", "unstaged.txt", "untracked.txt"], [], "on disk"],
    ] as const) {
      await scope.click();
      await page.getByRole("menuitemradio", { name, exact: true }).click();
      await expect(scope).toHaveText(name);
      for (const file of present) await expect(panel).toContainText(file);
      for (const file of absent) await expect(panel).not.toContainText(file);
      const expand = panel.getByRole("button", { name: "Expand staged.txt" });
      if (await expand.isVisible()) await expand.click();
      await expect(panel.getByText(hunk, { exact: false }).first()).toBeVisible();
    }
    await scope.click();
    await page.getByRole("menuitemradio", { name: "Staged", exact: true }).click();
    await page.reload();
    await expect(page.getByRole("button", { name: "Diff scope: Staged" })).toBeVisible();
    expect(readFileSync(path.join(repo, ".git/index"))).toEqual(index);
  } finally {
    if (host.exitCode === null) {
      host.kill("SIGTERM");
      await new Promise<void>((resolve) => {
        const timer = setTimeout(() => host.kill("SIGKILL"), 5_000);
        host.once("exit", () => { clearTimeout(timer); resolve(); });
      });
    }
    rmSync(scratch, { recursive: true, force: true });
  }
});
