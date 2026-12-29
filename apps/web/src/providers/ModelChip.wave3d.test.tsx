// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import { ModelPicker } from "./ModelPickerPanel.tsx";
import { ProvidersProvider } from "./context.tsx";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import type { HostProviderPort } from "./hostProviderPort.ts";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

async function mount(element: ReactElement) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(element);
  });
  return {
    container,
    unmount: async () => {
      await act(async () => {
        root.unmount();
      });
      container.remove();
    },
  };
}

describe("Model picker keyboard controls", () => {
  it("opens the speed menu with ArrowUp without selecting a different model", async () => {
    const entries = demoProviderEntries("2026-12-18T00:00:00Z");
    const port: HostProviderPort = {
      subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => {
        listener(entries);
        return () => {};
      },
      onRefused: () => () => {},
      watchState: () => () => {},
      call: vi.fn().mockResolvedValue(undefined) as unknown as HostProviderPort["call"],
    } as unknown as HostProviderPort;
    const onPick = vi.fn();
    const view = await mount(
      <ProvidersProvider port={port}>
        <ModelPicker
          entries={entries}
          selection={{ instanceId: "codex", model: "gpt-6.1-sol" }}
          width={420}
          onPick={onPick}
          onClose={vi.fn()}
        />
      </ProvidersProvider>,
    );

    const footer = view.container.querySelector<HTMLElement>("[data-model-hero] [data-model-footer]")!;
    const speed = footer.querySelector<HTMLButtonElement>("[data-speed-dropdown]")!;

    const fader = view.container.querySelector<HTMLElement>('[data-effort-column] [role="slider"]')!;
    expect(fader.getAttribute("aria-orientation")).toBe("vertical");
    expect(fader.getAttribute("aria-valuetext")).toBe("High");

    // Arrow keys on the speed dropdown open its menu and never jump to the model list or pick anything.
    speed.focus();
    await act(async () => {
      speed.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }));
    });
    const menu = footer.querySelector<HTMLElement>("[data-footer-dropdown-menu]")!;
    expect(menu).not.toBeNull();
    expect(document.activeElement?.getAttribute("data-choice-row")).toBe("default");
    expect(onPick).not.toHaveBeenCalled();
    const fast = menu.querySelector<HTMLButtonElement>('[data-choice-row="fast"]')!;
    await act(async () => fast.click());
    expect(onPick).toHaveBeenCalledWith(expect.objectContaining({ options: expect.arrayContaining([{ id: "serviceTier", value: "fast" }]) }));
    expect(footer.querySelector("[data-footer-dropdown-menu]")).toBeNull();

    await view.unmount();
  });
});
