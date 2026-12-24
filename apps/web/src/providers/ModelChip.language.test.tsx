// @vitest-environment jsdom
// Outside the composer (Memory's dreaming model, for example) the chip's button names provider, model and effort.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ModelChip } from "./ModelChip.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => setWebLocaleForTest(null));

it("names the effort on the button in the interface language", async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  const entries = demoProviderEntries("2026-11-30T11:55:00.000Z");
  const port = {
    subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => { listener(entries); return () => {}; },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: async () => undefined,
  } as unknown as HostProviderPort;
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  act(() => root.render(<ProvidersProvider port={port}><ModelChip variant="field" selection={{ instanceId: "codex", model: "gpt-6.1-sol" }} onChange={() => {}} label="Thread" /></ProvidersProvider>));
  const shown = host.querySelector("button[data-model-chip-trigger]")?.textContent;
  expect(shown).toContain("높음");
  expect(shown).not.toContain("High");
  act(() => root.unmount());
  host.remove();
});
