import { expect, type Page } from "@playwright/test";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
export const REPO_ROOT = resolve(here, "../../../..");
export const HOST_BIN = process.env.GOAT2_HOST_BIN ?? join(REPO_ROOT, "target/debug/goat2-host");
export const SCRATCH_ROOT = join(homedir(), ".cache/goat2/scratch/acc");
export const ARTIFACTS_ROOT = join(
  REPO_ROOT,
  "acc-artifacts",
  `round-${process.env.GOAT2_ACC_ROUND ?? "1"}`,
);

export interface HostReady {
  wsUrl: string;
  mcpUrl: string;
  port: number;
  generation: number;
}

export interface ManagedHost {
  readonly scenarioId: string;
  readonly dataDir: string;
  readonly port: number;
  readonly token: string;
  wsUrl: string;
  ready: HostReady;
  readonly stderrLines: string[];
  appUrl(extraParams?: Record<string, string>): string;
  restart(beforeStart?: () => void): Promise<HostReady>;
  stop(): Promise<void>;
  readHostLogTail(maxLines?: number): string;
}

async function allocateFreePort(): Promise<number> {
  return await new Promise<number>((resolvePort, reject) => {
    const server = createServer();
    server.unref();
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      if (!addr || typeof addr === "string") {
        server.close(() => reject(new Error("failed to allocate port")));
        return;
      }
      const { port } = addr;
      server.close((err) => (err ? reject(err) : resolvePort(port)));
    });
  });
}

function killProcessTree(proc: ChildProcess | null, signal: NodeJS.Signals = "SIGTERM") {
  if (!proc || proc.pid === undefined) return;
  try {
    process.kill(-proc.pid, signal);
  } catch {
    try {
      proc.kill(signal);
    } catch {
      /* already exited */
    }
  }
}

async function waitForExit(proc: ChildProcess | null, timeoutMs = 8_000): Promise<void> {
  if (!proc || proc.exitCode !== null || proc.signalCode !== null) return;
  await new Promise<void>((resolveExit) => {
    const timer = setTimeout(() => {
      killProcessTree(proc, "SIGKILL");
      resolveExit();
    }, timeoutMs);
    proc.once("exit", () => {
      clearTimeout(timer);
      resolveExit();
    });
  });
}

async function spawnHostProcess(
  dataDir: string,
  port: number,
  token: string,
  stderrLines: string[],
  extraEnv?: Record<string, string>,
): Promise<{ proc: ChildProcess; ready: HostReady }> {
  if (!existsSync(HOST_BIN)) {
    throw new Error(`goat2-host binary not found at ${HOST_BIN}; build it first`);
  }
  const webPort = Number(process.env.GOAT2_ACC_WEB_PORT ?? 5811);
  const forgeEntry = process.env.GOAT2_ACC_FORGE_ENTRY ?? join(REPO_ROOT, "apps/forge-helper/dist/main.js");
  const hcBin = join(SCRATCH_ROOT, "bin/hc");
  const proc = spawn(HOST_BIN, ["serve", "--data-dir", dataDir, "--port", String(port)], {
    cwd: REPO_ROOT,
    detached: true,
    stdio: ["ignore", "pipe", "pipe"],
    env: {
      ...process.env,
      GOAT2_HOST_TOKEN: token,
      GOAT2_DEV_ALLOWED_ORIGINS: `http://127.0.0.1:${webPort},http://localhost:${webPort}`,
      ...(existsSync(forgeEntry)
        ? {
            GOAT2_FORGE_HELPER_NODE: process.execPath,
            GOAT2_FORGE_HELPER_ENTRY: forgeEntry,
          }
        : {}),
      ...(existsSync(hcBin) ? { GOAT2_HC_BIN: hcBin } : {}),
      GOAT2_LOG: process.env.GOAT2_ACC_HOST_LOG ?? "goat2_host=info,goat2_engine_codex=info,warn",
      GOAT2_SHELL_PROBE: "0",
      ...extraEnv,
    },
  });

  let stdoutBuf = "";
  let stderrBuf = "";
  proc.stderr?.on("data", (chunk: Buffer) => {
    stderrBuf += chunk.toString("utf8");
    const parts = stderrBuf.split(/\r?\n/);
    stderrBuf = parts.pop() ?? "";
    for (const line of parts) {
      if (!line) continue;
      stderrLines.push(line.replaceAll(token, "***"));
      if (stderrLines.length > 500) stderrLines.shift();
    }
  });

  const ready = await new Promise<HostReady>((resolveReady, rejectReady) => {
    const timer = setTimeout(() => {
      killProcessTree(proc, "SIGKILL");
      rejectReady(
        new Error(
          `goat2-host did not emit ready line within 30s. stderr:\n${stderrLines.slice(-40).join("\n")}`,
        ),
      );
    }, 30_000);

    proc.once("exit", (code, sig) => {
      clearTimeout(timer);
      rejectReady(
        new Error(
          `goat2-host exited early (code=${code}, sig=${sig}). stderr:\n${stderrLines.slice(-40).join("\n")}`,
        ),
      );
    });

    proc.stdout?.on("data", (chunk: Buffer) => {
      stdoutBuf += chunk.toString("utf8");
      const parts = stdoutBuf.split(/\r?\n/);
      stdoutBuf = parts.pop() ?? "";
      for (const line of parts) {
        const trimmed = line.trim();
        if (!trimmed.startsWith("{")) continue;
        try {
          const parsed = JSON.parse(trimmed) as Partial<HostReady>;
          if (typeof parsed.wsUrl === "string" && typeof parsed.port === "number") {
            clearTimeout(timer);
            resolveReady(parsed as HostReady);
            return;
          }
        } catch {
          /* ignore non-JSON lines */
        }
      }
    });
  });

  return { proc, ready };
}

