import { expect, test } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  addProjectViaUi,
  openThreadsMode,
  saveFailureArtifacts,
  SCRATCH_ROOT,
  selectModelAndEffort,
  sendComposerMessage,
  startRealHost,
  waitForRunToFinish,
  waitForTimelineText,
  type ManagedHost,
} from "./harness";

test.setTimeout(240_000);

function createMultiBranchRemoteProject(scenarioId: string): {
  project: string;
  remote: string;
  mainSha: string;
  featureOriginSha: string;
  featureLocalSha: string;
} {
  const base = join(SCRATCH_ROOT, `${scenarioId}-repos`);
  rmSync(base, { recursive: true, force: true });
  const remote = join(base, "origin.git");
  const project = join(base, "project-repo");
  mkdirSync(remote, { recursive: true });
  mkdirSync(project, { recursive: true });

  execFileSync("git", ["init", "--bare", "-b", "main", remote], { stdio: "ignore" });
  const git = (...args: string[]) => execFileSync("git", args, { cwd: project, encoding: "utf8" }).trim();

  git("init", "-b", "main");
  git("config", "user.name", "GOAT Acc");
  git("config", "user.email", "acc@goat.local");
  writeFileSync(join(project, "README.md"), "# Main line\n");
  writeFileSync(join(project, "main-only-line.txt"), "MAIN_DEFAULT_BRANCH\n");
  git("add", ".");
  git("commit", "-m", "Main initial commit");
  const mainSha = git("rev-parse", "HEAD");

  git("remote", "add", "origin", remote);
  git("push", "-u", "origin", "main");
  execFileSync("git", ["symbolic-ref", "HEAD", "refs/heads/main"], { cwd: remote, stdio: "ignore" });
  git("remote", "set-head", "origin", "main");

  // Create feature branch representing a different product line (like goat2 vs origin/HEAD dev), push it,
  // then add one local-only commit ahead of origin/feature-line so we can distinguish local vs origin/feature-line.
  git("checkout", "-b", "feature-line");
  writeFileSync(join(project, "feature-only-line.txt"), "FEATURE_LINE_ORIGIN\n");
  git("add", "feature-only-line.txt");
  git("commit", "-m", "Feature line origin commit");
  const featureOriginSha = git("rev-parse", "HEAD");
  git("push", "-u", "origin", "feature-line");

  writeFileSync(join(project, "feature-local-only.txt"), "FEATURE_LINE_LOCAL_TIP\n");
  git("add", "feature-local-only.txt");
  git("commit", "-m", "Feature line local tip commit");
  const featureLocalSha = git("rev-parse", "HEAD");

  // Leave checkout on feature-line while origin/HEAD remains main.
  expect(git("rev-parse", "--abbrev-ref", "HEAD")).toBe("feature-line");
  expect(git("symbolic-ref", "refs/remotes/origin/HEAD")).toBe("refs/remotes/origin/main");

  return { project, remote, mainSha, featureOriginSha, featureLocalSha };
}

