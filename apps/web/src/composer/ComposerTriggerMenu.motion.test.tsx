// @vitest-environment jsdom
// Wave 6 PR-052: the composer trigger menu's spinners respect reduced motion.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove());
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

describe("ComposerTriggerMenu loading rows", () => {
  // The shared Spinner spins only under motion-safe; the row keeps one status role.
  it.each([
    ["searching", { triggerKind: "pull-request" as const, items: [], isLoading: true, emptyMessage: "" }],
    ["loading more", { triggerKind: "pull-request" as const, items: [{ id: "pr:1", kind: "pull-request", category: "Pull requests", label: "#1 Fix", description: "", number: 1, title: "Fix", state: "open", url: "https://example.invalid/1" } as never], isLoading: true, emptyMessage: "" }],
  ])("%s spinner never spins unguarded", (_name, props) => {
    act(() => root.render(createElement(ComposerTriggerMenu, { open: true, highlightedIndex: -1, onHighlightIndex: () => {}, onSelect: () => {}, onDismiss: () => {}, ...props })));
    const statuses = [...document.querySelectorAll('[role="status"]')];
    expect(statuses.length).toBeGreaterThan(0);
    for (const status of statuses) {
      const spinner = status.querySelector("svg");
      expect(spinner).not.toBeNull();
      const classes = (spinner?.getAttribute("class") ?? "").split(/\s+/);
      expect(classes).not.toContain("animate-spin");
      expect(classes.some((c) => c.startsWith("motion-safe:"))).toBe(true);
      expect(status.querySelectorAll('[role="status"]')).toHaveLength(0);
    }
  });
});
