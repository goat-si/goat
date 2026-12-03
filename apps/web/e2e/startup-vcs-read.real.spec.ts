import { expect, test } from "@playwright/test";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { once } from "node:events";
import { chmodSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";
import { createInterface } from "node:readline";

const repo = resolve(process.cwd(), "../..");
const scratchRoot = resolve(homedir(), ".cache/goat2/scratch/cl/startup-vcs-read");
const webOrigin = `http://127.0.0.1:${Number(process.env.GOAT2_WEB_PORT ?? 5735)}`;
const token = "cl-startup-vcs-token";

type Frame = {
  type?: string;
  reqId?: string;
  subId?: string;
  ok?: boolean;
  error?: { message?: string };
};

class Wire {
  private readonly frames: Frame[] = [];
  private wake: (() => void) | null = null;
  constructor(readonly socket: WebSocket) {
    socket.addEventListener("message", (event) => {
      this.frames.push(JSON.parse(String(event.data)));
      this.wake?.();
    });
  }
  send(frame: object) {
    this.socket.send(JSON.stringify(frame));
  }
  async take(predicate: (frame: Frame) => boolean, timeoutMs = 20_000): Promise<Frame> {
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const index = this.frames.findIndex(predicate);
      if (index >= 0) return this.frames.splice(index, 1)[0]!;
      const remaining = deadline - Date.now();
      if (remaining <= 0) throw new Error("Timed out waiting for host frame");
      await new Promise<void>((resolveWait) => {
        const timer = setTimeout(() => {
          this.wake = null;
          resolveWait();
        }, remaining);
        this.wake = () => {
          clearTimeout(timer);
          this.wake = null;
          resolveWait();
        };
      });
    }
  }
  async command(frame: { reqId: string } & Record<string, unknown>) {
    this.send(frame);
    const result = await this.take((value) => value.type === "command_result" && value.reqId === frame.reqId);
    if (!result.ok) {
      throw new Error(`Host rejected ${String(frame.type)}: ${result.error?.message ?? "unknown error"}`);
    }
    return result;
  }
}

async function hostReady(child: ChildProcess): Promise<string> {
  if (!child.stdout) throw new Error("Host stdout unavailable");
  const lines = createInterface({ input: child.stdout });
  try {
    const [line] = await Promise.race([
      once(lines, "line") as Promise<[string]>,
      once(child, "exit").then(() => {
        throw new Error("Host exited before readiness");
      }),
      new Promise<never>((_, reject) =>
        setTimeout(() => reject(new Error("Host readiness timed out")), 15_000),
      ),
    ]);
    const ready = JSON.parse(line) as { wsUrl?: string };
    if (!ready.wsUrl) throw new Error("Host readiness omitted wsUrl");
    return ready.wsUrl;
  } finally {
    lines.close();
    child.stdout.resume();
  }
}

async function stopHost(child: ChildProcess) {
  const exited =
    child.exitCode !== null || child.signalCode !== null
      ? Promise.resolve()
      : once(child, "exit").then(() => {});
  child.stdin?.end();
  const graceful = await Promise.race([
    exited.then(() => true),
    new Promise<false>((resolveWait) => setTimeout(() => resolveWait(false), 5_000)),
  ]);
  if (!graceful && child.pid) {
    try {
      process.kill(-child.pid, "SIGKILL");
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error;
    }
    await exited;
  }
}

function resolveRealGit(): string {
  return execFileSync("which", ["git"], { encoding: "utf8" }).trim();
}

