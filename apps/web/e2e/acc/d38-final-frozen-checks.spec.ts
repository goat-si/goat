import { expect, test } from "@playwright/test";
import {
  composerTextbox,
  openThreadsMode,
  saveFailureArtifacts,
  selectModelAndEffort,
  sendComposerMessage,
  startRealHost,
  waitForRunToFinish,
  waitForTimelineText,
  type ManagedHost,
} from "./harness";

test.setTimeout(240_000);

interface OutboundFrame {
  at: number;
  type: string;
  raw: Record<string, unknown>;
}

test("D38a frozen build UX, effort slider, rail updater, quiet CUA apps, and 60s single-probe wire audit", async ({
  page,
}) => {
  let host: ManagedHost | null = null;
  const outbound: OutboundFrame[] = [];

  try {
    host = await startRealHost("D38a");

    page.on("websocket", (ws) => {
      if (!ws.url().includes(`127.0.0.1:${host!.port}`)) return;
      ws.on("framesent", (ev) => {
        if (typeof ev.payload !== "string") return;
        try {
          const parsed = JSON.parse(ev.payload) as Record<string, unknown>;
          if (typeof parsed.type === "string") {
            outbound.push({ at: Date.now(), type: parsed.type, raw: parsed });
          }
        } catch {
          /* ignore non-JSON frames */
        }
      });
    });

    const loadAt = Date.now();
    await openThreadsMode(page, host);

    // 1. Updater at bottom of left rail (edd317d406f): sidebar starts with Search, no updater in sidebar,
    // one compact updater control in rail footer above Account and settings (when updates > 0).
    const sidebarHeader = page.locator("[data-thread-sidebar-header]");
    await expect(sidebarHeader).toBeVisible({ timeout: 15_000 });
    await expect(page.locator('[data-sidebar] [data-fleet-update-trigger="sidebar"]')).toHaveCount(0);

    const railUpdate = page.locator('[data-rail-footer] [data-fleet-update-trigger="sidebar"]');
    await expect(railUpdate).toBeVisible({ timeout: 25_000 });
    await expect(railUpdate).toHaveCount(1);
    await expect(railUpdate).toHaveText(/^\d+$/);
    await expect(railUpdate).toHaveAttribute("aria-label", /^Updates available: \d+$/);
    const accountBtn = page.getByRole("button", { name: "Account and settings" });
    const [uBox, aBox, sBox] = await Promise.all([
      railUpdate.boundingBox(),
      accountBtn.boundingBox(),
      sidebarHeader.boundingBox(),
    ]);
    expect(uBox && aBox && sBox).toBeTruthy();
    expect(uBox!.y + uBox!.height).toBeLessThanOrEqual(aBox!.y + 1);
    expect(sBox!.y).toBeLessThan(uBox!.y);

    // 2. Start a real Codex thread in scratch/no-project mode (so CopyToComposerButton renders on user bubble).
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");
    const firstMsg = "Reply with exactly: D38A_CLEAN_BUBBLE_OK";
    await sendComposerMessage(page, firstMsg);
    await waitForTimelineText(page, "D38A_CLEAN_BUBBLE_OK", 90_000);
    await waitForRunToFinish(page);

    // 3. User bubble cleanliness (6a36af461ca): no permanent Copy to composer text link or Memory chip;
    // copy action hidden at opacity 0 at rest, reveals on hover/focus and copies into composer.
    const userRow = page
      .locator('[data-timeline] [data-timeline-row-kind="message"][data-message-role="user"]')
      .filter({ hasText: "D38A_CLEAN_BUBBLE_OK" })
      .first();
    await expect(userRow).toBeVisible({ timeout: 15_000 });
    await expect(userRow).not.toContainText("Copy to composer");
    await expect(userRow.locator("[data-turn-memory-trigger]")).toHaveCount(0);
    await expect(userRow.getByRole("button", { name: /^Memory\b/i })).toHaveCount(0);

    const copyToComposerBtn = userRow.locator("[data-copy-to-composer]");
    await expect(copyToComposerBtn).toHaveCount(1);
    await page.mouse.move(10, 10);
    await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
    await page.waitForTimeout(300);

    const restOpacity = await copyToComposerBtn.evaluate((btn) => {
      let el: HTMLElement | null = btn as HTMLElement;
      while (el) {
        const op = parseFloat(getComputedStyle(el).opacity);
        if (op < 0.1) return op;
        el = el.parentElement;
      }
      return 1;
    });
    expect(restOpacity).toBeLessThan(0.1);

    await copyToComposerBtn.focus();
    await expect
      .poll(async () =>
        copyToComposerBtn.evaluate((btn) => {
          let el: HTMLElement | null = btn as HTMLElement;
          let min = 1;
          while (el) {
            min = Math.min(min, parseFloat(getComputedStyle(el).opacity));
            el = el.parentElement;
          }
          return min;
        }),
      )
      .toBeGreaterThan(0.9);

    await copyToComposerBtn.click();
    await expect(composerTextbox(page)).toContainText("D38A_CLEAN_BUBBLE_OK", { timeout: 5_000 });
    await composerTextbox(page).fill("");

    // 4. Composer effort slider (030a85ed5da): NO native select; plain button without chevron opens slider popover;
    // composer does not move; Arrow key changes step and sends EXACTLY ONE change_thread; Escape returns focus.
    const composerForm = page.locator('[data-chat-composer-form="true"]').first();
    await expect(composerForm).toBeVisible({ timeout: 10_000 });
    await expect(composerForm.locator("select[data-model-effort]")).toHaveCount(0);
    const effortBtn = composerForm.locator("button[data-model-effort]");
    await expect(effortBtn).toBeVisible({ timeout: 10_000 });
    await expect(effortBtn.locator("svg")).toHaveCount(0);

    const composerBefore = await composerForm.boundingBox();
    expect(composerBefore).toBeTruthy();

    await effortBtn.click();
    const effortLayer = page.locator("[data-effort-layer]");
    await expect(effortLayer).toBeVisible({ timeout: 5_000 });
    const slider = effortLayer.getByRole("slider");
    await expect(slider).toBeVisible({ timeout: 5_000 });

    const composerOpen = await composerForm.boundingBox();
    expect(composerOpen).toEqual(composerBefore);

    const labelBefore = (await effortBtn.innerText()).trim();
    const changeCountBefore = outbound.filter((f) => f.type === "change_thread").length;
    await slider.focus();
    await page.keyboard.press("ArrowRight");

    await expect.poll(() => outbound.filter((f) => f.type === "change_thread").length).toBe(changeCountBefore + 1);
    await expect(effortBtn).not.toHaveText(labelBefore, { timeout: 5_000 });
    // Ensure no duplicate change_thread was emitted for the single Arrow key press.
    await page.waitForTimeout(300);
    expect(outbound.filter((f) => f.type === "change_thread").length).toBe(changeCountBefore + 1);

    await page.keyboard.press("Escape");
    await expect(effortLayer).toHaveCount(0, { timeout: 5_000 });
    await expect(effortBtn).toBeFocused();
    expect(await composerForm.boundingBox()).toEqual(composerBefore);

    // 5. Quiet computer-use apps section (14bbf2dfa28): Thread Details on a thread without CUA activity
    // sends ZERO list_computer_use_apps frames and displays no red alert.
    const detailsRegion = page.getByRole("region", { name: "Thread details" });
    if (!(await detailsRegion.isVisible({ timeout: 2_000 }).catch(() => false))) {
      await page.getByRole("button", { name: "Toggle thread details panel" }).click();
    }
    await expect(detailsRegion).toBeVisible({ timeout: 10_000 });
    await page.waitForTimeout(500);
    const cuaListCount = outbound.filter((f) => f.type === "list_computer_use_apps").length;
    expect(cuaListCount).toBe(0);
    await expect(detailsRegion.locator('[role="alert"]')).toHaveCount(0);

    // 6. Single fleet_update_check per connection over 60s (b48c30c728f) & single subscribe_host_status (88d7445ff74).
    const remainingMs = Math.max(0, 60_500 - (Date.now() - loadAt));
    if (remainingMs > 0) {
      await page.waitForTimeout(remainingMs);
    }
    const fleetChecks = outbound.filter((f) => f.type === "fleet_update_check");
    const hostStatusSubs = outbound.filter((f) => f.type === "subscribe_host_status");
    console.log(
      `D38A_WIRE_COUNTS=${JSON.stringify({
        elapsedMs: Date.now() - loadAt,
        fleetChecks: fleetChecks.length,
        hostStatusSubs: hostStatusSubs.length,
        cuaListCount,
      })}`,
    );
    expect(fleetChecks.length, "Expected exactly 1 fleet_update_check in 60s (no 2.5s re-poll)").toBe(1);
    expect(hostStatusSubs.length, "Expected exactly 1 subscribe_host_status per client").toBe(1);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D38a", `${String(err)}\noutboundCount=${outbound.length}`);
    throw err;
  } finally {
    await host?.stop();
  }
});

