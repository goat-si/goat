// Real-host Playwright E2E proof for N10: person-only import from GOAT 2 (Dev) into Nightly/Release.
// Uses two isolated scratch data dirs under ~/.cache/goat2/scratch/n10/dev-import-e2e and never
// touches ~/.goat2, ~/.goat2-dev, or /Applications/.
import { chromium, expect, test, type Page } from "@playwright/test";
import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";

const repoRoot = path.resolve(import.meta.dirname, "../../..");
const hostBin = process.env.GOAT2_HOST_BIN ?? path.join(repoRoot, "target/debug/goat2-host");
const scratchRoot = path.join(os.homedir(), ".cache/goat2/scratch/n10/dev-import-e2e");
const webPort = Number(process.env.GOAT2_WEB_PORT ?? 5733);

const chrome =
  process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH ??
  (!existsSync(chromium.executablePath()) && existsSync("/usr/local/bin/google-chrome")
    ? "/usr/local/bin/google-chrome"
    : undefined);

test.use({
  viewport: { width: 1440, height: 1000 },
  ...(chrome ? { launchOptions: { executablePath: chrome } } : {}),
});
test.describe.configure({ mode: "serial" });
test.skip(
  !existsSync(hostBin) && process.env.GOAT2_REAL_HOST_E2E !== "1",
  "build goat2-host (or set GOAT2_HOST_BIN / GOAT2_REAL_HOST_E2E=1) for real-host dev-import E2E",
);

const runningHosts: ChildProcessWithoutNullStreams[] = [];

test.beforeAll(() => {
  if (!existsSync(hostBin)) {
    throw new Error(`Real-host dev-import E2E requested but goat2-host binary is missing: ${hostBin}`);
  }
  rmSync(scratchRoot, { recursive: true, force: true });
  mkdirSync(scratchRoot, { recursive: true, mode: 0o700 });
});

test.afterAll(async () => {
  while (runningHosts.length > 0) {
    const child = runningHosts.pop();
    if (child) await stopHost(child);
  }
  rmSync(scratchRoot, { recursive: true, force: true });
});

function snapshotTree(rootDir: string): Record<string, string> {
  const out: Record<string, string> = {};
  const walk = (current: string) => {
    const entries = readdirSync(current, { withFileTypes: true }).sort((a, b) =>
      a.name.localeCompare(b.name),
    );
    for (const entry of entries) {
      const full = path.join(current, entry.name);
      const rel = path.relative(rootDir, full);
      if (entry.isDirectory()) {
        walk(full);
      } else if (entry.isFile()) {
        out[rel] = readFileSync(full).toString("base64");
      }
    }
  };
  walk(rootDir);
  return out;
}

function sha256SetupScript(name: string, command: string, isAsync: boolean): string {
  return createHash("sha256")
    .update(name)
    .update("\0")
    .update(command)
    .update("\0")
    .update(isAsync ? "async" : "sync")
    .digest("hex");
}

interface ScratchFixture {
  runDir: string;
  devDir: string;
  nightlyDir: string;
  externalProjectDir: string;
  oldProjectId: string;
  expectedScriptDigest: string;
}

