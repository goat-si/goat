// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AutoStageCard } from "./AutoStageCard.tsx";

const cleanups: (() => void)[] = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
});

async function show(bridge: unknown) {
  (window as { goat2Desktop?: unknown }).goat2Desktop = bridge;
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  cleanups.push(() => {
    act(() => root.unmount());
    host.remove();
  });
  await act(async () => root.render(<AutoStageCard cardStyle={{}} />));
  return host;
}

describe("AutoStageCard", () => {
  it("shows the saved choice and saves a new one", async () => {
    const setAutoStage = vi.fn(async (enabled: boolean) => ({ supported: true, enabled }));
    const host = await show({ getAutoStage: async () => ({ supported: true, enabled: false }), setAutoStage });
    const toggle = host.querySelector<HTMLElement>('[role="switch"]')!;
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    await act(async () => toggle.click());
    expect(setAutoStage).toHaveBeenCalledWith(true);
    expect(toggle.getAttribute("aria-checked")).toBe("true");
  });

  it("says so when the choice was not saved", async () => {
    const host = await show({
      getAutoStage: async () => ({ supported: true, enabled: false }),
      setAutoStage: async () => ({ supported: true, enabled: false }),
    });
    await act(async () => host.querySelector<HTMLElement>('[role="switch"]')!.click());
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
    expect(host.querySelector('[role="switch"]')!.getAttribute("aria-checked")).toBe("false");
  });

  it("is not there without a desktop app that can do it", async () => {
    expect((await show({ getAutoStage: async () => ({ supported: false, enabled: false }) })).textContent).toBe("");
    expect((await show({})).textContent).toBe("");
  });
});
