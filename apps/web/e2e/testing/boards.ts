// Shared setup for the Paper board specs (boards*.spec.ts): the board manifest and side-by-side shots, the needs-you
// dock locators, and fake-host helpers. Split out of boards.spec.ts so each spec file stays under 1000 lines.
import type { Page } from "@playwright/test";
import { readFileSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
const here = join(dirname(fileURLToPath(import.meta.url)), "..");
const boards = join(here, "boards");
const out = join(here, "out");
mkdirSync(out, { recursive: true });
const manifest = JSON.parse(readFileSync(join(boards, "manifest.json"), "utf8")) as Array<{ id: string; w: number; h: number }>;
export function size(id: string): { id: string; w: number; h: number } {
  const board = manifest.find((b) => b.id === id);
  if (!board) throw new Error(`no Paper board ${id} in e2e/boards/manifest.json`);
  return board;
}

export async function open(page: Page, id: string) {
  const { w, h } = size(id);
  await page.setViewportSize({ width: w, height: h });
  // The demo world is dated at DEMO_NOW (host/demoWorld.ts); lifted v1 code reads Date.now() itself (devlog 070 A2:
  // frozen clock for the thread view), so the browser clock is fixed there too.
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.goto(`/?fake=${id}`);
  await page.waitForTimeout(400);
}

// The needs-you dock (docs/structure/70): the composer's top drawer, v1's panels.
export const drawer = (page: Page) => page.locator("[data-chat-composer-top-drawer]");
export const choice = (page: Page, label: string) => drawer(page).locator("button[aria-pressed]", { has: page.getByText(label, { exact: true }) });
export const primary = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
export const T0 = "2026-11-28T06:41:00.000Z";
// Adds a log line to a fake-host thread as the host would (tests only; FakeHost.append is TS-private).
export const fakeAppend = (page: Page, threadId: string, ev: Record<string, unknown>) => page.evaluate(([id, e]) => {
  const fake = (window as unknown as { __goat2Fake: { world: { threads: Record<string, unknown> }; append: (t: unknown, ev: unknown) => void } }).__goat2Fake;
  fake.append(fake.world.threads[id as string], e);
}, [threadId, ev] as const);
export const received = (page: Page, type: string) => page.evaluate((t) => (window as unknown as { __goat2Fake: { received: Array<{ type: string } & Record<string, unknown>> } }).__goat2Fake.received.filter((f) => f.type === t), type);

export async function sideBySide(page: Page, id: string) {
  const shot = await page.screenshot({ fullPage: false });
  writeFileSync(join(out, `${id}.png`), shot);
  const { w, h } = size(id);
  const board = readFileSync(join(boards, `${id}.jpg`)).toString("base64");
  const sbs = await page.context().newPage();
  await sbs.setViewportSize({ width: w * 2 + 8, height: h });
  await sbs.setContent(`<body style="margin:0;background:#f0f;display:flex;gap:8px"><img src="data:image/jpeg;base64,${board}" width="${w}" height="${h}"><img src="data:image/png;base64,${shot.toString("base64")}" width="${w}" height="${h}"></body>`);
  await sbs.screenshot({ path: join(out, `${id}-sbs.png`) });
  await sbs.close();
  await page.bringToFront();
}

// Worker children fold under their parent in v1's SidebarLaunchGroup (collapsed by default), and a child needing
// attention lifts its parent into Priority with the child's request.
export const addChildCard = (page: Page, patch: Record<string, unknown>) => page.evaluate((p) => {
  const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
  const billing = fake.world.threads["t-billing"];
  if (!billing) throw new Error("the demo world has no t-billing thread");
  const base = billing.card;
  const card = { ...base, id: "t-child", title: "Child task", parent: { threadId: "t-billing", byItemId: "it-launch" }, status: "idle", needsYou: null, latestAnswerExcerpt: "", cardSeq: 9000, ...p };
  for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
}, patch);


// Paper boards draw icons as stand-in shapes (a solid gray/black square or circle); the app must pass real icons.
export async function standInBoxes(page: Page) {
  return page.evaluate(() => [...document.querySelectorAll("body *")].filter((el) => {
    if (el.children.length > 0 || (el.textContent ?? "").trim() !== "") return false;
    // Connect Hub and the background-work banner use dots alongside a text status.
    if (el.matches('[data-connect-hub-status] > .bh-state-dot[data-state][aria-hidden="true"]')) return false;
    if (el.closest("[data-composer-banner-drawer], [data-composer-banner-stack]") &&
        el.matches('span[aria-hidden="true"].rounded-full.bg-foreground[class~="size-1.5"]')) return false;
    const r = el.getBoundingClientRect();
    if (r.width < 4 || r.width > 24 || Math.abs(r.width - r.height) > 0.5) return false;
    const style = getComputedStyle(el);
    if (style.visibility === "hidden") return false;
    // Any CSS color (v1 tokens come back as oklch / color(srgb)) painted on a 1px canvas, read back as sRGB bytes.
    const ctx = Object.assign(document.createElement("canvas"), { width: 1, height: 1 }).getContext("2d");
    if (!ctx) throw new Error("no 2d canvas context to read the stand-in color");
    ctx.fillStyle = style.backgroundColor;
    ctx.fillRect(0, 0, 1, 1);
    const [red, green, blue, alpha] = ctx.getImageData(0, 0, 1, 1).data as unknown as [number, number, number, number];
    return alpha > 128 && Math.max(red, green, blue) - Math.min(red, green, blue) <= 8 && Math.max(red, green, blue) < 0xe0;
  }).map((el) => el.outerHTML.slice(0, 200)));
}