function createScratchFixture(label: string): ScratchFixture {
  const runDir = path.join(scratchRoot, `${label}-${process.pid}`);
  rmSync(runDir, { recursive: true, force: true });
  const devDir = path.join(runDir, ".goat2-dev");
  const nightlyDir = path.join(runDir, ".goat2");
  const externalProjectDir = path.join(runDir, "repo-alpha");

  mkdirSync(devDir, { recursive: true, mode: 0o700 });
  mkdirSync(nightlyDir, { recursive: true, mode: 0o700 });
  chmodSync(nightlyDir, 0o700);
  mkdirSync(externalProjectDir, { recursive: true });
  writeFileSync(path.join(externalProjectDir, "README.md"), "# Repo Alpha\n");

  const canonicalDevDir = realpathSync(devDir);
  const canonicalProjectDir = realpathSync(externalProjectDir);

  // 1. settings.json (includes an external MCP server with a secret slot that must be cleared on import)
  writeFileSync(
    path.join(devDir, "settings.json"),
    JSON.stringify(
      {
        version: 1,
        settings: {
          goatBotAlerts: "off",
          newWorktreesStartFromOrigin: false,
          threadTitleInstructions: "Keep titles concise and direct",
          mcpServers: {
            github: {
              transport: "stdio",
              enabled: true,
              command: "gh-mcp",
              args: ["serve"],
              env: {
                GITHUB_TOKEN: {
                  hasValue: true,
                  source: "stored",
                },
              },
            },
          },
        },
      },
      null,
      2,
    ),
  );

  // 2. provider-instances.json (plus Dev provider-homes and provider-secrets that must NEVER be copied)
  const devShadowHome = path.join(canonicalDevDir, "provider-homes", "codex-work");
  mkdirSync(devShadowHome, { recursive: true });
  writeFileSync(path.join(devShadowHome, "auth.json"), JSON.stringify({ token: "secret-never-copy" }));

  writeFileSync(
    path.join(devDir, "provider-instances.json"),
    JSON.stringify(
      [
        {
          instanceId: "codex",
          driver: "codex",
          enabled: true,
          displayName: "My Dev Codex",
          config: { launchArgs: "--fast" },
          environment: ["OPENAI_API_KEY"],
          signInEnvironment: ["OPENAI_API_KEY"],
        },
        {
          instanceId: "codex-work",
          driver: "codex",
          enabled: false,
          displayName: "Work Codex",
          config: {
            shadowHomePath: devShadowHome,
            binaryPath: "/usr/local/bin/codex",
          },
        },
      ],
      null,
      2,
    ),
  );
  writeFileSync(
    path.join(devDir, "provider-secrets.json"),
    JSON.stringify({ codex: { OPENAI_API_KEY: "sk-live-never-copy" } }),
  );

  // 3. projects.json (pointing at the scratch external project directory)
  const oldProjectId = "project_dev_old_alpha";
  writeFileSync(
    path.join(devDir, "projects.json"),
    JSON.stringify(
      {
        version: 1,
        projects: [
          {
            id: oldProjectId,
            title: "Repo Alpha",
            hasCustomTitle: true,
            workspaceRoot: canonicalProjectDir,
            defaultModelSelection: null,
            autoPull: true,
            scripts: [
              {
                id: "setup",
                name: "Setup",
                command: "pnpm install",
                icon: "configure",
                runOnWorktreeCreate: true,
                async: false,
              },
            ],
            pinnedAt: "2026-12-01T00:00:00Z",
            createdAt: "2026-12-01T00:00:00Z",
            updatedAt: "2026-12-01T00:00:00Z",
            deletedAt: null,
          },
        ],
      },
      null,
      2,
    ),
  );

  // 4. approved-setup-scripts.json (external project approval + a Dev-internal entry that must be filtered out)
  const expectedScriptDigest = sha256SetupScript("Setup", "pnpm install", false);
  const devInternalProj = path.join(canonicalDevDir, "projects", "dev-only");
  mkdirSync(devInternalProj, { recursive: true });
  writeFileSync(
    path.join(devDir, "approved-setup-scripts.json"),
    JSON.stringify(
      {
        version: 1,
        projects: {
          [canonicalProjectDir]: {
            Setup: expectedScriptDigest,
          },
          [devInternalProj]: {
            Internal: sha256SetupScript("Internal", "echo dev-only", true),
          },
        },
      },
      null,
      2,
    ),
  );

  // 5. Sensitive / channel-specific files and dummy worktree folder that must NEVER be copied
  mkdirSync(path.join(devDir, "secrets"), { recursive: true });
  writeFileSync(path.join(devDir, "secrets", "vault.bin"), "top-secret-vault");

  mkdirSync(path.join(devDir, "pen"), { recursive: true });
  writeFileSync(path.join(devDir, "pen", "node.key"), "pen-private-key");

  mkdirSync(path.join(devDir, "threads", "t-dev"), { recursive: true });
  writeFileSync(path.join(devDir, "threads", "t-dev", "goat.jsonl"), '{"type":"thread"}\n');

  mkdirSync(path.join(devDir, "worktrees", "repo-alpha-wt"), { recursive: true });
  writeFileSync(path.join(devDir, "worktrees", "repo-alpha-wt", "marker.txt"), "stay-in-dev");

  return {
    runDir,
    devDir: canonicalDevDir,
    nightlyDir: realpathSync(nightlyDir),
    externalProjectDir: canonicalProjectDir,
    oldProjectId,
    expectedScriptDigest,
  };
}

