// Rich block alignment (lane goat2_chat_rich_block_alignment, owner report 2026-12-07): in the desktop chat a Markdown
// table broke out of the prose column on both sides (lift-entry.css forced a symmetric breakout on every table, live-html,
// chart, html-render and Mermaid block). Every rich block now starts on the paragraph's left edge at every width: short
// tables fill the column and stop there, a wide table scrolls inside its own frame (which may use the right gutter), and
// visuals and diagrams take the column width. Measured in the real thread view and the bot chat (scene v1-rich-blocks).
import { expect, test, type Page } from "@playwright/test";

type Box = { name: string; left: number; right: number; width: number };
type Layout = {
  prose: Box;
  blocks: Box[];
  shortTable: Box;
  wideTable: Box & { scrollWidth: number; clientWidth: number; paintedInGutter: boolean | null };
  timeline: { left: number; right: number; scrollWidth: number; clientWidth: number };
  page: { scrollWidth: number; clientWidth: number };
};

const ANCHOR = "Rich block alignment check";

async function layout(page: Page): Promise<Layout> {
  return page.evaluate((anchor) => {
    const box = (name: string, el: Element): Box => {
      const r = el.getBoundingClientRect();
      return { name, left: r.left, right: r.right, width: r.width };
    };
    const prose = [...document.querySelectorAll<HTMLElement>(".chat-markdown p")].find((p) => p.textContent?.startsWith(anchor));
    if (!prose) throw new Error("rich reply paragraph not rendered");
    const row = prose.closest('[data-timeline-row-kind="message"]') ?? prose.closest(".chat-markdown")!;
    const tables = [...row.querySelectorAll<HTMLElement>(".chat-markdown-table-container")];
    if (tables.length !== 2) throw new Error("expected 2 tables, saw " + tables.length);
    // The table's visible frame: its scroll area root (the bordered box); a bot reply's table card wraps it.
    const frame = (t: HTMLElement) => t.closest<HTMLElement>(".goat-bot-table") ?? (t.firstElementChild as HTMLElement);
    const viewport = tables[1]!.querySelector<HTMLElement>('[data-slot="scroll-area-viewport"]')!;
    const visuals: Array<[string, string]> = [
      ["live-html", "[data-live-visual]"],
      ["chart-json", "[data-chart-json]"],
      ["mermaid", "[data-markdown-mermaid]"],
      // A diagram has no frame, so the drawing itself is the edge a reader sees.
      ["mermaid diagram", "[data-markdown-mermaid] svg"],
    ];
    const scope = row.closest("[data-goat2-timeline-root]") ?? document;
    const blocks: Box[] = [box("short table", frame(tables[0]!)), box("wide table", frame(tables[1]!))];
    for (const [name, sel] of visuals) {
      const el = row.querySelector(sel);
      if (!el) throw new Error(name + " not rendered");
      blocks.push(box(name, el));
    }
    const htmlPage = scope.querySelector('[data-timeline-row-kind="html-render"] [data-visual-mode]');
    if (htmlPage) blocks.push(box("html-render", htmlPage));
    const scroller = prose.closest<HTMLElement>(".messages-timeline-scroll")!;
    const sr = scroller.getBoundingClientRect();
    // Where the wide table's frame reaches past the column, the frame is painted there (the lane does not clip it).
    const wide = frame(tables[1]!).getBoundingClientRect();
    const pr = prose.getBoundingClientRect();
    const paintedInGutter = wide.right > pr.right + 12
      ? tables[1]!.contains(document.elementFromPoint(pr.right + 6, wide.top + Math.min(20, wide.height / 2)))
      : null;
    return {
      prose: box("paragraph", prose),
      blocks,
      shortTable: box("short table", frame(tables[0]!)),
      wideTable: { ...box("wide table", frame(tables[1]!)), scrollWidth: viewport.scrollWidth, clientWidth: viewport.clientWidth, paintedInGutter },
      timeline: { left: sr.left, right: sr.right, scrollWidth: scroller.scrollWidth, clientWidth: scroller.clientWidth },
      page: { scrollWidth: document.documentElement.scrollWidth, clientWidth: document.documentElement.clientWidth },
    };
  }, ANCHOR);
}

async function open(page: Page, scene: string, width: number, scheme: "light" | "dark") {
  await page.emulateMedia({ colorScheme: scheme });
  await page.setViewportSize({ width, height: 900 });
  await page.goto("/?fake=" + scene);
  const prose = page.locator(".chat-markdown p", { hasText: ANCHOR }).first();
  await expect(prose).toBeVisible();
  await expect(page.locator("[data-markdown-mermaid] svg").first()).toBeVisible();
  await expect(page.locator("[data-chart-json]").first()).toBeVisible();
  await prose.evaluate((el) => el.scrollIntoView({ block: "start" }));
  // Let the live visual and Mermaid settle their heights before measuring.
  await page.waitForTimeout(300);
}