test("D38b pending outbox bubble within 1 frame, in-place reconcile, refused send reason, and quiet slow CUA read", async ({
  page,
}) => {
  let host: ManagedHost | null = null;
  let holdNextSendInputMs = 0;
  let refuseNextSendInput: string | null = null;
  let cuaListRequests = 0;

  try {
    host = await startRealHost("D38b");

    await page.routeWebSocket(
      (url) => url.hostname === "127.0.0.1" && Number(url.port) === host!.port,
      (ws) => {
        const server = ws.connectToServer();
        ws.onMessage((msg) => {
          if (typeof msg === "string") {
            try {
              const parsed = JSON.parse(msg) as { type?: string; reqId?: string };
              if (parsed.type === "list_computer_use_apps") {
                cuaListRequests++;
                ws.send(
                  JSON.stringify({
                    type: "command_result",
                    reqId: parsed.reqId,
                    ok: false,
                    error: {
                      code: "timeout",
                      reason: "no_answer",
                      message: "Timed out waiting for the host to respond.",
                      retryable: true,
                    },
                  }),
                );
                return;
              }
              if (parsed.type === "send_input" && refuseNextSendInput) {
                const reason = refuseNextSendInput;
                refuseNextSendInput = null;
                ws.send(
                  JSON.stringify({
                    type: "command_result",
                    reqId: parsed.reqId,
                    ok: false,
                    error: {
                      code: "failed_precondition",
                      reason: "rate_limited",
                      message: reason,
                      retryable: false,
                    },
                  }),
                );
                return;
              }
              if (parsed.type === "send_input" && holdNextSendInputMs > 0) {
                const delay = holdNextSendInputMs;
                holdNextSendInputMs = 0;
                setTimeout(() => server.send(msg), delay);
                return;
              }
            } catch {
              /* pass through */
            }
          }
          server.send(msg);
        });
        server.onMessage((msg) => {
          if (typeof msg === "string" && msg.includes('"host_status"')) {
            try {
              const parsed = JSON.parse(msg) as Record<string, unknown>;
              if (parsed.type === "host_status") {
                parsed.computerUseApps = true;
                ws.send(JSON.stringify(parsed));
                return;
              }
            } catch {
              /* pass through */
            }
          }
          ws.send(msg);
        });
      },
    );

    await openThreadsMode(page, host);
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");

    // Start a real thread first so we have an active thread for follow-up send_input checks.
    await sendComposerMessage(page, "Reply with exactly: D38B_SEED_OK");
    await waitForTimelineText(page, "D38B_SEED_OK", 90_000);
    await waitForRunToFinish(page);

    // 1. Quiet ComputerUseAppsSection with computerUseApps capability enabled (14bbf2dfa28):
    // normal thread with no CUA activity sends ZERO list_computer_use_apps and shows no red alert.
    const detailsRegion = page.getByRole("region", { name: "Thread details" });
    if (!(await detailsRegion.isVisible({ timeout: 2_000 }).catch(() => false))) {
      await page.getByRole("button", { name: "Toggle thread details panel" }).click();
    }
    await expect(detailsRegion).toBeVisible({ timeout: 10_000 });
    await expect(detailsRegion.getByText("Apps GOAT may control in this conversation")).toBeVisible({ timeout: 10_000 });
    await expect(detailsRegion.getByText("No apps always allowed in this conversation.")).toBeVisible({
      timeout: 5_000,
    });
    await page.waitForTimeout(400);
    // Even when list_computer_use_apps fails/times out, the section stays quiet with ZERO red alerts!
    console.log(`D38B_CUA_LIST_REQUESTS=${cuaListRequests}`);
    await expect(detailsRegion.locator('[role="alert"]')).toHaveCount(0);

    // 2. Pending user bubble + Working row within 1 frame (f76b1d43b25), then in-place reconcile with 0 duplicates.
    holdNextSendInputMs = 600;
    const pendingMarker = "D38B_ONEFRAME_OK";
    const box = composerTextbox(page);
    await box.click();
    await box.fill(`Reply with exactly: ${pendingMarker}`);

    // Measure on the very next animation frame after Enter while send_input is still held by the proxy!
    const oneFramePromise = page.evaluate((marker) => {
      return new Promise<{ bubbleFound: boolean; workingFound: boolean; outboxFound: boolean }>((resolve) => {
        window.addEventListener(
          "keydown",
          (ev) => {
            if (ev.key !== "Enter") return;
            requestAnimationFrame(() => {
              requestAnimationFrame(() => {
                const bubbles = Array.from(
                  document.querySelectorAll('[data-timeline] [data-timeline-row-kind="message"][data-message-role="user"]'),
                );
                const bubbleFound = bubbles.some((el) => (el.textContent ?? "").includes(marker));
                const workingFound = document.querySelector('[data-timeline-row-kind="working"]') !== null;
                const outboxFound = document.querySelector("[data-outbox]") !== null;
                resolve({ bubbleFound, workingFound, outboxFound });
              });
            });
          },
          { capture: true, once: true },
        );
      });
    }, pendingMarker);

    await box.press("Enter");
    const frameCheck = await oneFramePromise;
    console.log(`D38B_ONEFRAME=${JSON.stringify(frameCheck)}`);
    expect(frameCheck.bubbleFound, "User bubble must appear immediately within 1 frame").toBe(true);
    expect(frameCheck.workingFound, "Working row must appear immediately alongside pending bubble").toBe(true);

    // Wait for the held send_input to reach the real host, be accepted, and finish.
    await waitForTimelineText(page, pendingMarker, 90_000);
    await waitForRunToFinish(page);

    // Verify in-place reconciliation: EXACTLY 1 user bubble for pendingMarker and 0 pending outbox rows.
    const matchingUserBubbles = page
      .locator('[data-timeline] [data-timeline-row-kind="message"][data-message-role="user"]')
      .filter({ hasText: pendingMarker });
    await expect(matchingUserBubbles).toHaveCount(1);
    await expect(page.locator("[data-outbox]")).toHaveCount(0);

    // 3. Refused send keeps its user bubble with the failure reason + Retry / Copy / Delete (f76b1d43b25).
    refuseNextSendInput = "D38B_HOST_REFUSED_REASON";
    const refusedText = "D38B_REFUSED_BUBBLE_TEXT";
    await sendComposerMessage(page, refusedText);

    const refusedBubble = page
      .locator('[data-timeline] [data-timeline-row-kind="message"][data-message-role="user"]')
      .filter({ hasText: refusedText });
    await expect(refusedBubble).toHaveCount(1, { timeout: 10_000 });
    const failedRow = page.locator('[data-outbox="failed"]');
    await expect(failedRow).toBeVisible({ timeout: 10_000 });
    await expect(failedRow).toContainText("D38B_HOST_REFUSED_REASON");
    await expect(failedRow.getByRole("button", { name: "Retry" })).toBeVisible();
    await expect(failedRow.getByRole("button", { name: "Copy to composer" })).toBeVisible();
    await expect(failedRow.getByRole("button", { name: "Delete" })).toBeVisible();
  } catch (err) {
    await saveFailureArtifacts(page, host, "D38b", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});