interface StartedHost {
  child: ChildProcessWithoutNullStreams;
  wsUrl: string;
  token: string;
}

async function startRealHost(nightlyDir: string, devDir: string, token: string): Promise<StartedHost> {
  const child = spawn(hostBin, [], {
    cwd: repoRoot,
    stdio: ["pipe", "pipe", "pipe"],
    env: {
      ...process.env,
      GOAT2_DATA_DIR: nightlyDir,
      GOAT2_DEV_DATA_DIR: devDir,
      GOAT2_HOST_PORT: "0",
      GOAT2_HOST_TOKEN: token,
      GOAT2_HOST_OWNER: "app",
      GOAT2_ENGINE: "fake",
      GOAT2_SHELL_PROBE: "0",
      GOAT2_DEV_ALLOWED_ORIGINS: `http://localhost:${webPort},http://127.0.0.1:${webPort}`,
    },
  });
  runningHosts.push(child);

  let stderrTail = "";
  child.stderr.on("data", (chunk: Buffer) => {
    stderrTail = (stderrTail + chunk.toString("utf8")).slice(-2000);
  });

  const lines = createInterface({ input: child.stdout });
  const abort = new AbortController();
  let timer: ReturnType<typeof setTimeout> | undefined;

  try {
    const wsUrl = await Promise.race([
      (async () => {
        for await (const line of lines) {
          const trimmed = line.trim();
          if (!trimmed.startsWith("{")) continue;
          const parsed = JSON.parse(trimmed) as { wsUrl?: string };
          if (parsed.wsUrl) return parsed.wsUrl;
        }
        throw new Error(`goat2-host stdout closed before ready line. stderr: ${stderrTail}`);
      })(),
      once(child, "exit", { signal: abort.signal }).then(([code, signal]) => {
        throw new Error(
          `goat2-host exited before ready (code=${String(code)}, signal=${String(signal)}). stderr: ${stderrTail}`,
        );
      }),
      new Promise<never>((_, reject) => {
        timer = setTimeout(
          () => reject(new Error(`goat2-host readiness timed out. stderr: ${stderrTail}`)),
          20_000,
        );
      }),
    ]);

    const hostRecordPath = path.join(nightlyDir, "host.json");
    await expect.poll(() => existsSync(hostRecordPath), { timeout: 10_000 }).toBe(true);
    return { child, wsUrl, token };
  } catch (error) {
    await stopHost(child);
    throw error;
  } finally {
    clearTimeout(timer);
    abort.abort();
    lines.close();
    child.stdout.resume();
  }
}

async function stopHost(child: ChildProcessWithoutNullStreams): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null || child.pid === undefined) return;
  const exited = once(child, "exit").then(() => {});
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    if (!child.stdin.destroyed) child.stdin.end();
  } catch {
    // stdin already closed
  }
  const stopped = await Promise.race([
    exited.then(() => true),
    new Promise<false>((resolve) => {
      timer = setTimeout(() => resolve(false), 5_000);
    }),
  ]);
  clearTimeout(timer);
  if (!stopped) {
    try {
      process.kill(-child.pid, "SIGTERM");
    } catch {
      try {
        child.kill("SIGTERM");
      } catch {
        // already exited
      }
    }
    const sigtermStopped = await Promise.race([
      exited.then(() => true),
      new Promise<false>((resolve) => {
        timer = setTimeout(() => resolve(false), 3_000);
      }),
    ]);
    clearTimeout(timer);
    if (!sigtermStopped) {
      try {
        process.kill(-child.pid, "SIGKILL");
      } catch {
        try {
          child.kill("SIGKILL");
        } catch {
          // already exited
        }
      }
      await exited;
    }
  }
}