function expectAligned(l: Layout, label: string) {
  for (const b of l.blocks) {
    expect(Math.abs(b.left - l.prose.left), label + ": " + b.name + " left edge on the paragraph's").toBeLessThanOrEqual(1);
    if (b.name !== "wide table") {
      expect(b.width, label + ": " + b.name + " no wider than the column").toBeLessThanOrEqual(l.prose.width + 1);
    }
  }
  // A short table fills the column and stops there.
  expect(Math.abs(l.shortTable.width - l.prose.width), label + ": short table spans the column").toBeLessThanOrEqual(1);
  // The 12-column table scrolls inside its frame; the frame never leaves the timeline and the page never scrolls sideways.
  expect(l.wideTable.scrollWidth, label + ": wide table scrolls").toBeGreaterThan(l.wideTable.clientWidth + 20);
  expect(l.wideTable.right, label + ": wide table frame inside the timeline").toBeLessThanOrEqual(l.timeline.right + 0.5);
  if (l.wideTable.paintedInGutter !== null) expect(l.wideTable.paintedInGutter, label + ": wide table frame painted in the gutter").toBe(true);
  expect(l.timeline.scrollWidth, label + ": timeline has no sideways overflow").toBeLessThanOrEqual(l.timeline.clientWidth + 1);
  expect(l.page.scrollWidth, label + ": page has no sideways overflow").toBeLessThanOrEqual(l.page.clientWidth + 1);
}

for (const scene of ["v1-rich-blocks", "v1-rich-blocks-bot"] as const) {
  for (const width of [1440, 900] as const) {
    for (const scheme of ["light", "dark"] as const) {
      test(scene + " " + width + "px " + scheme + ": rich blocks start on the paragraph's left edge", async ({ page }) => {
        await open(page, scene, width, scheme);
        await page.screenshot({ path: test.info().outputPath(scene + "-" + width + "-" + scheme + ".png") });
        const l = await layout(page);
        console.log(scene, width, scheme, JSON.stringify(l));
        expectAligned(l, scene + " " + width + " " + scheme);
        if (scene === "v1-rich-blocks") {
          // The thread holds an html.render page too; it must be measured, never skipped.
          expect(l.blocks.map((b) => b.name)).toContain("html-render");
        }
        if (scene === "v1-rich-blocks" && width === 1440) {
          // A 1440px thread pane has spare width: the 12-column table's frame reaches into the right gutter, painted.
          expect(l.wideTable.width, "wide table frame uses the right gutter").toBeGreaterThan(l.prose.width + 40);
          expect(l.wideTable.paintedInGutter).toBe(true);
        }
        await page.locator("[data-live-visual]").first().evaluate((el) => el.scrollIntoView({ block: "start" }));
        await page.screenshot({ path: test.info().outputPath(scene + "-" + width + "-" + scheme + "-visuals.png") });
      });
    }
  }
}

for (const scene of ["v1-rich-blocks", "v1-rich-blocks-bot"] as const) {
  // Both settings widen the column past comfortable; at 1440 px the thread's lane already fills its pane under "wide"
  // (ChatCanvas keeps the details card's room on the right), so "full" there may only match "wide".
  test(scene + ": the wide and full chat widths widen the column and its rich blocks together", async ({ page }) => {
    // A bot's answer has no bubble padding, so at 1440 px "full" is wide enough for the 12-column table to fit.
    await open(page, scene, scene === "v1-rich-blocks-bot" ? 1360 : 1440, "light");
    const comfortable = await layout(page);
    expectAligned(comfortable, "comfortable");
    let previous = comfortable.prose.width;
    for (const setting of ["wide", "full"] as const) {
      await page.evaluate((value) => document.documentElement.setAttribute("data-chat-width", value), setting);
      await expect.poll(async () => (await layout(page)).prose.width).toBeGreaterThan(comfortable.prose.width + 40);
      const l = await layout(page);
      console.log(scene, setting, JSON.stringify(l));
      expectAligned(l, setting);
      expect(l.prose.width, setting + ": never narrower than the previous setting").toBeGreaterThanOrEqual(previous - 0.5);
      expect(l.shortTable.width, setting + ": short table follows the wider column").toBeGreaterThan(comfortable.shortTable.width + 40);
      previous = l.prose.width;
      await page.screenshot({ path: test.info().outputPath(scene + "-" + setting + ".png") });
    }
  });
}
