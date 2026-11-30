// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Project as WireProject } from "@goat2/contracts-rs";
import { project__example } from "../../../../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { setGoat2Navigator, type NavigateOptions } from "../../npm/tanstack-react-router";
import { ThreadSidebarHeader } from "./ThreadSidebarHeader.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
const navigated: NavigateOptions[] = [];

beforeEach(() => {
  navigated.length = 0;
  setGoat2Navigator((opts) => navigated.push(opts));
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (typeof Element !== "undefined" && typeof Element.prototype.getAnimations !== "function") {
    Element.prototype.getAnimations = () => [];
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setGoat2Navigator(() => {});
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("ThreadSidebarHeader openProjectSettings navigation", () => {
  it("navigates to /settings/projects with the clicked project's id instead of showing an unavailable notice", async () => {
    const project = project__example as unknown as WireProject;
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(ThreadSidebarHeader, {
          projects: [project],
          onNewThread: () => {},
          onOpenThread: () => {},
        }),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const filterBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Filter threads by project"]',
    );
    expect(filterBtn).not.toBeNull();

    await act(async () => {
      filterBtn!.click();
      await new Promise((r) => setTimeout(r, 15));
    });

    const settingsBtn = document.body.querySelector<HTMLButtonElement>(
      `button[title="Project settings for ${project.title}"]`,
    );
    expect(settingsBtn).not.toBeNull();

    await act(async () => {
      settingsBtn!.click();
      await new Promise((r) => setTimeout(r, 10));
    });

    expect(navigated).toEqual([
      { to: "/settings/projects", search: { projectId: project.id } },
    ]);
    expect(container.querySelector("[data-sidebar-header-notice]")).toBeNull();
  });
});
