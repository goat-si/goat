import { expect, test } from "@playwright/test";

test("remote machine New worktree draft fetches remote refs, defaults per v1, and sends chosen baseRef", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await page.waitForFunction(() => Boolean((window as unknown as { __goat2Fake?: unknown }).__goat2Fake));
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  await page.waitForFunction(() => {
    const fake = (window as unknown as { __goat2Fake?: { fleetSubs?: Set<string> } }).__goat2Fake;
    return Boolean(fake?.fleetSubs && fake.fleetSubs.size > 0);
  });
  await page.evaluate(() => {
    const fake = (window as unknown as {
      __goat2Fake: {
        fleetSubs: Set<string>;
        lastProviders: Array<{ enabled?: boolean }>;
        emit: (f: unknown) => void;
        world: {
          remoteRefs?: Record<string, Record<string, unknown>>;
          machineOptions?: Record<string, unknown>;
        };
      };
    }).__goat2Fake;
    const at = "2026-12-03T00:00:00Z";
    fake.world.machineOptions = {
      "studio-node": {
        projects: [
          {
            id: "remote-api",
            title: "remote-api",
            workspaceRoot: "/remote/api",
            defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-terra", options: [] },
            scripts: [],
            createdAt: at,
            updatedAt: at,
            deletedAt: null,
          },
        ],
        providers: fake.lastProviders.filter((p) => p.enabled),
        worktreeProjectIds: ["remote-api"],
      },
    };
    const ref = (name: string, current: boolean, isDefault: boolean, isRemote = false) => ({
      name,
      current,
      isDefault,
      isRemote,
      worktreePath: null,
    });
    fake.world.remoteRefs = {
      "studio-node": {
        "/remote/api": {
          refs: [
            ref("feature/remote-dev", true, false),
            ref("main", false, true),
            ref("origin/release/v2", false, false, true),
          ],
          hasPrimaryRemote: true,
        },
      },
    };
    for (const subId of fake.fleetSubs) {
      fake.emit({
        type: "fleet",
        subId,
        snapshot: {
          machines: [
            { status: { machine: { nodeId: "demo-local", name: "This Mac" }, state: "online" }, cached: false },
            { status: { machine: { nodeId: "studio-node", name: "Mac Studio" }, state: "online", path: "direct" }, cached: false },
          ],
        },
      });
    }
  });

  const toolbar = page.locator("[data-new-thread-toolbar]");
  await toolbar.getByLabel("Run on").click();
  await page.locator('[data-machine-row="studio-node"]').click();
  await page.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "remote-api" }).click();
  await toolbar.getByRole("button", { name: "Workspace" }).click();
  await page.getByRole("menuitemradio", { name: "New worktree" }).click();

  // Defaults to the remote repository's default branch ("main"), not checked-out "feature/remote-dev".
  const picker = toolbar.getByRole("combobox", { name: /^Branch:/ });
  await expect(picker).toHaveAccessibleName("Branch: From main (remote)");

  const remoteListRefs = await page.evaluate(() => {
    const fake = (window as unknown as {
      __goat2Fake: { received: Array<{ type?: string; cwd?: string; machine?: { nodeId?: string; name?: string } }> };
    }).__goat2Fake;
    return {
      listRefs: fake.received.filter((f) => f.type === "list_refs" && f.machine?.nodeId === "studio-node"),
      remoteGitStatus: fake.received.filter((f) => f.type === "git_status" && f.cwd === "/remote/api"),
    };
  });
  expect(remoteListRefs.listRefs[0]).toMatchObject({
    type: "list_refs",
    cwd: "/remote/api",
    machine: { nodeId: "studio-node", name: "Mac Studio" },
  });
  expect(remoteListRefs.remoteGitStatus).toHaveLength(0);

  // Picking a remote-tracking ref omits the duplicate "(remote)" suffix even while Start from remote is on.
  await picker.click();
  const remoteRelease = page.getByRole("option", { name: /^origin\/\s*release\/\s*v2/ });
  await expect(remoteRelease).toBeVisible();
  await remoteRelease.click();
  await expect(picker).toHaveAccessibleName("Branch: From origin/release/v2");

  // Open the picker, choose feature/remote-dev, and toggle Start from remote off.
  await picker.click();
  const featureOption = page.getByRole("option", { name: /^feature\/\s*remote-dev current$/ });
  await expect(featureOption).toBeVisible();
  await featureOption.click();
  await expect(picker).toHaveAccessibleName("Branch: From feature/remote-dev (remote)");

  await picker.click();
  await page.getByRole("switch", { name: "Start worktree from remote" }).click();
  await expect(picker).toHaveAccessibleName("Branch: From feature/remote-dev");
  await page.keyboard.press("Escape");

  await page.getByLabel("Message", { exact: true }).fill("start remote worktree");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect.poll(() =>
    page.evaluate(() => {
      const fake = (window as unknown as { __goat2Fake: { received: Array<{ type?: string }> } }).__goat2Fake;
      return fake.received.filter((f) => f.type === "start_thread");
    }),
  ).toHaveLength(1);
  const started = await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { received: Array<{ type?: string }> } }).__goat2Fake;
    return fake.received.filter((f) => f.type === "start_thread")[0];
  });
  expect(started).toMatchObject({
    type: "start_thread",
    cwd: "/remote/api",
    projectId: "remote-api",
    machine: { nodeId: "studio-node", name: "Mac Studio" },
    workspaceStrategy: { type: "worktree", baseRef: "feature/remote-dev", startFromOrigin: false },
  });
});

