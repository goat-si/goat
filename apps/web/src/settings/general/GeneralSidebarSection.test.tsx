// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { getSidebarRowLayout, setSidebarRowLayout, V1I18n } from "../../surfaces.ts";
import { updateGeneralClientSettings, useGeneralClientSettings } from "../../surfaces.settings.ts";
import { GeneralSidebarSection } from "./GeneralSidebarSection.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(async () => { setSidebarRowLayout("two-line"); await updateGeneralClientSettings({ projectsSidebarEnabled: false }); document.body.innerHTML = ""; });

it("switches sidebar views and row layouts and resets the layout", async () => {
  await updateGeneralClientSettings({ projectsSidebarEnabled: false });
  setSidebarRowLayout("two-line");
  const container = document.createElement("div"); document.body.appendChild(container);
  const root = createRoot(container);
  let projects = false;
  function Observer() { projects = useGeneralClientSettings().projectsSidebarEnabled; return null; }
  await act(async () => { root.render(<V1I18n><Observer /><GeneralSidebarSection /></V1I18n>); });
  async function choose(label: string, option: string) {
    const trigger = container.querySelector<HTMLElement>(`[aria-label="${label}"]`);
    expect(trigger).not.toBeNull();
    await act(async () => { trigger!.click(); });
    const target = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find((el) => el.textContent?.trim() === option);
    expect(target).toBeDefined();
    await act(async () => { target!.click(); });
  }
  await choose("Sidebar view", "Projects"); expect(projects).toBe(true);
  await choose("Sidebar view", "Activity"); expect(projects).toBe(false);
  await choose("Sidebar row layout", "One-line"); expect(getSidebarRowLayout()).toBe("one-line");
  await choose("Sidebar row layout", "Auto"); expect(getSidebarRowLayout()).toBe("auto");
  const reset = container.querySelector<HTMLButtonElement>('button[aria-label="Reset sidebar row layout to default"]');
  expect(reset).not.toBeNull();
  await act(async () => { reset!.click(); });
  expect(getSidebarRowLayout()).toBe("two-line");
  await act(async () => root.unmount());
});
