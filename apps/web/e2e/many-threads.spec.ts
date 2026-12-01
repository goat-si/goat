import { test, expect, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { rmSync } from "node:fs";
import { mkdir, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";

const dir = join(homedir(), ".cache/goat2/scratch/p5u2/s25");
test.afterAll(() => rmSync(join(dir, "dist"), { recursive: true, force: true }));

async function scroll(page: Page) {
  const container = page.locator("[data-goat2-thread-list]");
  const dimensions = await container.evaluate((el) => {
    const isScrollable = (node: Element): node is HTMLElement =>
      node instanceof HTMLElement &&
      node.scrollHeight > node.clientHeight &&
      /auto|scroll/.test(getComputedStyle(node).overflowY);
    let scroller: HTMLElement | null =
      Array.from(el.querySelectorAll<HTMLElement>("*")).find(isScrollable) ?? null;
    if (!scroller) {
      let p = el.parentElement;
      while (p && !isScrollable(p)) p = p.parentElement;
      scroller = p;
    }
    if (!scroller) throw new Error("No scrollable sidebar container");
    document.querySelectorAll("[data-measure-scroll]").forEach((n) => n.removeAttribute("data-measure-scroll"));
    scroller.setAttribute("data-measure-scroll", "");
    scroller.scrollTop = 0;
    return { height: scroller.scrollHeight, client: scroller.clientHeight };
  });
  const scroller = page.locator("[data-measure-scroll]");
  await scroller.hover();
  const start = await page.evaluate(() => performance.now());
  for (let i = 0; i < 20; i++) {
    await page.mouse.wheel(0, Math.ceil((dimensions.height - dimensions.client) / 20) + 1);
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(resolve)));
  }
  const result = await scroller.evaluate((el) => ({ top: el.scrollTop, client: el.clientHeight, height: el.scrollHeight }));
  const end = await page.evaluate(() => performance.now());
  const tasks = await page.evaluate(
    ({ start, end }) => {
      const win = window as unknown as {
        __sidebarMetrics: { tasks: { start: number; duration: number }[] };
      };
      return win.__sidebarMetrics.tasks.filter((t) => t.start >= start && t.start <= end);
    },
    { start, end },
  );
  expect(result.top + result.client).toBeGreaterThanOrEqual(result.height - 2);
  return { ...result, longestTaskMs: Math.max(0, ...tasks.map((t: { duration: number }) => t.duration)), totalTaskMs: tasks.reduce((n: number, t: { duration: number }) => n + t.duration, 0) };
}

test("measure a large thread sidebar", async ({ browser }) => {
  await mkdir(dir, { recursive: true });
  const uptimeBefore = execFileSync("uptime", { encoding: "utf8" }).trim();
  const runs = [];
  for (let run = 0; run < 3; run++) {
    const context = await browser.newContext({ colorScheme: "light" });
    const page = await context.newPage();
    await page.addInitScript(() => {
      const state = { tasks: [] as { start: number; duration: number }[], first: 0, changed: 0, count: 0 };
      (window as unknown as { __sidebarMetrics?: typeof state }).__sidebarMetrics = state;
      new PerformanceObserver((list) => { for (const e of list.getEntries()) state.tasks.push({ start: e.startTime, duration: e.duration }); }).observe({ type: "longtask", buffered: true });
      new MutationObserver(() => {
        const count = document.querySelectorAll('[data-testid="sidebar-row-card"]').length;
        if (count !== state.count) { state.count = count; state.changed = performance.now(); if (count && !state.first) state.first = state.changed; }
      }).observe(document, { subtree: true, childList: true });
    });
    await page.goto("/?fake=many-threads");
    const openStart = await page.evaluate(() => performance.now());
    await page.getByTitle("Threads", { exact: true }).first().click();
    const rows = page.locator('[data-testid="sidebar-row-card"]');
    await expect(rows.first()).toBeVisible();
    const openEnd = await page.evaluate(() => performance.now());
    await expect.poll(() =>
      page.evaluate(() => {
        const win = window as unknown as { __sidebarMetrics: { changed: number } };
        return performance.now() - win.__sidebarMetrics.changed;
      }),
    ).toBeGreaterThan(500);
    const ready = await page.evaluate(() => {
      const win = window as unknown as {
        __sidebarMetrics: {
          tasks: { start: number; duration: number }[];
          first: number;
          changed: number;
          count: number;
        };
      };
      return { ...win.__sidebarMetrics };
    });
    const firstRows = await rows.count();
    await page.getByTestId("sidebar-settled-header").getByRole("button").click();
    const foldRows = await rows.count();
    if (run === 0) {
      await page.locator("[data-sidebar-col]").screenshot({ path: join(dir, "sidebar-light.png") });
      await page.emulateMedia({ colorScheme: "dark" });
      await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
      await page.locator("[data-sidebar-col]").screenshot({ path: join(dir, "sidebar-dark.png") });
    }
    const initialScroll = await scroll(page);
    const more = page.getByRole("button", { name: /^Show \d+ more$/ });
    while (await more.count()) await more.first().click();
    const allRows = await rows.count();
    const expandedScroll = await scroll(page);
    const target = page.locator('[data-sidebar-row="goat2-local:many-thread-100"][data-testid="sidebar-row-card"]');
    // Under LegendList virtualization, scroll back from the bottom until the target row mounts into the viewport.
    for (let step = 0; step < 30 && (await target.count()) === 0; step++) {
      await page.locator("[data-measure-scroll]").evaluate((el, fraction) => {
        el.scrollTop = Math.round((el.scrollHeight - el.clientHeight) * fraction);
      }, step / 30);
      await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(resolve)));
    }
    await target.scrollIntoViewIfNeeded();
    const clickStart = await page.evaluate(() => performance.now());
    await target.click();
    await expect(page.getByText("Completed the requested investigation.", { exact: true })).toBeVisible();
    const clickToTimelineMs = await page.evaluate((start) => performance.now() - start, clickStart);
    runs.push({ firstRowMs: ready.first, stableMs: ready.changed, openThreadModeMs: openEnd - openStart, firstRows, foldRows, allRows, initialScroll, expandedScroll, clickToTimelineMs });
    await context.close();
  }
  const median = (values: number[]) => [...values].sort((a, b) => a - b)[1]!;
  const metrics = { uptimeBefore, uptimeAfter: execFileSync("uptime", { encoding: "utf8" }).trim(), runs, median: Object.fromEntries(["firstRowMs", "stableMs", "openThreadModeMs", "firstRows", "foldRows", "allRows", "clickToTimelineMs"].map((key) => [key, median(runs.map((r) => r[key as keyof typeof r] as number))])) };
  await writeFile(join(dir, "metrics.json"), JSON.stringify(metrics, null, 2) + "\n");
  expect(metrics.median.firstRowMs).toBeLessThan(5000);
  expect(Math.max(...runs.flatMap((r) => [r.initialScroll.longestTaskMs, r.expandedScroll.longestTaskMs]))).toBeLessThan(1000);
});
