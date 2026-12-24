// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { ThreadHeaderBreadcrumb } from "./ThreadHeaderBreadcrumb.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

describe("ThreadHeaderBreadcrumb", () => {
  it("shows the project as text alone, without the folder icon DESIGN.md §4.1 forbids", () => {
    const host = render(
      createElement(ThreadHeaderBreadcrumb, {
        project: "goat2",
        title: "Thread title",
      }),
    );

    const projectEl = host.querySelector<HTMLElement>("[data-thread-header-project]");
    expect(projectEl?.textContent).toContain("goat2");
    expect(projectEl?.querySelector("svg")).toBeNull();
    expect(host.textContent).toContain("/");
    expect(host.querySelector("[data-thread-header-title]")?.textContent).toBe("Thread title");
  });

  it("omits the project crumb when project is empty", () => {
    const host = render(
      createElement(ThreadHeaderBreadcrumb, {
        project: "",
        title: "Standalone thread",
      }),
    );

    expect(host.querySelector("[data-thread-header-project]")).toBeNull();
    expect(host.querySelector("svg")).toBeNull();
    expect(host.querySelector("[data-thread-header-title]")?.textContent).toBe("Standalone thread");
  });
});