test("remote machine New worktree draft falls back to From current branch and HEAD when remote refs are empty", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await page.waitForFunction(() => Boolean((window as unknown as { __goat2Fake?: unknown }).__goat2Fake));
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  await page.waitForFunction(() => {
    const fake = (window as unknown as { __goat2Fake?: { fleetSubs?: Set<string> } }).__goat2Fake;
    return Boolean(fake?.fleetSubs && fake.fleetSubs.size > 0);
  });
  await page.evaluate(() => {
    const fake = (window as unknown as {
      __goat2Fake: {
        fleetSubs: Set<string>;
        lastProviders: Array<{ enabled?: boolean }>;
        emit: (f: unknown) => void;
        world: { machineOptions?: Record<string, unknown> };
      };
    }).__goat2Fake;
    const at = "2026-12-03T00:00:00Z";
    fake.world.machineOptions = {
      "legacy-node": {
        projects: [
          {
            id: "legacy-repo",
            title: "legacy-repo",
            workspaceRoot: "/legacy/repo",
            defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-terra", options: [] },
            scripts: [],
            createdAt: at,
            updatedAt: at,
            deletedAt: null,
          },
        ],
        providers: fake.lastProviders.filter((p) => p.enabled),
        worktreeProjectIds: ["legacy-repo"],
      },
    };
    for (const subId of fake.fleetSubs) {
      fake.emit({
        type: "fleet",
        subId,
        snapshot: {
          machines: [
            { status: { machine: { nodeId: "demo-local", name: "This Mac" }, state: "online" }, cached: false },
            { status: { machine: { nodeId: "legacy-node", name: "Old Studio" }, state: "online", path: "direct" }, cached: false },
          ],
        },
      });
    }
  });

  const toolbar = page.locator("[data-new-thread-toolbar]");
  await toolbar.getByLabel("Run on").click();
  await page.locator('[data-machine-row="legacy-node"]').click();
  await page.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "legacy-repo" }).click();
  await toolbar.getByRole("button", { name: "Workspace" }).click();
  await page.getByRole("menuitemradio", { name: "New worktree" }).click();

  const picker = toolbar.getByRole("combobox", { name: /^Branch:/ });
  await expect(picker).toHaveAccessibleName("Branch: From current branch");

  await page.getByLabel("Message", { exact: true }).fill("fallback remote worktree");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect.poll(() =>
    page.evaluate(() => {
      const fake = (window as unknown as { __goat2Fake: { received: Array<{ type?: string }> } }).__goat2Fake;
      return fake.received.filter((f) => f.type === "start_thread");
    }),
  ).toHaveLength(1);
  const started = await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { received: Array<{ type?: string }> } }).__goat2Fake;
    return fake.received.filter((f) => f.type === "start_thread")[0];
  });
  expect(started).toMatchObject({
    type: "start_thread",
    cwd: "/legacy/repo",
    projectId: "legacy-repo",
    machine: { nodeId: "legacy-node", name: "Old Studio" },
    workspaceStrategy: { type: "worktree", baseRef: "HEAD", startFromOrigin: true },
  });
});
