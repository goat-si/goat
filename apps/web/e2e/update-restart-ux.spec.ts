import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const SCRATCH_OUT = process.env["GOAT2_U1_SCREENSHOT_DIR"] || null;
async function maybeSnap(page: Page, name: string) {
  if (!SCRATCH_OUT) return;
  mkdirSync(SCRATCH_OUT, { recursive: true });
  await page.screenshot({ path: join(SCRATCH_OUT, name), animations: "disabled" });
}

async function installMockDesktopUpdater(page: Page, initialTheme: "dark" | "light") {
  await page.addInitScript((theme: "dark" | "light") => {
    try {
      window.localStorage.setItem("goat:theme", theme);
    } catch {
      // Ignore storage restrictions.
    }
    type Listener = (state: Record<string, unknown>) => void;
    const listeners = new Set<Listener>();
    let seq = 1;
    let currentState: Record<string, unknown> = {
      epoch: "e2e-epoch-1",
      seq,
      installPolicy: "restart-when-idle",
      pendingUpdate: null,
      recoveryStatus: null,
      hostArch: "arm64",
      appArch: "arm64",
      runningUnderArm64Translation: false,
      enabled: true,
      status: "ready",
      channel: "nightly",
      currentVersion: "2.0.0",
      availableVersion: "2.1.0",
      downloadedVersion: "2.1.0",
      stagedVersion: "2.1.0",
      stagingPhase: null,
      preStaged: true,
      progress: { percent: 100 },
      restart: null,
      errorDetail: null,
      releaseNotes: [
        {
          version: "2.1.0",
          items: [
            "Background update pre-staging makes restarts complete in under two seconds.",
            "Cross-OS swap lock prevents double-launch races during updates.",
          ],
          totalItems: 2,
        },
      ],
      omittedReleaseCount: 0,
      downloadPercent: 100,
      checkedAt: "2026-12-10T00:00:00.000Z",
      message: null,
      errorContext: null,
      canRetry: true,
      pendingRestartReason: null,
    };

    const emit = (patch: Record<string, unknown>) => {
      seq += 1;
      currentState = { ...currentState, ...patch, seq };
      for (const listener of listeners) listener(currentState);
    };

    (window as unknown as { __pushDesktopUpdateState?: (patch: Record<string, unknown>) => void }).__pushDesktopUpdateState = emit;

    (window as unknown as { goat2Desktop: unknown }).goat2Desktop = {
      platform: "darwin",
      getUpdateState: async () => currentState,
      onUpdateState: (listener: Listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      checkForUpdate: async () => ({ checked: true, state: currentState }),
      downloadUpdate: async () => ({ accepted: true, completed: true, state: currentState }),
      installUpdate: async (req?: { mode?: string }) => {
        if (req?.mode === "cancel") {
          emit({ status: "ready", restart: null });
        } else if (req?.mode === "force") {
          emit({
            status: "restarting_stopping_work",
            restart: {
              attemptId: "e2e-attempt-1",
              startedAtMs: Date.now() - 18_000,
              deadlineMs: Date.now() - 3_000,
              activeWorkCount: 2,
              stoppingStep: "flushing_threads",
              preStaged: true,
              stalled: true,
            },
          });
        } else {
          emit({
            status: "restarting_confirm_active",
            restart: {
              attemptId: "e2e-attempt-1",
              startedAtMs: Date.now(),
              deadlineMs: Date.now() + 15_000,
              activeWorkCount: 2,
              preStaged: true,
              uiOnlyAvailable: true,
            },
          });
        }
        return { accepted: true, completed: false, state: currentState };
      },
      forceQuitAndRelaunchUpdate: async () => ({ accepted: true, completed: true, state: currentState }),
      openUpdateLog: async () => true,
      restartHostCore: async (force: boolean) => {
        if (!force) return { kind: "busy", busyThreads: 2 };
        emit({ hostCore: null });
        return { kind: "replaced" };
      },
      dismissPostUpdateNotice: async () => currentState,
      confirmUpdateWorkspace: async () => ({ confirmed: false }),
      setUpdateChannel: async () => currentState,
      setInstallPolicy: async () => currentState,
      openExternal: async () => true,
      setNotificationBadge: async () => undefined,
    };
  }, initialTheme);
}

async function openAbout(page: Page) {
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  const nav = page.getByRole("navigation", { name: "Settings" });
  await nav.getByRole("button", { name: "Security & System" }).click();
  await page.getByRole("tab", { name: "About" }).click();
  await expect(page.locator('[data-settings-page="about"]')).toBeVisible();
}

for (const theme of ["dark", "light"] as const) {
  test(`Slice U1 restart UX renders cleanly in ${theme} mode`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme });
    await installMockDesktopUpdater(page, theme);
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/?fake=1NEM-1");

    await openAbout(page);
    const about = page.locator('[data-settings-page="about"]');
    await expect(about.getByRole("button", { name: "Restart to update" })).toBeVisible();
    await maybeSnap(page, `u1-about-ready-${theme}.png`);
    await page.evaluate(() => {
      (window as unknown as { __pushDesktopUpdateState?: (p: Record<string, unknown>) => void })
        .__pushDesktopUpdateState?.({ status: "checking" });
    });
    await expect(about.locator('[data-install-policy="paused"]')).toBeEnabled();
    await maybeSnap(page, `pr-021-about-checking-${theme}.png`);
    await page.evaluate(() => {
      (window as unknown as { __pushDesktopUpdateState?: (p: Record<string, unknown>) => void })
        .__pushDesktopUpdateState?.({ status: "ready" });
    });
    await expect(about.getByRole("button", { name: "Restart to update" })).toBeVisible();

    // Click Restart to update -> opens RestartActiveWorkDialog with safe initial focus on waiting.
    await about.getByRole("button", { name: "Restart to update" }).click();
    const question = page.locator("[data-restart-active-work-dialog]");
    await expect(question.getByRole("button", { name: /^Update when work finishes/ })).toBeFocused();
    await expect(question.getByRole("button", { name: /^Update only the app/ })).toBeEnabled();
    await maybeSnap(page, `u1-active-work-dialog-${theme}.png`);

    // Without a compatible host the app-only answer stays in place, dimmed, and says why.
    const offerAppOnly = (uiOnlyAvailable: boolean) => page.evaluate((available: boolean) => {
      (window as unknown as { __pushDesktopUpdateState?: (p: Record<string, unknown>) => void })
        .__pushDesktopUpdateState?.({
          restart: { attemptId: "e2e-attempt-1", startedAtMs: Date.now(), deadlineMs: Date.now() + 15_000, activeWorkCount: 2, preStaged: true, uiOnlyAvailable: available },
        });
    }, uiOnlyAvailable);
    await offerAppOnly(false);
    await expect(question.getByRole("button", { name: /^Update only the app/ })).toBeDisabled();
    await expect(question).toContainText("The new app needs the new host core.");
    await maybeSnap(page, "u1-active-work-dialog-app-only-unavailable-" + theme + ".png");
    await offerAppOnly(true);

    // Stop work and update now -> shows RestartProgressOverlay with >15s Escape Hatch bar.
    await question.getByRole("button", { name: /^Stop work and update now/ }).click();
    await expect(page.locator("[data-restart-progress-overlay]")).toBeVisible();
    await expect(page.locator("[data-restart-escape-hatch]")).toBeVisible();
    await maybeSnap(page, `u1-restart-overlay-escape-${theme}.png`);

    // A swap 20 s in that the app has not marked stalled (an installer helper may own the relaunch): no Force quit.
    const swapping = (stalled: boolean) => page.evaluate((isStalled: boolean) => {
      (window as unknown as { __pushDesktopUpdateState?: (p: Record<string, unknown>) => void })
        .__pushDesktopUpdateState?.({
          status: "restarting_swapping",
          restart: {
            attemptId: "e2e-attempt-1", startedAtMs: Date.now() - 20_000, deadlineMs: Date.now() - 5_000,
            activeWorkCount: 0, stoppingStep: "swapping", preStaged: true, ...(isStalled ? { stalled: true } : {}),
          },
        });
    }, stalled);
    await swapping(false);
    await expect(page.locator("[data-restart-escape-hatch]")).toBeVisible();
    await expect(page.locator("[data-restart-open-log]")).toBeVisible();
    await expect(page.locator("[data-restart-force-quit]")).toHaveCount(0);
    await maybeSnap(page, `update-swap-unstalled-${theme}.png`);
    await swapping(true);
    await expect(page.locator("[data-restart-force-quit]")).toBeVisible();
    await maybeSnap(page, `update-swap-stalled-${theme}.png`);

    // Transition to unlinked_bundle_restart_required -> displays UpdateRecoveryBanner (role=alert).
    await page.evaluate(() => {
      (window as unknown as { __pushDesktopUpdateState?: (p: Record<string, unknown>) => void })
        .__pushDesktopUpdateState?.({
          status: "unlinked_bundle_restart_required",
          restart: null,
        });
    });
    await expect(page.locator("[data-update-recovery-banner='unlinked']")).toBeVisible();
    await maybeSnap(page, `u1-recovery-banner-${theme}.png`);
  });
}

