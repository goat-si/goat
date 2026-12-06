// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import {
  DEFAULT_COMPUTER_USE_CURSOR_SETTINGS,
  resolveComputerUseCursorSettings,
  type HostSettingsWithCursor,
} from "../host/computerUseViewModel.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { defaultFakeHostSettings, FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import {
  getAgentCursorSettings,
  resetAgentCursorSettingsForTests,
} from "../v1/seam/goat2/browser/agentCursorSettings.ts";
import { getHostAgentCursorSettings } from "../v1/seam/goat2/browser/agentCursorSettings.ts";
import { ComputerUseCursorSettingsCard } from "./ComputerUseCursorSettingsCard.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  resetAgentCursorSettingsForTests();
  vi.restoreAllMocks();
});

async function flush(ms = 25): Promise<void> {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms));
  });
}

function makeFakeClient(): { fake: FakeHost; client: HostClient } {
  const fake = new FakeHost(demoWorld(), { runStepMs: 60_000 });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  cleanups.push(() => client.close());
  return { fake, client };
}

async function renderWithHost(
  client: HostClient,
  element: ReactElement,
): Promise<{ container: HTMLDivElement; root: Root }> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}>
        {element}
      </HostProvider>,
    );
    await new Promise((resolve) => setTimeout(resolve, 25));
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, root };
}

function makeBaseSettings(overrides?: Partial<HostSettingsWithCursor>): HostSettingsWithCursor {
  return defaultFakeHostSettings(overrides);
}

