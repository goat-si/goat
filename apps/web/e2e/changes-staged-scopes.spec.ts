import { expect, test } from "@playwright/test";
import { spawn, execFileSync, type ChildProcess } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import path from "node:path";

const root = path.resolve(import.meta.dirname, "../../..");
const hostBin =
  process.env.GOAT2_HOST_BIN ?? path.join(root, "target/debug/goat2-host");
const transcript = path.join(root, "crates/goat2-engine-codex/tests/fixtures/codex-0.167.0/basic.json");
test.skip(!existsSync(hostBin), "build goat2-host to run the real-host Changes test");

function gitIn(cwd: string, ...args: string[]) {
  execFileSync(
    "git",
    ["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", ...args],
    { cwd, stdio: "ignore" },
  );
}

async function waitForHostInfo(host: ChildProcess, dataDir: string): Promise<{ port: number; token: string }> {
  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline) {
    if (host.exitCode !== null) throw new Error(`host exited before readiness: ${host.exitCode}`);
    try {
      const info = JSON.parse(readFileSync(path.join(dataDir, "host.json"), "utf8")) as {
        port: number;
        token: string;
      };
      if (info.port && info.token) return info;
    } catch {
      /* host has not published host.json yet */
    }
    await new Promise((done) => setTimeout(done, 50));
  }
  throw new Error("host did not publish its ready file");
}

async function stopHost(host: ChildProcess): Promise<void> {
  if (host.exitCode !== null) return;
  host.kill("SIGTERM");
  await new Promise<void>((resolve) => {
    const timer = setTimeout(() => {
      host.kill("SIGKILL");
      resolve();
    }, 5_000);
    host.once("exit", () => {
      clearTimeout(timer);
      resolve();
    });
  });
}

