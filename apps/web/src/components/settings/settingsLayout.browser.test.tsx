import { expect, it } from "vitest";
import { scrollToSettingsTarget } from "./settingsLayout";

// discipline-allow: test-fixed-sleep the smooth scroll must be under way, or have had its time to follow, no fake child
const settle = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/** A page as the Shortcuts tab: a list above the section that grows after the search result was opened. */
function longPage() {
  const page = document.createElement("div");
  page.dataset.settingsPage = "general";
  page.style.cssText = "height: 400px; overflow: auto";
  page.innerHTML = '<div><div data-list style="height: 600px"></div><section id="late-section"><div style="height: 900px">Voice</div></section></div>';
  document.body.append(page);
  const list = page.querySelector<HTMLElement>("[data-list]")!;
  const offset = () => page.querySelector("#late-section")!.getBoundingClientRect().top - page.getBoundingClientRect().top;
  return { page, list, offset };
}

it("stays on the section of a search result while the page above it still loads", async () => {
  const { page, list, offset } = longPage();
  try {
    expect(scrollToSettingsTarget("late-section")).toBe(true);
    await settle(80);
    list.style.height = "9000px";
    await expect.poll(() => Math.abs(offset()), { timeout: 3000 }).toBeLessThan(2);
  } finally { page.remove(); }
});

it("lets go as soon as the person scrolls", async () => {
  const { page, list, offset } = longPage();
  try {
    scrollToSettingsTarget("late-section");
    await expect.poll(() => Math.abs(offset()), { timeout: 3000 }).toBeLessThan(2);
    page.dispatchEvent(new WheelEvent("wheel", { bubbles: true }));
    page.style.overflowAnchor = "none";
    list.style.height = "9000px";
    await settle(400);
    expect(offset()).toBeGreaterThan(1000);
  } finally { page.remove(); }
});
