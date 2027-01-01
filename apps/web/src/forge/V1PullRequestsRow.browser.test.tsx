import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { V1Boundary } from "../V1Boundary.tsx";
import { PR_OPEN } from "./forgeUi.fixtures.ts";
import { V1PullRequestsRow } from "./V1PullRequestsRow.tsx";

// The hover actions pill once carried a backdrop-filter that turned on and off with every row hover. On macOS
// Chromium that re-rasterized the scroll tile under the list and flashed whole rows blank white. These checks keep
// the pill opaque and free of any blur or fade layer, at rest and while the row is hovered.

const cleanups: Array<() => void> = [];

afterEach(() => {
  vi.restoreAllMocks();
  for (const cleanup of cleanups.splice(0)) cleanup();
});

function mountRows(): HTMLElement {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  root.render(
    <V1Boundary>
      <div className="@container/pr-list w-[720px] p-2">
        {[7712, 7713].map((number) => (
          <V1PullRequestsRow
            key={number}
            entry={{
              key: `github.com/goat-si/goat#${number}`,
              projectId: "p1",
              projectName: "goat",
              cwd: "/repo",
              summary: { ...PR_OPEN, number, url: `https://github.com/goat-si/goat/pull/${number}` },
              involvement: "authored",
            } as unknown as import("react").ComponentProps<typeof V1PullRequestsRow>["entry"]}
            selected={false}
            onSelect={() => {}}
            loadChecks={async () => []}
          />
        ))}
      </div>
    </V1Boundary>,
  );
  cleanups.push(() => {
    root.unmount();
    host.remove();
  });
  return host;
}

function expectNoLayerStyles(actions: HTMLElement) {
  const style = getComputedStyle(actions);
  expect(style.backdropFilter).toBe("none");
  expect(style.getPropertyValue("-webkit-backdrop-filter") || "none").toBe("none");
  expect(style.willChange).toBe("auto");
  expect(style.transitionDuration.split(",").every((duration) => duration.trim() === "0s")).toBe(true);
  // Opaque background: full alpha, so nothing behind the pill has to show through it.
  const probe = document.createElement("canvas").getContext("2d")!;
  // Start transparent so a color the canvas cannot parse reads as alpha 0 and fails.
  probe.fillStyle = "rgba(0, 0, 0, 0)";
  probe.fillStyle = style.backgroundColor;
  probe.fillRect(0, 0, 1, 1);
  expect(probe.getImageData(0, 0, 1, 1).data[3]).toBe(255);
  expect(actions.className).not.toMatch(/backdrop|will-change/);
}

function row(host: HTMLElement, number: number): HTMLElement {
  return host.querySelector<HTMLElement>(`[data-pulls-row="github.com/goat-si/goat#${number}"]`)!;
}

// The browser tab and its mouse are shared with earlier test files, so the pointer can rest wherever their last hover
// left it, often over the top of the page where the first row mounts. Move it to the bottom-right corner, outside the
// 720px rows, so "at rest" really means no row is hovered.
async function parkPointer() {
  const corner = document.createElement("div");
  corner.style.cssText = "position: fixed; right: 0; bottom: 0; width: 8px; height: 8px;";
  document.body.append(corner);
  await page.elementLocator(corner).hover();
  corner.remove();
}

describe("V1PullRequestsRow hover actions (Chromium)", () => {
  it("shows an opaque actions pill with no backdrop-filter or fade layer, at rest and on hover", async () => {
    await page.viewport(900, 400);
    await parkPointer();
    const host = mountRows();
    await expect.poll(() => host.querySelectorAll("[data-pulls-row-actions]").length).toBe(2);
    const [first, second] = [...host.querySelectorAll<HTMLElement>("[data-pulls-row-actions]")];

    expectNoLayerStyles(first!);
    expect(getComputedStyle(first!).opacity).toBe("0");

    await page.elementLocator(row(host, 7712)).hover();
    await expect.poll(() => getComputedStyle(first!).opacity).toBe("1");
    expectNoLayerStyles(first!);
    expect(getComputedStyle(second!).opacity).toBe("0");

    await page.elementLocator(row(host, 7713)).hover();
    await expect.poll(() => getComputedStyle(second!).opacity).toBe("1");
    expect(getComputedStyle(first!).opacity).toBe("0");
    expectNoLayerStyles(second!);
  });

  it("keeps the actions keyboard reachable and shows them on focus", async () => {
    const host = mountRows();
    await expect.poll(() => host.querySelector("[data-pulls-row-copy-link]")).not.toBeNull();
    const copy = host.querySelector<HTMLButtonElement>("[data-pulls-row-copy-link]")!;
    copy.focus();
    expect(document.activeElement).toBe(copy);
    const actions = copy.closest<HTMLElement>("[data-pulls-row-actions]")!;
    await expect.poll(() => getComputedStyle(actions).opacity).toBe("1");
    expectNoLayerStyles(actions);

    const pending = Promise.withResolvers<void>();
    const write = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
    vi.spyOn(document, "execCommand").mockReturnValue(false);
    copy.click();
    await expect.poll(() => copy.getAttribute("aria-label")).toBe("PR link copied");
    expect(write).toHaveBeenCalledWith("https://github.com/goat-si/goat/pull/7712");
    write.mockReturnValueOnce(pending.promise).mockRejectedValueOnce(new Error("Denied"));
    copy.click();
    copy.click();
    await expect.poll(() => copy.getAttribute("aria-label")).toBe("Copy link to PR #7712");
    pending.resolve();
    await new Promise(requestAnimationFrame);
    expect(copy.getAttribute("aria-label")).toBe("Copy link to PR #7712");
  });
});
