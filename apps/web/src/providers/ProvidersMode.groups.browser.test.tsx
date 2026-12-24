// Settings > Providers rows in a real browser: a provider with two accounts drags as one block, and in every language the
// number of accounts stays readable however long the state beside it is.
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { HostSettings } from "@goat2/contracts-rs";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { DEFAULT_HOST_SETTINGS } from "../settings/scopedHostSettings.ts";
import { DEFAULT_UI, type UiState } from "../ui-state/uiState.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ProvidersMode } from "./ProvidersMode.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-11-30T11:55:00.000Z";
const LOCALES = ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"] as const;
let root: Root | null = null;
let host: HTMLDivElement | null = null;
const unmount = () => {
  const r = root;
  if (r) act(() => r.unmount());
  host?.remove();
  root = null;
  host = null;
};
afterEach(() => {
  unmount();
  setWebLocaleForTest(null);
});

function mount(entries: ServerProviderEntry[]) {
  const port = {
    subscribe: (listener: (list: ServerProviderEntry[]) => void) => { listener(entries); return () => {}; },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: vi.fn(async () => ({})),
  } as unknown as HostProviderPort;
  const settings: HostSettings = { ...DEFAULT_HOST_SETTINGS, providerOrder: [] };
  const updateSettings = vi.fn(async () => ({ ok: true }));
  const client = { setDocumentHidden: () => {}, watchSettings: (cb: (s: HostSettings | null) => void) => { cb(settings); return () => {}; }, updateSettings };
  function Harness() {
    const [ui, setUiState] = useState<UiState>({ ...DEFAULT_UI, mode: "settings" });
    return (
      <HostProvider value={{ client, now: () => new Date(AT) } as unknown as HostContextValue}>
        <ProvidersProvider port={port}>
          <ProvidersMode ui={ui} setUi={(patch) => setUiState((prev) => ({ ...prev, ...(typeof patch === "function" ? patch(prev) : patch) }))} top={null} rail={null} nav={null} />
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
  return { updateSettings };
}

const row = (key: string) => {
  const el = document.querySelector<HTMLElement>('[data-provider-row="' + key + '"]');
  if (!el) throw new Error("no row " + key);
  return el;
};
const center = (el: Element) => {
  const r = el.getBoundingClientRect();
  return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
};
const pointer = (target: EventTarget, type: string, x: number, y: number) =>
  target.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y, pointerId: 1, isPrimary: true, button: 0, buttons: type === "pointerup" ? 0 : 1, pointerType: "mouse" }));
// dnd-kit drops a press on any window "resize" (see ProvidersMode.drag.browser.test.tsx), so wait for the event itself.
async function setViewport(width: number, height: number) {
  if (window.innerWidth === width && window.innerHeight === height) return;
  const resized = new Promise<void>((resolve) => window.addEventListener("resize", () => resolve(), { once: true }));
  await page.viewport(width, height);
  await resized;
}

it("drags a provider with two accounts as one block", async () => {
  await setViewport(1000, 800);
  act(() => setWebLocaleForTest("en"));
  const { updateSettings } = mount(demoProviderEntries(AT));
  const grip = document.querySelector<HTMLElement>('[data-provider-grip="codex"]');
  if (!grip) throw new Error("no grip");
  const start = center(grip);
  const target = center(row("cursor"));
  await act(async () => { pointer(grip, "pointerdown", start.x, start.y); });
  for (let i = 1; i <= 10; i++) {
    await act(async () => {
      pointer(document, "pointermove", start.x, start.y + ((target.y - start.y) * i) / 10);
      await new Promise((resolve) => requestAnimationFrame(resolve));
    });
  }
  await act(async () => { pointer(document, "pointerup", start.x, target.y); });
  await vi.waitFor(() => expect(updateSettings).toHaveBeenCalledWith({ providerOrder: ["claudeAgent", "cursor", "codex", "codex-2", "opencode", "antigravity", "pi", "omo", "acp-kimi-code", "acp-kilo"] }));
  expect([...document.querySelectorAll<HTMLElement>("[data-provider-row]")].map((r) => r.dataset.providerRow).slice(0, 4)).toEqual(["claudeAgent", "cursor", "codex", "opencode"]);
});

it("keeps the number of accounts readable beside every state in all 9 languages", async () => {
  await setViewport(1000, 800);
  const states: Array<(e: ServerProviderEntry) => ServerProviderEntry> = [
    (e) => e,
    (e) => ({ ...e, probe: { ...e.probe, status: "warning", auth: { status: "unauthenticated" } } }),
    (e) => ({ ...e, probe: { ...e.probe, status: "error" } }),
    (e) => ({ ...e, probe: { ...e.probe, status: "warning" } }),
    (e) => ({ ...e, accountHealth: { status: "credits_active" } as NonNullable<ServerProviderEntry["accountHealth"]> }),
    (e) => ({ ...e, enabled: false }),
  ];
  for (const locale of LOCALES) {
    await loadWebLocale(locale);
    act(() => setWebLocaleForTest(locale));
    for (const state of states) {
      mount(demoProviderEntries(AT).map((e) => (e.driver === "codex" ? state(e) : e)));
      const line = row("codex");
      const count = line.querySelector<HTMLElement>("[data-provider-account-count]");
      const grip = document.querySelector<HTMLElement>('[data-provider-grip="codex"]');
      if (!count || !grip) throw new Error("no count in " + locale);
      const said = locale + ": " + line.textContent;
      expect(count.textContent, said).toContain("2");
      expect(count.scrollWidth, said).toBeLessThanOrEqual(count.clientWidth + 1);
      expect(count.getBoundingClientRect().right, said).toBeLessThanOrEqual(grip.getBoundingClientRect().left + 0.5);
      // The state keeps enough room to be read, even when it is cut.
      expect(count.previousElementSibling?.getBoundingClientRect().width, said).toBeGreaterThan(20);
      expect(line.getBoundingClientRect().height, said).toBeLessThan(60);
      unmount();
    }
  }
});
