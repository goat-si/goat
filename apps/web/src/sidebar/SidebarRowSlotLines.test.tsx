// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import SidebarRowSlotLines from "./SidebarRowSlotLines.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
});

function draw(slots: unknown) {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  act(() =>
    root.render(
      <SidebarRowSlotLines
        slots={slots}
        status={<button type="button">Done</button>}
        fallback={<p>usual row</p>}
        values={{ title: () => <span>Fix login</span>, branch: (option) => `main ${option}`, time: () => "3m", pullRequest: () => null }}
      />,
    ),
  );
  cleanups.push(() => {
    act(() => root.unmount());
    host.remove();
  });
  return host;
}
const lines = (host: HTMLElement) =>
  [...host.querySelectorAll<HTMLElement>("[data-sidebar-row-line]")].map((line) => [line.dataset.sidebarRowLine, line.textContent]);

it("draws the items in their order and keeps the status on the first line", () => {
  const host = draw({ middle: ["title"], bottom: ["time", "spacer", "branch:compact"], hidden: ["pullRequest"] });
  expect(lines(host)).toEqual([
    ["middle", "Fix loginDone"],
    ["bottom", "3mmain compact"],
  ]);
});

it("keeps a line's place only when asked", () => {
  expect(lines(draw({ top: ["title"], keep: ["bottom"] })).map(([line]) => line)).toEqual(["top", "bottom"]);
  expect(lines(draw({ top: ["title"] })).map(([line]) => line)).toEqual(["top"]);
});

it("draws the usual row for a value that is no arrangement", () => {
  expect(draw({ top: ["avatar"] }).textContent).toBe("usual row");
});