async function openGeneralSettings(page: Page): Promise<void> {
  const accountButton = page.getByRole("button", { name: "Account and settings" });
  await expect(accountButton).toBeVisible({ timeout: 20_000 });
  await accountButton.click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await page.locator("[data-settings-nav]").getByRole("button", { name: "General", exact: true }).click();
  await expect(page.locator('[data-settings-page="general"]')).toBeVisible({ timeout: 15_000 });
}

test("imports settings, providers, projects, and approved scripts from GOAT 2 (Dev) without copying secrets or overwriting existing files", async ({
  page,
}) => {
  test.setTimeout(90_000);
  const fixture = createScratchFixture("import-flow");
  const devSnapshotBefore = snapshotTree(fixture.devDir);

  let host: StartedHost | undefined;
  try {
    host = await startRealHost(fixture.nightlyDir, fixture.devDir, "n10-dev-import-e2e-token");
    await page.goto(
      `/?host=${encodeURIComponent(host.wsUrl)}&token=${encodeURIComponent(host.token)}`,
    );

    // 1. First-run banner appears with "Import settings from GOAT 2 (Dev)".
    const banner = page.locator("[data-dev-import-banner]");
    await expect(banner).toBeVisible({ timeout: 20_000 });
    await expect(banner).toContainText("Import settings from GOAT 2 (Dev)");
    const importButton = banner.locator('[data-dev-import-action="import"]');
    await expect(importButton).toBeVisible();
    await expect(banner.locator('[data-dev-import-action="dismiss"]')).toBeVisible();

    // 2. Click "Import settings from GOAT 2 (Dev)" and verify the summary in the UI.
    await importButton.click();

    const bannerSummary = banner.locator("[data-dev-import-summary]");
    await expect(bannerSummary).toBeVisible({ timeout: 15_000 });
    await expect(bannerSummary.locator('[data-dev-import-item="settings"]')).toContainText("Imported");
    await expect(bannerSummary.locator('[data-dev-import-item="providerInstances"]')).toContainText(
      "2 imported",
    );
    await expect(bannerSummary.locator('[data-dev-import-item="projects"]')).toContainText(
      "1 re-registered",
    );
    await expect(
      bannerSummary.locator('[data-dev-import-item="approvedSetupScripts"]'),
    ).toContainText("1 imported");

    // Snapshot target config files right after first import so we can prove the second import
    // from Settings > General never overwrites any existing file.
    const importedFileNames = [
      "settings.json",
      "provider-instances.json",
      "projects.json",
      "approved-setup-scripts.json",
    ] as const;
    for (const fileName of importedFileNames) {
      expect(
        existsSync(path.join(fixture.nightlyDir, fileName)),
        `expected ${fileName} to exist in target dir`,
      ).toBe(true);
    }
    const targetBytesAfterFirstImport = Object.fromEntries(
      importedFileNames.map((fileName) => [
        fileName,
        readFileSync(path.join(fixture.nightlyDir, fileName)).toString("base64"),
      ]),
    );

    // 3. Dismiss the completed summary with Done and confirm the prompt stays hidden after reload.
    const doneButton = banner.locator('[data-dev-import-action="done"]');
    await expect(doneButton).toHaveText("Done");
    await doneButton.click();
    await expect(banner).toHaveCount(0);

    await page.reload();
    await openGeneralSettings(page);

    // 4. Settings > General shows "Import settings from GOAT 2 (Dev)"; since [data-dev-import-settings]
    // only renders once host_status.devImport arrives, this also proves the first-run banner did not reappear.
    const settingsSection = page.locator("[data-dev-import-settings]");
    await expect(settingsSection).toBeVisible({ timeout: 15_000 });
    await expect(settingsSection).toContainText("Import settings from GOAT 2 (Dev)");
    await expect(page.locator("[data-dev-import-banner]")).toHaveCount(0);

    // Clicking import again must keep every already-configured file untouched.
    await settingsSection.locator("[data-dev-import-settings-button]").getByRole("button").click();
    const settingsSummary = settingsSection.locator("[data-dev-import-summary]");
    await expect(settingsSummary).toBeVisible({ timeout: 15_000 });
    for (const itemId of [
      "settings",
      "providerInstances",
      "projects",
      "approvedSetupScripts",
    ] as const) {
      await expect(settingsSummary.locator(`[data-dev-import-item="${itemId}"]`)).toContainText(
        "Already configured (kept)",
      );
    }

    // 5. Verify on-disk target files were not overwritten by the second import.
    for (const fileName of importedFileNames) {
      expect(
        readFileSync(path.join(fixture.nightlyDir, fileName)).toString("base64"),
        `${fileName} must not be overwritten on repeat import`,
      ).toBe(targetBytesAfterFirstImport[fileName]);
    }

    // 6. Verify imported file contents and sanitization.
    const targetSettings = JSON.parse(
      readFileSync(path.join(fixture.nightlyDir, "settings.json"), "utf8"),
    ) as {
      version: number;
      settings: {
        goatBotAlerts: string;
        newWorktreesStartFromOrigin: boolean;
        threadTitleInstructions: string;
        mcpServers: Record<string, { command?: string; env?: Record<string, unknown> }>;
      };
    };
    expect(targetSettings.version).toBe(1);
    expect(targetSettings.settings.goatBotAlerts).toBe("off");
    expect(targetSettings.settings.newWorktreesStartFromOrigin).toBe(false);
    expect(targetSettings.settings.threadTitleInstructions).toBe("Keep titles concise and direct");
    expect(targetSettings.settings.mcpServers.github?.command).toBe("gh-mcp");
    expect(targetSettings.settings.mcpServers.github?.env ?? {}).toEqual({});

    const targetProviders = JSON.parse(
      readFileSync(path.join(fixture.nightlyDir, "provider-instances.json"), "utf8"),
    ) as Array<{
      instanceId: string;
      enabled: boolean;
      displayName?: string;
      config?: Record<string, string>;
      environment?: string[];
      signInEnvironment?: string[];
      secretConfig?: string[];
    }>;
    const codex = targetProviders.find((entry) => entry.instanceId === "codex");
    expect(codex?.displayName).toBe("My Dev Codex");
    expect(codex?.config?.launchArgs).toBe("--fast");
    expect(codex?.environment ?? []).toEqual([]);
    expect(codex?.signInEnvironment ?? []).toEqual([]);
    const codexWork = targetProviders.find((entry) => entry.instanceId === "codex-work");
    expect(codexWork?.enabled).toBe(false);
    expect(codexWork?.config?.binaryPath).toBe("/usr/local/bin/codex");
    expect(codexWork?.config?.shadowHomePath).toBeUndefined();

    const targetProjects = JSON.parse(
      readFileSync(path.join(fixture.nightlyDir, "projects.json"), "utf8"),
    ) as {
      version: number;
      projects: Array<{
        id: string;
        title: string;
        workspaceRoot: string;
        autoPull?: boolean;
        pinnedAt?: string | null;
        scripts: Array<{ name: string; command: string }>;
        deletedAt: string | null;
      }>;
    };
    expect(targetProjects.version).toBe(1);
    const liveProjects = targetProjects.projects.filter((project) => project.deletedAt === null);
    expect(liveProjects).toHaveLength(1);
    const importedAlpha = liveProjects[0];
    expect(importedAlpha).toBeDefined();
    if (!importedAlpha) throw new Error("expected imported Repo Alpha project");
    expect(importedAlpha.id).not.toBe(fixture.oldProjectId);
    expect(importedAlpha.id).toMatch(/^project_/);
    expect(importedAlpha.title).toBe("Repo Alpha");
    expect(importedAlpha.workspaceRoot).toBe(fixture.externalProjectDir);
    expect(importedAlpha.autoPull).toBe(true);
    expect(importedAlpha.pinnedAt).toBeTruthy();
    expect(importedAlpha.scripts).toEqual(
      expect.arrayContaining([expect.objectContaining({ name: "Setup", command: "pnpm install" })]),
    );

    const targetApproved = JSON.parse(
      readFileSync(path.join(fixture.nightlyDir, "approved-setup-scripts.json"), "utf8"),
    ) as {
      version: number;
      projects?: Record<string, Record<string, string>>;
    };
    expect(targetApproved.version).toBe(1);
    expect(Object.keys(targetApproved.projects ?? {})).toEqual([fixture.externalProjectDir]);
    expect(targetApproved.projects?.[fixture.externalProjectDir]?.Setup).toBe(
      fixture.expectedScriptDigest,
    );

    // 7. Verify sensitive and channel-specific Dev files were NEVER copied into target.
    expect(existsSync(path.join(fixture.nightlyDir, "provider-secrets.json"))).toBe(false);
    expect(existsSync(path.join(fixture.nightlyDir, "provider-homes"))).toBe(false);
    expect(existsSync(path.join(fixture.nightlyDir, "secrets", "vault.bin"))).toBe(false);
    expect(existsSync(path.join(fixture.nightlyDir, "pen"))).toBe(false);
    expect(existsSync(path.join(fixture.nightlyDir, "threads", "t-dev"))).toBe(false);
    expect(existsSync(path.join(fixture.nightlyDir, "worktrees", "repo-alpha-wt"))).toBe(false);

    // 8. Verify source Dev directory is byte-for-byte untouched.
    expect(snapshotTree(fixture.devDir)).toEqual(devSnapshotBefore);
  } finally {
    if (host) await stopHost(host.child);
    rmSync(fixture.runDir, { recursive: true, force: true });
  }
});

