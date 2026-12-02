import { expect, test } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const outDir = join(here, "out");
mkdirSync(outDir, { recursive: true });

test("lane SB proof: GOAT 1 launch fold, Lineage/Previous agents details, truncation, and two-line vs one-line layouts", async ({ page }) => {
  await page.clock.setFixedTime(new Date(2026, 11, 3, 5, 0, 0));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator("[data-goat2-thread-list]")).toBeVisible();

  await page.evaluate(() => {
    const fake = (
      window as unknown as {
        __goat2Fake: {
          projectSubs: Set<string>;
          cardSubs: Set<string>;
          world: { threads: Record<string, { card: Record<string, unknown>; lines: unknown[] }> };
          emit: (f: unknown) => void;
        };
      }
    ).__goat2Fake;
    const at = "2026-12-03T04:55:00.000Z";
    const projects = [
      { id: "goat2", title: "goat2", workspaceRoot: "/Users/jun/Developer/goat2", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null },
    ];
    for (const subId of fake.projectSubs) fake.emit({ type: "projects", subId, projects });

    const template = fake.world.threads["t-copy"]!.card;
    const emitCard = (card: Record<string, unknown>) => {
      fake.world.threads[card.id as string] = { card, lines: [] };
      for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
    };

    // 1 parent thread (pinned + running)
    emitCard({
      ...template,
      id: "t-sb-parent",
      kind: "user",
      title: "GOAT 2 · Release Orchestrator With Extra Long Parent Title For Truncation Proof",
      projectId: "goat2",
      parent: null,
      pinnedAt: "2026-12-03T04:00:00.000Z",
      pinOrderKey: "a0",
      status: "running",
      activeRunId: "run-parent",
      needsYou: null,
      latestAnswerExcerpt: "",
      machine: null,
      launchedBy: null,
      children: { running: 2, waiting: 0, total: 6 },
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-6.1-terra" },
        runtimeMode: "full-access",
        cwd: "/Users/jun/Developer/goat2",
      },
      updatedAt: "2026-12-03T04:59:00.000Z",
      cardSeq: 30000,
    });

    // 12 launched child threads across 2 machines with mixed states
    const launchStates: Array<{
      readonly status: string;
      readonly needsYou: Record<string, unknown> | null;
      readonly excerpt: string;
      readonly machine: { readonly nodeId: string; readonly name: string };
      readonly title: string;
    }> = [
      { status: "running", needsYou: null, excerpt: "", machine: { nodeId: "peer-studio", name: "Mac Studio" }, title: "L1 Remote Dispatch And Very Long Launched Child Thread Title That Must Truncate Cleanly" },
      { status: "running", needsYou: null, excerpt: "", machine: { nodeId: "peer-lidge", name: "lidge" }, title: "L2 Phone Pen Pairing Verification Across Linux Relay" },
      { status: "needs_you", needsYou: { kind: "approval", summary: "Approve deploy script" }, excerpt: "", machine: { nodeId: "peer-studio", name: "Mac Studio" }, title: "L3 Computer Use Permission Prompt Needs Approval" },
      { status: "needs_you", needsYou: { kind: "question", summary: "Pick target host" }, excerpt: "", machine: { nodeId: "peer-lidge", name: "lidge" }, title: "L4 MCP Agent Surface Question Waiting For User Input" },
      { status: "running", needsYou: null, excerpt: "", machine: { nodeId: "peer-studio", name: "Mac Studio" }, title: "L5 Daily Driver UI Polish And Keyboard Navigation" },
      { status: "failed", needsYou: null, excerpt: "Exit code 1", machine: { nodeId: "peer-lidge", name: "lidge" }, title: "L6 Failed Build Diagnostic On Linux Host" },
      { status: "idle", needsYou: null, excerpt: "Done", machine: { nodeId: "peer-studio", name: "Mac Studio" }, title: "L7 Settled Worktree Cleanup Verification" },
      { status: "idle", needsYou: null, excerpt: "Done", machine: { nodeId: "peer-lidge", name: "lidge" }, title: "L8 Settled Relay Smoke Check Complete" },
      { status: "idle", needsYou: null, excerpt: "Done", machine: { nodeId: "peer-studio", name: "Mac Studio" }, title: "L9 Settled Provider Probe Parity Check" },
      { status: "idle", needsYou: null, excerpt: "Done", machine: { nodeId: "peer-lidge", name: "lidge" }, title: "L10 Settled Memory Store Budget Audit" },
      { status: "idle", needsYou: null, excerpt: "Done", machine: { nodeId: "peer-studio", name: "Mac Studio" }, title: "L11 Settled Theme Token Verification" },
      { status: "idle", needsYou: null, excerpt: "Done", machine: { nodeId: "peer-lidge", name: "lidge" }, title: "L12 Settled Signed Dev App Bundle Check" },
    ];
    for (let i = 0; i < launchStates.length; i++) {
      const spec = launchStates[i]!;
      emitCard({
        ...template,
        id: `t-sb-launch-${i + 1}`,
        kind: "user",
        title: spec.title,
        projectId: "goat2",
        parent: null,
        pinnedAt: null,
        pinOrderKey: null,
        status: spec.status,
        activeRunId: spec.status === "running" ? `run-launch-${i + 1}` : null,
        needsYou: spec.needsYou,
        latestAnswerExcerpt: spec.excerpt,
        latestRunOutcome: spec.status === "failed" ? "failed" : spec.status === "idle" ? "completed" : null,
        machine: spec.machine,
        launchedBy: {
          kind: "launch",
          threadId: "t-sb-parent",
          environmentId: "goat2-local",
          environmentLabel: "jun's MacBook Pro",
          threadTitle: "GOAT 2 · Release Orchestrator With Extra Long Parent Title For Truncation Proof",
          via: "thread_launch",
        },
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-6.1-terra" },
          runtimeMode: "full-access",
          cwd: "/Users/jun/Developer/goat2",
        },
        updatedAt: new Date(Date.UTC(2026, 11, 3, 4, 58 - i, 0)).toISOString(),
        cardSeq: 30010 + i,
      });
    }

    // 6 subagent tasks (task.create children: 2 running, 1 failed, 3 completed)
    const subSpecs = [
      { id: "t-sb-sub-1", title: "Opus Review R1: Sidebar row structure parity", status: "running", outcome: null },
      { id: "t-sb-sub-2", title: "W2: Sidebar rows and launch fold slice", status: "running", outcome: null },
      { id: "t-sb-sub-3", title: "W1: Read-only GOAT 1 vs GOAT 2 map", status: "idle", outcome: "completed" },
      { id: "t-sb-sub-4", title: "W3: Details Lineage & Previous agents", status: "idle", outcome: "completed" },
      { id: "t-sb-sub-5", title: "W4: Two-line layout & CSS truncation", status: "idle", outcome: "completed" },
      { id: "t-sb-sub-6", title: "Smoke probe: legacy chevron check", status: "idle", outcome: "failed" },
    ];
    for (let i = 0; i < subSpecs.length; i++) {
      const sub = subSpecs[i]!;
      emitCard({
        ...template,
        id: sub.id,
        kind: "worker",
        title: sub.title,
        projectId: "goat2",
        parent: { threadId: "t-sb-parent", byItemId: `item-sub-${i + 1}` },
        pinnedAt: null,
        pinOrderKey: null,
        status: sub.status,
        activeRunId: sub.status === "running" ? `run-sub-${i + 1}` : null,
        needsYou: null,
        latestAnswerExcerpt: sub.status === "idle" ? "Finished" : "",
        latestRunOutcome: sub.outcome,
        machine: null,
        launchedBy: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-6.1-terra" },
          runtimeMode: "full-access",
          cwd: "/Users/jun/Developer/goat2",
        },
        updatedAt: new Date(Date.UTC(2026, 11, 3, 4, 55 - i, 0)).toISOString(),
        cardSeq: 30050 + i,
      });
    }
  });

  const parentRow = page.locator('[data-sidebar-row="goat2-local:t-sb-parent"]');
  await expect(parentRow).toBeVisible();

  // A: No leading chevron button named "Expand children of ..." / "Collapse children of ..."
  await expect(page.locator('button[aria-label^="Expand children of"], button[aria-label^="Collapse children of"]')).toHaveCount(0);

  // B (sidebar): None of the 6 subagent tasks appear as sidebar rows
  await expect(page.locator('[data-sidebar-row*="t-sb-sub-"]')).toHaveCount(0);

  // C: Single GOAT 1 SidebarLaunchGroup summary line under parent ("12 threads · 3 running" + status dots)
  const launchGroup = page.locator('[data-launch-group="goat2-local:t-sb-parent"]');
  await expect(launchGroup).toBeVisible();
  const launchToggle = launchGroup.locator("> button");
  await expect(launchToggle).toContainText("12 threads");
  await expect(launchToggle).toContainText("3 running");
  expect(await launchToggle.locator("span.rounded-full").count()).toBeGreaterThanOrEqual(8);

  // Expand launch group and click "+N more" to reveal all 12 ordinary child rows
  await launchToggle.click();
  const showMore = launchGroup.locator("button", { hasText: /^\+\d+ more$/ });
  await expect(showMore).toBeVisible();
  await showMore.click();
  const childRows = launchGroup.locator("ul[aria-label='Launched threads'] [data-sidebar-row]");
  await expect(childRows).toHaveCount(12);
  await expect(launchGroup.locator('[title="Mac Studio"]').first()).toBeVisible();
  await expect(launchGroup).toContainText("lidge");

  // Open parent thread and open details panel (Lineage / Previous agents)
  await parentRow.click();
  const detailsToggle = page.getByRole("button", { name: "Toggle thread details panel" });
  if ((await page.locator('[data-thread-details-panel]').count()) === 0) {
    await detailsToggle.click();
  }
  const lineage = page.locator('[data-thread-relationships-panel]');
  await expect(lineage).toBeVisible();
  await expect(lineage).toContainText("Lineage · 2 running");
  await expect(lineage.locator('[data-lineage-active-agent]')).toHaveCount(2);
  const prevToggle = lineage.locator('[data-lineage-previous-toggle]');
  await expect(prevToggle).toContainText("4");
  await prevToggle.click();
  await expect(lineage.locator('[data-lineage-previous-agents] li')).toHaveCount(4);

  // D (Two-line layout): verify every parent + child row is two-line card, titles truncate with no horizontal overflow
  await expect(parentRow).toHaveAttribute("data-testid", "sidebar-row-card");
  for (let i = 0; i < 12; i++) {
    await expect(childRows.nth(i)).toHaveAttribute("data-testid", "sidebar-row-card");
  }
  const twoLineGeometry = await page.evaluate(() => {
    const list = document.querySelector<HTMLElement>("[data-thread-sidebar-list]")!;
    const parent = document.querySelector<HTMLElement>('[data-sidebar-row="goat2-local:t-sb-parent"]')!;
    const child = document.querySelector<HTMLElement>('[data-sidebar-row="peer-studio:t-sb-launch-1"]')!;
    const childTitle = child.querySelector<HTMLElement>("span[dir]")!;
    const style = getComputedStyle(childTitle);
    return {
      overflowX: list.scrollWidth - list.clientWidth,
      parentHeight: parent.getBoundingClientRect().height,
      childHeight: child.getBoundingClientRect().height,
      titleWhiteSpace: style.whiteSpace,
      titleTextOverflow: style.textOverflow,
      titleTruncated: childTitle.scrollWidth > childTitle.clientWidth,
    };
  });
  expect(twoLineGeometry.overflowX).toBeLessThanOrEqual(1);
  expect(twoLineGeometry.parentHeight).toBeGreaterThanOrEqual(50);
  expect(twoLineGeometry.childHeight).toBeGreaterThanOrEqual(50);
  expect(twoLineGeometry.titleWhiteSpace).toBe("nowrap");
  expect(twoLineGeometry.titleTextOverflow).toBe("ellipsis");
  expect(twoLineGeometry.titleTruncated).toBe(true);

  await page.screenshot({ path: join(outDir, "sb-two-line.png"), fullPage: false });

  // B (Child Launched by in details panel): click first launched child and screenshot its Lineage > Launched by
  await page.locator('[data-sidebar-row="peer-studio:t-sb-launch-1"]').click();
  if ((await page.locator('[data-thread-details-panel]').count()) === 0) {
    await detailsToggle.click();
  }
  await expect(page.locator('[data-thread-relationships-panel]')).toContainText("Launched by");
  await expect(page.locator('[data-thread-relationships-panel]')).toContainText("jun's MacBook Pro");
  await page.screenshot({ path: join(outDir, "sb-child-lineage.png"), fullPage: false });

  // D (One-line layout): switch sidebar row layout to "one-line" and verify parent + all 12 child rows switch cleanly
  await page.evaluate(() => {
    window.localStorage.setItem("goat2:sidebar:row-layout", "one-line");
    window.dispatchEvent(new StorageEvent("storage", { key: "goat2:sidebar:row-layout" }));
  });
  await expect(parentRow).toHaveAttribute("data-testid", "sidebar-row-slim");
  for (let i = 0; i < 12; i++) {
    await expect(childRows.nth(i)).toHaveAttribute("data-testid", "sidebar-row-slim");
  }
  const oneLineGeometry = await page.evaluate(() => {
    const list = document.querySelector<HTMLElement>("[data-thread-sidebar-list]")!;
    const parent = document.querySelector<HTMLElement>('[data-sidebar-row="goat2-local:t-sb-parent"]')!;
    const child = document.querySelector<HTMLElement>('[data-sidebar-row="peer-studio:t-sb-launch-1"]')!;
    return {
      overflowX: list.scrollWidth - list.clientWidth,
      parentHeight: parent.getBoundingClientRect().height,
      childHeight: child.getBoundingClientRect().height,
    };
  });
  expect(oneLineGeometry.overflowX).toBeLessThanOrEqual(1);
  expect(oneLineGeometry.parentHeight).toBeLessThanOrEqual(40);
  expect(oneLineGeometry.childHeight).toBeLessThanOrEqual(40);
  // Active needs_you status stays visible in one-line layout
  await expect(page.locator('[data-sidebar-row="peer-studio:t-sb-launch-3"]')).toContainText("Approval");
  await expect(page.locator('[data-sidebar-row="peer-lidge:t-sb-launch-4"]')).toContainText("Input");

  await page.screenshot({ path: join(outDir, "sb-one-line.png"), fullPage: false });
});