test("real host cold-start slow git_status (>15s) shows loading then fills in without Retry", async ({
  page,
}) => {
  let proofPassed = false;
  const hostBin = resolve(repo, "target/debug/goat2-host");
  if (!existsSync(hostBin)) throw new Error("Build target/debug/goat2-host before running this proof");
  const realGit = resolveRealGit();

  rmSync(scratchRoot, { recursive: true, force: true });
  mkdirSync(scratchRoot, { recursive: true });
  const scratch = resolve(scratchRoot, `run-${process.pid}`);
  mkdirSync(scratch, { recursive: true });

  const projectDir = resolve(scratch, "goat2");
  const binDir = resolve(scratch, "bin");
  const startedMarker = resolve(scratch, "git-status-started");
  const releaseMarker = resolve(scratch, "release-git-status");
  mkdirSync(projectDir, { recursive: true });
  mkdirSync(binDir, { recursive: true });

  // Initialize a real Git repository on branch `goat2`.
  execFileSync(realGit, ["init", "-b", "goat2"], { cwd: projectDir, stdio: "ignore" });
  execFileSync(realGit, ["config", "user.name", "GOAT Test"], { cwd: projectDir, stdio: "ignore" });
  execFileSync(realGit, ["config", "user.email", "test@goat.local"], { cwd: projectDir, stdio: "ignore" });
  writeFileSync(resolve(projectDir, "README.md"), "# goat2 startup vcs fixture\n", "utf8");
  execFileSync(realGit, ["add", "README.md"], { cwd: projectDir, stdio: "ignore" });
  execFileSync(realGit, ["commit", "-m", "initial"], { cwd: projectDir, stdio: "ignore" });

  // Wrap git on PATH so the host's first `git status --porcelain=2` pauses deterministically
  // until the test releases it after exceeding the old 15s command deadline.
  const gitWrapperPath = resolve(binDir, "git");
  writeFileSync(
    gitWrapperPath,
    `#!/usr/bin/env bash
set -euo pipefail
if [[ "\${1:-}" == "status" && "\${2:-}" == --porcelain=2* && ! -f "${releaseMarker}" ]]; then
  printf 'started\\n' > "${startedMarker}"
  for _ in $(seq 1 500); do
    if [[ -f "${releaseMarker}" ]]; then
      break
    fi
    sleep 0.05
  done
fi
exec "${realGit}" "$@"
`,
    "utf8",
  );
  chmodSync(gitWrapperPath, 0o755);

  const host = spawn(hostBin, [], {
    cwd: repo,
    detached: true,
    stdio: ["pipe", "pipe", "ignore"],
    env: {
      ...process.env,
      PATH: `${binDir}:${process.env.PATH ?? ""}`,
      GOAT2_DATA_DIR: resolve(scratch, "data"),
      GOAT2_HOST_PORT: "0",
      GOAT2_HOST_TOKEN: token,
      GOAT2_DEV_ALLOWED_ORIGINS: webOrigin,
      GOAT2_FORGE_HELPER_NODE: process.execPath,
      GOAT2_FORGE_HELPER_ENTRY: resolve(repo, "apps/forge-helper/src/index.ts"),
    },
  });

  let socket: WebSocket | undefined;
  try {
    const wsUrl = await hostReady(host);
    socket = new WebSocket(`${wsUrl}?token=${encodeURIComponent(token)}`);
    await once(socket, "open");
    const wire = new Wire(socket);
    wire.send({ type: "subscribe_cards", subId: "cl-cards", after: null });
    await wire.take((frame) => frame.type === "cards_caught_up" && frame.subId === "cl-cards");
    await wire.command({
      type: "create_project",
      reqId: "create-proj-1",
      clientRequestId: "create-proj-1",
      workspaceRoot: projectDir,
      title: "goat2",
    });

    await page.setViewportSize({ width: 1600, height: 900 });
    await page.goto(`/?host=${encodeURIComponent(wsUrl)}&token=${encodeURIComponent(token)}`);
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();

    // First wait deterministically until the host actually starts running `git status --porcelain=2`.
    await expect.poll(() => existsSync(startedMarker), { timeout: 15_000 }).toBe(true);

    const versionControl = page.locator('[aria-label="Version Control"]');
    await expect(versionControl).toBeVisible();
    await expect(versionControl.locator("[data-git-status-loading]")).toBeVisible();
    await expect(versionControl).not.toContainText("may still apply");
    await expect(versionControl.getByRole("button", { name: "Retry", exact: true })).toHaveCount(0);

    // Hold past the old 15s command deadline (16.5s after git status actually started):
    // must still show loading, never the write timeout message or a Retry button.
    await page.waitForTimeout(16_500);
    await expect(versionControl.locator("[data-git-status-loading]")).toBeVisible();
    await expect(versionControl.locator('[role="alert"]')).toHaveCount(0);
    await expect(versionControl).not.toContainText("may still apply");
    await expect(versionControl.getByRole("button", { name: "Retry", exact: true })).toHaveCount(0);

    // Release the slow git status: Version Control must fill in automatically without Retry.
    writeFileSync(releaseMarker, "go\n", "utf8");
    await expect(versionControl.locator("[data-changes-action]")).toBeVisible({ timeout: 15_000 });
    await expect(versionControl).toContainText("goat2");
    await expect(versionControl).toContainText("Changes (Uncommitted)");
    await expect(versionControl).toContainText("+0");
    await expect(versionControl).toContainText("-0");
    await expect(versionControl.locator('[role="alert"]')).toHaveCount(0);
    await expect(versionControl.getByRole("button", { name: "Retry", exact: true })).toHaveCount(0);

    proofPassed = true;
  } finally {
    writeFileSync(releaseMarker, "cleanup\n", "utf8");
    socket?.close();
    try {
      await stopHost(host);
    } finally {
      if (proofPassed) rmSync(scratch, { recursive: true, force: true });
      else console.log("retained failure scratch:", scratch);
    }
  }
});