test("dismissing the first-run banner hides it across reload without importing while keeping Settings > General import available", async ({
  page,
}) => {
  test.setTimeout(90_000);
  const fixture = createScratchFixture("dismiss-flow");
  const devSnapshotBefore = snapshotTree(fixture.devDir);

  let host: StartedHost | undefined;
  try {
    host = await startRealHost(fixture.nightlyDir, fixture.devDir, "n10-dev-import-dismiss-token");
    await page.goto(
      `/?host=${encodeURIComponent(host.wsUrl)}&token=${encodeURIComponent(host.token)}`,
    );

    const banner = page.locator("[data-dev-import-banner]");
    await expect(banner).toBeVisible({ timeout: 20_000 });
    await banner.locator('[data-dev-import-action="dismiss"]').click();
    await expect(banner).toHaveCount(0);

    // Dismissing writes only dev-import-state.json; no Dev configuration is copied.
    // (Fresh goat2-host seeds an empty approved-setup-scripts.json with projects: {} on startup.)
    expect(existsSync(path.join(fixture.nightlyDir, "dev-import-state.json"))).toBe(true);
    expect(existsSync(path.join(fixture.nightlyDir, "settings.json"))).toBe(false);
    expect(existsSync(path.join(fixture.nightlyDir, "provider-instances.json"))).toBe(false);
    expect(existsSync(path.join(fixture.nightlyDir, "projects.json"))).toBe(false);
    const approvedPath = path.join(fixture.nightlyDir, "approved-setup-scripts.json");
    if (existsSync(approvedPath)) {
      const approved = JSON.parse(readFileSync(approvedPath, "utf8")) as {
        projects?: Record<string, unknown>;
      };
      expect(Object.keys(approved.projects ?? {})).toEqual([]);
    }

    // After reload, the banner stays hidden while Settings > General still offers manual import.
    await page.reload();
    await openGeneralSettings(page);
    await expect(page.locator("[data-dev-import-settings]")).toBeVisible({ timeout: 15_000 });
    await expect(page.locator("[data-dev-import-banner]")).toHaveCount(0);

    expect(snapshotTree(fixture.devDir)).toEqual(devSnapshotBefore);
  } finally {
    if (host) await stopHost(host.child);
    rmSync(fixture.runDir, { recursive: true, force: true });
  }
});
