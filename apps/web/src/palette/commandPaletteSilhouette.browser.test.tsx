import "../index.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, it } from "vitest";
import { page } from "vitest/browser";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
import { OpenCommandPaletteDialog } from "../components/CommandPalette.tsx";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { demoLocalProjects } from "../host/demoFleetMachines.ts";
import { setGoat2HostProjects } from "../newThreadDraft.ts";
import { clearPalettePortStateForTests } from "./palettePort.ts";
import { V1CommandPalette } from "./V1CommandPalette.tsx";

// The command palette keeps one silhouette: a long list, a short list and the empty state all render at the same
// height, so typing never resizes the dialog under the cursor.
const cleanup: Array<() => void> = [];

beforeAll(async () => {
  // Warm the deferred OpenCommandPaletteDialog chunk once so cold Vite transforms under CI load do not
  // outlast the first test's option-list poll.
  await OpenCommandPaletteDialog.preload();
}, 30_000);

beforeEach(() => {
  localStorage.clear();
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

function openPalette() {
  const mac = navigator.platform.toLowerCase().includes("mac");
  window.dispatchEvent(
    new KeyboardEvent("keydown", { key: "k", code: "KeyK", metaKey: mac, ctrlKey: !mac, bubbles: true, cancelable: true }),
  );
}

// Layout height (offsetHeight), so the dialog's open scale transition does not count.
const paletteHeight = () =>
  document.querySelector<HTMLElement>('[data-testid="command-palette"]')?.offsetHeight ?? 0;

for (const theme of ["light", "dark"] as const) {
  it(`keeps the palette height fixed across a long list, a short list and the empty state (${theme})`, async () => {
    await page.viewport(1024, 800);
    await mountPalette(theme);
    await act(async () => openPalette());
    await expect.poll(() => document.querySelector('[data-testid="command-palette"]'), { timeout: 10_000 }).not.toBeNull();
    await expect
      .poll(() => document.querySelectorAll('[data-testid="command-palette"] [role="option"]').length, { timeout: 15_000 })
      .toBeGreaterThan(3);
    await expect.poll(paletteHeight).toBeGreaterThan(0);
    const full = paletteHeight();

    const input = page.getByRole("combobox");
    await input.fill("settings");
    await expect.poll(() => document.querySelectorAll('[data-testid="command-palette"] [role="option"]').length).toBeLessThan(6);
    await expect.poll(() => document.querySelectorAll('[data-testid="command-palette"] [role="option"]').length).toBeGreaterThan(0);
    expect(paletteHeight()).toBe(full);

    await input.fill("zzqxv no such command");
    await expect.poll(() => document.querySelector("[data-command-palette-empty]")).not.toBeNull();
    expect(paletteHeight()).toBe(full);

    // The empty message sits in the middle of the panel the results use.
    const panel = document.querySelector<HTMLElement>('[data-testid="command-palette"] [data-panel-size="list"]')!;
    const empty = document.querySelector<HTMLElement>("[data-command-palette-empty]")!;
    const panelBox = panel.getBoundingClientRect();
    const message = document.createRange();
    message.selectNodeContents(empty);
    const textBox = message.getBoundingClientRect();
    expect(textBox.height).toBeGreaterThan(0);
    expect(Math.abs(textBox.top - panelBox.top - (panelBox.bottom - textBox.bottom))).toBeLessThanOrEqual(2);
  }, 30_000);
}
