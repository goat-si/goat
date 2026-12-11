// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it } from "vitest";
import type { ArtifactRecord } from "@goat2/contracts-rs";
import { SidebarProjectArtifacts } from "./SidebarProjectArtifacts.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

describe("project artifact shelf", () => {
  it("marks only starred artifacts", () => {
    window.localStorage.setItem("goat2:sidebar:open-project-artifacts", JSON.stringify(["p"]));
    const container = document.createElement("div"); document.body.appendChild(container);
    const root = createRoot(container);
    const entries = [true, false].map((starred, i) => ({ artifact: { artifactId: String(i), title: `Item ${i}`, kind: "html", latestVersion: 1, starred } as ArtifactRecord, machine: null }));
    act(() => root.render(createElement(SidebarProjectArtifacts, { groupKey: "p", entries, activeThreadId: null })));
    expect(container.querySelector('[data-sidebar-artifact="0"] [data-artifact-star-indicator]')).not.toBeNull();
    expect(container.querySelector('[data-sidebar-artifact="1"] [data-artifact-star-indicator]')).toBeNull();
    act(() => root.unmount()); container.remove(); window.localStorage.removeItem("goat2:sidebar:open-project-artifacts");
  });
  it("shows at most five rows and a view all action", () => {
    window.localStorage.setItem("goat2:sidebar:open-project-artifacts", JSON.stringify(["p"]));
    const container = document.createElement("div"); document.body.appendChild(container);
    const root = createRoot(container);
    const entries = Array.from({ length: 7 }, (_, i) => ({ artifact: { artifactId: String(i), title: `Item ${i}`, kind: "html", latestVersion: 1 } as ArtifactRecord, machine: null }));
    act(() => root.render(createElement(SidebarProjectArtifacts, { groupKey: "p", entries, activeThreadId: null })));
    expect(container.querySelectorAll("[data-sidebar-artifact]")).toHaveLength(5);
    expect(container.querySelector("[data-sidebar-artifacts-all]")?.textContent).toContain("7");
    act(() => root.unmount()); container.remove(); window.localStorage.removeItem("goat2:sidebar:open-project-artifacts");
  });
});
