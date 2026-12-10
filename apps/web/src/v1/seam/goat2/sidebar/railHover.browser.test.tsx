import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { RailDestinationTooltip } from "../../../../shell/RailDestinationTooltip.tsx";
import "../../../../app.css";

const cleanup: Array<() => void> = [];
afterEach(() => { for (const fn of cleanup.splice(0)) fn(); });

it("renders an unclipped right tooltip and rail feedback on hover and focus", async () => {
  await page.viewport(1100, 760);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const click = vi.fn();
  root.render(<div style={{ position: "fixed", left: 8, top: 80, width: 30, overflow: "hidden" }}>
    <RailDestinationTooltip label="Threads">{(props) => <button {...props} aria-label="Threads" onClick={click} style={{ width: 30, height: 30, backgroundColor: "var(--goat2-surface-muted)" }}>
      <svg viewBox="0 0 16 16"><path d="M2 8h12" stroke="var(--goat2-muted)" /></svg>
    </button>}</RailDestinationTooltip>
  </div>);
  cleanup.push(() => { root.unmount(); host.remove(); });
  const trigger = page.getByRole("button", { name: "Threads" });
  const popup = () => document.querySelector<HTMLElement>('[data-slot="tooltip-popup"]');
  await expect.element(trigger).toBeVisible();
  const path = host.querySelector("path")!;
  const restingStroke = getComputedStyle(path).stroke;
  await userEvent.keyboard("{Tab}");
  await expect.poll(() => popup()?.textContent).toContain("Threads");
  const button = document.querySelector<HTMLElement>('[data-rail-hover-target]')!;
  expect(document.activeElement).toBe(button);
  expect(getComputedStyle(button).outlineStyle).toBe("solid");
  expect(getComputedStyle(path).stroke).not.toBe(restingStroke);
  // Read the resting fill before hovering: the hover fill applies with a 0ms transition (DESIGN.md pure CSS :hover).
  const beforeHover = getComputedStyle(button).backgroundColor;
  await trigger.hover();
  await expect.poll(() => popup()?.textContent).toContain("Threads");
  expect(popup()?.closest("[data-v1][data-v1-portal]")).not.toBeNull();
  expect(popup()?.closest('[data-side="right"]')).not.toBeNull();
  expect(popup()!.getBoundingClientRect().left).toBeGreaterThan(button.getBoundingClientRect().right);
  expect(getComputedStyle(button).transitionProperty).toContain("background-color");
  expect(getComputedStyle(button).getPropertyValue("-webkit-app-region")).toBe("no-drag");
  await expect.poll(() => getComputedStyle(button).backgroundColor).not.toBe(beforeHover);
  expect(button.hasAttribute("title")).toBe(false);
  await page.screenshot({ path: "../../../../../../.vitest/rail-hover.png" });
  await trigger.click();
  expect(click).toHaveBeenCalledOnce();
});
