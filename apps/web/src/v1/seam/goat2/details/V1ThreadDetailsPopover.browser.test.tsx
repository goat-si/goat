import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import type { ThreadCard } from "@goat2/contracts-rs";
import { thread_card__example } from "../../../../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { V1ThreadDetailsPopover } from "./V1ThreadDetailsPopover";

const fixture = thread_card__example as unknown as ThreadCard;
const cleanups: Array<() => void> = [];
afterEach(() => { for (const cleanup of cleanups.splice(0)) cleanup(); });

async function mount(projectId: string | null, width: number) {
  await page.viewport(width, 700);
  const container = document.createElement("div");
  container.style.cssText = "display:flex;justify-content:flex-end;height:40px;padding-right:30px";
  document.body.append(container);
  const root = createRoot(container);
  cleanups.push(() => { root.unmount(); container.remove(); });
  const card = { ...fixture, projectId } as ThreadCard;
  root.render(<V1ThreadDetailsPopover threadId={card.id} card={card} cards={{ [card.id]: card }} agents={<div>Agents slot</div>} />);
  const button = () => container.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]');
  await expect.poll(button).not.toBeNull();
  return button()!;
}

it("opens a 320px popover under the button without usage or git for No project, and closes on Escape", async () => {
  const button = await mount(null, 1280);
  const visibleTime = new Promise<number>((resolve) => {
    button.addEventListener("click", () => {
      const start = performance.now();
      const check = () => {
        const popup = document.querySelector<HTMLElement>('[data-thread-details-panel="popover"]');
        if (popup && popup.getBoundingClientRect().width > 0) resolve(performance.now() - start);
        else requestAnimationFrame(check);
      };
      requestAnimationFrame(check);
    }, { once: true });
  });
  await userEvent.click(button);
  await expect.poll(() => document.querySelector('[data-thread-details-panel="popover"]')).not.toBeNull();
  const elapsed = await visibleTime;
  console.log(`thread details click to visible: ${elapsed.toFixed(1)} ms`);
  expect(elapsed).toBeLessThan(100);
  const popup = document.querySelector<HTMLElement>('[data-thread-details-panel="popover"]')!;
  await expect.poll(() => Math.round(popup.getBoundingClientRect().width)).toBe(320);
  const box = popup.getBoundingClientRect();
  expect(box.top).toBeGreaterThanOrEqual(button.getBoundingClientRect().bottom);
  expect(button.getAttribute("aria-pressed")).toBe("true");
  expect(popup.textContent).not.toMatch(/usage|limits/i);
  expect(popup.querySelector('[aria-label="Version Control"]')).toBeNull();
  expect(popup.textContent).toContain("Agents slot");
  await userEvent.keyboard("{Escape}");
  await expect.poll(() => button.getAttribute("aria-pressed")).toBe("false");
});

it("offers Version Control for a project even at narrow widths and closes on outside click", async () => {
  const button = await mount("project-1", 600);
  await userEvent.click(button);
  await expect.poll(() => document.querySelector('[data-thread-details-panel="popover"] [aria-label="Version Control"]')).not.toBeNull();
  expect(document.querySelector('[data-thread-details-panel="inline"]')).toBeNull();
  await userEvent.click(document.body, { position: { x: 5, y: 500 } });
  await expect.poll(() => button.getAttribute("aria-pressed")).toBe("false");
});
