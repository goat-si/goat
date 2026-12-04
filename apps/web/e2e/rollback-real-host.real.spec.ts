import { expect, test } from "@playwright/test";
import { spawn, execFileSync, type ChildProcess } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

const root = resolve(import.meta.dirname, "../../..");
const hostBin = join(root, "target/debug/goat2-host");
const scratch = join(homedir(), ".cache/goat2/scratch/df1/rollback-real-host");
const repo = join(scratch, "repo");
const data = join(scratch, "data");
const transcript = join(root, "crates/goat2-engine-codex/tests/fixtures/codex-0.167.0/basic.json");

function git(...args: string[]) {
  execFileSync("git", ["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", ...args], { cwd: repo, stdio: "ignore" });
}

async function hostInfo(host: ChildProcess): Promise<{ port: number; token: string }> {
  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline) {
    if (host.exitCode !== null) throw new Error(`host exited before readiness: ${host.exitCode}`);
    try {
      const info = JSON.parse(readFileSync(join(data, "host.json"), "utf8")) as { port: number; token: string };
      if (info.port && info.token) return info;
    } catch { /* host has not published its ready file yet */ }
    await new Promise((done) => setTimeout(done, 50));
  }
  throw new Error("host did not publish its ready file");
}

test("checkpoint retry recovers with a real host read", async ({ page }) => {
  test.skip(!existsSync(hostBin), "host binary has not been built");
  // A test host must never run alongside another GOAT 2 server on this machine.
  let otherHostRunning = false;
  try { execFileSync("pgrep", ["-x", "goat2-host"], { stdio: "ignore" }); otherHostRunning = true; } catch { /* none running */ }
  test.skip(otherHostRunning, "another GOAT 2 host is running");
  rmSync(scratch, { recursive: true, force: true }); // a previous run's scratch is overwritten, never reused
  mkdirSync(repo, { recursive: true });
  mkdirSync(data, { recursive: true });
  git("init", "-q");
  writeFileSync(join(repo, "base.txt"), "base\n");
  git("add", "base.txt");
  git("commit", "-qm", "base");
  const fake = join(scratch, "fake-codex.cjs");
  writeFileSync(fake, `#!/usr/bin/env node
const fs = require("node:fs");
const readline = require("node:readline");
if (process.argv.includes("--version")) { process.stdout.write("codex-cli 0.167.0\\n"); process.exit(0); }
fs.writeFileSync(${JSON.stringify(join(scratch, "codex-ready"))}, "ready");
const entries = JSON.parse(fs.readFileSync(${JSON.stringify(transcript)}, "utf8")).entries;
const output = (frame, id) => process.stdout.write(JSON.stringify(id === undefined ? frame : { ...frame, id }) + "\\n");
readline.createInterface({ input: process.stdin }).on("line", (line) => {
  const frame = JSON.parse(line);
  if (frame.method === "initialize") output(entries[1].frame, frame.id);
  else if (frame.method === "thread/start") { output(entries[4].frame, frame.id); output(entries[5].frame); }
  else if (frame.method === "config/read") output(entries[7].frame, frame.id);
  else if (frame.method === "turn/start") {
    fs.writeFileSync(${JSON.stringify(join(repo, "image.png"))}, Buffer.from([0, 1, 2, 0]));
    output(entries[9].frame, frame.id);
    for (const entry of entries.slice(10, 23)) output(entry.frame);
  }
});
`, { mode: 0o755 });
  const host = spawn(hostBin, ["serve", "--port", "0", "--data-dir", data], {
    env: { ...process.env, GOAT2_ENGINE: "codex", GOAT2_CODEX_BIN: fake, GOAT2_DEV_ALLOWED_ORIGINS: `http://localhost:${process.env.GOAT2_WEB_PORT ?? "5733"}` }, stdio: "ignore",
  });
  try {
    const info = await hostInfo(host);
    await page.addInitScript(({ port, token }) => {
      (window as unknown as { goat2Host: { wsUrl: string; token: string } }).goat2Host = { wsUrl: `ws://127.0.0.1:${port}/ws`, token };
    }, info);
    await page.goto("/");
    await expect.poll(() => page.evaluate(async () => {
      const path = "/src/host/HostProvider.tsx";
      const { getActiveHostClient } = await import(/* @vite-ignore */ path);
      return getActiveHostClient()?.getSnapshot().connection;
    })).toBe("open");
    const threadId = await page.evaluate(async (cwd) => {
      const path = "/src/host/HostProvider.tsx";
      const { getActiveHostClient } = await import(/* @vite-ignore */ path);
      const client = getActiveHostClient();
      const result = await client.command({ type: "start_thread", kind: "user", title: "Binary checkpoint", cwd, text: "Create an image", modelSelection: { instanceId: "codex", model: "gpt-6-luna" } });
      if (!result.ok || !result.value?.threadId) throw new Error("Could not start fixture thread");
      client.watchThread(result.value.threadId);
      return result.value.threadId as string;
    }, repo);
    await expect.poll(() => existsSync(join(scratch, "codex-ready")), { timeout: 10_000 }).toBe(true);
    await expect.poll(() => page.evaluate(async (id) => {
      const path = "/src/host/HostProvider.tsx";
      const { getActiveHostClient } = await import(/* @vite-ignore */ path);
      return getActiveHostClient()?.getSnapshot().state.threads[id]?.lines.some((line: { type: string }) => line.type === "run.finished") ?? false;
    }, threadId), { timeout: 20_000 }).toBe(true);
    await page.evaluate(async () => {
      const path = "/src/host/HostProvider.tsx";
      const { getActiveHostClient } = await import(/* @vite-ignore */ path);
      const client = getActiveHostClient();
      const actual = client.vcsDiff.bind(client);
      let fail = true;
      (window as unknown as { allowCheckpointRead: () => void }).allowCheckpointRead = () => { fail = false; };
      (window as unknown as { failCheckpointRead: () => void }).failCheckpointRead = () => { fail = true; };
      client.vcsDiff = (input: { runId?: string }) => {
        if (input.runId === undefined && fail) return Promise.reject(new Error("fixture checkpoint read failure"));
        return actual(input);
      };
    });
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    const shelf = page.getByTestId("sidebar-settled-shelf-toggle");
    if (await shelf.isVisible()) await shelf.click();
    await page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid=sidebar-row-card]`).click();
    await page.evaluate(async (id) => {
      const path = "/src/v1/seam/state/checkpointRollback.ts";
      const { useCheckpointRollbackStore } = await import(/* @vite-ignore */ path);
      useCheckpointRollbackStore.getState().bumpDiffEpoch(id);
    }, threadId);
    const error = page.locator("[data-checkpoint-load-error]");
    await expect(error).toContainText("Checkpoints didn't load");
    const edit = page.getByRole("button", { name: "Edit from here" }).first();
    await expect(edit).toHaveAttribute("aria-disabled", "true");
    await edit.focus();
    await expect(edit).toBeFocused();
    await page.keyboard.press("Enter");
    await page.keyboard.press("Space");
    await expect(page.locator("[data-edit-from-here-menu]")).toHaveCount(0);
    const editBox = await edit.boundingBox();
    if (!editBox) throw new Error("Edit control has no pointer target");
    await page.mouse.click(editBox.x + editBox.width / 2, editBox.y + editBox.height / 2);
    await expect(page.locator("[data-edit-from-here-menu]")).toHaveCount(0);
    const copy = page.getByRole("button", { name: "Copy prompt to composer" }).first();
    await expect(copy).toBeEnabled();
    await copy.focus();
    await expect(copy).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(page.locator('[data-checkpoint-rollback-dialog]')).toHaveCount(0);
    await page.evaluate(() => (window as unknown as { allowCheckpointRead: () => void }).allowCheckpointRead());
    await error.getByRole("button", { name: "Retry" }).click();
    await expect(error).toHaveCount(0);
    await expect(edit).not.toHaveAttribute("aria-disabled", "true");
    await edit.focus();
    await edit.click();
    const menu = page.locator("[data-edit-from-here-menu]");
    await expect(menu).toBeVisible();
    await page.evaluate(() => (window as unknown as { failCheckpointRead: () => void }).failCheckpointRead());
    await menu.locator('[data-edit-from-here-option="restore"]').click();
    await expect(page.locator("[data-checkpoint-rollback-dialog]")).toBeVisible();
    await expect(page.locator("[data-checkpoint-safety-retry]")).toBeVisible();
    await expect(page.locator("[data-checkpoint-confirm-restore]")).toBeDisabled();
    await page.evaluate(() => (window as unknown as { allowCheckpointRead: () => void }).allowCheckpointRead());
    await page.locator("[data-checkpoint-safety-retry]").click();
    await expect(page.locator("[data-checkpoint-confirm-restore]")).toBeEnabled();
  } finally {
    if (host.exitCode === null) {
      host.kill("SIGTERM");
      await new Promise<void>((done) => {
        const timer = setTimeout(() => { host.kill("SIGKILL"); done(); }, 5_000);
        host.once("exit", () => { clearTimeout(timer); done(); });
      });
    }
    rmSync(scratch, { recursive: true, force: true });
  }
});