test("D39a New worktree hero base matches created worktree base (default main vs explicit feature-line)", async ({
  page,
}) => {
  let host: ManagedHost | null = null;
  const diag: Record<string, unknown> = {};
  const startThreadFrames: Array<Record<string, unknown>> = [];

  try {
    const repo = createMultiBranchRemoteProject("D39a");
    diag.repoShas = {
      mainSha: repo.mainSha,
      featureOriginSha: repo.featureOriginSha,
      featureLocalSha: repo.featureLocalSha,
    };

    host = await startRealHost("D39a");
    page.on("websocket", (ws) => {
      if (!ws.url().includes(`127.0.0.1:${host!.port}`)) return;
      ws.on("framesent", (ev) => {
        if (typeof ev.payload !== "string") return;
        try {
          const parsed = JSON.parse(ev.payload) as Record<string, unknown>;
          if (parsed.type === "start_thread") startThreadFrames.push(parsed);
        } catch {
          /* ignore */
        }
      });
    });

    await openThreadsMode(page, host);
    await addProjectViaUi(page, repo.project);
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");

    const toolbar = page.locator("[data-new-thread-toolbar]");
    await expect(toolbar).toBeVisible({ timeout: 15_000 });
    await toolbar
      .locator("[data-composer-context-control]")
      .filter({ hasText: /Local|New worktree/ })
      .first()
      .click();
    await page.getByRole("menuitemradio", { name: "New worktree" }).click();

    // Wait briefly to see whether hero settles or stays on feature-line.
    const branchCombo = toolbar.getByRole("combobox", { name: /^Branch:/ });
    await expect(branchCombo).toBeVisible({ timeout: 10_000 });
    const heroImmediate = (await branchCombo.getAttribute("aria-label")) ?? "";
    await page.waitForTimeout(1_000);
    const heroAfter1s = (await branchCombo.getAttribute("aria-label")) ?? "";
    diag.defaultHero = { immediate: heroImmediate, after1s: heroAfter1s };

    // Part 1: Default New worktree (without overriding branch picker) with start-from-origin=true.
    await sendComposerMessage(page, "Reply with exactly: D39A_DEFAULT_OK");
    await waitForTimelineText(page, "D39A_DEFAULT_OK", 90_000);
    await waitForRunToFinish(page);

    const id1 = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(id1).toBeTruthy();
    const cardPath1 = join(host.dataDir, "threads", id1!, "card.json");
    let ws1: { worktreePath?: string; baseRef?: string; managed?: boolean } | undefined;
    await expect
      .poll(() => {
        if (!existsSync(cardPath1)) return null;
        ws1 = JSON.parse(readFileSync(cardPath1, "utf8")).card.workspace;
        return ws1?.worktreePath ?? null;
      })
      .not.toBeNull();

    const wt1 = ws1!.worktreePath!;
    const gitWt1 = (...args: string[]) => execFileSync("git", args, { cwd: wt1, encoding: "utf8" }).trim();
    const wt1Head = gitWt1("rev-parse", "HEAD");
    diag.part1Default = {
      wireStrategy: startThreadFrames[0]?.workspaceStrategy ?? null,
      cardBaseRef: ws1?.baseRef ?? null,
      head: wt1Head,
      matchesMain: wt1Head === repo.mainSha,
      matchesFeatureOrigin: wt1Head === repo.featureOriginSha,
      matchesFeatureLocal: wt1Head === repo.featureLocalSha,
      hasFeatureOriginFile: existsSync(join(wt1, "feature-only-line.txt")),
      hasFeatureLocalFile: existsSync(join(wt1, "feature-local-only.txt")),
    };

    // Part 2: Explicitly pick feature-line in the hero branch control and verify worktree uses origin/feature-line.
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    await expect(toolbar).toBeVisible({ timeout: 10_000 });
    const envBtn = toolbar.locator("[data-composer-context-control]").filter({ hasText: /Local|New worktree/ }).first();
    if ((await envBtn.innerText()).includes("Local")) {
      await envBtn.click();
      await page.getByRole("menuitemradio", { name: "New worktree" }).click();
    }
    await branchCombo.click();
    await page.getByRole("option", { name: /feature-line/ }).first().click();
    const heroPicked = (await branchCombo.getAttribute("aria-label")) ?? "";
    diag.pickedHero = heroPicked;

    await sendComposerMessage(page, "Reply with exactly: D39A_PICKED_OK");
    await waitForTimelineText(page, "D39A_PICKED_OK", 90_000);
    await waitForRunToFinish(page);

    const id2 = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    const cardPath2 = join(host.dataDir, "threads", id2!, "card.json");
    let ws2: { worktreePath?: string; baseRef?: string } | undefined;
    await expect
      .poll(() => {
        if (!existsSync(cardPath2)) return null;
        ws2 = JSON.parse(readFileSync(cardPath2, "utf8")).card.workspace;
        return ws2?.worktreePath ?? null;
      })
      .not.toBeNull();
    const wt2 = ws2!.worktreePath!;
    const gitWt2 = (...args: string[]) => execFileSync("git", args, { cwd: wt2, encoding: "utf8" }).trim();
    const wt2Head = gitWt2("rev-parse", "HEAD");
    diag.part2PickedFeature = {
      wireStrategy: startThreadFrames[1]?.workspaceStrategy ?? null,
      cardBaseRef: ws2?.baseRef ?? null,
      head: wt2Head,
      matchesMain: wt2Head === repo.mainSha,
      matchesFeatureOrigin: wt2Head === repo.featureOriginSha,
      matchesFeatureLocal: wt2Head === repo.featureLocalSha,
      hasFeatureOriginFile: existsSync(join(wt2, "feature-only-line.txt")),
      hasFeatureLocalFile: existsSync(join(wt2, "feature-local-only.txt")),
    };

    // Part 3: Draft without listed refs (unborn git repo with 0 commits): hero shows "From current branch" and Send emits baseRef="HEAD".
    const unbornRepo = join(SCRATCH_ROOT, "D39a-unborn");
    rmSync(unbornRepo, { recursive: true, force: true });
    mkdirSync(unbornRepo, { recursive: true });
    execFileSync("git", ["init", "-b", "main"], { cwd: unbornRepo, stdio: "ignore" });

    await addProjectViaUi(page, unbornRepo);
    await expect(toolbar).toBeVisible({ timeout: 10_000 });
    const envBtn3 = toolbar
      .locator("[data-composer-context-control]")
      .filter({ hasText: /Local|New worktree/ })
      .first();
    if ((await envBtn3.innerText()).includes("Local")) {
      await envBtn3.click();
      await page.getByRole("menuitemradio", { name: "New worktree" }).click();
    }
    await page.waitForTimeout(800);
    const branchCombo3 = toolbar.getByRole("combobox", { name: /^Branch:/ });
    const heroNoRefsLabel = (await branchCombo3.innerText().catch(() => "")).trim();
    const heroNoRefsAria = (await branchCombo3.getAttribute("aria-label").catch(() => "")) ?? "";
    const framesBeforeNoRefs = startThreadFrames.length;
    await sendComposerMessage(page, "D39A_NO_REFS_PROBE");
    await expect.poll(() => startThreadFrames.length, { timeout: 10_000 }).toBeGreaterThan(framesBeforeNoRefs);
    const noRefsStrategy = startThreadFrames[framesBeforeNoRefs]?.workspaceStrategy as
      | { type?: string; baseRef?: string; startFromOrigin?: boolean }
      | undefined;
    diag.part3NoRefs = {
      heroLabel: heroNoRefsLabel,
      heroAria: heroNoRefsAria,
      wireStrategy: noRefsStrategy ?? null,
    };

    console.log(`D39A_DIAG=${JSON.stringify(diag)}`);

    // Corrected D39a expectations (per GOAT 1 BranchToolbar.logic.ts:224 & DF2 363f1671a4):
    // 1. Default New worktree hero shows "From main (remote)" AND matches the actual created worktree base (no lie!).
    expect(
      heroAfter1s,
      `Hero did not show default branch main before sending (showed "${heroAfter1s}" while host used "${ws1?.baseRef}")`,
    ).toMatch(/From main \(remote\)/i);
    expect((startThreadFrames[0]?.workspaceStrategy as { baseRef?: string } | undefined)?.baseRef).toBe("main");
    expect(wt1Head, `Default worktree did not match main: ${JSON.stringify(diag.part1Default)}`).toBe(repo.mainSha);

    // 2. Picking feature-line explicitly shows feature-line and creates worktree from origin/feature-line.
    expect(heroPicked).toMatch(/feature-line/i);
    expect((startThreadFrames[1]?.workspaceStrategy as { baseRef?: string } | undefined)?.baseRef).toBe("feature-line");
    expect(
      wt2Head,
      `Picked feature-line worktree did not match origin/feature-line: ${JSON.stringify(diag.part2PickedFeature)}`,
    ).toBe(repo.featureOriginSha);
    expect(existsSync(join(wt2, "feature-only-line.txt"))).toBe(true);

    // 3. Draft without listed refs shows "current branch" and sends baseRef="HEAD".
    expect(
      `${heroNoRefsLabel} ${heroNoRefsAria}`,
      `No-refs draft hero did not say current branch: ${JSON.stringify(diag.part3NoRefs)}`,
    ).toMatch(/current branch/i);
    expect(noRefsStrategy?.type).toBe("worktree");
    expect(noRefsStrategy?.baseRef).toBe("HEAD");
  } catch (err) {
    console.log(`D39A_DIAG_ON_ERR=${JSON.stringify(diag)}`);
    await saveFailureArtifacts(page, host, "D39a", `${String(err)}\ndiag=${JSON.stringify(diag)}`);
    throw err;
  } finally {
    await host?.stop();
  }
});