describe("Settings > Computer use > Cursor", () => {
  it("defaults Show agent cursor ON, Name label Minimal, Window border ON", () => {
    expect(resolveComputerUseCursorSettings(null)).toEqual(DEFAULT_COMPUTER_USE_CURSOR_SETTINGS);
    expect(resolveComputerUseCursorSettings(makeBaseSettings())).toEqual({
      showAgentCursor: true,
      cursorNameLabel: "minimal",
      cursorWindowBorder: true,
    });
    expect(
      resolveComputerUseCursorSettings(
        makeBaseSettings({
          showAgentCursor: false,
          cursorNameLabel: "always",
          cursorWindowBorder: false,
        }),
      ),
    ).toEqual({
      showAgentCursor: false,
      cursorNameLabel: "always",
      cursorWindowBorder: false,
    });
  });

  it("persists Show agent cursor, Name label, and Window border via update_settings", async () => {
    const { client } = makeFakeClient();
    const updateSpy = vi.spyOn(client, "updateSettings").mockResolvedValue({
      type: "command_result",
      reqId: "req-1",
      ok: true,
      value: {},
    });
    const onUpdated = vi.fn();
    let currentSettings = makeBaseSettings();

    const { container, root } = await renderWithHost(
      client,
      <ComputerUseCursorSettingsCard
        hostSettings={currentSettings}
        settingsStatus="live"
        onSettingsUpdated={(next) => {
          currentSettings = next;
          onUpdated(next);
        }}
        locale="en"
      />,
    );

    const rerender = async () => {
      await act(async () => {
        root.render(
          <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}>
            <ComputerUseCursorSettingsCard
              hostSettings={currentSettings}
              settingsStatus="live"
              onSettingsUpdated={(next) => {
                currentSettings = next;
                onUpdated(next);
              }}
              locale="en"
            />
          </HostProvider>,
        );
      });
    };

    // 1. Show agent cursor toggle (default ON -> OFF)
    const showToggle = container.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Show agent cursor"]',
    );
    expect(showToggle?.getAttribute("aria-checked")).toBe("true");
    await act(async () => {
      showToggle!.click();
    });
    await flush();
    expect(updateSpy).toHaveBeenNthCalledWith(1, { showAgentCursor: false });
    await rerender();
    expect(showToggle?.getAttribute("aria-checked")).toBe("false");

    // 2. Name label segmented control (Minimal -> Always)
    const minimalRadio = container.querySelector<HTMLButtonElement>(
      'button[data-cua-name-label-option="minimal"]',
    );
    const alwaysRadio = container.querySelector<HTMLButtonElement>(
      'button[data-cua-name-label-option="always"]',
    );
    expect(minimalRadio?.getAttribute("aria-checked")).toBe("true");
    expect(alwaysRadio?.getAttribute("aria-checked")).toBe("false");

    await act(async () => {
      alwaysRadio!.click();
    });
    await flush();
    expect(updateSpy).toHaveBeenNthCalledWith(2, { cursorNameLabel: "always" });
    await rerender();
    expect(alwaysRadio?.getAttribute("aria-checked")).toBe("true");
    expect(minimalRadio?.getAttribute("aria-checked")).toBe("false");

    // 3. Window border toggle (default ON -> OFF)
    const borderToggle = container.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Window border"]',
    );
    expect(borderToggle?.getAttribute("aria-checked")).toBe("true");
    await act(async () => {
      borderToggle!.click();
    });
    await flush();
    expect(updateSpy).toHaveBeenNthCalledWith(3, { cursorWindowBorder: false });
    await rerender();
    expect(borderToggle?.getAttribute("aria-checked")).toBe("false");
    expect(onUpdated).toHaveBeenCalledTimes(3);
    expect(getHostAgentCursorSettings(client)).toEqual({
      showAgentCursor: false,
      nameLabel: "always",
      windowBorder: false,
      reduceMotion: "system",
    });
  });

  it("rolls back optimistic change and surfaces an alert when updateSettings fails", async () => {
    const { client } = makeFakeClient();
    vi.spyOn(client, "updateSettings").mockResolvedValueOnce({
      type: "command_result",
      reqId: "req-fail",
      ok: false,
      error: {
        code: "permission_denied",
        reason: "not_allowed",
        message: "Cursor setting write refused.",
        retryable: false,
      },
    });

    const { container } = await renderWithHost(
      client,
      <ComputerUseCursorSettingsCard
        hostSettings={makeBaseSettings({ cursorWindowBorder: true })}
        settingsStatus="live"
        locale="en"
      />,
    );

    const borderToggle = container.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Window border"]',
    );
    expect(borderToggle?.getAttribute("aria-checked")).toBe("true");

    await act(async () => {
      borderToggle!.click();
    });
    await flush();

    expect(borderToggle?.getAttribute("aria-checked")).toBe("true");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain(
      "Cursor setting write refused.",
    );
  });

  it("follows OS prefers-reduced-motion live changes and supports Korean locale", async () => {
    let matches = false;
    const listeners = new Set<() => void>();
    const originalMatchMedia = window.matchMedia;
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      value: vi.fn().mockImplementation((query: string) => ({
        matches: query === "(prefers-reduced-motion: reduce)" ? matches : false,
        media: query,
        addEventListener: (_type: string, cb: () => void) => listeners.add(cb),
        removeEventListener: (_type: string, cb: () => void) => listeners.delete(cb),
      })),
    });
    cleanups.push(() => {
      Object.defineProperty(window, "matchMedia", {
        configurable: true,
        value: originalMatchMedia,
      });
    });

    const { client } = makeFakeClient();
    const { container } = await renderWithHost(
      client,
      <ComputerUseCursorSettingsCard
        hostSettings={makeBaseSettings()}
        settingsStatus="live"
        locale="ko"
      />,
    );

    expect(container.textContent).toContain("커서");
    expect(container.textContent).toContain("에이전트 커서 표시");
    expect(container.textContent).toContain("이름 라벨");
    expect(container.textContent).toContain("최소");
    expect(container.textContent).toContain("항상");
    expect(container.textContent).toContain("창 테두리");
    expect(container.textContent).toContain("동작 줄이기");

    const reduceRow = container.querySelector('[data-cua-reduce-motion]');
    expect(reduceRow?.getAttribute("data-cua-reduce-motion")).toBe("no-preference");
    expect(reduceRow?.textContent).toContain("OS 설정 따름 (꺼짐)");

    matches = true;
    await act(async () => {
      for (const listener of listeners) listener();
    });

    expect(reduceRow?.getAttribute("data-cua-reduce-motion")).toBe("reduced");
    expect(reduceRow?.textContent).toContain("OS 설정 따름 (켜짐)");
    const reduceToggle = container.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="동작 줄이기"]',
    );
    expect(reduceToggle?.disabled).toBe(true);
    expect(reduceToggle?.getAttribute("aria-checked")).toBe("true");
  });

  it("supports WCAG roving focus and arrow-key navigation on the Name label radiogroup", async () => {
    const { client } = makeFakeClient();
    const updateSpy = vi.spyOn(client, "updateSettings").mockResolvedValue({
      type: "command_result",
      reqId: "req-kb",
      ok: true,
      value: {},
    });
    let currentSettings = makeBaseSettings({ cursorNameLabel: "minimal" });

    const { container, root } = await renderWithHost(
      client,
      <ComputerUseCursorSettingsCard
        hostSettings={currentSettings}
        settingsStatus="live"
        onSettingsUpdated={(next) => {
          currentSettings = next;
        }}
        locale="en"
      />,
    );

    const rerender = async () => {
      await act(async () => {
        root.render(
          <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}>
            <ComputerUseCursorSettingsCard
              hostSettings={currentSettings}
              settingsStatus="live"
              onSettingsUpdated={(next) => {
                currentSettings = next;
              }}
              locale="en"
            />
          </HostProvider>,
        );
      });
    };

    const minimalRadio = container.querySelector<HTMLButtonElement>(
      'button[data-cua-name-label-option="minimal"]',
    );
    const alwaysRadio = container.querySelector<HTMLButtonElement>(
      'button[data-cua-name-label-option="always"]',
    );
    expect(minimalRadio?.tabIndex).toBe(0);
    expect(alwaysRadio?.tabIndex).toBe(-1);

    minimalRadio?.focus();
    await act(async () => {
      minimalRadio?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    await flush();
    expect(document.activeElement).toBe(alwaysRadio);
    expect(updateSpy).toHaveBeenNthCalledWith(1, { cursorNameLabel: "always" });
    await rerender();
    expect(alwaysRadio?.tabIndex).toBe(0);
    expect(minimalRadio?.tabIndex).toBe(-1);

    await act(async () => {
      alwaysRadio?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true }));
    });
    await flush();
    expect(document.activeElement).toBe(minimalRadio);
    expect(updateSpy).toHaveBeenNthCalledWith(2, { cursorNameLabel: "minimal" });
  });

  it("synchronizes local agentCursorSettings in real time on changes and rolls back on write error", async () => {
    const { client } = makeFakeClient();
    const updateSpy = vi
      .spyOn(client, "updateSettings")
      .mockResolvedValueOnce({ type: "command_result", reqId: "r-ok", ok: true, value: {} })
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r-fail",
        ok: false,
        error: { code: "permission_denied", reason: "denied", message: "Denied", retryable: false },
      });
    let currentSettings = makeBaseSettings({
      showAgentCursor: true,
      cursorNameLabel: "minimal",
      cursorWindowBorder: true,
    });

    const { container } = await renderWithHost(
      client,
      <ComputerUseCursorSettingsCard
        hostSettings={currentSettings}
        settingsStatus="live"
        onSettingsUpdated={(next) => {
          currentSettings = next;
        }}
        locale="en"
      />,
    );

    expect(getAgentCursorSettings()).toMatchObject({
      showAgentCursor: true,
      nameLabel: "minimal",
      windowBorder: true,
      reduceMotion: "system",
    });

    // Successful toggle updates BOTH local and HostClient cursor stores immediately (unified syncHostAgentCursorSettings).
    const showToggle = container.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Show agent cursor"]',
    );
    await act(async () => {
      showToggle!.click();
    });
    expect(getAgentCursorSettings().showAgentCursor).toBe(false);
    expect(getHostAgentCursorSettings(client).showAgentCursor).toBe(false);
    await flush();
    expect(updateSpy).toHaveBeenCalledTimes(1);
    expect(getAgentCursorSettings().showAgentCursor).toBe(false);
    expect(getHostAgentCursorSettings(client).showAgentCursor).toBe(false);

    // Failed write rolls back BOTH local and HostClient cursor stores to last server value.
    const borderToggle = container.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Window border"]',
    );
    await act(async () => {
      borderToggle!.click();
    });
    await flush();
    expect(getAgentCursorSettings().windowBorder).toBe(true);
    expect(getHostAgentCursorSettings(client).windowBorder).toBe(true);
  });
});
