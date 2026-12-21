// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import ChatMarkdown from "../ChatMarkdown";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const fn of cleanups.splice(0).reverse()) fn();
  document.body.innerHTML = "";
});

function mount(element: ReturnType<typeof createElement>) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => root.render(element));
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return container;
}

describe("in-progress - [~] plan checklist rendering", () => {
  it("renders tight and loose [~] list items as styled in-progress checklist indicators without literal [~]", () => {
    const markdown = [
      "- [x] Completed step",
      "- [~] Active **build** step",
      "- [ ] Pending step",
      "",
      "1. [~] Ordered active item",
      "",
      "- [~] Loose active item",
      "",
      "- [ ] Loose pending item",
    ].join("\n");

    const container = mount(
      createElement(ChatMarkdown, {
        text: markdown,
        cwd: undefined,
      }),
    );

    const inProgressItems = [...container.querySelectorAll('li.task-list-item[data-task-state="in-progress"]')];
    expect(inProgressItems).toHaveLength(3);
    for (const item of inProgressItems) {
      expect(item.textContent).not.toContain("[~]");
      const indicator = item.querySelector('[data-markdown-task-in-progress]');
      expect(indicator).not.toBeNull();
      expect(indicator?.getAttribute("role")).toBe("checkbox");
      expect(indicator?.getAttribute("aria-checked")).toBe("mixed");
      expect(indicator?.getAttribute("aria-label")).toBe("In progress");
      expect(indicator?.querySelector("svg")).not.toBeNull();
      expect(item.parentElement?.classList.contains("contains-task-list")).toBe(true);
    }

    expect(inProgressItems[0]?.querySelector("strong")?.textContent).toBe("build");
    expect(container.querySelectorAll('input[type="checkbox"]')).toHaveLength(3);
  });

  it("leaves literal [~] untouched outside list markers, in inline code, or without trailing space", () => {
    const markdown = [
      "Paragraph with [~] marker.",
      "",
      "- `[~]` inline code stays literal",
      "- [~]attached without space",
    ].join("\n");

    const container = mount(
      createElement(ChatMarkdown, {
        text: markdown,
        cwd: undefined,
      }),
    );

    expect(container.querySelectorAll("[data-markdown-task-in-progress]")).toHaveLength(0);
    expect(container.textContent).toContain("Paragraph with [~] marker.");
    expect(container.querySelector("code")?.textContent).toBe("[~]");
    expect(container.textContent).toContain("[~]attached without space");
  });

  it("keeps [x]/[ ] checkboxes interactive when onTaskListChange is provided alongside [~] items", () => {
    const onTaskListChange = vi.fn();
    const markdown = "- [x] Done\n- [~] In flight\n- [ ] Next";

    const container = mount(
      createElement(ChatMarkdown, {
        text: markdown,
        cwd: undefined,
        onTaskListChange,
      }),
    );

    expect(container.querySelectorAll("[data-markdown-task-in-progress]")).toHaveLength(1);
    const checkboxes = [...container.querySelectorAll<HTMLInputElement>('input[type="checkbox"]')];
    expect(checkboxes).toHaveLength(2);
    expect(checkboxes[0]?.checked).toBe(true);
    expect(checkboxes[1]?.checked).toBe(false);

    act(() => {
      checkboxes[1]?.click();
    });
    expect(onTaskListChange).toHaveBeenCalledTimes(1);
    expect(onTaskListChange).toHaveBeenCalledWith({
      markerOffset: markdown.indexOf("[ ]"),
      checked: true,
    });
  });
});
