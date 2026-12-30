// Settings > Providers rows in a real browser: a provider with two accounts drags as one block, and in every language the
// number of accounts stays readable however long the state beside it is.
import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import type { ServerProviderEntry } from "./wire.ts";
import { AT, dragProvider, mountProviderList, ProviderView, setProviderViewport } from "./__tests__/providerFixtures.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let view: ProviderView;
beforeEach(() => { view = new ProviderView(); });
afterEach(() => {
  view.cleanup();
  setWebLocaleForTest(null);
});

const LOCALES = ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"] as const;
const row = (key: string) => {
  const el = document.querySelector<HTMLElement>('[data-provider-row="' + key + '"]');
  if (!el) throw new Error("no row " + key);
  return el;
};

it("drags a provider with two accounts as one block", async () => {
  await setProviderViewport(page);
  act(() => setWebLocaleForTest("en"));
  const { updateSettings } = mountProviderList(view);
  const grip = document.querySelector<HTMLElement>('[data-provider-grip="codex"]');
  if (!grip) throw new Error("no grip");
  await dragProvider(grip, row("opencode"));
  await vi.waitFor(() => expect(updateSettings).toHaveBeenCalledWith({ providerOrder: ["claudeAgent", "opencode", "codex", "codex-2", "antigravity", "pi", "omo", "acp-kimi-code", "acp-kilo"] }));
  expect([...document.querySelectorAll<HTMLElement>("[data-provider-row]")].map((r) => r.dataset.providerRow).slice(0, 4)).toEqual(["claudeAgent", "opencode", "codex", "antigravity"]);
});

it("keeps the number of accounts readable beside every state in all 9 languages", async () => {
  await setProviderViewport(page);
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
      mountProviderList(view, demoProviderEntries(AT).map((e) => (e.driver === "codex" ? state(e) : e)));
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
      view.cleanup();
    }
  }
});
