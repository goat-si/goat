// Settings > Providers reorder by pointer drag in a real browser (goat-si/goat#4257): dragging OmO's grip onto
// OpenCode's row moves OmO there, keeps it there, and saves the new order on the host.
import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { dragProvider, mountProviderList, ProviderView, rowIds, setProviderViewport } from "./__tests__/providerFixtures.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let view: ProviderView;
beforeEach(() => { view = new ProviderView(); });
afterEach(() => {
  view.cleanup();
  setWebLocaleForTest(null);
});

it("drags a provider to a new place in the list and saves the order", async () => {
  await setProviderViewport(page);
  act(() => setWebLocaleForTest("en"));
  const { updateSettings } = mountProviderList(view);

  expect(rowIds()).toEqual(["codex", "claudeAgent", "opencode", "antigravity", "pi", "omo", "acp-kimi-code", "acp-kilo"]);
  const grip = document.querySelector<HTMLElement>('[data-provider-grip="omo"]')!;
  await dragProvider(grip, document.querySelector('[data-provider-row="opencode"]')!);
  const moved = ["codex", "codex-2", "claudeAgent", "omo", "opencode", "antigravity", "pi", "acp-kimi-code", "acp-kilo"];
  await vi.waitFor(() => expect(updateSettings).toHaveBeenCalledWith({ providerOrder: moved }));
  expect(rowIds()).toEqual(moved.filter((id) => id !== "codex-2"));
  expect(document.querySelector("[data-providers-order-status]")?.textContent).toBe("OmO moved to position 3 of 8.");
});
