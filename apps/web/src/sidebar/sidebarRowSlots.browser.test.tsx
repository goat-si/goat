// Thread rows in an arrangement of the person's own (layout.sidebarRowSlots), drawn by the real sidebar with its real CSS.
// Whatever stands on which line, a row keeps the marks and the look of the usual row.
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld, withUnreadCompletion } from "../host/demoWorld.ts";
import { blankCard, FakeHost } from "../host/fakeHost.ts";
import { memoryStorage } from "../host/outbox.ts";
import { ThreadMode } from "../threads/ThreadMode.tsx";
import { DEFAULT_UI } from "../ui-state/uiState.ts";
import { setDeviceRowSlots } from "./deviceRowSlots.ts";
import { SIDEBAR_VIRTUALIZE_THRESHOLD } from "./ThreadSidebarVirtualList.tsx";

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
});

const LONG = "Move the invoice export to the new queue and keep the old files readable";
// One thread that needs the person, one with an unread answer and one that runs. Pinned, so that all three show.
const SHOWN = ["t-auth", "t-copy", "t-billing"];

async function draw(slots: unknown, extra = 0) {
  await page.viewport(1280, 900);
  setDeviceRowSlots(slots);
  cleanups.push(() => setDeviceRowSlots(null));
  const world = withUnreadCompletion(demoWorld());
  for (const id of Object.keys(world.threads)) {
    if (!SHOWN.includes(id)) delete world.threads[id];
  }
  const now = Date.now();
  const at = new Date(now - 60_000).toISOString();
  for (const { card } of Object.values(world.threads)) {
    Object.assign(card, { title: LONG, pinnedAt: at, updatedAt: at, lastActivityAt: at }, card.unread ? { latestRunCompletedAt: at, appliedSeq: 5 } : {});
  }
  for (let index = 0; index < extra; index += 1) {
    const at = new Date(now - index * 1_000).toISOString();
    const card = blankCard("t-extra-" + index, "user", LONG, at, { botId: null, parent: null, model: "gpt-6.1-sol", cwd: "/repo/shop", projectId: null });
    world.threads[card.id] = { card: { ...card, status: "running", activeRunId: "run-" + index }, lines: [] };
  }
  const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: "test" });
  const host = document.createElement("div");
  host.style.cssText = "width:1200px;height:860px;position:relative";
  document.body.append(host);
  const root = createRoot(host);
  cleanups.push(() => {
    root.unmount();
    client.close();
    host.remove();
  });
  root.render(
    <HostProvider value={{ client, now: () => new Date(now), desktop: false, build: null }}>
      <ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: null, sidebarOpen: true, hostReadState: true }} setUi={() => {}} rail={null}
        lights={null} stamp={null} toggleSidebar={() => {}} activityActive={true} />
    </HostProvider>,
  );
  const drawn = () => [...host.querySelectorAll<HTMLElement>("[data-sidebar-row]")].filter((row) => row.querySelector("span[dir]"));
  await expect.poll(() => drawn().length, { timeout: 10_000 }).toBeGreaterThanOrEqual(SHOWN.length);
  if (slots) await expect.poll(() => host.querySelector("[data-sidebar-row-line]")).not.toBeNull();
  return drawn;
}

/** What a person reads from a row's look: its status, its dot, and the ink and weight of its title. */
function look(row: HTMLElement) {
  const title = getComputedStyle(row.querySelector("span[dir]")!);
  const slot = row.querySelector("[data-sidebar-status-slot]")!;
  const dot = getComputedStyle(slot, "::before");
  return [
    row.dataset.rowStatus,
    title.fontWeight,
    title.fontSize,
    title.color,
    dot.display !== "none" && dot.content !== "none" ? "dot " + dot.backgroundColor : "no dot",
    slot.querySelectorAll("svg, [class*='signal-needs']").length,
  ].join(" | ");
}

const ARRANGEMENTS = {
  "the title below": { top: ["projectName", "spacer", "time"], middle: ["title"], bottom: ["agents"] },
  "a wrapped title": { top: ["title:wrap"], middle: ["projectName"] },
};

for (const [name, slots] of Object.entries(ARRANGEMENTS)) {
  it("keeps the marks and the look of the usual row with " + name, async () => {
    const usual = (await draw(null))().map(look).sort();
    for (const cleanup of cleanups.splice(0).reverse()) cleanup();
    expect((await draw(slots))().map(look).sort()).toEqual(usual);
    expect(usual.map((row) => row.split(" | ")[0])).toEqual(["needs-you", "running", "unread"]);
    expect(usual.filter((row) => row.includes("| dot "))).toHaveLength(1);
  });
}

it("wraps a title that is set to wrap, and only then", async () => {
  const titleHeight = (row: HTMLElement) => row.querySelector("span[dir]")!.getBoundingClientRect().height;
  expect((await draw({ top: ["title"], middle: ["projectName"] }))().map(titleHeight).every((height) => height < 20)).toBe(true);
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  expect((await draw({ top: ["title:wrap"], middle: ["projectName"] }))().map(titleHeight).every((height) => height > 30)).toBe(true);
});

it("writes a fact in the same quiet ink on every line and in every state", async () => {
  const rows = (await draw({ top: ["projectName", "spacer", "time"], middle: ["title"], bottom: ["agents"] }))();
  const styles = rows.map((row) => {
    const { color, fontSize } = getComputedStyle(row.querySelector('[data-sidebar-row-item="projectName"] > span')!);
    return color + " " + fontSize;
  });
  const quiet = getComputedStyle(rows[0]!.querySelector('[data-sidebar-row-line="bottom"]')!);
  expect(new Set(styles)).toEqual(new Set([quiet.color + " " + quiet.fontSize]));
});

it("never lays tall rows over each other in a long list", async () => {
  const drawn = await draw({ top: ["projectName", "spacer", "time"], middle: ["title:wrap"], bottom: ["agents"] }, SIDEBAR_VIRTUALIZE_THRESHOLD + 12);
  await expect.poll(() => {
    const boxes = drawn().map((row) => row.getBoundingClientRect()).sort((a, b) => a.top - b.top);
    return boxes.slice(1).filter((box, index) => box.top < boxes[index]!.bottom - 0.5).length;
  }, { timeout: 5_000 }).toBe(0);
});
