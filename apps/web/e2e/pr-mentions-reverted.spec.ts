import { expect, test } from "@playwright/test";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";

const root = path.resolve(import.meta.dirname, "../../..");
const hostBin = process.env.GOAT2_HOST_BIN ?? path.join(root, "target/debug/goat2-host");
const transcript = path.join(root, "crates/goat2-engine-codex/tests/fixtures/codex-0.167.0/basic.json");
test.skip(!existsSync(hostBin), "build goat2-host to run the real-host reverted card e2e"); // discipline-allow: test-unreasoned-skip needs a built goat2-host binary

function gitIn(cwd: string, ...args: string[]) {
  execFileSync(
    "git",
    ["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", ...args],
    { cwd, stdio: "ignore" },
  );
}

async function stopHost(child: ChildProcess | undefined): Promise<void> {
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  const exited = once(child, "exit");
  child.stdin?.end();
  child.kill("SIGTERM");
  await Promise.race([exited, new Promise((resolve) => setTimeout(resolve, 5_000))]);
  if (child.exitCode === null && child.signalCode === null) {
    child.kill("SIGKILL");
    await exited;
  }
}

test("real host wires the reverted ChangedFilesCard state (Verdict #90)", async ({
  page,
}) => {
  const scratch = path.join(homedir(), ".cache/goat2/scratch/n6/pr-mentions-reverted");
  rmSync(scratch, { recursive: true, force: true });
  const repo = path.join(scratch, "repo");
  const data = path.join(scratch, "host");
  mkdirSync(repo, { recursive: true });
  mkdirSync(data, { recursive: true });

  gitIn(repo, "init", "-q", "-b", "main");
  gitIn(repo, "remote", "add", "origin", "git@github.com:fixture/repo.git");
  writeFileSync(path.join(repo, "base.txt"), "base\n");
  gitIn(repo, "add", "-A");
  gitIn(repo, "commit", "-qm", "base");

  const codexReady = path.join(scratch, "codex-ready");
  const fakeCodex = path.join(scratch, "fake-codex.cjs");
  writeFileSync(
    fakeCodex,
    `#!/usr/bin/env node
const fs = require("node:fs");
const path = require("node:path");
const readline = require("node:readline");
if (process.argv.includes("--version")) { process.stdout.write("codex-cli 0.167.0\\n"); process.exit(0); }
fs.writeFileSync(${JSON.stringify(codexReady)}, "ready");
const entries = JSON.parse(fs.readFileSync(${JSON.stringify(transcript)}, "utf8")).entries;
const repo = ${JSON.stringify(repo)};
let turnCount = 0;
const rewrite = (frame, turnNum) => JSON.parse(
  JSON.stringify(frame)
    .replaceAll("01a2229b-6ba8-70b2-9917-8dcb2d8b4ae4", "turn-n6-" + turnNum)
    .replaceAll("msg_03b01dcdecd340f0016b", "msg_n6_" + turnNum + "_")
);
const output = (frame, id) => process.stdout.write(JSON.stringify(id === undefined ? frame : { ...frame, id }) + "\\n");
readline.createInterface({ input: process.stdin }).on("line", (line) => {
  const frame = JSON.parse(line);
  if (frame.method === "initialize") output(entries[1].frame, frame.id);
  else if (frame.method === "thread/start") { output(entries[4].frame, frame.id); output(entries[5].frame); }
  else if (frame.method === "config/read") output(entries[7].frame, frame.id);
  else if (frame.method === "turn/start") {
    turnCount += 1;
    fs.writeFileSync(path.join(repo, "turn" + turnCount + ".txt"), "turn " + turnCount + " edit\\n");
    output(rewrite(entries[9].frame, turnCount), frame.id);
    for (const entry of entries.slice(10, 23)) output(rewrite(entry.frame, turnCount));
  }
});
`,
    { mode: 0o755 },
  );

  const webPort = process.env.GOAT2_WEB_PORT ?? "5733";
  let child: ChildProcess | undefined;
  try {
    child = spawn(hostBin, ["--data-dir", data, "--port", "0"], {
      env: {
        ...process.env,
        GOAT2_ENGINE: "codex",
        GOAT2_CODEX_BIN: fakeCodex,
        GOAT2_HOST_TOKEN: "synthetic-n6-ui",
        GOAT2_SHELL_PROBE: "0",
        GOAT2_DEV_ALLOWED_ORIGINS: `http://localhost:${webPort}`,
      },
      stdio: ["pipe", "pipe", "ignore"],
    });
    const hostStdout = child.stdout;
    if (!hostStdout) throw new Error("host stdout is not piped");
    const lines = createInterface({ input: hostStdout });
    const ready = await Promise.race([
      once(lines, "line").then(([line]) => JSON.parse(String(line)) as { wsUrl: string }),
      once(child, "exit").then(() => {
        throw new Error("host exited before ready");
      }),
      new Promise<never>((_, reject) =>
        setTimeout(() => reject(new Error("host did not become ready")), 30_000),
      ),
    ]);

    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(`/?host=${encodeURIComponent(ready.wsUrl)}&token=synthetic-n6-ui`);
    await expect
      .poll(
        () =>
          page.evaluate(async () => {
            const mod = await import("/src/host/HostProvider.tsx");
            return mod.getActiveHostClient()?.getSnapshot().connection;
          }),
        { timeout: 15_000 },
      )
      .toBe("open");

    const opened = await page.evaluate(async (workspaceRoot) => {
      const mod = await import("/src/host/HostProvider.tsx");
      const res = await mod.getActiveHostClient()!.command({ type: "open_project_folder", workspaceRoot });
      return res.ok;
    }, repo);
    expect(opened).toBe(true);

    // Verdict #90 — Real git checkpoint revert wires ChangedFilesCard reverted state through TimelineAssistantRows
    const threadId = await page.evaluate(async (cwd) => {
      const mod = await import("/src/host/HostProvider.tsx");
      const client = mod.getActiveHostClient()!;
      const res = await client.command({
        type: "start_thread",
        kind: "user",
        title: "N6 Reverted Card Thread",
        cwd,
        text: "Write turn 1",
        modelSelection: { instanceId: "codex", model: "gpt-6-luna" },
        runtimeMode: "full-access",
      });
      if (!res.ok || !res.value?.threadId) throw new Error("start_thread failed");
      return res.value.threadId as string;
    }, repo);

    await expect.poll(() => existsSync(codexReady), { timeout: 10_000 }).toBe(true);
    await expect
      .poll(
        () =>
          page.evaluate(async (id) => {
            const mod = await import("/src/host/HostProvider.tsx");
            const client = mod.getActiveHostClient()!;
            client.watchThread(id);
            const lines = client.getSnapshot().state.threads[id]?.lines ?? [];
            return lines.filter((line: { type: string }) => line.type === "run.finished").length;
          }, threadId),
        { timeout: 20_000 },
      )
      .toBe(1);

    // Send Turn 2 so we have Turn 1 (turn1.txt) and Turn 2 (turn2.txt).
    await page.evaluate(async (id) => {
      const mod = await import("/src/host/HostProvider.tsx");
      const res = await mod.getActiveHostClient()!.command({
        type: "send_input",
        threadId: id,
        text: "Write turn 2",
        mode: "followup",
      });
      if (!res.ok) throw new Error("send_input failed");
    }, threadId);

    await expect
      .poll(
        () =>
          page.evaluate(async (id) => {
            const mod = await import("/src/host/HostProvider.tsx");
            const lines = mod.getActiveHostClient()!.getSnapshot().state.threads[id]?.lines ?? [];
            return lines.filter((line: { type: string }) => line.type === "run.finished").length;
          }, threadId),
        { timeout: 20_000 },
      )
      .toBe(2);

    // Open the thread in the UI and wait for both ChangedFilesCards to appear.
    await page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid="sidebar-row-card"]`).click();
    const cards = page.locator("[data-changed-files-card]");
    await expect(cards).toHaveCount(2, { timeout: 15_000 });
    await expect(cards.nth(0)).not.toContainText("Reverted");
    await expect(cards.nth(1)).not.toContainText("Reverted");
    expect(existsSync(path.join(repo, "turn2.txt"))).toBe(true);

    // Wait for host checkpoints (turns 0, 1, 2) to finish sealing, then revert files to Turn 1.
    await expect
      .poll(
        () =>
          page.evaluate(async (id) => {
            const mod = await import("/src/host/HostProvider.tsx");
            const diff = await mod.getActiveHostClient()!.vcsDiff({ threadId: id, scope: "turn", ignoreWhitespace: true });
            return diff.turns.filter((t) => t.status === "ready").map((t) => t.turn);
          }, threadId),
        { timeout: 15_000 },
      )
      .toEqual(expect.arrayContaining([0, 1, 2]));

    const revertedOk = await page.evaluate(async (id) => {
      const hostMod = await import("/src/host/HostProvider.tsx");
      const rbMod = await import("/src/v1/seam/state/checkpointRollback.ts");
      const client = hostMod.getActiveHostClient()!;
      await rbMod.refreshThreadCheckpoints({ client, threadId: id, completedRunCount: 2 });
      const res = await rbMod.executeCheckpointRollback({
        client,
        threadId: id,
        turn: 1,
        restoreFiles: true,
        completedRunCount: 2,
      });
      return res.ok;
    }, threadId);
    expect(revertedOk).toBe(true);

    // Turn 2's card now shows Reverted and turn2.txt is removed from disk; Turn 1 stays active.
    await expect(cards.nth(0)).not.toContainText("Reverted");
    await expect(cards.nth(1)).toContainText("1 file changed · Reverted");
    await expect(cards.nth(1)).toHaveAttribute("data-changed-files-reverted", "true");
    expect(existsSync(path.join(repo, "turn2.txt"))).toBe(false);

    // Click the real Undo button -> restores turn2.txt and clears Reverted on Turn 2's card.
    const undoBanner = page.locator("[data-checkpoint-undo-banner]");
    await expect(undoBanner).toBeVisible();
    await undoBanner.getByRole("button", { name: "Undo" }).click();
    await expect(cards.nth(1)).not.toContainText("Reverted", { timeout: 10_000 });
    await expect.poll(() => existsSync(path.join(repo, "turn2.txt")), { timeout: 10_000 }).toBe(true);
  } finally {
    await stopHost(child);
    rmSync(scratch, { recursive: true, force: true });
  }
});