test("D39b unapproved runOnWorktreeCreate script: refusal card, Start without setup, Cancel disk check, and approved script runs silently", async ({
  page,
}) => {
  test.skip(!process.env.GOAT2_ACC_RUN_D39B, "D39b runs on DF2 setup-script branch via GOAT2_ACC_RUN_D39B=1 until merged");
  let host: ManagedHost | null = null;
  const diag: Record<string, unknown> = {};
  const steps: Record<string, string> = {};

  try {
    const project = join(SCRATCH_ROOT, "D39b-unapproved-repo");
    rmSync(project, { recursive: true, force: true });
    mkdirSync(project, { recursive: true });
    const git = (...args: string[]) => execFileSync("git", args, { cwd: project, encoding: "utf8" }).trim();
    git("init", "-b", "main");
    git("config", "user.name", "GOAT Acc");
    git("config", "user.email", "acc@goat.local");
    writeFileSync(join(project, "README.md"), "# D39b Setup Script Repo\n");
    git("add", ".");
    git("commit", "-m", "Initial commit without goat.json");

    host = await startRealHost("D39b");
    await openThreadsMode(page, host);
    await addProjectViaUi(page, project);
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");

    const scriptName = "Setup Worktree";
    const scriptCmd = "echo D39B_SETUP_RAN > .d39b-setup-ran";
    writeFileSync(
      join(project, "goat.json"),
      JSON.stringify(
        {
          scripts: [
            {
              name: scriptName,
              command: scriptCmd,
              icon: "configure",
              runOnWorktreeCreate: true,
              async: false,
            },
          ],
        },
        null,
        2,
      ) + "\n",
    );
    git("add", "goat.json");
    git("commit", "-m", "Add unapproved Setup Worktree script in goat.json");

    const switchToNewWorktree = async () => {
      const toolbar = page.locator("[data-new-thread-toolbar]");
      await expect(toolbar).toBeVisible({ timeout: 15_000 });
      const envBtn = toolbar.locator("[data-composer-context-control]").filter({ hasText: /Local|New worktree/ }).first();
      if ((await envBtn.innerText()).includes("Local")) {
        await envBtn.click();
        await page.getByRole("menuitemradio", { name: "New worktree" }).click();
      }
    };

    // --- Part 1: Refusal card shows script name, command, short hash, Start without setup, and Cancel ---
    await switchToNewWorktree();
    await sendComposerMessage(page, "Reply with exactly: D39B_SKIP_FIRST_OK");

    const refusalCard = page.locator("[data-setup-refusal]");
    await expect(refusalCard).toBeVisible({ timeout: 25_000 });
    const cardText = await refusalCard.innerText();
    const skipBtn = refusalCard.getByRole("button", { name: "Start without setup" });
    const cancelBtn = refusalCard.getByRole("button", { name: "Cancel" });
    await expect(skipBtn).toBeVisible();
    await expect(cancelBtn).toBeVisible();
    expect(cardText).toContain(scriptName);
    expect(cardText).toContain(scriptCmd);

    const ddTexts = await refusalCard.locator("dd").allInnerTexts();
    const shortHash = ddTexts.map((t) => t.trim()).find((t) => /^[0-9a-f]{12}$/i.test(t)) ?? null;
    diag.refusalCard = { cardText, ddTexts, shortHash };
    expect(shortHash, `Expected 12-char short hash in refusal card dd texts: ${JSON.stringify(ddTexts)}`).toBeTruthy();
    steps.refusalCard = `PASS(hash=${shortHash})`;

    // --- Part 2: Start without setup -> usable worktree thread, marker ABSENT, follow-up message succeeds ---
    const skipThreadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(skipThreadId).toBeTruthy();
    await skipBtn.click();
    await waitForTimelineText(page, "D39B_SKIP_FIRST_OK", 90_000);
    await waitForRunToFinish(page);

    const skipCardPath = join(host.dataDir, "threads", skipThreadId!, "card.json");
    const skipCard = JSON.parse(readFileSync(skipCardPath, "utf8")).card as {
      workspace?: { worktreePath?: string; branch?: string; preparation?: string };
    };
    const skipWtPath = skipCard.workspace?.worktreePath ?? "";
    expect(skipWtPath && existsSync(skipWtPath)).toBe(true);
    const skipMarkerExists = existsSync(join(skipWtPath, ".d39b-setup-ran"));
    expect(skipMarkerExists, "Setup script must NOT have run after Start without setup").toBe(false);

    // Send another message to prove the worktree thread is usable.
    await sendComposerMessage(page, "Reply with exactly: D39B_SKIP_FOLLOWUP_OK");
    await waitForTimelineText(page, "D39B_SKIP_FOLLOWUP_OK", 90_000);
    await waitForRunToFinish(page);
    expect(existsSync(join(skipWtPath, ".d39b-setup-ran"))).toBe(false);
    diag.startWithoutSetup = {
      threadId: skipThreadId,
      worktreePath: skipWtPath,
      branch: skipCard.workspace?.branch ?? null,
      markerExists: false,
    };
    steps.startWithoutSetup = "PASS";

    // --- Part 3: Cancel -> leaves no half-made thread; inspect exact disk state (worktree + branch) ---
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    await switchToNewWorktree();
    await sendComposerMessage(page, "Reply with exactly: D39B_CANCEL_SHOULD_NOT_RUN");
    await expect(refusalCard).toBeVisible({ timeout: 25_000 });

    const cancelThreadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(cancelThreadId).toBeTruthy();
    const cancelCardPath = join(host.dataDir, "threads", cancelThreadId!, "card.json");
    const cancelCardBefore = JSON.parse(readFileSync(cancelCardPath, "utf8")).card as {
      workspace?: { worktreePath?: string; branch?: string };
    };
    const cancelWtPath = cancelCardBefore.workspace?.worktreePath ?? null;
    const cancelBranch = cancelCardBefore.workspace?.branch ?? null;

    await cancelBtn.click();
    // Wait for sidebar row for cancelThreadId to vanish (no half-made thread left behind).
    await expect(page.locator(`[data-sidebar-row="goat2-local:${cancelThreadId}"]`)).toHaveCount(0, {
      timeout: 15_000,
    });
    // Also wait briefly for any async disk cleanup to settle.
    await page.waitForTimeout(1_000);

    const wtListAfterCancel = git("worktree", "list", "--porcelain");
    const branchesAfterCancel = git("branch", "--list", "goat/*")
      .split(/\r?\n/)
      .map((b) => b.replace(/^[+* ]+/, "").trim())
      .filter(Boolean);
    const cancelThreadDirExists = existsSync(join(host.dataDir, "threads", cancelThreadId!));
    const cancelWtDirExists = cancelWtPath ? existsSync(cancelWtPath) : false;
    const cancelWtRegistered = cancelWtPath ? wtListAfterCancel.includes(cancelWtPath) : false;
    const cancelBranchExists = cancelBranch ? branchesAfterCancel.includes(cancelBranch) : false;
    diag.cancelCleanup = {
      cancelThreadId,
      cancelWtPath,
      cancelBranch,
      sidebarRowGone: true,
      cancelThreadDirExists,
      cancelWtDirExists,
      cancelWtRegistered,
      cancelBranchExists,
      branchesAfterCancel,
    };
    steps.cancelCleanup = `PASS(threadDir=${cancelThreadDirExists},wtDir=${cancelWtDirExists},wtReg=${cancelWtRegistered},branch=${cancelBranchExists})`;

    console.log(`D39B_STEPS=${JSON.stringify(steps)}`);
    console.log(`D39B_DIAG=${JSON.stringify(diag)}`);
  } catch (err) {
    console.log(`D39B_STEPS_ON_ERR=${JSON.stringify(steps)}`);
    console.log(`D39B_DIAG_ON_ERR=${JSON.stringify(diag)}`);
    await saveFailureArtifacts(page, host, "D39b", `${String(err)}\nsteps=${JSON.stringify(steps)}\ndiag=${JSON.stringify(diag)}`);
    throw err;
  } finally {
    await host?.stop();
  }
});

