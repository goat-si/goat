import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { userEvent } from "vitest/browser";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { defaultFakeHostSettings, FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { ComputerUseCursorSettingsCard } from "./ComputerUseCursorSettingsCard.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
});

it("shows a focus ring on every cursor switch reached with the keyboard", async () => {
  const client = new HostClient(new FakeHost(demoWorld(), { runStepMs: 60_000 }), {
    outbox: memoryStorage(),
    cache: null,
    demo: "test",
  });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  cleanups.push(() => {
    act(() => root.unmount());
    host.remove();
    client.close();
  });
  await act(async () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}>
        <ComputerUseCursorSettingsCard hostSettings={defaultFakeHostSettings()} settingsStatus="live" locale="en" />
      </HostProvider>,
    );
  });

  const switches = [...host.querySelectorAll<HTMLButtonElement>('button[role="switch"]')];
  expect(switches.map((el) => el.getAttribute("aria-label"))).toEqual([
    "Show agent cursor",
    "Always show name",
    "Window border",
  ]);
  for (const toggle of switches) {
    await userEvent.keyboard("{Tab}");
    expect(document.activeElement).toBe(toggle);
    const style = getComputedStyle(toggle);
    expect(style.outlineStyle).toBe("solid");
    expect(style.outlineWidth).toBe("2px");
  }
});
