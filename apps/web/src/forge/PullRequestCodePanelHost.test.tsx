// @vitest-environment jsdom
import { act, createElement, useEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PullRequestCodePanelHost } from "./PullRequestCodePanelHost.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let container: HTMLDivElement, root: Root;

beforeEach(() => { container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container); });
afterEach(() => { act(() => root.unmount()); container.remove(); });

describe("PullRequestCodePanelHost keep-mounted Code tab", () => {
  it("lazily mounts Code on first visit and preserves its DOM node off-flow across Summary/hidden switches", () => {
    const onMount = vi.fn();
    function CodeChild() { useEffect(() => { onMount(); }, []); return createElement("div", { "data-code-child": "" }, "code"); }
    const render = (active: boolean, visible = true) => act(() => root.render(createElement(PullRequestCodePanelHost, { scopeKey: "pr#7712", active, canRender: true, visible, cwd: "/repo", renderCode: () => createElement(CodeChild), children: createElement("div", { "data-summary": "" }, "summary") })));

    render(false, true);
    expect(onMount).toHaveBeenCalledTimes(0);
    expect(container.querySelector("[data-pr-code-tab-panel]")).toBeNull();

    render(true, true);
    expect(onMount).toHaveBeenCalledTimes(1);
    const panel = container.querySelector<HTMLElement>("[data-pr-code-tab-panel]")!;
    expect(panel.getAttribute("data-pr-code-tab-panel")).toBe("visible");
    expect(panel.getAttribute("aria-hidden")).toBeNull();

    render(false, true);
    expect(container.querySelector("[data-pr-code-tab-panel]")).toBe(panel);
    expect(panel.getAttribute("data-pr-code-tab-panel")).toBe("hidden");
    expect(panel.getAttribute("aria-hidden")).toBe("true");
    expect(panel.hasAttribute("inert")).toBe(true);

    render(true, false);
    render(true, true);
    expect(container.querySelector("[data-pr-code-tab-panel]")).toBe(panel);
    expect(panel.getAttribute("data-pr-code-tab-panel")).toBe("visible");
    expect(panel.hasAttribute("inert")).toBe(false);
    expect(onMount).toHaveBeenCalledTimes(1);
  });
});