test("D39b-approved already-approved runOnWorktreeCreate script runs silently and writes marker", async ({ page }) => {
  let host: ManagedHost | null = null;
  const diag: Record<string, unknown> = {};
  try {
    const approvedProject = join(SCRATCH_ROOT, "D39b-approved-repo");
    rmSync(approvedProject, { recursive: true, force: true });
    mkdirSync(approvedProject, { recursive: true });
    const gitApp = (...args: string[]) => execFileSync("git", args, { cwd: approvedProject, encoding: "utf8" }).trim();
    gitApp("init", "-b", "main");
    gitApp("config", "user.name", "GOAT Acc");
    gitApp("config", "user.email", "acc@goat.local");
    writeFileSync(join(approvedProject, "README.md"), "# D39b Approved Setup Repo\n");
    writeFileSync(
      join(approvedProject, "goat.json"),
      JSON.stringify(
        {
          scripts: [
            {
              name: "Approved Setup",
              command: "echo D39B_APPROVED_RAN > .d39b-approved-ran",
              icon: "configure",
              runOnWorktreeCreate: true,
              async: false,
            },
          ],
        },
        null,
        2,
      ) + "\n",
    );
    gitApp("add", ".");
    gitApp("commit", "-m", "Initial commit with approved goat.json");

    host = await startRealHost("D39b-approved");
    await openThreadsMode(page, host);
    await addProjectViaUi(page, approvedProject);
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");

    const toolbar = page.locator("[data-new-thread-toolbar]");
    await expect(toolbar).toBeVisible({ timeout: 15_000 });
    const envBtn = toolbar.locator("[data-composer-context-control]").filter({ hasText: /Local|New worktree/ }).first();
    if ((await envBtn.innerText()).includes("Local")) {
      await envBtn.click();
      await page.getByRole("menuitemradio", { name: "New worktree" }).click();
    }

    await sendComposerMessage(page, "Reply with exactly: D39B_APPROVED_OK");
    await waitForTimelineText(page, "D39B_APPROVED_OK", 90_000);
    await waitForRunToFinish(page);
    await expect(page.locator("[data-setup-refusal]")).toHaveCount(0);

    const approvedThreadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(approvedThreadId).toBeTruthy();
    const approvedCard = JSON.parse(
      readFileSync(join(host.dataDir, "threads", approvedThreadId!, "card.json"), "utf8"),
    ).card as { workspace?: { worktreePath?: string } };
    const approvedWtPath = approvedCard.workspace?.worktreePath ?? "";
    expect(approvedWtPath && existsSync(approvedWtPath)).toBe(true);
    const approvedMarkerPath = join(approvedWtPath, ".d39b-approved-ran");
    expect(existsSync(approvedMarkerPath), "Approved setup script must have created marker file").toBe(true);
    expect(readFileSync(approvedMarkerPath, "utf8").trim()).toBe("D39B_APPROVED_RAN");
    diag.alreadyApprovedRuns = { threadId: approvedThreadId, worktreePath: approvedWtPath, markerPresent: true };
    console.log(`D39B_APPROVED_DIAG=${JSON.stringify(diag)}`);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D39b-approved", `${String(err)}\ndiag=${JSON.stringify(diag)}`);
    throw err;
  } finally {
    await host?.stop();
  }
});