function createRepoWithUpstream(realGit: string, scratch: string): string {
  const bareDir = resolve(scratch, "origin.git");
  const projectDir = resolve(scratch, "goat2");
  mkdirSync(bareDir, { recursive: true });
  mkdirSync(projectDir, { recursive: true });
  execFileSync(realGit, ["init", "--bare", "-q", "-b", "main"], { cwd: bareDir, stdio: "ignore" });
  execFileSync(realGit, ["init", "-q", "-b", "main"], { cwd: projectDir, stdio: "ignore" });
  execFileSync(realGit, ["config", "user.name", "GOAT Test"], { cwd: projectDir, stdio: "ignore" });
  execFileSync(realGit, ["config", "user.email", "test@goat.local"], { cwd: projectDir, stdio: "ignore" });
  execFileSync(realGit, ["remote", "add", "origin", bareDir], { cwd: projectDir, stdio: "ignore" });
  writeFileSync(resolve(projectDir, "README.md"), "# goat2 fixture\n", "utf8");
  execFileSync(realGit, ["add", "README.md"], { cwd: projectDir, stdio: "ignore" });
  execFileSync(realGit, ["commit", "-qm", "initial"], { cwd: projectDir, stdio: "ignore" });
  execFileSync(realGit, ["push", "-qu", "origin", "main"], { cwd: projectDir, stdio: "ignore" });
  execFileSync(realGit, ["checkout", "-qb", "feat/local-first"], { cwd: projectDir, stdio: "ignore" });
  writeFileSync(resolve(projectDir, "README.md"), "# goat2 fixture\ncommitted\n", "utf8");
  execFileSync(realGit, ["add", "README.md"], { cwd: projectDir, stdio: "ignore" });
  execFileSync(realGit, ["commit", "-qm", "feature commit"], { cwd: projectDir, stdio: "ignore" });
  execFileSync(realGit, ["push", "-qu", "origin", "feat/local-first"], { cwd: projectDir, stdio: "ignore" });
  // One uncommitted line so Changes shows +1 -0.
  writeFileSync(resolve(projectDir, "README.md"), "# goat2 fixture\ncommitted\nuncommitted\n", "utf8");
  return projectDir;
}

