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
  it("renders an aria-hidden folder svg inside [data-thread-header-project] before the project name", () => {
    const host = render(
      createElement(ThreadHeaderBreadcrumb, {
        project: "goat2",
        title: "Thread title",
      }),
    );

    const projectEl = host.querySelector<HTMLElement>("[data-thread-header-project]");
    expect(projectEl).not.toBeNull();
    const folderSvg = projectEl?.querySelector("svg");
    expect(folderSvg).not.toBeNull();
    expect(folderSvg?.getAttribute("aria-hidden")).toBe("true");
    expect(folderSvg?.getAttribute("data-icon")).toBe("FolderIcon");
    expect(folderSvg?.getAttribute("class")).toContain("size-3.5");
    expect(folderSvg?.getAttribute("class")).toContain("shrink-0");
    expect(projectEl?.firstElementChild).toBe(folderSvg);
    expect(projectEl?.textContent).toContain("goat2");
    expect(host.textContent).toContain("/");
    expect(host.querySelector("[data-thread-header-title]")?.textContent).toBe("Thread title");
  });

  it("omits the project crumb and folder svg when project is empty", () => {
    const host = render(
      createElement(ThreadHeaderBreadcrumb, {
        project: "",
        title: "Standalone thread",
      }),
    );

    expect(host.querySelector("[data-thread-header-project]")).toBeNull();
    expect(host.querySelector('svg[data-icon="FolderIcon"]')).toBeNull();
    expect(host.querySelector("[data-thread-header-title]")?.textContent).toBe("Standalone thread");
  });
});