export async function startRealHost(
  scenarioId: string,
  options?: { extraEnv?: Record<string, string>; seedDataDir?: (dataDir: string) => void },
): Promise<ManagedHost> {
  const scenarioScratch = join(SCRATCH_ROOT, scenarioId);
  rmSync(scenarioScratch, { recursive: true, force: true });
  const dataDir = join(scenarioScratch, "data");
  mkdirSync(dataDir, { recursive: true });
  options?.seedDataDir?.(dataDir);

  const port = await allocateFreePort();
  const token = randomBytes(18).toString("hex");
  const stderrLines: string[] = [];

  let { proc, ready } = await spawnHostProcess(dataDir, port, token, stderrLines, options?.extraEnv);
  let stopped = false;

  const host: ManagedHost = {
    scenarioId,
    dataDir,
    port,
    token,
    wsUrl: ready.wsUrl,
    ready,
    stderrLines,
    appUrl(extraParams?: Record<string, string>) {
      const qs = new URLSearchParams({ host: host.wsUrl, token: host.token, ...extraParams });
      return `/?${qs.toString()}`;
    },
    async restart(beforeStart?: () => void) {
      killProcessTree(proc, "SIGTERM");
      await waitForExit(proc, 8_000);
      beforeStart?.();
      const restarted = await spawnHostProcess(dataDir, port, token, stderrLines, options?.extraEnv);
      proc = restarted.proc;
      ready = restarted.ready;
      host.wsUrl = ready.wsUrl;
      host.ready = ready;
      return ready;
    },
    async stop() {
      if (stopped) return;
      stopped = true;
      killProcessTree(proc, "SIGTERM");
      await waitForExit(proc, 8_000);
    },
    readHostLogTail(maxLines = 120) {
      const sections: string[] = [];
      const hostJsonl = join(dataDir, "logs/host.jsonl");
      if (existsSync(hostJsonl)) {
        try {
          const content = readFileSync(hostJsonl, "utf8").replaceAll(token, "***");
          const lines = content.trimEnd().split(/\r?\n/);
          sections.push("=== logs/host.jsonl tail ===", ...lines.slice(-maxLines));
        } catch {
          /* ignore */
        }
      }
      if (stderrLines.length > 0) {
        sections.push("=== stderr tail ===", ...stderrLines.slice(-maxLines));
      }
      return sections.join("\n");
    },
  };

  return host;
}

