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

test("D39b unapproved runOnWorktreeCreate script in goat.json surfaces approval/proceed controls", async ({ page }) => {
  let host: ManagedHost | null = null;
  const diag: Record<string, unknown> = {};

  try {
    const project = join(SCRATCH_ROOT, "D39b-repo");
    rmSync(project, { recursive: true, force: true });
    mkdirSync(project, { recursive: true });
    const git = (...args: string[]) => execFileSync("git", args, { cwd: project, stdio: "ignore" });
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

    // Add an UNAPPROVED runOnWorktreeCreate script in goat.json AFTER project registration (simulating a
    // pulled/branch goat.json whose SHA-256 was never approved by the user).
    writeFileSync(
      join(project, "goat.json"),
      JSON.stringify(
        {
          scripts: [
            {
              name: "Setup Worktree",
              command: "echo D39B_SETUP_RAN > .d39b-setup-ran",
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

    const toolbar = page.locator("[data-new-thread-toolbar]");
    await toolbar
      .locator("[data-composer-context-control]")
      .filter({ hasText: /Local|New worktree/ })
      .first()
      .click();
    await page.getByRole("menuitemradio", { name: "New worktree" }).click();

    await sendComposerMessage(page, "Reply with exactly: D39B_SETUP_OK");
    // Wait up to 8s to observe either refusal alert/error or approval prompt or normal start.
    await page.waitForTimeout(8_000);

    const alerts = await page.locator('[role="alert"]').allInnerTexts();
    const outboxAlerts = await page.locator("[data-outbox]").allInnerTexts();
    const buttons = await page
      .locator("button")
      .evaluateAll((els) =>
        els
          .map((e) => (e.textContent || e.getAttribute("aria-label") || "").trim())
          .filter((t) => /approve|setup|without|retry|trust|allow|run/i.test(t)),
      );
    const worktrees = execFileSync("git", ["worktree", "list", "--porcelain"], {
      cwd: project,
      encoding: "utf8",
    });
    diag.alerts = alerts;
    diag.outboxAlerts = outboxAlerts;
    diag.relevantButtons = buttons;
    diag.worktreeCount = (worktrees.match(/^worktree /gm) ?? []).length;
    diag.hostLogTail = host.readHostLogTail(30);

    console.log(`D39B_DIAG=${JSON.stringify({ ...diag, hostLogTail: undefined })}`);

    // Post-fix expectation: user must see an actionable control to approve or start without setup!
    const hasApproveOrSkip = buttons.some((b) => /approve|without setup/i.test(b));
    expect(
      hasApproveOrSkip,
      `No Approve or Start without setup control shown for unapproved runOnWorktreeCreate script. alerts=${JSON.stringify(alerts)} outbox=${JSON.stringify(outboxAlerts)} buttons=${JSON.stringify(buttons)}`,
    ).toBe(true);
  } catch (err) {
    console.log(`D39B_DIAG_ON_ERR=${JSON.stringify({ ...diag, hostLogTail: undefined })}`);
    await saveFailureArtifacts(page, host, "D39b", `${String(err)}\ndiag=${JSON.stringify(diag)}`);
    throw err;
  } finally {
    await host?.stop();
  }
});
