// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import type { HostSettingsWithCursor } from "../host/computerUseViewModel.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { defaultFakeHostSettings, FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { ComputerUseInputGuardsCard, resolveStrictInputGuards } from "./ComputerUseInputGuardsCard.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function makeClient(): HostClient {
  const client = new HostClient(new FakeHost(demoWorld(), { runStepMs: 60_000 }), {
    outbox: memoryStorage(),
    cache: null,
    demo: "test",
  });
  cleanups.push(() => client.close());
  return client;
}

async function render(client: HostClient, element: ReactElement): Promise<HTMLDivElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}>{element}</HostProvider>,
    );
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return container;
}

const toggle = (container: HTMLElement) =>
  container.querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Strict input guards"]');

function settingsWithout(): HostSettingsWithCursor {
  const settings: Record<string, unknown> = { ...defaultFakeHostSettings() };
  delete settings.cuaStrictInputGuards;
  return settings as HostSettingsWithCursor;
}

describe("Settings > Computer use > Strict input guards", () => {
  it("shows guards off when the host omits the key, as the host runs them (opt-in)", async () => {
    expect(resolveStrictInputGuards(null)).toBe(false);
    expect(resolveStrictInputGuards(settingsWithout())).toBe(false);
    expect(resolveStrictInputGuards(defaultFakeHostSettings({ cuaStrictInputGuards: true }))).toBe(true);
    const container = await render(
      makeClient(),
      <ComputerUseInputGuardsCard hostSettings={settingsWithout()} settingsStatus="live" cardStyle={{}} />,
    );
    expect(toggle(container)?.getAttribute("aria-checked")).toBe("false");
    expect(toggle(container)?.disabled).toBe(false);
  });

  it("persists the switch through update_settings and reports the new settings", async () => {
    const client = makeClient();
    const update = vi
      .spyOn(client, "updateSettings")
      .mockResolvedValue({ type: "command_result", reqId: "r1", ok: true, value: {} });
    const onPatchSaved = vi.fn();
    const container = await render(
      client,
      <ComputerUseInputGuardsCard
        hostSettings={defaultFakeHostSettings({ cuaStrictInputGuards: true })}
        settingsStatus="live"
        onPatchSaved={onPatchSaved}
        cardStyle={{}}
      />,
    );
    await act(async () => toggle(container)?.click());
    expect(update).toHaveBeenCalledExactlyOnceWith({ cuaStrictInputGuards: false });
    expect(onPatchSaved).toHaveBeenCalledExactlyOnceWith({ cuaStrictInputGuards: false });
  });

  it("writes through the scoped save of another machine", async () => {
    const savePatch = vi.fn().mockResolvedValue({ ok: true });
    const container = await render(
      makeClient(),
      <ComputerUseInputGuardsCard
        hostSettings={defaultFakeHostSettings({ cuaStrictInputGuards: false })}
        settingsStatus="live"
        savePatch={savePatch}
        cardStyle={{}}
      />,
    );
    await act(async () => toggle(container)?.click());
    expect(savePatch).toHaveBeenCalledExactlyOnceWith({ cuaStrictInputGuards: true });
  });

  it("returns to the host value and says why when the write is refused", async () => {
    const client = makeClient();
    vi.spyOn(client, "updateSettings").mockResolvedValue({
      type: "command_result",
      reqId: "r2",
      ok: false,
      error: { code: "permission_denied", reason: "person_only", message: "A person must change this.", retryable: false },
    });
    const container = await render(
      client,
      <ComputerUseInputGuardsCard
        hostSettings={defaultFakeHostSettings({ cuaStrictInputGuards: true })}
        settingsStatus="live"
        cardStyle={{}}
      />,
    );
    await act(async () => toggle(container)?.click());
    expect(toggle(container)?.getAttribute("aria-checked")).toBe("true");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("A person must change this.");
  });

  it("cannot be changed while the host's settings are not live", async () => {
    const container = await render(
      makeClient(),
      <ComputerUseInputGuardsCard
        hostSettings={null}
        settingsStatus="unavailable"
        unavailableReason="Offline."
        cardStyle={{}}
      />,
    );
    expect(toggle(container)?.disabled).toBe(true);
    expect(container.textContent).toContain("Offline.");
  });
});


describe("Settings > Computer use > Screen capture (Part 90 G-01)", () => {
  const captureToggle = (container: HTMLElement) =>
    container.querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Screen capture"]');

  it("shows capture on when the host omits the key and saves only enableComputerScreenCapture", async () => {
    const client = makeClient();
    const update = vi
      .spyOn(client, "updateSettings")
      .mockResolvedValue({ type: "command_result", reqId: "r3", ok: true, value: {} });
    const onPatchSaved = vi.fn();
    const container = await render(
      client,
      <ComputerUseInputGuardsCard
        setting="enableComputerScreenCapture"
        hostSettings={defaultFakeHostSettings()}
        settingsStatus="live"
        onPatchSaved={onPatchSaved}
        cardStyle={{}}
      />,
    );
    expect(container.querySelector("[data-cua-screen-capture-card]")).not.toBeNull();
    expect(container.querySelector("[data-cua-input-guards-card]")).toBeNull();
    expect(container.textContent).toContain("no pixels reach the agent");
    expect(captureToggle(container)?.getAttribute("aria-checked")).toBe("true");
    await act(async () => captureToggle(container)?.click());
    expect(update).toHaveBeenCalledExactlyOnceWith({ enableComputerScreenCapture: false });
    expect(onPatchSaved).toHaveBeenCalledExactlyOnceWith({ enableComputerScreenCapture: false });
  });

  it("reads an explicit off from the host", async () => {
    const container = await render(
      makeClient(),
      <ComputerUseInputGuardsCard
        setting="enableComputerScreenCapture"
        hostSettings={defaultFakeHostSettings({ enableComputerScreenCapture: false })}
        settingsStatus="live"
        cardStyle={{}}
      />,
    );
    expect(captureToggle(container)?.getAttribute("aria-checked")).toBe("false");
  });
});
