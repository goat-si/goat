import { expect, test, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import {
  addProjectViaUi, composerTextbox, createGitProject, openThreadsMode,
  saveFailureArtifacts, selectModelAndEffort, sendComposerMessage, startRealHost,
  waitForRunToFinish, waitForTimelineText, type ManagedHost,
} from "./harness.ts";

test.setTimeout(175_000);

async function setup(page: Page, host: ManagedHost, id: string) {
  const project = createGitProject(id);
  await openThreadsMode(page, host);
  await addProjectViaUi(page, project);
  await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");
  return project;
}

async function reply(page: Page, marker: string) {
  await waitForTimelineText(page, marker);
  // The prompt contains the marker too: require a second occurrence in the response.
  await expect.poll(async () => ((await page.locator("[data-timeline]").first().innerText()).match(new RegExp(marker, "g")) ?? []).length,
    { timeout: 100_000 }).toBeGreaterThanOrEqual(2);
  await waitForRunToFinish(page, 110_000);
}

test("D11 commits a working tree change from the UI", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D11");
    const project = await setup(page, host, "D11");
    await sendComposerMessage(page, "Append ACC_D11 to README.md, then reply ACC_D11_DONE.");
    await reply(page, "ACC_D11_DONE");
    expect(readFileSync(join(project, "README.md"), "utf8")).toContain("ACC_D11");
    const actions = page.locator("[data-git-actions-control]").first();
    await actions.getByRole("button", { name: "Git action options" }).click();
    await page.getByRole("menuitem", { name: "Commit", exact: true }).click();
    const dialog = page.getByRole("dialog", { name: "Commit changes" });
    await dialog.getByLabel("Commit message").fill("ACC_D11_COMMIT");
    await dialog.getByRole("button", { name: "Commit", exact: true }).click();
    await expect.poll(() => execFileSync("git", ["log", "-1", "--pretty=%s"], { cwd: project, encoding: "utf8" }).trim(), { timeout: 30_000 }).toBe("ACC_D11_COMMIT");
  } catch (err) {
    await saveFailureArtifacts(page, host, "D11", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});

test("D12 opens a shell in the thread folder", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D12");
    const project = await setup(page, host, "D12");
    await sendComposerMessage(page, "Reply ACC_D12_READY.");
    await reply(page, "ACC_D12_READY");
    // Observe terminal output; the readiness marker is constructed by the shell,
    // so a painted echo of the command cannot satisfy the readiness check.
    await page.evaluate(() => {
      const state = window as Window & { __accTerminalPaints?: string[] };
      state.__accTerminalPaints = [];
      const fill = CanvasRenderingContext2D.prototype.fillText;
      CanvasRenderingContext2D.prototype.fillText = function (text, x, y, maxWidth) {
        if (this.canvas.closest("[data-thread-terminal-drawer]")) state.__accTerminalPaints!.push(text);
        if (maxWidth === undefined) fill.call(this, text, x, y);
        else fill.call(this, text, x, y, maxWidth);
      };
    });
    await page.getByRole("button", { name: "Toggle terminal drawer" }).click();
    const drawer = page.locator("[data-thread-terminal-drawer]:visible");
    const terminal = drawer.locator('textarea[aria-label="Terminal input"]');
    await expect(terminal).toBeVisible();
    // Wait for the real shell prompt (demo-repo $) to paint before typing so early keystrokes are not lost.
    await expect.poll(
      () => page.evaluate(() => (window as Window & { __accTerminalPaints?: string[] }).__accTerminalPaints?.some((line) => line.includes("demo-repo") || line.includes("$")) ?? false),
      { timeout: 20_000 },
    ).toBe(true);
    await drawer.locator("canvas").first().click({ force: true });
    await terminal.focus();
    await page.keyboard.type("pwd && echo ACC_D12_SHELL_OK > acc_d12_out.txt");
    await page.keyboard.press("Enter");
    await expect.poll(() => existsSync(join(project, "acc_d12_out.txt")) ? readFileSync(join(project, "acc_d12_out.txt"), "utf8").trim() : "", { timeout: 25_000 }).toBe("ACC_D12_SHELL_OK");
  } catch (err) {
    await saveFailureArtifacts(page, host, "D12", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});

test("D13 composer mentions, menus, and pasted image", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D13");
    await setup(page, host, "D13");
    await sendComposerMessage(page, "Reply ACC_D13_READY.");
    await reply(page, "ACC_D13_READY");
    const input = composerTextbox(page);
    await input.fill("@README");
    const menu = page.locator('[data-composer-trigger-menu="true"]');
    await menu.locator('[data-composer-item-kind="path"]').filter({ hasText: "README.md" }).first().click();
    await expect(input.locator('[data-composer-chip="mention"]')).toContainText("README.md");
    await input.fill("$");
    await expect(menu).toHaveAttribute("data-composer-trigger-kind", "skill");
    await input.fill("/");
    await expect(menu).toHaveAttribute("data-composer-trigger-kind", "slash-command");
    await expect(menu.locator('[data-composer-item-kind="slash-command"]').first()).toBeVisible();
    await input.fill("");
    await input.evaluate((element) => {
      const bytes = Uint8Array.from(atob("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/aXcAAAAASUVORK5CYII="), (c) => c.charCodeAt(0));
      const data = new DataTransfer();
      data.items.add(new File([bytes], "acc-d13.png", { type: "image/png" }));
      element.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData: data }));
    });
    const attachment = page.locator('[data-composer-attachment][data-attachment-type="image"]');
    await expect(attachment.locator('img[alt="acc-d13.png"]')).toBeVisible();
    await expect(attachment).toHaveAttribute("data-attachment-status", "ready", { timeout: 30_000 });
    await sendComposerMessage(page, "Confirm you received an attached image, then reply ACC_D13_IMG_OK.");
    await expect(page.locator('[data-timeline] img[alt="acc-d13.png"]')).toBeVisible({ timeout: 30_000 });
    await reply(page, "ACC_D13_IMG_OK");
  } catch (err) {
    await saveFailureArtifacts(page, host, "D13", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});

