// Settings > Providers reorder by pointer drag in a real browser (goat-si/goat#4257): dragging OmO's grip onto
// Cursor's row moves OmO there, keeps it there, and saves the new order on the host.
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { HostSettings } from "@goat2/contracts-rs";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { DEFAULT_HOST_SETTINGS } from "../settings/scopedHostSettings.ts";
import { DEFAULT_UI, type UiState } from "../ui-state/uiState.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ProvidersMode } from "./ProvidersMode.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-11-30T11:55:00.000Z";
let root: Root | null = null;
let host: HTMLDivElement | null = null;
afterEach(() => {
  const r = root;
  if (r) act(() => r.unmount());
  host?.remove();
  root = null;
  host = null;
  setWebLocaleForTest(null);
});

const rowIds = () => [...document.querySelectorAll<HTMLElement>("[data-providers-list] [data-provider-row]")].map((row) => row.dataset.providerRow);
const center = (el: Element) => {
  const r = el.getBoundingClientRect();
  return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
};
const pointer = (target: EventTarget, type: string, x: number, y: number) =>
  target.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y, pointerId: 1, isPrimary: true, button: 0, buttons: type === "pointerup" ? 0 : 1, pointerType: "mouse" }));
// page.viewport() answers once the frame has its new size, but Chromium fires the frame's `resize` event at its next
// rendering step. dnd-kit's PointerSensor cancels a press on any window `resize`, so a press made before that event
// arrives is dropped without a drag (no move, no save). Wait for the event itself before pressing.
async function setViewport(width: number, height: number) {
  if (window.innerWidth === width && window.innerHeight === height) return;
  const resized = new Promise<void>((resolve) => window.addEventListener("resize", () => resolve(), { once: true }));
  await page.viewport(width, height);
  await resized;
}

it("drags a provider to a new place in the list and saves the order", async () => {
  await setViewport(1000, 800);
  act(() => setWebLocaleForTest("en"));
  const entries: ServerProviderEntry[] = demoProviderEntries(AT);
  const port = {
    subscribe: (listener: (list: ServerProviderEntry[]) => void) => {
      listener(entries);
      return () => {};
    },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: vi.fn(async () => ({})),
  } as unknown as HostProviderPort;
  const settings: HostSettings = { ...DEFAULT_HOST_SETTINGS, providerOrder: [] };
  const updateSettings = vi.fn(async () => ({ ok: true }));
  const client = {
    setDocumentHidden: () => {},
    watchSettings: (cb: (s: HostSettings | null) => void) => {
      cb(settings);
      return () => {};
    },
    updateSettings,
  };
  function Harness() {
    const [ui, setUiState] = useState<UiState>({ ...DEFAULT_UI, mode: "settings" });
    const setUi = (patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) =>
      setUiState((prev) => ({ ...prev, ...(typeof patch === "function" ? patch(prev) : patch) }));
    return (
      <HostProvider value={{ client, now: () => new Date(AT) } as unknown as HostContextValue}>
        <ProvidersProvider port={port}>
          <ProvidersMode ui={ui} setUi={setUi} top={null} rail={null} nav={null} />
        </ProvidersProvider>
      </HostProvider>
    );
  }
  host = document.createElement("div");
  host.style.cssText = "display:flex;height:760px;width:960px";
  document.body.appendChild(host);
  const r = createRoot(host);
  root = r;
  act(() => r.render(<Harness />));

  expect(rowIds()).toEqual(["codex", "claudeAgent", "cursor", "opencode", "antigravity", "pi", "omo", "acp-kimi-code", "acp-kilo"]);
  const grip = document.querySelector<HTMLElement>('[data-provider-grip="omo"]')!;
  const start = center(grip);
  const target = center(document.querySelector('[data-provider-row="cursor"]')!);
  await act(async () => {
    pointer(grip, "pointerdown", start.x, start.y);
  });
  // Past the 6px activation distance, then onto Cursor's row in steps, then drop.
  for (let i = 1; i <= 10; i++) {
    await act(async () => {
      pointer(document, "pointermove", start.x, start.y + ((target.y - start.y) * i) / 10);
      await new Promise((resolve) => requestAnimationFrame(resolve));
    });
  }
  await act(async () => {
    pointer(document, "pointerup", start.x, target.y);
  });
  const moved = ["codex", "codex-2", "claudeAgent", "omo", "cursor", "opencode", "antigravity", "pi", "acp-kimi-code", "acp-kilo"];
  await vi.waitFor(() => expect(updateSettings).toHaveBeenCalledWith({ providerOrder: moved }));
  expect(rowIds()).toEqual(moved.filter((id) => id !== "codex-2"));
  expect(document.querySelector("[data-providers-order-status]")?.textContent).toBe("OmO moved to position 3 of 9.");
});