for (const theme of ["dark", "light"] as const) {
  test(`automatic update switches in ${theme} mode`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme });
    await page.addInitScript((value) => localStorage.setItem("goat:theme", value), theme);
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/?fake=1NEM-1");
    await page.locator('[data-fleet-update-trigger="sidebar"]').click();
    await page.locator('[data-fleet-tab="runtimes"]').click();
    await expect(page.locator('[data-fleet-auto-runtimes]')).toBeVisible();
    await maybeSnap(page, `pr-021-switches-${theme}.png`);
  });
}

for (const theme of ["dark", "light"] as const) {
  test("a stale host core is named on the rail and restarts from the Update dialog in " + theme + " mode", async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme });
    await installMockDesktopUpdater(page, theme);
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/?fake=1NEM-1");
    await expect(page.locator('[data-fleet-update-trigger="sidebar"]')).toBeVisible();
    await page.evaluate(() => {
      (window as unknown as { __pushDesktopUpdateState?: (p: Record<string, unknown>) => void })
        .__pushDesktopUpdateState?.({
          status: "up-to-date", currentVersion: "0.2.0-nightly.20261224.1", availableVersion: null, downloadedVersion: null, stagedVersion: null, releaseNotes: [],
          hostCore: { runningVersion: "v0.2.0-nightly.20261223.1", shippedVersion: "v0.2.0-nightly.20261224.1", replaceQueued: true, busyThreads: 2 },
        });
    });
    const trigger = page.locator('[data-fleet-update-trigger="sidebar"]');
    await expect(trigger).toHaveAttribute("aria-label", "Host core restart required");
    await trigger.click();
    const notice = page.locator("[data-host-core-notice]");
    await expect(notice).toContainText("Host core: v0.2.0-nightly.20261223.1 → v0.2.0-nightly.20261224.1");
    await expect(notice).toContainText("once 2 running tasks finish");
    await maybeSnap(page, "host-core-notice-" + theme + ".png");
    await notice.getByRole("button", { name: "Restart host now" }).click();
    const confirm = page.locator("[data-host-core-confirm]");
    await expect(confirm).toContainText("2 running tasks will stop");
    await expect(confirm.getByRole("button", { name: "Cancel" })).toBeFocused();
    await maybeSnap(page, "host-core-confirm-" + theme + ".png");
    await confirm.getByRole("button", { name: "Stop work and restart host" }).click();
    await expect(notice).toHaveCount(0);
  });
}