export function createGitProject(scenarioId: string, name = "demo-repo"): string {
  const dir = join(SCRATCH_ROOT, scenarioId, name);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(join(dir, "src"), { recursive: true });
  writeFileSync(join(dir, "README.md"), "# Demo Repo\n\nInitial readme content.\n");
  writeFileSync(join(dir, "notes.txt"), "alpha\nbeta\ngamma\n");
  writeFileSync(join(dir, "src/hello.ts"), 'export const greeting = "hello";\n');
  writeFileSync(
    join(dir, "package.json"),
    JSON.stringify({ name, version: "0.1.0", private: true }, null, 2) + "\n",
  );
  execFileSync("git", ["init", "-b", "main"], { cwd: dir, stdio: "ignore" });
  execFileSync("git", ["config", "user.name", "GOAT Acc"], { cwd: dir, stdio: "ignore" });
  execFileSync("git", ["config", "user.email", "acc@goat.local"], { cwd: dir, stdio: "ignore" });
  execFileSync("git", ["add", "."], { cwd: dir, stdio: "ignore" });
  execFileSync("git", ["commit", "-m", "Initial commit"], { cwd: dir, stdio: "ignore" });
  return dir;
}

export function createPlainFolder(scenarioId: string, name = "plain-folder"): string {
  const dir = join(SCRATCH_ROOT, scenarioId, name);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, "notes.txt"), "plain non-git folder\n");
  return dir;
}

export async function saveFailureArtifacts(
  page: Page,
  host: ManagedHost | null,
  scenarioId: string,
  extraInfo?: string,
): Promise<{ screenshotPath: string; logPath: string }> {
  mkdirSync(ARTIFACTS_ROOT, { recursive: true });
  const screenshotPath = join(ARTIFACTS_ROOT, `${scenarioId}.png`);
  const logPath = join(ARTIFACTS_ROOT, `${scenarioId}-host.log`);
  try {
    await page.screenshot({ path: screenshotPath, fullPage: false });
  } catch {
    /* page may already be closed */
  }
  let errorBoundaryDetails = "";
  try {
    const detailsSummary = page.getByText("Error details", { exact: true });
    if (await detailsSummary.isVisible({ timeout: 500 }).catch(() => false)) {
      await detailsSummary.click().catch(() => {});
      errorBoundaryDetails = (await page.locator('[role="alert"]').innerText().catch(() => "")) || "";
    }
  } catch {
    /* ignore */
  }
  const logText = [
    extraInfo ? `=== failure context ===\n${extraInfo}\n` : "",
    errorBoundaryDetails ? `=== error boundary ===\n${errorBoundaryDetails}\n` : "",
    host ? host.readHostLogTail(150) : "(no host)",
  ]
    .filter(Boolean)
    .join("\n");
  writeFileSync(logPath, logText + "\n", "utf8");
  return { screenshotPath, logPath };
}

export async function openThreadsMode(page: Page, host: ManagedHost): Promise<void> {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(host.appUrl(), { waitUntil: "domcontentloaded" });
  // Wait for host WebSocket connection to open (no disconnected status banner).
  await expect(page.getByText("Not connected to GOAT host.")).toHaveCount(0, { timeout: 20_000 });
  // Switch to Threads mode via rail button (app defaults to bots mode on fresh localStorage).
  const railThreads = page.locator("[data-rail-threads]");
  await expect(railThreads).toBeVisible({ timeout: 25_000 });
  const isActive = await railThreads.getAttribute("data-active");
  if (isActive !== "true") {
    await railThreads.click();
  }
  await expect(page.locator("[data-thread-sidebar-header]")).toBeVisible({ timeout: 20_000 });
}

