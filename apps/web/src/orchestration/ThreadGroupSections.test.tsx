// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadGroup } from "@goat2/contracts-rs";
import { ThreadGroupSections } from "./ThreadGroupSections.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

function makeGroup(groupId: string, title: string): ThreadGroup {
  return {
    groupId,
    title,
    ownerMachine: "local",
    members: [],
    createdBy: "person",
    rollbackOnEmpty: false,
    position: 0,
    revision: 1,
    createdAt: "2026-12-13T00:00:00.000Z",
    updatedAt: "2026-12-13T00:00:00.000Z",
  };
}

beforeEach(() => {
  window.localStorage.clear();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

describe("ThreadGroupSections open-PR count badge", () => {
  it("renders a compact monochrome open-PR count badge with accessible label only when openPrCount > 0", () => {
    const withPrs = makeGroup("grp-1", "Release train");
    const withoutPrs = makeGroup("grp-2", "Scratch");

    act(() => {
      root.render(
        createElement(ThreadGroupSections, {
          sections: [
            {
              group: withPrs,
              rows: [createElement("li", { key: "r1" }, "Thread 1")],
              urgentRows: [],
              openPrCount: 3,
            },
            {
              group: withoutPrs,
              rows: [createElement("li", { key: "r2" }, "Thread 2")],
              urgentRows: [],
              openPrCount: 0,
            },
          ],
          groups: [withPrs, withoutPrs],
          port: { changeOrchestration: vi.fn(async () => ({ ok: true })) },
          onOpenBoard: vi.fn(),
          onError: vi.fn(),
        }),
      );
    });

    const prBadge = host.querySelector('[data-thread-section="grp-1"] [data-thread-section-pr-count="3"]');
    expect(prBadge).not.toBeNull();
    expect(prBadge?.textContent).toContain("3");
    expect(prBadge?.querySelector(".sr-only")?.textContent).toBe("3 open pull requests");

    const noPrBadge = host.querySelector('[data-thread-section="grp-2"] [data-thread-section-pr-count]');
    expect(noPrBadge).toBeNull();
  });
});
