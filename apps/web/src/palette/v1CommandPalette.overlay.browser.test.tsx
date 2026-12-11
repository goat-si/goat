import "../index.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { page } from "vitest/browser";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { demoLocalProjects } from "../host/demoFleetMachines.ts";
import { setGoat2HostProjects } from "../newThreadDraft.ts";
import { clearPalettePortStateForTests } from "./palettePort.ts";
import { V1CommandPalette } from "./V1CommandPalette.tsx";

const cleanup: Array<() => void> = [];

beforeEach(() => {
  localStorage.clear();
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-theme");
});

afterEach(async () => {
  for (const close of cleanup.splice(0)) await act(async () => close());
  clearPalettePortStateForTests();
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-theme");
  localStorage.clear();
});

async function mountPalette(theme: "light" | "dark") {
  document.documentElement.classList.toggle("dark", theme === "dark");
  document.documentElement.dataset.theme = theme;
  setGoat2HostProjects(demoLocalProjects());
  const host = new FakeHost(demoWorld(), { now: () => "2026-12-12T00:00:00.000Z" });
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: null });
  const div = document.createElement("div");
  div.style.minHeight = "100vh";
  div.style.background = "var(--background)";
  document.body.append(div);
  const root = createRoot(div);
  await act(async () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <V1CommandPalette
          browse={async () => ({ error: { message: "unused" } })}
          openProjectFolder={async () => ({ error: "unused" })}
          cards={() => ({})}
          openThread={() => {}}
          openNewThread={() => {}}
          openBot={() => {}}
          projectsUnavailable={() => null}
          searcher={null}
          connected
          bots={[]}
        />
      </HostProvider>,
    );
  });
  cleanup.push(() => {
    root.unmount();
    div.remove();
    client.close();
  });
}

function dispatchCmdK() {
  const event = new KeyboardEvent("keydown", {
    key: "k",
    code: "KeyK",
    metaKey: navigator.platform.toLowerCase().includes("mac"),
    ctrlKey: !navigator.platform.toLowerCase().includes("mac"),
    bubbles: true,
    cancelable: true,
  });
  window.dispatchEvent(event);
  return event;
}

for (const theme of ["light", "dark"] as const) {
  it(`gates Command Palette Cmd+K over a modal and toggles cleanly when unobstructed (${theme})`, async () => {
    await page.viewport(960, 640);
    await mountPalette(theme);

    const modal = document.createElement("div");
    modal.setAttribute("role", "dialog");
    modal.setAttribute("aria-modal", "true");
    document.body.appendChild(modal);
    cleanup.push(() => modal.remove());

    const blocked = dispatchCmdK();
    expect(blocked.defaultPrevented).toBe(true);
    expect(document.querySelector('[data-testid="command-palette"]')).toBeNull();

    modal.remove();
    await act(async () => {
      dispatchCmdK();
    });
    await expect.poll(() => document.querySelector('[data-testid="command-palette"]')).not.toBeNull();

    await act(async () => {
      dispatchCmdK();
    });
    await expect.poll(() => document.querySelector('[data-testid="command-palette"]')).toBeNull();
  });
}