test("all 6 Changes scopes, empty-scope copy, and per-thread persistence survive reload and host restart", async ({
  page,
}) => {
  // Never spawn a second test host alongside an already-running GOAT 2 host.
  let otherHostRunning = false;
  try {
    execFileSync("pgrep", ["-x", "goat2-host"], { stdio: "ignore" });
    otherHostRunning = true;
  } catch {
    /* none running */
  }
  test.skip(otherHostRunning, "another GOAT 2 host is running");

  const scratch = path.join(homedir(), ".cache/goat2/scratch/cs/changes-all-scopes");
  rmSync(scratch, { recursive: true, force: true });
  const repoA = path.join(scratch, "repo-a");
  const repoB = path.join(scratch, "repo-b");
  const data = path.join(scratch, "data");
  mkdirSync(repoA, { recursive: true });
  mkdirSync(repoB, { recursive: true });
  mkdirSync(data, { recursive: true });

  // repoA: base commit on main, then feature branch with branch-only.txt commit.
  gitIn(repoA, "init", "-q", "-b", "main");
  writeFileSync(path.join(repoA, "base.txt"), "base\n");
  writeFileSync(path.join(repoA, "staged.txt"), "base\n");
  writeFileSync(path.join(repoA, "unstaged.txt"), "before\n");
  gitIn(repoA, "add", "-A");
  gitIn(repoA, "commit", "-qm", "base");
  gitIn(repoA, "checkout", "-q", "-b", "feat/scopes");
  writeFileSync(path.join(repoA, "branch-only.txt"), "on feature branch\n");
  gitIn(repoA, "add", "branch-only.txt");
  gitIn(repoA, "commit", "-qm", "branch commit");

  // repoB: clean repository with no uncommitted/staged/unstaged changes.
  gitIn(repoB, "init", "-q", "-b", "main");
  writeFileSync(path.join(repoB, "clean.txt"), "clean\n");
  gitIn(repoB, "add", "-A");
  gitIn(repoB, "commit", "-qm", "clean base");

  // Fake codex binary that writes turn1.txt on turn 1 and turn2.txt on turn 2 in repoA.
  const fakeCodex = path.join(scratch, "fake-codex.cjs");
  writeFileSync(
    fakeCodex,
    `#!/usr/bin/env node
const fs = require("node:fs");
const path = require("node:path");
const readline = require("node:readline");
if (process.argv.includes("--version")) { process.stdout.write("codex-cli 0.167.0\\n"); process.exit(0); }
fs.writeFileSync(${JSON.stringify(path.join(scratch, "codex-ready"))}, "ready");
const entries = JSON.parse(fs.readFileSync(${JSON.stringify(transcript)}, "utf8")).entries;
const repoA = ${JSON.stringify(repoA)};
let turnCount = 0;
const rewrite = (frame, turnNum) => JSON.parse(
  JSON.stringify(frame)
    .replaceAll("01a2229b-6ba8-70b2-9917-8dcb2d8b4ae4", "turn-scopes-" + turnNum)
    .replaceAll("msg_03b01dcdecd340f0016b", "msg_scopes_" + turnNum + "_")
);
const output = (frame, id) => process.stdout.write(JSON.stringify(id === undefined ? frame : { ...frame, id }) + "\\n");
readline.createInterface({ input: process.stdin }).on("line", (line) => {
  const frame = JSON.parse(line);
  if (frame.method === "initialize") output(entries[1].frame, frame.id);
  else if (frame.method === "thread/start") { output(entries[4].frame, frame.id); output(entries[5].frame); }
  else if (frame.method === "config/read") output(entries[7].frame, frame.id);
  else if (frame.method === "turn/start") {
    turnCount += 1;
    if (process.cwd() === repoA) {
      fs.writeFileSync(path.join(repoA, "turn" + turnCount + ".txt"), "turn " + turnCount + " edit\\n");
    }
    output(rewrite(entries[9].frame, turnCount), frame.id);
    for (const entry of entries.slice(10, 23)) output(rewrite(entry.frame, turnCount));
  }
});
`,
    { mode: 0o755 },
  );

  const webPort = process.env.GOAT2_WEB_PORT ?? "5733";
  const spawnHost = () =>
    spawn(hostBin, ["serve", "--port", "0", "--data-dir", data], {
      env: {
        ...process.env,
        GOAT2_ENGINE: "codex",
        GOAT2_CODEX_BIN: fakeCodex,
        GOAT2_SHELL_PROBE: "0",
        GOAT2_DEV_ALLOWED_ORIGINS: `http://localhost:${webPort}`,
      },
      stdio: "ignore",
    });

  let host = spawnHost();
  try {
    const info1 = await waitForHostInfo(host, data);
    const wsUrl1 = `ws://127.0.0.1:${info1.port}/ws`;
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(`/?host=${encodeURIComponent(wsUrl1)}&token=${encodeURIComponent(info1.token)}`);
    await expect
      .poll(() =>
        page.evaluate(async () => {
          const pathMod = "/src/host/HostProvider.tsx";
          const { getActiveHostClient } = await import(/* @vite-ignore */ pathMod);
          return getActiveHostClient()?.getSnapshot().connection;
        }),
      )
      .toBe("open");

    // Start threadA in repoA (Turn 1 -> writes turn1.txt).
    const threadA = await page.evaluate(async (cwd) => {
      const pathMod = "/src/host/HostProvider.tsx";
      const { getActiveHostClient } = await import(/* @vite-ignore */ pathMod);
      const client = getActiveHostClient();
      const result = await client.command({
        type: "start_thread",
        kind: "user",
        title: "All 6 scopes thread A",
        cwd,
        text: "Write turn 1",
        modelSelection: { instanceId: "codex", model: "gpt-6-luna" },
        runtimeMode: "full-access",
      });
      if (!result.ok || !result.value?.threadId) throw new Error("Could not start threadA");
      client.watchThread(result.value.threadId);
      return result.value.threadId as string;
    }, repoA);

    await expect.poll(() => existsSync(path.join(scratch, "codex-ready")), { timeout: 10_000 }).toBe(true);
    await expect
      .poll(
        () =>
          page.evaluate(async (id) => {
            const pathMod = "/src/host/HostProvider.tsx";
            const { getActiveHostClient } = await import(/* @vite-ignore */ pathMod);
            const lines = getActiveHostClient()?.getSnapshot().state.threads[id]?.lines ?? [];
            return lines.filter((line: { type: string }) => line.type === "run.finished").length;
          }, threadA),
        { timeout: 20_000 },
      )
      .toBe(1);

    // Send Turn 2 on threadA (-> writes turn2.txt).
    await page.evaluate(async (id) => {
      const pathMod = "/src/host/HostProvider.tsx";
      const { getActiveHostClient } = await import(/* @vite-ignore */ pathMod);
      const client = getActiveHostClient();
      const res = await client.command({
        type: "send_input",
        threadId: id,
        text: "Write turn 2",
        mode: "followup",
      });
      if (!res.ok) throw new Error(`send_input failed: ${JSON.stringify(res)}`);
    }, threadA);

    await expect
      .poll(
        () =>
          page.evaluate(async (id) => {
            const pathMod = "/src/host/HostProvider.tsx";
            const { getActiveHostClient } = await import(/* @vite-ignore */ pathMod);
            const lines = getActiveHostClient()?.getSnapshot().state.threads[id]?.lines ?? [];
            return lines.filter((line: { type: string }) => line.type === "run.finished").length;
          }, threadA),
        { timeout: 20_000 },
      )
      .toBe(2);

    // Wait for both turn checkpoints to be ready on host.
    await expect
      .poll(
        () =>
          page.evaluate(async (id) => {
            const pathMod = "/src/host/HostProvider.tsx";
            const { getActiveHostClient } = await import(/* @vite-ignore */ pathMod);
            const diff = await getActiveHostClient().vcsDiff({
              threadId: id,
              scope: "thread",
              ignoreWhitespace: false,
            });
            return diff.state === "ready" ? diff.files.map((f: { path: string }) => f.path).sort() : diff.state;
          }, threadA),
        { timeout: 15_000 },
      )
      .toEqual(["turn1.txt", "turn2.txt"]);

    // Create threadB in clean repoB (no uncommitted/staged/unstaged edits).
    const threadB = await page.evaluate(async (cwd) => {
      const pathMod = "/src/host/HostProvider.tsx";
      const { getActiveHostClient } = await import(/* @vite-ignore */ pathMod);
      const client = getActiveHostClient();
      const result = await client.command({
        type: "start_thread",
        kind: "user",
        title: "Clean scopes thread B",
        cwd,
        text: "Inspect clean repo",
        modelSelection: { instanceId: "codex", model: "gpt-6-luna" },
        runtimeMode: "full-access",
      });
      if (!result.ok || !result.value?.threadId) throw new Error("Could not start threadB");
      client.watchThread(result.value.threadId);
      return result.value.threadId as string;
    }, repoB);

    await expect
      .poll(
        () =>
          page.evaluate(async (id) => {
            const pathMod = "/src/host/HostProvider.tsx";
            const { getActiveHostClient } = await import(/* @vite-ignore */ pathMod);
            const lines = getActiveHostClient()?.getSnapshot().state.threads[id]?.lines ?? [];
            return lines.filter((line: { type: string }) => line.type === "run.finished").length;
          }, threadB),
        { timeout: 20_000 },
      )
      .toBe(1);

    // Prepare staged, unstaged, and untracked edits in repoA after checkpoints completed.
    writeFileSync(path.join(repoA, "staged.txt"), "in index\n");
    gitIn(repoA, "add", "staged.txt");
    writeFileSync(path.join(repoA, "staged.txt"), "on disk\n");
    writeFileSync(path.join(repoA, "unstaged.txt"), "after\n");
    writeFileSync(path.join(repoA, "untracked.txt"), "new file\n");
    const savedIndex = readFileSync(path.join(repoA, ".git/index"));

    const openThreadRow = async (id: string) => {
      await page.getByRole("button", { name: "Threads", exact: true }).click();
      const settled = page.getByTestId("sidebar-settled-shelf-toggle");
      if (await settled.isVisible()) {
        const row = page.locator(`[data-sidebar-row="goat2-local:${id}"][data-testid=sidebar-row-card]`);
        if (!(await row.isVisible())) await settled.click();
      }
      const row = page.locator(`[data-sidebar-row="goat2-local:${id}"][data-testid=sidebar-row-card]`);
      await expect(row).toBeVisible();
      await row.click();
    };

    const ensureDiffOpen = async () => {
      const panelToggle = page.getByRole("button", { name: "Toggle right panel" });
      if ((await panelToggle.getAttribute("aria-pressed")) !== "true") await panelToggle.click();
      if (await page.getByRole("button", { name: /^Diff scope:/ }).isVisible()) return;
      const diffTab = page.getByRole("tab", { name: /^Diff\b/ });
      if (await diffTab.isVisible()) {
        await diffTab.click();
      } else {
        await page.getByRole("button", { name: /^Diff\b(?! scope:)/ }).click();
      }
    };

    await openThreadRow(threadA);
    await ensureDiffOpen();

    const panel = page.locator("[data-right-panel-surface-content]");
    const scope = page.getByRole("button", { name: /^Diff scope:/ });

    // Verify all 6 Changes panel scopes on threadA.
    const scopeChecks: ReadonlyArray<{
      readonly name: string;
      readonly present: readonly string[];
      readonly absent: readonly string[];
      readonly hunkFile?: string;
      readonly hunkText?: string;
    }> = [
      { name: "This turn", present: ["turn2.txt"], absent: ["turn1.txt", "branch-only.txt"] },
      { name: "Thread", present: ["turn1.txt", "turn2.txt"], absent: ["branch-only.txt"] },
      {
        name: "Staged",
        present: ["staged.txt"],
        absent: ["unstaged.txt", "untracked.txt"],
        hunkFile: "staged.txt",
        hunkText: "in index",
      },
      {
        name: "Unstaged",
        present: ["staged.txt", "unstaged.txt", "untracked.txt"],
        absent: [],
        hunkFile: "staged.txt",
        hunkText: "on disk",
      },
      {
        name: "Uncommitted",
        present: ["staged.txt", "unstaged.txt", "untracked.txt"],
        absent: [],
        hunkFile: "staged.txt",
        hunkText: "on disk",
      },
      { name: "Branch vs base", present: ["branch-only.txt"], absent: [] },
    ];

    for (const check of scopeChecks) {
      await scope.click();
      await page.getByRole("menuitemradio", { name: check.name, exact: true }).click();
      await expect(scope).toHaveText(check.name);
      for (const file of check.present) await expect(panel).toContainText(file);
      for (const file of check.absent) await expect(panel).not.toContainText(file);
      if (check.hunkFile && check.hunkText) {
        const expand = panel.getByRole("button", { name: `Expand ${check.hunkFile}` });
        if (await expand.isVisible()) await expand.click();
        await expect(panel.getByText(check.hunkText, { exact: false }).first()).toBeVisible();
      }
    }

    // Set threadA sticky scope to Staged.
    await scope.click();
    await page.getByRole("menuitemradio", { name: "Staged", exact: true }).click();
    await expect(scope).toHaveText("Staged");

    // Switch to clean threadB: verify empty-scope copy in words, leave threadB on Unstaged.
    await openThreadRow(threadB);
    await ensureDiffOpen();
    await scope.click();
    await page.getByRole("menuitemradio", { name: "Staged", exact: true }).click();
    await expect(scope).toHaveText("Staged");
    await expect(panel).toContainText("No net changes in this selection.");

    await scope.click();
    await page.getByRole("menuitemradio", { name: "Unstaged", exact: true }).click();
    await expect(scope).toHaveText("Unstaged");
    await expect(panel).toContainText("No net changes in this selection.");

    // Switch back to threadA and verify per-thread scope before reload.
    await openThreadRow(threadA);
    await expect(page.getByRole("button", { name: "Diff scope: Staged" })).toBeVisible();

    // 1) Page reload preserves per-thread scope for both threadA and threadB.
    await page.reload();
    await expect(page.getByRole("button", { name: "Diff scope: Staged" })).toBeVisible();
    await openThreadRow(threadB);
    await expect(page.getByRole("button", { name: "Diff scope: Unstaged" })).toBeVisible();

    // 2) Restarting goat2-host on the same data directory preserves per-thread scopes and diffs.
    await stopHost(host);
    rmSync(path.join(data, "host.json"), { force: true });
    host = spawnHost();
    const info2 = await waitForHostInfo(host, data);
    const wsUrl2 = `ws://127.0.0.1:${info2.port}/ws`;
    await page.goto(`/?host=${encodeURIComponent(wsUrl2)}&token=${encodeURIComponent(info2.token)}`);
    await expect
      .poll(() =>
        page.evaluate(async () => {
          const pathMod = "/src/host/HostProvider.tsx";
          const { getActiveHostClient } = await import(/* @vite-ignore */ pathMod);
          return getActiveHostClient()?.getSnapshot().connection;
        }),
      )
      .toBe("open");

    await openThreadRow(threadA);
    await ensureDiffOpen();
    await expect(page.getByRole("button", { name: "Diff scope: Staged" })).toBeVisible();
    await expect(panel).toContainText("staged.txt");

    await openThreadRow(threadB);
    await ensureDiffOpen();
    await expect(page.getByRole("button", { name: "Diff scope: Unstaged" })).toBeVisible();
    await expect(panel).toContainText("No net changes in this selection.");

    // Reading diffs must never mutate the repository's git index.
    expect(readFileSync(path.join(repoA, ".git/index"))).toEqual(savedIndex);
  } finally {
    await stopHost(host);
    rmSync(scratch, { recursive: true, force: true });
  }
});