test("D14 changes model and effort between turns", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D14");
    await setup(page, host, "D14");
    await sendComposerMessage(page, "Reply ACC_D14_T1.");
    await reply(page, "ACC_D14_T1");
    await selectModelAndEffort(page, /GPT-6\.2 Sol|gpt-6\.2-sol/i, "medium");
    const chip = page.locator("[data-model-chip]").first();
    await expect(chip).toContainText(/6\.2.*sol/i);
    await expect(chip).toContainText(/medium/i);
    await expect(chip.getByRole("status")).toHaveCount(0, { timeout: 30_000 });
    await sendComposerMessage(page, "Reply ACC_D14_T2.");
    await reply(page, "ACC_D14_T2");
    const threadsDir = join(host.dataDir, "threads");
    const logs = readdirSync(threadsDir).map((dir) => join(threadsDir, dir, "goat.jsonl")).filter(existsSync);
    const eventLogs = logs.map((path) => readFileSync(path, "utf8").trim().split("\n").map((line) => JSON.parse(line)));
    const events = eventLogs.find((entries) => entries.filter((event) => event.type === "run.started").length >= 2) ?? [];
    const starts = events.filter((event) => event.type === "run.started");
    expect(starts.length).toBeGreaterThanOrEqual(2);
    const change = [...events].reverse().find((event) => event.modelSelection?.model === "gpt-6.2-sol" && event.modelSelection?.options?.some((option: { id: string; value: string }) => option.id === "reasoningEffort" && option.value === "medium"));
    expect(change).toBeTruthy();
    expect(change.seq).toBeLessThan(starts.at(-1).seq);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D14", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});

test("D15 supervised mode requires approval before a shell write", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D15");
    const project = await setup(page, host, "D15");
    await page.getByLabel("Runtime mode", { exact: true }).click();
    await page.getByRole("option", { name: /Supervised/ }).click();
    await expect(page.getByLabel("Runtime mode", { exact: true })).toContainText("Supervised");
    await sendComposerMessage(page, "Run shell command: echo ACC_D15_WRITTEN > acc_d15.txt, then reply ACC_D15_DONE. If read-only sandbox blocks it, retry with escalated permissions.");
    const approval = page.getByRole("group", { name: "Command approval" });
    await expect(approval).toBeVisible({ timeout: 90_000 });
    await expect(approval).toContainText("acc_d15.txt");
    expect(existsSync(join(project, "acc_d15.txt"))).toBe(false);
    await page.getByRole("button", { name: "Approve", exact: true }).click();
    // In Supervised mode (untrusted + readOnly sandbox), Codex may first ask to run inside the
    // read-only sandbox (which fails EROFS) and then ask a second escalated approval to write.
    const deadline = Date.now() + 60_000;
    let approvalsClicked = 1;
    while (Date.now() < deadline) {
      if (existsSync(join(project, "acc_d15.txt")) && readFileSync(join(project, "acc_d15.txt"), "utf8").trim() === "ACC_D15_WRITTEN") {
        break;
      }
      const approveBtn = page.getByRole("button", { name: "Approve", exact: true });
      if (await approveBtn.isVisible().catch(() => false)) {
        await approveBtn.click();
        approvalsClicked++;
      }
      await page.waitForTimeout(500);
    }
    console.log(`D15_APPROVALS_CLICKED=${approvalsClicked}`);
    expect(existsSync(join(project, "acc_d15.txt")) ? readFileSync(join(project, "acc_d15.txt"), "utf8").trim() : "").toBe("ACC_D15_WRITTEN");
    await reply(page, "ACC_D15_DONE");
  } catch (err) {
    await saveFailureArtifacts(page, host, "D15", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});