test("real host delayed gh pr list (20s) shows local branch and counts immediately, PR loading row, and single gh run", async ({
  page,
}) => {
  let proofPassed = false;
  const hostBin = resolve(repo, "target/debug/goat2-host");
  if (!existsSync(hostBin)) throw new Error("Build target/debug/goat2-host before running this proof");
  const realGit = resolveRealGit();

  const scratch = resolve(scratchRoot, `gh-delay-${process.pid}`);
  rmSync(scratch, { recursive: true, force: true });
  mkdirSync(scratch, { recursive: true });
  const projectDir = createRepoWithUpstream(realGit, scratch);
  const binDir = resolve(scratch, "bin");
  mkdirSync(binDir, { recursive: true });
  const ghCallsLog = resolve(scratch, "gh-calls.log");
  const releaseGh = resolve(scratch, "release-gh");

  const fakeGh = resolve(binDir, "gh");
  writeFileSync(
    fakeGh,
    `#!/usr/bin/env bash
set -euo pipefail
printf '%s\\n' "$*" >> "${ghCallsLog}"
for _ in $(seq 1 600); do
  if [[ -f "${releaseGh}" ]]; then
    break
  fi
  sleep 0.05
done
cat <<'JSON'
[{"number":42,"title":"Local-first PR","url":"https://github.com/goat-si/goat/pull/42","state":"OPEN","isDraft":false,"headRefName":"feat/local-first","baseRefName":"main","updatedAt":"2026-12-03T01:00:00Z"}]
JSON
`,
    "utf8",
  );
  chmodSync(fakeGh, 0o755);

  const host = spawn(hostBin, [], {
    cwd: repo,
    detached: true,
    stdio: ["pipe", "pipe", "ignore"],
    env: {
      ...process.env,
      PATH: `${binDir}:${process.env.PATH ?? ""}`,
      GOAT2_DATA_DIR: resolve(scratch, "data"),
      GOAT2_HOST_PORT: "0",
      GOAT2_HOST_TOKEN: token,
      GOAT2_DEV_ALLOWED_ORIGINS: webOrigin,
      GOAT2_FORGE_HELPER_NODE: process.execPath,
      GOAT2_FORGE_HELPER_ENTRY: resolve(repo, "apps/forge-helper/src/index.ts"),
    },
  });

  let socket: WebSocket | undefined;
  try {
    const wsUrl = await hostReady(host);
    socket = new WebSocket(`${wsUrl}?token=${encodeURIComponent(token)}`);
    await once(socket, "open");
    const wire = new Wire(socket);
    wire.send({ type: "subscribe_cards", subId: "cl-cards-gh", after: null });
    await wire.take((frame) => frame.type === "cards_caught_up" && frame.subId === "cl-cards-gh");
    await wire.command({
      type: "create_project",
      reqId: "create-proj-gh",
      clientRequestId: "create-proj-gh",
      workspaceRoot: projectDir,
      title: "goat2",
    });

    await page.setViewportSize({ width: 1600, height: 900 });
    await page.goto(`/?host=${encodeURIComponent(wsUrl)}&token=${encodeURIComponent(token)}`);
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();

    const versionControl = page.locator('[aria-label="Version Control"]');
    await expect(versionControl).toBeVisible();

    // Local branch and diff counts appear immediately without waiting for delayed gh pr list.
    await expect(versionControl.locator("[data-changes-action]")).toBeVisible({ timeout: 5_000 });
    await expect(versionControl).toContainText("feat/local-first");
    await expect(versionControl).toContainText("+1");
    await expect(versionControl).toContainText("-0");
    await expect(versionControl.locator("[data-git-pr-loading]")).toBeVisible({ timeout: 5_000 });

    // Wait deterministically until gh actually started, then hold 20s to verify local stays intact & single gh call.
    await expect.poll(() => existsSync(ghCallsLog), { timeout: 10_000 }).toBe(true);
    await page.waitForTimeout(20_000);
    await expect(versionControl.locator("[data-changes-action]")).toBeVisible();
    await expect(versionControl).toContainText("feat/local-first");
    await expect(versionControl.locator("[data-git-pr-loading]")).toBeVisible();
    await expect(versionControl.locator('[role="alert"]')).toHaveCount(0);
    const ghLines = readFileSync(ghCallsLog, "utf8").trim().split("\n").filter(Boolean);
    expect(ghLines).toHaveLength(1);

    // Release delayed gh pr list: PR row fills in and PR loading clears.
    writeFileSync(releaseGh, "go\n", "utf8");
    await expect(versionControl.locator("[data-git-pr-loading]")).toHaveCount(0, { timeout: 10_000 });
    await expect(versionControl).toContainText("#42", { timeout: 10_000 });
    await expect(versionControl.locator('[role="alert"]')).toHaveCount(0);

    proofPassed = true;
  } finally {
    writeFileSync(releaseGh, "cleanup\n", "utf8");
    socket?.close();
    try {
      await stopHost(host);
    } finally {
      if (proofPassed) rmSync(scratch, { recursive: true, force: true });
      else console.log("retained failure scratch:", scratch);
    }
  }
});

