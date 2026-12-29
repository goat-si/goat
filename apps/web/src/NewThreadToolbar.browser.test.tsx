import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
import "./app.css";
import "./index.css";
import "./lift-entry.css";
import "./mux/mux.css";
import { loadWebLocale, setWebLocaleForTest } from "./i18n/index.ts";
import { NewChatOpenTerminal } from "./mux/NewChatOpenTerminal";
import { NewThreadToolbar } from "./NewThreadToolbar";
import { __resetNewThreadDraftForTests, setGoat2HostProjects } from "./newThreadDraft";

it("shows workspace controls when a host project arrives after mount", async () => {
  localStorage.clear();
  __resetNewThreadDraftForTests();
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  try {
    await act(async () => root.render(<NewThreadToolbar />));
    expect(container.textContent).not.toContain("Local");
    await act(async () => setGoat2HostProjects([{
      id: "repo", title: "Repo", workspaceRoot: "/repo", defaultModelSelection: null,
      scripts: [{ id: "setup", name: "Setup", command: "pwd", icon: "terminal", runOnWorktreeCreate: false }],
      createdAt: "2026-11-01T00:00:00.000Z", updatedAt: "2026-11-01T00:00:00.000Z",
    }] as unknown as Parameters<typeof setGoat2HostProjects>[0]));
    expect(container.textContent).toContain("Local");
  } finally {
    await act(async () => root.unmount());
    container.remove();
    __resetNewThreadDraftForTests();
    localStorage.clear();
  }
});

it.each(["es", "fr", "ru", "de"] as const)("keeps every control under the composer in one row in %s", async (locale) => {
  localStorage.clear();
  __resetNewThreadDraftForTests();
  setGoat2HostProjects([{
    id: "repo", title: "Repo", workspaceRoot: "/repo", defaultModelSelection: null, scripts: [],
    createdAt: "2026-11-01T00:00:00.000Z", updatedAt: "2026-11-01T00:00:00.000Z",
  }] as unknown as Parameters<typeof setGoat2HostProjects>[0]);
  const container = document.createElement("div");
  // The composer's width in a 1024px window with the sidebar open, as ComposerSurface.Shell measures it.
  container.className = "@container/composer-surface";
  // The Tailwind classes apply inside a [data-v1] parent only (postcss.config.js), as the app root is.
  container.dataset.v1 = "";
  container.style.width = "640px";
  document.body.append(container);
  const root = createRoot(container);
  try {
    await act(async () => { setWebLocaleForTest(locale); await loadWebLocale(locale); });
    await act(async () => root.render(<NewThreadToolbar supportsAdditionalFolders trailing={<NewChatOpenTerminal />} />));
    const strip = container.querySelector<HTMLElement>("[data-new-thread-toolbar] [data-slot=composer-context-strip]")!;
    const controls = [...strip.querySelectorAll<HTMLElement>("button")].filter((button) => button.getClientRects().length > 0);
    expect(controls.length).toBeGreaterThan(2);
    const bounds = strip.getBoundingClientRect();
    expect(getComputedStyle(strip).display).toBe("flex");
    const ordered = controls.map((control) => control.getBoundingClientRect()).sort((a, b) => a.left - b.left);
    for (const [index, box] of ordered.slice(1).entries()) expect(box.left).toBeGreaterThanOrEqual(ordered[index]!.right - 0.5);
    for (const control of controls) {
      const box = control.getBoundingClientRect();
      expect(Math.abs(box.top + box.height / 2 - (controls[0]!.getBoundingClientRect().top + controls[0]!.getBoundingClientRect().height / 2))).toBeLessThan(4);
      expect(box.width).toBeGreaterThan(16);
      expect(box.left).toBeGreaterThanOrEqual(bounds.left);
      expect(box.right).toBeLessThanOrEqual(bounds.right + 1);
    }
  } finally {
    await act(async () => root.unmount());
    container.remove();
    setWebLocaleForTest(null);
    __resetNewThreadDraftForTests();
    localStorage.clear();
  }
});
