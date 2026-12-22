// @vitest-environment jsdom
// #5664: in a fresh setup with no provider on, Send opens the model picker; it used to show only an empty Favorites list
// ("Star a model to keep it here."). It says a provider is needed and offers Add a provider (another machine's picker
// says where to set one up instead).
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ModelPicker } from "./ModelPickerPanel.tsx";
import { setProvidersOpener, type ProvidersTarget } from "./navigation.ts";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  setProvidersOpener(null);
});

const disabled: ServerProviderEntry[] = demoProviderEntries("2026-12-13T00:00:00.000Z").map((e) => ({ ...e, enabled: false }));
const port = { subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => { listener(disabled); return () => {}; }, onRefused: () => () => {}, watchState: () => () => {}, call: vi.fn() } as unknown as HostProviderPort;

function renderPicker(props: { readonly onClose: () => void; readonly remote?: boolean; readonly loaded?: boolean }) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const picker = createElement(ModelPicker, {
    entries: disabled, selection: { instanceId: "codex", model: "gpt-6.1-sol" }, width: 406, onPick: vi.fn(), onClose: props.onClose, remote: props.remote ?? false, loaded: props.loaded ?? true,
  });
  act(() => root.render(createElement(ProvidersProvider, { port, children: picker })));
  cleanup = () => { act(() => root.unmount()); host.remove(); };
  return host;
}

it("says a provider is needed and offers Add a provider instead of an empty Favorites list", () => {
  const onClose = vi.fn();
  const opened: ProvidersTarget[] = [];
  setProvidersOpener((target) => opened.push(target));
  const host = renderPicker({ onClose });
  expect(host.querySelectorAll("[data-model-section]")).toHaveLength(0);
  const panel = host.querySelector<HTMLElement>("[data-model-panel] [data-no-providers]");
  expect(panel?.textContent).toContain("Add a provider to start");
  expect(panel?.textContent).toContain("GOAT needs an AI provider, such as Claude Code or Codex, to run your message.");
  expect(host.querySelector("[data-model-panel]")?.textContent).not.toContain("Star a model to keep it here.");
  const add = panel?.querySelector<HTMLButtonElement>("button[data-no-providers-add]");
  expect(add?.textContent).toBe("Add a provider");
  act(() => add?.click());
  expect(onClose).toHaveBeenCalledTimes(1);
  expect(opened).toEqual([{ view: "add", scopeMachine: null }]);
});

it("tells another machine's picker where to set a provider up, with no Add action here", () => {
  const host = renderPicker({ onClose: vi.fn(), remote: true });
  const panel = host.querySelector<HTMLElement>("[data-no-providers]");
  expect(panel?.textContent).toContain("That machine has no AI provider yet. Set one up there, then choose a model.");
  expect(panel?.querySelector("button")).toBeNull();
});

// C-gate P2: a list that has not arrived (still loading, or another machine's read failed) is not "no provider".
it("says the models are loading, not that a provider is missing, before the list arrives", () => {
  const host = renderPicker({ onClose: vi.fn(), remote: true, loaded: false });
  expect(host.querySelector("[data-no-providers]")).toBeNull();
  expect(host.querySelector("[data-providers-loading]")?.textContent).toBe("Models are still loading. Try again in a moment.");
});