test("real host failing gh pr list keeps local Version Control intact with no error alert", async ({
  page,
}) => {
  let proofPassed = false;
  const hostBin = resolve(repo, "target/debug/goat2-host");
  if (!existsSync(hostBin)) throw new Error("Build target/debug/goat2-host before running this proof");
  const realGit = resolveRealGit();

  const scratch = resolve(scratchRoot, `gh-fail-${process.pid}`);
  rmSync(scratch, { recursive: true, force: true });
  mkdirSync(scratch, { recursive: true });
  const projectDir = createRepoWithUpstream(realGit, scratch);
  const binDir = resolve(scratch, "bin");
  mkdirSync(binDir, { recursive: true });
  const ghCallsLog = resolve(scratch, "gh-fail-calls.log");

  const fakeGh = resolve(binDir, "gh");
  writeFileSync(
    fakeGh,
    `#!/usr/bin/env bash
printf '%s\\n' "$*" >> "${ghCallsLog}"
echo "You are not logged into any GitHub hosts." >&2
exit 1
`,
    "utf8",
  );
  chmodSync(fakeGh, 0o755);

  const host = spawn(hostBin, [], {
    cwd: repo,
    detached: true,
    stdio: ["pipe", "pipe", "ignore"],
    env: {
      ...process.env,
      PATH: `${binDir}:${process.env.PATH ?? ""}`,
      GOAT2_DATA_DIR: resolve(scratch, "data"),
      GOAT2_HOST_PORT: "0",
      GOAT2_HOST_TOKEN: token,
      GOAT2_DEV_ALLOWED_ORIGINS: webOrigin,
      GOAT2_FORGE_HELPER_NODE: process.execPath,
      GOAT2_FORGE_HELPER_ENTRY: resolve(repo, "apps/forge-helper/src/index.ts"),
    },
  });

  let socket: WebSocket | undefined;
  try {
    const wsUrl = await hostReady(host);
    socket = new WebSocket(`${wsUrl}?token=${encodeURIComponent(token)}`);
    await once(socket, "open");
    const wire = new Wire(socket);
    wire.send({ type: "subscribe_cards", subId: "cl-cards-gh-fail", after: null });
    await wire.take((frame) => frame.type === "cards_caught_up" && frame.subId === "cl-cards-gh-fail");
    await wire.command({
      type: "create_project",
      reqId: "create-proj-gh-fail",
      clientRequestId: "create-proj-gh-fail",
      workspaceRoot: projectDir,
      title: "goat2",
    });

    await page.setViewportSize({ width: 1600, height: 900 });
    await page.goto(`/?host=${encodeURIComponent(wsUrl)}&token=${encodeURIComponent(token)}`);
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();

    const versionControl = page.locator('[aria-label="Version Control"]');
    await expect(versionControl).toBeVisible();
    await expect.poll(() => existsSync(ghCallsLog), { timeout: 10_000 }).toBe(true);
    await expect(versionControl.locator("[data-changes-action]")).toBeVisible({ timeout: 5_000 });
    await expect(versionControl.locator("[data-git-pr-loading]")).toHaveCount(0, { timeout: 5_000 });
    await expect(versionControl).toContainText("feat/local-first");
    await expect(versionControl).toContainText("Changes (Uncommitted)");
    await expect(versionControl).toContainText("+1");
    await expect(versionControl).toContainText("-0");
    await expect(versionControl.locator('[role="alert"]')).toHaveCount(0);
    await expect(versionControl.getByRole("button", { name: "Retry", exact: true })).toHaveCount(0);

    proofPassed = true;
  } finally {
    socket?.close();
    try {
      await stopHost(host);
    } finally {
      if (proofPassed) rmSync(scratch, { recursive: true, force: true });
      else console.log("retained failure scratch:", scratch);
    }
  }
});