export async function addProjectViaUi(page: Page, folderPath: string): Promise<void> {
  // Click "New thread" in the sidebar header to ensure we are on the draft composer or hero.
  const newThreadBtn = page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" });
  if (await newThreadBtn.isVisible()) {
    await newThreadBtn.click();
  }
  const draftTrigger = page.locator("[data-draft-project-trigger]");
  if (await draftTrigger.isVisible({ timeout: 5_000 }).catch(() => false)) {
    await draftTrigger.click();
    await page.getByRole("option", { name: "Add project" }).click();
  } else {
    // Fallback: open via project filter or command palette
    const filterBtn = page.getByLabel("Filter threads by project", { exact: true });
    if (await filterBtn.isVisible({ timeout: 3_000 }).catch(() => false)) {
      await filterBtn.click();
      await page.getByRole("option", { name: "Add project" }).click();
    } else {
      await page.keyboard.press("ControlOrMeta+k");
    }
  }
  const palette = page.getByTestId("command-palette");
  await expect(palette).toBeVisible({ timeout: 10_000 });
  await palette.getByRole("option", { name: /Local folder/ }).click();
  await palette.getByRole("combobox").fill(folderPath);
  await palette.getByRole("button", { name: /^(Create & )?Add/ }).click();
  await expect(palette).toHaveCount(0, { timeout: 10_000 });
}

export async function selectModelAndEffort(
  page: Page,
  modelPattern: RegExp = /GPT-6\.1 Terra|gpt-6\.1-terra/i,
  effort: "low" | "medium" | "high" = "low",
): Promise<void> {
  const chip = page.locator("[data-model-chip]").first();
  await expect(chip).toBeVisible({ timeout: 15_000 });
  const currentText = (await chip.innerText()).trim();
  const wantsLow = effort === "low";
  if (modelPattern.test(currentText) && (!wantsLow || /low/i.test(currentText))) {
    return;
  }
  await chip.locator("button").first().click();
  const panel = page.locator("[data-model-panel]");
  await expect(panel).toBeVisible({ timeout: 10_000 });

  // Ensure Codex provider is selected if provider rail exists
  const codexBtn = panel.locator('button[aria-label^="Codex"]').first();
  if (await codexBtn.isVisible({ timeout: 2_000 }).catch(() => false)) {
    await codexBtn.click();
  }

  // Click matching model row
  const row = panel.locator("button[data-model-row]").filter({ hasText: modelPattern }).first();
  await expect(row).toBeVisible({ timeout: 15_000 });
  await row.click();

  // Set effort if effort column is present
  const effortCol = panel.locator("[data-effort-column]");
  if (await effortCol.isVisible({ timeout: 2_000 }).catch(() => false)) {
    const effortBtn = effortCol.getByRole("button", { name: new RegExp(`^${effort}$`, "i") });
    if (await effortBtn.isVisible({ timeout: 1_000 }).catch(() => false)) {
      await effortBtn.click();
    } else {
      // Base-UI slider: Home/ArrowDown goes to lowest effort ("low"), ArrowUp increases
      const thumb = effortCol.locator('[role="slider"], input[type="range"]').first();
      if (await thumb.isVisible({ timeout: 1_000 }).catch(() => false)) {
        await thumb.focus();
        await page.keyboard.press("Home");
        if (effort === "medium") await page.keyboard.press("ArrowUp");
        if (effort === "high") {
          await page.keyboard.press("ArrowUp");
          await page.keyboard.press("ArrowUp");
        }
      }
    }
  }
  await page.keyboard.press("Escape");
  await expect(panel).toHaveCount(0, { timeout: 5_000 });
}

export function composerTextbox(page: Page) {
  return page.locator('[data-chat-column] [role="textbox"][aria-label="Message"], [data-testid="composer-editor"]').first();
}

export async function sendComposerMessage(page: Page, text: string): Promise<void> {
  const input = composerTextbox(page);
  await expect(input).toBeVisible({ timeout: 15_000 });
  await input.click();
  await input.fill(text);
  await input.press("Enter");
}

export async function waitForRunToFinish(page: Page, timeoutMs = 120_000): Promise<void> {
  const stopBtn = page.getByRole("button", { name: "Stop", exact: true });
  // Wait briefly for Stop to appear (fast runs might already finish, so don't fail if it already ended)
  await stopBtn.waitFor({ state: "visible", timeout: 15_000 }).catch(() => {});
  await expect(stopBtn).toHaveCount(0, { timeout: timeoutMs });
}

export async function waitForTimelineText(
  page: Page,
  pattern: string | RegExp,
  timeoutMs = 120_000,
): Promise<void> {
  const timeline = page.locator("[data-timeline]").first();
  await expect(timeline).toBeVisible({ timeout: 20_000 });
  await expect(timeline).toContainText(pattern, { timeout: timeoutMs });
}
